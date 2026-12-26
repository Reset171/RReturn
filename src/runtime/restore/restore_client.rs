use super::scrub_timeline::with_scrub_ring;
use super::super::Game;
use super::benchmark::*;
use super::restore::{sync_streaming_lit_for_chunks, sync_streaming_lit_from_world};
use super::snapshots::*;
use super::types::*;
use super::ui_snapshot::*;
use horizon_client::{
    chunk::Chunk,
    chunk_map::ChunkMembershipDelta,
    fast_hash::{FxHashMap, FxHashSet},
    world::DirtySections,
};
use horizon_world::registry::BlockStateId;
use std::{
    collections::HashSet,
    sync::Arc,
};

pub fn apply_client_rollback_with_ui(game: &mut Game<'_>, slot: &str, restore_ui: bool) {
    apply_client_rollback_with_ui_opts(game, slot, restore_ui, true);
}

pub fn apply_client_rollback_with_ui_opts(
    game: &mut Game<'_>,
    slot: &str,
    restore_ui: bool,
    emit_log: bool,
) {
    apply_client_rollback_with_ui_preopened(game, slot, restore_ui, emit_log, None);
}

pub fn apply_client_rollback_with_ui_preopened(
    game: &mut Game<'_>,
    slot: &str,
    restore_ui: bool,
    emit_log: bool,
    preopened: Option<(Option<Arc<ClientUiSnapshot>>, Option<i32>)>,
) {
    let t_total = std::time::Instant::now();
    let mut cli_bench = apply_client_level_rollback_inner(game, slot, None);
    let hint = current_client_policy_hint(game, slot == "scrub");
    if restore_ui && slot != "scrub" && !hint.skip_client_ui {
        let policy = resolve_local_client_policy(game, false);
        let (poll_ns, ui_apply_ns) = match preopened {
            Some((Some(ui_snap), srv_gm)) => {
                cache_client_ui_slot(slot, Arc::clone(&ui_snap));
                restore_client_ui_on_rollback_preopened(game, &ui_snap, &policy, srv_gm)
            }
            Some((None, _)) => {
                let fence = take_owner_rollback_fence();
                let t_poll = std::time::Instant::now();
                if fence.is_some() && game.remote.is_some() {
                    game.rreturn_drain_remote_until_fence(fence, false);
                } else {
                    let _ = game.poll_remote();
                }
                (t_poll.elapsed().as_nanos().min(u64::MAX as u128) as u64, 0)
            }
            None => {
                let ui_root = resolve_ui_world_root(&game.world_root);
                if let Some(ui_snap) = load_client_ui_slot(&ui_root, slot) {
                    restore_client_ui_on_rollback_timed(game, &ui_snap, &policy)
                } else {
                    let fence = take_owner_rollback_fence();
                    let t_poll = std::time::Instant::now();
                    if fence.is_some() && game.remote.is_some() {
                        game.rreturn_drain_remote_until_fence(fence, false);
                    }
                    (t_poll.elapsed().as_nanos().min(u64::MAX as u128) as u64, 0)
                }
            }
        };
        if let Some(ref mut b) = cli_bench {
            b.poll_remote_ns = poll_ns;
            b.ui_ns = ui_apply_ns;
            b.total_ns = t_total.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            b.total_ms = b.total_ns as f64 / 1_000_000.0;
        }
    } else {
        let _ = take_owner_rollback_fence();
    }
    if let Some(b) = cli_bench {
        with_state_mut(|st| st.last_client_rollback_benchmark = Some(b));
        enqueue_client_rollback_bench_log(&game.world_root, slot, b, emit_log);
    }
}

pub fn apply_client_level_rollback(game: &mut Game<'_>, slot: &str) {
    apply_client_level_rollback_with_origin(game, slot, None);
}

pub fn apply_client_level_rollback_with_origin(
    game: &mut Game<'_>,
    slot: &str,
    anchor_dim: Option<Dim>,
) {
    if let Some(b) = apply_client_level_rollback_inner(game, slot, anchor_dim) {
        with_state_mut(|st| st.last_client_rollback_benchmark = Some(b));
        enqueue_client_rollback_bench_log(&game.world_root, slot, b, true);
    }
}

fn mark_section_3x3x3(
    dirty_sections: &mut DirtySections,
    cx: i32,
    sy: usize,
    cz: i32,
    num_sections: i32,
) {
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let s = sy as i32 + dy;
                if (0..num_sections).contains(&s) {
                    dirty_sections.insert((cx + dx, s, cz + dz));
                }
            }
        }
    }
}

fn mark_changed_chunk_sections(
    dirty_sections: &mut DirtySections,
    live_chunk: &Chunk,
    snap_chunk: &Chunk,
    cx: i32,
    cz: i32,
    num_sections: i32,
) -> usize {
    let mut dirtied = 0usize;
    for (s_idx, snap_sec) in snap_chunk.sections.iter().enumerate() {
        let changed_sec = match live_chunk.sections.get(s_idx) {
            Some(live_sec) => {
                !Arc::ptr_eq(live_sec, snap_sec)
                    && (live_sec.blocks != snap_sec.blocks
                        || live_sec.biomes != snap_sec.biomes
                        || !live_sec.light.same_as(&snap_sec.light))
            }
            None => true,
        };
        if changed_sec {
            mark_section_3x3x3(dirty_sections, cx, s_idx, cz, num_sections);
            dirtied += 1;
        }
    }
    dirtied
}

fn insert_missing_client_chunks(
    game: &mut Game<'_>,
    client_snap: &ClientBlockSnapshot,
    keys: &[(i32, i32)],
    num_sections: i32,
    sections_dirtied: &mut usize,
    lit_dirty_keys: &mut Vec<(i32, i32)>,
    chunks_swapped: &mut usize,
) {
    for &(cx, cz) in keys {
        if let Some(snap_chunk) = client_snap.chunks.get(&(cx, cz)) {
            for s_idx in 0..snap_chunk.sections.len() {
                mark_section_3x3x3(&mut game.world.dirty_sections, cx, s_idx, cz, num_sections);
                *sections_dirtied += 1;
            }
            game.streaming
                .insert_remote(&mut game.world, (**snap_chunk).clone());
            lit_dirty_keys.push((cx, cz));
            *chunks_swapped += 1;
        }
    }
}

fn apply_client_level_rollback_inner(
    game: &mut Game<'_>,
    slot: &str,
    anchor_dim: Option<Dim>,
) -> Option<ClientRollbackBenchmark> {
    let is_scrub = slot == "scrub";
    let t_start = std::time::Instant::now();
    if !is_scrub {
        let _ = game.stop_remote_mining();
        if let Some(r) = game.remote.as_mut() {
            r.rreturn_reset_client_state();
        }
    } else if let Some(r) = game.remote.as_mut() {
        r.rreturn_clear_transient_menu_state();
    }
    let jukebox_positions: Vec<[i32; 3]> = game
        .jukebox_sounds
        .keys()
        .map(|&(x, y, z)| [x, y, z])
        .collect();
    for pos in jukebox_positions {
        game.jukebox_stop_event(pos);
    }
    game.mount_menu_reset();
    game.mount = Default::default();
    game.ender_open = None;
    game.rreturn_restore_sign_edit(None);
    game.close_dialogs();
    game.rreturn_restore_book(None);
    if game.screen == super::super::Screen::Mod {
        game.close_mod_screen();
    }
    game.kept_block_entities.get_mut().clear();
    close_client_container_local(game);
    game.carried = None;
    game.craft_grid.fill(None);
    game.craft_size = 2;
    game.station = None;
    game.container = None;
    game.craft_table = None;
    game.sign_edit = None;
    game.book = None;
    game.command_block_screen = None;
    if !is_scrub {
        game.mining = None;
    }
    game.clicks.miss_time = 0;
    game.hotbar_pop = [0; 10];
    if !is_scrub {
        let prev_vignette = if game.screen_fx.vignette_brightness >= 0.99 {
            0.0
        } else {
            game.screen_fx.vignette_brightness
        };
        game.screen_fx = Default::default();
        game.screen_fx.vignette_brightness = prev_vignette;
        game.sculk.darkness = Default::default();
    }
    game.stop_emote();
    game.clear_remote_hooks();
    game.end.clear_remote_eyes();
    game.maps = Default::default();
    game.recipe_ui.reset_screen();
    if !is_scrub {
        game.snap_player_model_rotation();
    }
    game.water_plane_scan.set(None);
    game.water_plane_memo.set(None);
    game.adv.toasts.clear();
    if !is_scrub {
        game.cart_sounds.clear();
        game.riding_cart_sounds = None;
    }
    game.pad.menu.stop_craft();
    game.pad_clear_focus();
    game.pad_player_replaced();
    game.far_beacons.clear();
    game.test_highlights.clear();
    game.spawner_tick_positions.clear();
    game.trial_spawner_tick_positions.clear();
    if !is_scrub {
        game.particles.clear();
        game.particles.sounds.clear();
        game.pickups.clear();
        game.transient_blocks.clear();
        game.world.immediate_sections.clear();
        game.destroying.clear();
        game.item_activation.reset();
        game.titles = Default::default();
        game.flash = 0;
    }

    let reset_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
    let t_lookup = std::time::Instant::now();
    let client_snap = match get_client_slot_snapshot_clone(slot) {
        Some(s) => s,
        None => {
            let lookup_ns = t_lookup.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            let (px, pz) = game
                .player
                .as_ref()
                .map(|p| ((p.position.x as i32) >> 4, (p.position.z as i32) >> 4))
                .unwrap_or((0, 0));

            let mut candidate_chunks: HashSet<(i32, i32)> =
                game.world.modified.iter().copied().collect();
            for dz in -3..=3 {
                for dx in -3..=3 {
                    candidate_chunks.insert((px + dx, pz + dz));
                }
            }

            let mut diffs = Vec::new();
            let mut changed_biomes = Vec::new();
            for (cx, cz) in candidate_chunks {
                if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)) {
                    if let Some(disk_chunk) =
                        game.save
                            .load(cx, cz, game.pack.assets.registry, game.res.biomes())
                    {
                        let min_y = disk_chunk.min_y();
                        for (s_idx, disk_sec) in disk_chunk.sections.iter().enumerate() {
                            let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                                continue;
                            };
                            if disk_sec.biomes != live_sec.biomes {
                                changed_biomes.push((cx, cz, s_idx, disk_sec.biomes.clone()));
                            }
                            if disk_sec.blocks == live_sec.blocks {
                                continue;
                            }
                            let y_base = min_y + (s_idx as i32) * 16;
                            let x_base = cx * 16;
                            let z_base = cz * 16;
                            for sy in 0..16 {
                                for sz in 0..16 {
                                    for sx in 0..16 {
                                        let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                                        let want = disk_sec.get(idx);
                                        let current = live_sec.get(idx);
                                        if current != want {
                                            diffs.push((
                                                x_base + sx,
                                                y_base + sy,
                                                z_base + sz,
                                                current,
                                                want,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let dirty_before = game.world.dirty_sections.len();
            for &(x, y, z, _, want) in &diffs {
                let _ = game.world.set(x, y, z, BlockStateId(want));
            }
            if !changed_biomes.is_empty() {
                let num_sections = game.world.layout().sections() as i32;
                for (cx, cz, s_idx, biomes) in changed_biomes {
                    if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                        let mut chunk = (*live_chunk).clone();
                        if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                            Arc::make_mut(sec_arc).biomes = biomes;
                        }
                        game.world.chunks.insert((cx, cz), Arc::new(chunk));
                    }
                    for dz in -1..=1 {
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                let s = s_idx as i32 + dy;
                                if (0..num_sections).contains(&s) {
                                    game.world.dirty_sections.insert((cx + dx, s, cz + dz));
                                }
                            }
                        }
                    }
                }
                game.world.revision = game.world.revision.wrapping_add(1);
            }
            sync_streaming_lit_from_world(game);
            game.streaming.center = (px, pz);
            let dirty_marked = game.world.dirty_sections.len().saturating_sub(dirty_before);
            let elapsed_ms = (t_start.elapsed().as_nanos() as f64) / 1_000_000.0;

            sync_client_epoch();
            game.mob_index = Default::default();
            game.dropped_index = Default::default();
            game.falling_index = Default::default();
            game.orb_index = Default::default();
            game.tnt_index = Default::default();

            let mut report = format!(
                "[RReturn][Client-Spark] === CLIENT ROLLBACK [{slot}]: {elapsed_ms:.2} ms ===\n\
                 |-- Source: Disk Fallback (RAM Cache MISS)\n\
                 |-- Blocks Changed ({}):",
                diffs.len()
            );
            for &(x, y, z, old_id, new_id) in diffs.iter().take(10) {
                let old_name = game.res.facts().get(BlockStateId(old_id)).name.clone();
                let new_name = game.res.facts().get(BlockStateId(new_id)).name.clone();
                report.push_str(&format!(
                    "\n|   |-- [{x}, {y}, {z}]: {old_name} ({old_id}) -> {new_name} ({new_id})"
                ));
            }
            if diffs.len() > 10 {
                report.push_str(&format!("\n|   |-- ... and {} more", diffs.len() - 10));
            }
            report.push_str(&format!("\n|-- Dirty Sections Marked: {dirty_marked}"));
            log::info!("{report}");
            append_to_rreturn_log(&game.world_root, &report);
            let total_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            return Some(ClientRollbackBenchmark {
                total_ns,
                total_ms: total_ns as f64 / 1_000_000.0,
                reset_ns,
                lookup_ns,
                scan_swap_ns: total_ns.saturating_sub(reset_ns.saturating_add(lookup_ns)),
                poll_remote_ns: 0,
                ui_ns: 0,
                chunks_total: game.world.chunks.len(),
                chunks_swapped: diffs.len(),
                sections_dirtied: dirty_marked,
                used_delta_cursor: false,
            });
        }
    };
    let lookup_ns = t_lookup.elapsed().as_nanos().min(u64::MAX as u128) as u64;

    let (px, pz) = game
        .player
        .as_ref()
        .map(|p| ((p.position.x as i32) >> 4, (p.position.z as i32) >> 4))
        .unwrap_or((0, 0));

    let dim_switched = game.dim != client_snap.dim
        || (is_scrub && game.rreturn_needs_dim_visual_sync(client_snap.dim));
    let crossed_dim = is_scrub
        && (dim_switched || anchor_dim.is_some_and(|anchor| anchor != client_snap.dim));

    if dim_switched {
        if !is_scrub {
            let total_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            return Some(ClientRollbackBenchmark {
                total_ns,
                total_ms: total_ns as f64 / 1_000_000.0,
                reset_ns,
                lookup_ns,
                scan_swap_ns: total_ns.saturating_sub(reset_ns.saturating_add(lookup_ns)),
                poll_remote_ns: 0,
                ui_ns: 0,
                chunks_total: client_snap.chunks.len(),
                chunks_swapped: 0,
                sections_dirtied: 0,
                used_delta_cursor: false,
            });
        }
        let target_visual = with_scrub_ring(|r| r.dim_visuals.get(&client_snap.dim).cloned());
        let center_pos = game
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z]);
        game.rreturn_clear_remote_entities_for_dim_switch();
        game.rreturn_switch_client_dim_and_chunks(
            client_snap.dim,
            target_visual.as_ref(),
            Some((*client_snap.chunks).clone()),
            center_pos,
            true,
        );
        game.rreturn_finish_seamless_level_load();
        sync_streaming_lit_from_world(game);
        sync_client_epoch();
        game.mob_index = Default::default();
        game.dropped_index = Default::default();
        game.falling_index = Default::default();
        game.orb_index = Default::default();
        game.tnt_index = Default::default();
        let total_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        return Some(ClientRollbackBenchmark {
            total_ns,
            total_ms: total_ns as f64 / 1_000_000.0,
            reset_ns,
            lookup_ns,
            scan_swap_ns: total_ns.saturating_sub(reset_ns.saturating_add(lookup_ns)),
            poll_remote_ns: 0,
            ui_ns: 0,
            chunks_total: client_snap.chunks.len(),
            chunks_swapped: client_snap.chunks.len(),
            sections_dirtied: 0,
            used_delta_cursor: false,
        });
    }

    if !is_scrub {
        let t_scan = std::time::Instant::now();
        let chunks_total = client_snap.chunks.len();
        let num_sections = game.world.layout().sections() as i32;
        let client_rd = game.settings.render_distance.max(2) + 2;
        let client_cursor = get_client_slot_cursor(slot, game.dim);
        let mut used_delta_cursor = false;
        let mut chunks_swapped = 0usize;
        let mut sections_dirtied = 0usize;
        let mut lit_dirty_keys: Vec<(i32, i32)> = Vec::new();
        let mut removed_keys: Vec<(i32, i32)> = Vec::new();
        let mut new_chunks_to_insert: Vec<(i32, i32)> = Vec::new();

        if let Some((touch_cur, mem_rev)) = client_cursor
            && let Some(srv_changed) = client_snap.changed_hint.as_deref()
            && let Some(srv_removed) = client_snap.removed_hint.as_deref()
            && let Some(mut candidates) = game
                .world
                .chunks
                .touched_since(touch_cur)
                .map(|iter| iter.copied().collect::<Vec<_>>())
                .or_else(|| {
                    let deltas = game.world.chunks.deltas_since(mem_rev)?;
                    let mut out: Vec<(i32, i32)> = Vec::new();
                    for (_, delta) in deltas {
                        match delta {
                            ChunkMembershipDelta::Added(k)
                            | ChunkMembershipDelta::Returned(k)
                            | ChunkMembershipDelta::Removed(k) => {
                                out.push(k);
                            }
                            ChunkMembershipDelta::Reset => return None,
                        }
                    }
                    out.extend(game.world.modified.iter().copied());
                    Some(out)
                })
        {
            candidates.extend(srv_changed.iter().copied());
            candidates.extend(srv_removed.iter().copied());
            if candidates.len() > 1 {
                candidates.sort_unstable();
                candidates.dedup();
            }
            for (cx, cz) in candidates {
                match (
                    game.world.chunks.get(&(cx, cz)).cloned(),
                    client_snap.chunks.get(&(cx, cz)),
                ) {
                    (Some(live_chunk), Some(snap_chunk)) => {
                        if !Arc::ptr_eq(&live_chunk, snap_chunk) {
                            let sec_diff = mark_changed_chunk_sections(
                                &mut game.world.dirty_sections,
                                &live_chunk,
                                snap_chunk,
                                cx,
                                cz,
                                num_sections,
                            );
                            sections_dirtied += sec_diff;
                            game.world.chunks.insert((cx, cz), Arc::clone(snap_chunk));
                            if sec_diff > 0 {
                                lit_dirty_keys.push((cx, cz));
                            }
                            chunks_swapped += 1;
                        }
                    }
                    (Some(_), None) => {
                        for s_idx in 0..(num_sections.max(0) as usize) {
                            mark_section_3x3x3(
                                &mut game.world.dirty_sections,
                                cx,
                                s_idx,
                                cz,
                                num_sections,
                            );
                        }
                        game.world.chunks.remove(&(cx, cz));
                        removed_keys.push((cx, cz));
                    }
                    (None, Some(_)) => {
                        if (cx - px).abs().max((cz - pz).abs()) <= client_rd {
                            new_chunks_to_insert.push((cx, cz));
                        }
                    }
                    (None, None) => {}
                }
            }
            for dz in -2..=2 {
                for dx in -2..=2 {
                    let key = (px + dx, pz + dz);
                    if !game.world.chunks.contains_key(&key)
                        && client_snap.chunks.contains_key(&key)
                        && !new_chunks_to_insert.contains(&key)
                    {
                        new_chunks_to_insert.push(key);
                    }
                }
            }
            if !new_chunks_to_insert.is_empty() {
                insert_missing_client_chunks(
                    game,
                    &client_snap,
                    &new_chunks_to_insert,
                    num_sections,
                    &mut sections_dirtied,
                    &mut lit_dirty_keys,
                    &mut chunks_swapped,
                );
            }
            used_delta_cursor = true;
        }

        if !used_delta_cursor {
            for &(cx, cz) in game.world.chunks.keys() {
                if !client_snap.chunks.contains_key(&(cx, cz)) {
                    removed_keys.push((cx, cz));
                }
            }
            for &(cx, cz) in &removed_keys {
                for s_idx in 0..(num_sections.max(0) as usize) {
                    mark_section_3x3x3(
                        &mut game.world.dirty_sections,
                        cx,
                        s_idx,
                        cz,
                        num_sections,
                    );
                }
                game.world.chunks.remove(&(cx, cz));
            }
            let mut to_swap: Vec<((i32, i32), Arc<Chunk>, bool)> = Vec::new();
            for (&(cx, cz), snap_chunk) in client_snap.chunks.iter() {
                if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)) {
                    if !Arc::ptr_eq(live_chunk, snap_chunk) {
                        let sec_diff = mark_changed_chunk_sections(
                            &mut game.world.dirty_sections,
                            live_chunk,
                            snap_chunk,
                            cx,
                            cz,
                            num_sections,
                        );
                        sections_dirtied += sec_diff;
                        to_swap.push(((cx, cz), Arc::clone(snap_chunk), sec_diff > 0));
                    }
                } else if (cx - px).abs().max((cz - pz).abs()) <= client_rd {
                    new_chunks_to_insert.push((cx, cz));
                }
            }
            for ((cx, cz), arc, had_sec_diff) in to_swap {
                game.world.chunks.insert((cx, cz), arc);
                if had_sec_diff {
                    lit_dirty_keys.push((cx, cz));
                }
                chunks_swapped += 1;
            }
            if !new_chunks_to_insert.is_empty() {
                insert_missing_client_chunks(
                    game,
                    &client_snap,
                    &new_chunks_to_insert,
                    num_sections,
                    &mut sections_dirtied,
                    &mut lit_dirty_keys,
                    &mut chunks_swapped,
                );
            }
        }

        if !lit_dirty_keys.is_empty() || !removed_keys.is_empty() {
            game.world.revision = game.world.revision.wrapping_add(1);
            if !removed_keys.is_empty() {
                let gone: FxHashSet<(i32, i32)> = removed_keys.iter().copied().collect();
                game.streaming.forget_columns(&mut game.world, &gone);
            }
            if !lit_dirty_keys.is_empty() {
                sync_streaming_lit_for_chunks(game, &lit_dirty_keys);
            }
        }

        game.streaming.center = (px, pz);
        sync_client_epoch();
        game.mob_index = Default::default();
        game.dropped_index = Default::default();
        game.falling_index = Default::default();
        game.orb_index = Default::default();
        game.tnt_index = Default::default();
        record_client_slot_cursor(
            slot,
            game.dim,
            (
                game.world.chunks.touch_cursor(),
                game.world.chunks.membership_revision(),
            ),
        );

        let scan_swap_ns = t_scan.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let total_ns = t_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        return Some(ClientRollbackBenchmark {
            total_ns,
            total_ms: total_ns as f64 / 1_000_000.0,
            reset_ns,
            lookup_ns,
            scan_swap_ns,
            poll_remote_ns: 0,
            ui_ns: 0,
            chunks_total,
            chunks_swapped,
            sections_dirtied,
            used_delta_cursor,
        });
    }

    if crossed_dim {
        game.rreturn_clear_remote_entities_for_dim_switch();
        game.rreturn_finish_seamless_level_load();
    }

    let old_chunks: FxHashMap<(i32, i32), Arc<Chunk>> = (&*game.world.chunks).clone();
    let chunks_total = client_snap.chunks.len();
    let mut chunks_skipped_ptr = 0usize;
    let mut chunks_evaluated = 0usize;
    let mut sections_total = 0usize;
    let mut sections_skipped_ptr = 0usize;
    let mut sections_skipped_uniform = 0usize;
    let mut sections_skipped_eq = 0usize;
    let mut sections_evaluated = 0usize;
    let mut changed_coords = Vec::new();
    let mut changed_biomes = Vec::new();
    let mut changed_lights = Vec::new();

    let candidate_chunks: Option<HashSet<(i32, i32)>> = if slot == "scrub" && !crossed_dim {
        let mut touched = HashSet::new();
        with_scrub_ring(|ring| {
            ring.collect_touched_delta_chunks(&mut touched);
        });
        for &c in game.world.modified.iter() {
            touched.insert(c);
        }
        for dz in -4..=4 {
            for dx in -4..=4 {
                touched.insert((px + dx, pz + dz));
            }
        }
        Some(touched)
    } else {
        None
    };

    let mut chunk_keys: Vec<(i32, i32)> = client_snap
        .chunks
        .keys()
        .copied()
        .filter(|coord| candidate_chunks.as_ref().map_or(true, |set| set.contains(coord)))
        .collect();
    chunk_keys.sort_unstable_by_key(|&(cx, cz)| (cx - px).abs().max((cz - pz).abs()));

    let t_scan = std::time::Instant::now();
    for &(cx, cz) in &chunk_keys {
        let snap_chunk = &client_snap.chunks[&(cx, cz)];
        if let Some(live_chunk) = old_chunks.get(&(cx, cz)) {
            if Arc::ptr_eq(live_chunk, snap_chunk) {
                chunks_skipped_ptr += 1;
                continue;
            }
            chunks_evaluated += 1;
            let min_y = snap_chunk.min_y();
            for (s_idx, snap_sec) in snap_chunk.sections.iter().enumerate() {
                sections_total += 1;
                let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                    continue;
                };
                if Arc::ptr_eq(live_sec, snap_sec) {
                    sections_skipped_ptr += 1;
                    continue;
                }
                if snap_sec.biomes != live_sec.biomes {
                    changed_biomes.push((cx, cz, s_idx, snap_sec.biomes.clone()));
                }
                if !snap_sec.light.same_as(&live_sec.light) {
                    changed_lights.push((cx, cz, s_idx, snap_sec.light.clone()));
                }
                if let (Some(u1), Some(u2)) =
                    (snap_sec.blocks.uniform(), live_sec.blocks.uniform())
                {
                    if u1 == u2 {
                        sections_skipped_uniform += 1;
                        continue;
                    }
                }
                if snap_sec.blocks == live_sec.blocks {
                    sections_skipped_eq += 1;
                    continue;
                }
                sections_evaluated += 1;

                let y_base = min_y + (s_idx as i32) * 16;
                let x_base = cx * 16;
                let z_base = cz * 16;
                for sy in 0..16 {
                    for sz in 0..16 {
                        for sx in 0..16 {
                            let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                            let want = snap_sec.get(idx);
                            let current = live_sec.get(idx);
                            if current != want {
                                changed_coords.push((
                                    x_base + sx,
                                    y_base + sy,
                                    z_base + sz,
                                    current,
                                    want,
                                ));
                            }
                        }
                    }
                }
            }
        } else {
            let chunk_clone = (**snap_chunk).clone();
            game.streaming.insert_remote(&mut game.world, chunk_clone);
            chunks_evaluated += 1;
        }
    }
    for (&(cx, cz), live_chunk) in old_chunks.iter() {
        if !client_snap.chunks.contains_key(&(cx, cz))
            && let Some(disk_chunk) =
                game.save
                    .load(cx, cz, game.pack.assets.registry, game.res.biomes())
        {
            chunks_evaluated += 1;
            let min_y = disk_chunk.min_y();
            for (s_idx, disk_sec) in disk_chunk.sections.iter().enumerate() {
                sections_total += 1;
                let Some(live_sec) = live_chunk.sections.get(s_idx) else {
                    continue;
                };
                if disk_sec.biomes != live_sec.biomes {
                    changed_biomes.push((cx, cz, s_idx, disk_sec.biomes.clone()));
                }
                if disk_sec.blocks == live_sec.blocks {
                    sections_skipped_eq += 1;
                    continue;
                }
                sections_evaluated += 1;
                let y_base = min_y + (s_idx as i32) * 16;
                let x_base = cx * 16;
                let z_base = cz * 16;
                for sy in 0..16 {
                    for sz in 0..16 {
                        for sx in 0..16 {
                            let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                            let want = disk_sec.get(idx);
                            let current = live_sec.get(idx);
                            if current != want {
                                changed_coords.push((
                                    x_base + sx,
                                    y_base + sy,
                                    z_base + sz,
                                    current,
                                    want,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    let scan_ms = (t_scan.elapsed().as_nanos() as f64) / 1_000_000.0;

    let t_set = std::time::Instant::now();
    let dirty_before = game.world.dirty_sections.len();
    for &(wx, wy, wz, _, want) in &changed_coords {
        let _ = game.world.set(wx, wy, wz, BlockStateId(want));
    }
    if !changed_biomes.is_empty() {
        let num_sections = game.world.layout().sections() as i32;
        for (cx, cz, s_idx, biomes) in changed_biomes {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).biomes = biomes;
                }
                game.world.chunks.insert((cx, cz), Arc::new(chunk));
            }
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let s = s_idx as i32 + dy;
                        if (0..num_sections).contains(&s) {
                            game.world.dirty_sections.insert((cx + dx, s, cz + dz));
                        }
                    }
                }
            }
        }
        game.world.revision = game.world.revision.wrapping_add(1);
    }
    if !changed_lights.is_empty() {
        let num_sections = game.world.layout().sections() as i32;
        for (cx, cz, s_idx, light) in changed_lights {
            if let Some(live_chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                let mut chunk = (*live_chunk).clone();
                if let Some(sec_arc) = chunk.sections.get_mut(s_idx) {
                    Arc::make_mut(sec_arc).light = light;
                }
                game.world.chunks.insert((cx, cz), Arc::new(chunk));
            }
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let s = s_idx as i32 + dy;
                        if (0..num_sections).contains(&s) {
                            game.world.dirty_sections.insert((cx + dx, s, cz + dz));
                        }
                    }
                }
            }
        }
        game.world.revision = game.world.revision.wrapping_add(1);
    }
    sync_streaming_lit_from_world(game);
    game.streaming.center = (px, pz);
    if crossed_dim {
        let extra_keys: Vec<(i32, i32)> = game
            .world
            .chunks
            .keys()
            .copied()
            .filter(|k| !client_snap.chunks.contains_key(k))
            .collect();
        game.rreturn_forget_extra_chunks(&extra_keys);
    }
    let dirty_marked = game.world.dirty_sections.len().saturating_sub(dirty_before);
    let set_ms = (t_set.elapsed().as_nanos() as f64) / 1_000_000.0;
    let elapsed_ms = (t_start.elapsed().as_nanos() as f64) / 1_000_000.0;

    sync_client_epoch();
    game.mob_index = Default::default();
    game.dropped_index = Default::default();
    game.falling_index = Default::default();
    game.orb_index = Default::default();
    game.tnt_index = Default::default();

    let mut report = format!(
        "[RReturn][Client-Spark] === CLIENT ROLLBACK [{slot}]: {elapsed_ms:.2} ms ===\n\
         |-- Phase 1 (Cache Lookup): {:.2} ms [RAM HIT | dim: {}]\n\
         |-- Phase 2 (Chunks & Sections Scan): {scan_ms:.2} ms\n\
         |   |-- Chunks: {chunks_total} total | {chunks_skipped_ptr} ptr_eq | {chunks_evaluated} eval (nearest-first)\n\
         |   |-- Sections: {sections_total} in eval | {sections_skipped_ptr} ptr_eq | {sections_skipped_uniform} uniform | {sections_skipped_eq} content_eq | {sections_evaluated} eval\n\
         |-- Phase 3 (Block World Sets): {set_ms:.2} ms (blocks changed: {})\n\
         |-- Phase 4 (Mesher Invalidation): {dirty_marked} dirty sections marked",
        (t_scan.duration_since(t_start).as_nanos() as f64) / 1_000_000.0,
        game.dim.id(),
        changed_coords.len()
    );
    if !changed_coords.is_empty() {
        report.push_str("\n|-- Changed Blocks Detail:");
        for &(x, y, z, old_id, new_id) in changed_coords.iter().take(10) {
            let old_name = game.res.facts().get(BlockStateId(old_id)).name.clone();
            let new_name = game.res.facts().get(BlockStateId(new_id)).name.clone();
            report.push_str(&format!(
                "\n|   |-- [{x}, {y}, {z}]: {old_name} ({old_id}) -> {new_name} ({new_id})"
            ));
        }
        if changed_coords.len() > 10 {
            report.push_str(&format!(
                "\n|   |-- ... and {} more",
                changed_coords.len() - 10
            ));
        }
    }
    log::info!("{report}");
    append_to_rreturn_log(&game.world_root, &report);
    None
}