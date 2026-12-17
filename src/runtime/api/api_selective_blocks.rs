use super::super::Game;
use super::api_eval::ApiExecutionPlan;
use super::api_nbt_conv::{api_copy_nbt_keys, api_tag_to_horizon, horizon_tag_to_api};
use super::api_selective_globals::api_merge_attachments;
use super::restore_level_chunks::LevelChunkRestoreState;
use super::snapshots::LevelSnapshot;
use horizon_client::{
    chunk::Chunk,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    save::{block_entity_encode, decode_block_entity, decode_block_entity_for_block},
};
use horizon_core::{
    nbt::Tag,
    position::ChunkPos,
    ticks::{ChunkTicks, SavedTick},
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::registry::BlockStateId;
use rreturn::api as rr_api;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub fn api_capture_live_chunks_for_rules(
    game: &Game<'_>,
    dim_id: &str,
    plan: &ApiExecutionPlan,
) -> FxHashMap<(i32, i32), Arc<Chunk>> {
    let mut out = FxHashMap::default();
    if !plan.needs_selective_chunk_blocks() {
        return out;
    }
    for (&(cx, cz), chunk) in game.world.chunks.iter() {
        if plan.chunk_may_need_selective_blocks(dim_id, cx, cz) {
            out.insert((cx, cz), Arc::clone(chunk));
        }
    }
    out
}

fn plan_has_unconditional_block_writer(plan: &ApiExecutionPlan) -> bool {
    plan.rules.iter().any(|r| {
        r.blocks.iter().any(|br| {
            matches!(
                br.action,
                rr_api::BlockAction::SetBlockId(_) | rr_api::BlockAction::Callback(_)
            )
        })
    })
}

pub fn api_apply_selective_blocks(
    game: &mut Game<'_>,
    dim_id: &str,
    live_chunks: &FxHashMap<(i32, i32), Arc<Chunk>>,
    plan: &ApiExecutionPlan,
    is_scrub: bool,
    state: &mut LevelChunkRestoreState,
) {
    if !plan.needs_selective_chunk_blocks() {
        return;
    }
    let has_writer = plan_has_unconditional_block_writer(plan);
    let mut keys: Vec<(i32, i32)> = game.world.chunks.keys().copied().collect();
    for &k in live_chunks.keys() {
        if !game.world.chunks.contains_key(&k) {
            keys.push(k);
        }
    }
    keys.sort_unstable();
    keys.dedup();

    let mut state_lookup_cache: HashMap<String, Option<BlockStateId>> = HashMap::new();
    let is_solo = game.lan.as_ref().is_none_or(|h| h.hub.guests.len() <= 1);
    let mut any_modified = false;

    for (cx, cz) in keys {
        if !plan.chunk_may_need_selective_blocks(dim_id, cx, cz) {
            continue;
        }
        let live_chunk_opt = live_chunks.get(&(cx, cz)).cloned();
        let Some(cur_chunk_arc) = game.world.chunks.get(&(cx, cz)).cloned() else {
            continue;
        };
        let min_y = cur_chunk_arc.min_y();
        let x_base = cx * 16;
        let z_base = cz * 16;
        let mut updates: Vec<(i32, i32, i32, BlockStateId)> = Vec::new();

        for (s_idx, cur_sec) in cur_chunk_arc.sections.iter().enumerate() {
            let live_sec_opt = live_chunk_opt
                .as_ref()
                .and_then(|c| c.sections.get(s_idx));
            if !has_writer
                && let Some(live_sec) = live_sec_opt
                && (Arc::ptr_eq(live_sec, cur_sec) || live_sec.blocks == cur_sec.blocks)
            {
                continue;
            }
            let y_base = min_y + (s_idx as i32) * 16;
            for sy in 0..16 {
                let wy = y_base + sy;
                for sz in 0..16 {
                    let wz = z_base + sz;
                    for sx in 0..16 {
                        let wx = x_base + sx;
                        let idx = ((sy << 8) | (sz << 4) | sx) as usize;
                        let snap_state = cur_sec.get(idx);
                        let live_state = live_sec_opt.map_or(0, |s| s.get(idx));
                        if !has_writer && snap_state == live_state {
                            continue;
                        }
                        let res = {
                            let facts = game.res.facts();
                            let live_name = facts.get(BlockStateId(live_state)).name.as_ref();
                            let snap_name = facts.get(BlockStateId(snap_state)).name.as_ref();
                            plan.eval_block(dim_id, [wx, wy, wz], live_name, snap_name)
                        };
                        match res {
                            rr_api::BlockResolution::PreserveLive => {
                                if live_state != snap_state && live_chunk_opt.is_some() {
                                    updates.push((wx, wy, wz, BlockStateId(live_state)));
                                }
                            }
                            rr_api::BlockResolution::SetBlockId(ref id_str) => {
                                let cached = state_lookup_cache
                                    .entry(id_str.clone())
                                    .or_insert_with(|| game.pack.assets.registry.default_state(id_str));
                                if let Some(target_sid) = *cached
                                    && target_sid.0 != snap_state
                                {
                                    updates.push((wx, wy, wz, target_sid));
                                }
                            }
                            rr_api::BlockResolution::Default
                            | rr_api::BlockResolution::RestoreSnapshot => {}
                        }
                    }
                }
            }
        }

        if !updates.is_empty() {
            any_modified = true;
            state.blocks_changed_count = state.blocks_changed_count.saturating_add(updates.len());
            for (wx, wy, wz, sid) in updates {
                let _ = game.world.set_with_notification(wx, wy, wz, sid, !is_solo);
            }
            if !state.changed_chunks.contains(&(cx, cz)) {
                state.changed_chunks.push((cx, cz));
            }
            if is_scrub {
                state.scrub_dirty_chunks.insert((cx, cz));
            }
            if !is_solo {
                game.world.bulk_log.insert((cx, cz));
            }
        }
    }

    if any_modified && is_solo {
        game.world.block_log_held.clear();
        if let Some(log) = game.world.block_log.as_mut() {
            log.clear();
        }
        game.world.bulk_log.clear();
        if let Some(log) = game.world.light_log.as_mut() {
            log.clear();
        }
    }
}

pub fn api_capture_live_be_state(
    game: &Game<'_>,
) -> (
    FxHashMap<(i32, i32, i32), BlockEntity>,
    HashMap<(i32, i32, i32), Attachments>,
) {
    let bes: FxHashMap<(i32, i32, i32), BlockEntity> = game
        .world
        .block_entities
        .iter()
        .filter(|(p, _)| p.1 != horizon_gameplay::minecarts::CART_KEY_Y)
        .map(|(&p, be)| (p, be.clone()))
        .collect();
    let mut atts = HashMap::new();
    for &p in bes.keys() {
        if let Some(a) = game.world.block_entities.attachments(p) {
            atts.insert(p, a.clone());
        }
    }
    (bes, atts)
}

fn encode_be_api(
    pos: (i32, i32, i32),
    be: &BlockEntity,
    block_name: &str,
) -> rr_api::ApiTag {
    let raw = block_entity_encode::encode(pos, be, block_name);
    horizon_tag_to_api(&raw)
}

fn decode_be_api(
    pos: (i32, i32, i32),
    api_tag: &rr_api::ApiTag,
    block_name: &str,
) -> Option<BlockEntity> {
    let raw = api_tag_to_horizon(api_tag);
    let _ = pos;
    decode_block_entity_for_block(&raw, block_name)
        .or_else(|| decode_block_entity(&raw))
        .map(|(_, be)| be)
}

pub fn api_apply_selective_block_entities(
    game: &mut Game<'_>,
    dim_id: &str,
    snap: &LevelSnapshot,
    live_bes: &FxHashMap<(i32, i32, i32), BlockEntity>,
    live_be_att: &HashMap<(i32, i32, i32), Attachments>,
    plan: &ApiExecutionPlan,
    is_scrub: bool,
    scrub_dirty_chunks: &mut HashSet<(i32, i32)>,
) {
    if !plan.has_block_entities
        && !plan.has_blocks
        && !plan.has_attachments
        && plan.ext_policy.be_attachments
    {
        return;
    }

    let mut snap_be_att_map: HashMap<(i32, i32, i32), &Attachments> = HashMap::new();
    for (p, a) in &snap.be_attachments {
        snap_be_att_map.insert(*p, a);
    }

    let mut positions: Vec<(i32, i32, i32)> = live_bes
        .keys()
        .chain(snap.block_entities.keys())
        .chain(live_be_att.keys())
        .chain(snap_be_att_map.keys())
        .copied()
        .filter(|p| p.1 != horizon_gameplay::minecarts::CART_KEY_Y)
        .collect();
    positions.sort_unstable();
    positions.dedup();

    let empty_att = Attachments::default();
    let allow_default_be = plan.ext_policy.core.block_entities;

    for pos in positions {
        let state_id = game.world.block(pos.0, pos.1, pos.2);
        let block_name = game.res.facts().get(state_id).name.to_string();
        let live_be = live_bes.get(&pos);
        let snap_be = snap.block_entities.get(&pos);

        let specific_act = plan.eval_block_entity_preserve_or_action(
            dim_id,
            [pos.0, pos.1, pos.2],
            &block_name,
        );
        let block_rule_be = plan.eval_block_preserve_be(dim_id, [pos.0, pos.1, pos.2], &block_name);

        let desired_be: Option<BlockEntity> = match specific_act {
            Some(rr_api::BlockEntityAction::RestoreSnapshot) => snap_be.cloned(),
            Some(rr_api::BlockEntityAction::PreserveLive) => live_be.cloned(),
            Some(rr_api::BlockEntityAction::KeepNbtKeys(keys)) => match (live_be, snap_be) {
                (Some(lb), Some(sb)) => {
                    let mut dst = encode_be_api(pos, sb, &block_name);
                    let src = encode_be_api(pos, lb, &block_name);
                    api_copy_nbt_keys(&mut dst, &src, keys);
                    decode_be_api(pos, &dst, &block_name).or_else(|| Some(sb.clone()))
                }
                (None, Some(sb)) => Some(sb.clone()),
                (Some(lb), None) => Some(lb.clone()),
                (None, None) => None,
            },
            Some(rr_api::BlockEntityAction::RestoreOnlyNbtKeys(keys)) => {
                match (live_be, snap_be) {
                    (Some(lb), Some(sb)) => {
                        let mut dst = encode_be_api(pos, lb, &block_name);
                        let src = encode_be_api(pos, sb, &block_name);
                        api_copy_nbt_keys(&mut dst, &src, keys);
                        decode_be_api(pos, &dst, &block_name).or_else(|| Some(lb.clone()))
                    }
                    (Some(lb), None) => Some(lb.clone()),
                    (None, Some(sb)) => Some(sb.clone()),
                    (None, None) => None,
                }
            }
            Some(rr_api::BlockEntityAction::KeepItems) => match (live_be, snap_be) {
                (Some(lb), Some(sb)) => {
                    let mut dst = encode_be_api(pos, sb, &block_name);
                    let src = encode_be_api(pos, lb, &block_name);
                    api_copy_nbt_keys(&mut dst, &src, &[String::from("Items")]);
                    decode_be_api(pos, &dst, &block_name).or_else(|| Some(sb.clone()))
                }
                (None, Some(sb)) => Some(sb.clone()),
                (Some(lb), None) => Some(lb.clone()),
                (None, None) => None,
            },
            Some(rr_api::BlockEntityAction::RestoreItemsKeepOther) => match (live_be, snap_be) {
                (Some(lb), Some(sb)) => {
                    let mut dst = encode_be_api(pos, lb, &block_name);
                    let src = encode_be_api(pos, sb, &block_name);
                    api_copy_nbt_keys(&mut dst, &src, &[String::from("Items")]);
                    decode_be_api(pos, &dst, &block_name).or_else(|| Some(lb.clone()))
                }
                (Some(lb), None) => Some(lb.clone()),
                (None, Some(sb)) => Some(sb.clone()),
                (None, None) => None,
            },
            Some(rr_api::BlockEntityAction::Callback(cb)) => {
                let live_api = live_be.map(|b| encode_be_api(pos, b, &block_name));
                let snap_api = snap_be.map(|b| encode_be_api(pos, b, &block_name));
                let res = cb(&rr_api::BlockEntityEvalCtx {
                    dim: dim_id,
                    pos: [pos.0, pos.1, pos.2],
                    block_id: &block_name,
                    live_nbt: live_api.as_ref(),
                    snapshot_nbt: snap_api.as_ref(),
                    is_scrub,
                });
                match res {
                    rr_api::BlockEntityResolution::PreserveLive => live_be.cloned(),
                    rr_api::BlockEntityResolution::RestoreSnapshot => snap_be.cloned(),
                    rr_api::BlockEntityResolution::ReplaceNbt(tag) => {
                        decode_be_api(pos, &tag, &block_name).or_else(|| snap_be.cloned())
                    }
                    rr_api::BlockEntityResolution::Default => {
                        if block_rule_be == Some(false) {
                            live_be.cloned()
                        } else if allow_default_be || block_rule_be == Some(true) {
                            snap_be.cloned()
                        } else {
                            live_be.cloned()
                        }
                    }
                }
            }
            Some(rr_api::BlockEntityAction::Default) | None => {
                if block_rule_be == Some(false) {
                    live_be.cloned()
                } else if block_rule_be == Some(true) || allow_default_be {
                    snap_be.cloned()
                } else {
                    live_be.cloned()
                }
            }
        };

        let _ = game.world.block_entities.remove(&pos);
        if let Some(be) = desired_be {
            game.world.block_entities.load_chunk(vec![(pos, be)]);
            if snap.block_entity_asleep.contains(&pos) && specific_act.is_none() {
                game.world.block_entities.sleep(pos);
            }
        }

        let live_a = live_be_att.get(&pos).unwrap_or(&empty_att);
        let snap_a = snap_be_att_map.get(&pos).copied().unwrap_or(&empty_att);
        let merged_att = api_merge_attachments(
            live_a,
            snap_a,
            rr_api::AttachmentHolderKind::BlockEntity,
            dim_id,
            Some([pos.0, pos.1, pos.2]),
            None,
            None,
            plan.ext_policy.be_attachments,
            plan,
        );
        if !merged_att.to_nbt().is_empty() && game.world.block_entities.contains_key(&pos) {
            game.world.block_entities.restore_attachments(pos, merged_att);
        }

        if is_scrub {
            scrub_dirty_chunks.insert((pos.0 >> 4, pos.2 >> 4));
        }
        if let Some(log) = game.world.block_log.as_mut() {
            log.push(pos);
        }
    }

    if !plan.has_block_entities && !plan.ext_policy.be_attachments {
        let mut att_by_pos: BTreeMap<(i32, i32, i32), Attachments> = BTreeMap::new();
        for (p, a) in live_be_att {
            att_by_pos.insert(*p, a.clone());
        }
        for (p, a) in att_by_pos {
            if game.world.block_entities.contains_key(&p) {
                game.world.block_entities.restore_attachments(p, a);
            }
        }
    }
}

pub fn api_capture_live_chunk_ticks(
    game: &Game<'_>,
    dim_id: &str,
    plan: &ApiExecutionPlan,
) -> HashMap<(i32, i32), (Vec<SavedTick>, Vec<SavedTick>)> {
    let mut out = HashMap::new();
    if !plan.has_block_tick_rules() {
        return out;
    }
    let gt = game.world.game_time;
    for &(cx, cz) in game.world.chunks.keys() {
        if !plan.chunk_may_need_selective_blocks(dim_id, cx, cz) {
            continue;
        }
        let cpos = ChunkPos::new(cx, cz);
        let b = game
            .block_ticks
            .blocks
            .chunk(cpos)
            .map(|ct| ct.pack(gt))
            .unwrap_or_default();
        let f = game
            .block_ticks
            .fluids
            .chunk(cpos)
            .map(|ct| ct.pack(gt))
            .unwrap_or_default();
        if !b.is_empty() || !f.is_empty() {
            out.insert((cx, cz), (b, f));
        }
    }
    out
}

pub fn api_apply_selective_chunk_ticks(
    game: &mut Game<'_>,
    dim_id: &str,
    live_ticks: &HashMap<(i32, i32), (Vec<SavedTick>, Vec<SavedTick>)>,
    plan: &ApiExecutionPlan,
    is_scrub: bool,
    scrub_dirty_chunks: &mut HashSet<(i32, i32)>,
) {
    if !plan.has_block_tick_rules() {
        return;
    }
    let gt = game.world.game_time;
    let mut keys: Vec<(i32, i32)> = game.world.chunks.keys().copied().collect();
    keys.sort_unstable();
    for (cx, cz) in keys {
        if !plan.chunk_may_need_selective_blocks(dim_id, cx, cz) {
            continue;
        }
        let cpos = ChunkPos::new(cx, cz);
        let (snap_b, snap_f) = {
            let (old_b, old_f) = game.block_ticks.remove_chunk(cpos);
            (
                old_b.map(|c| c.pack(gt)).unwrap_or_default(),
                old_f.map(|c| c.pack(gt)).unwrap_or_default(),
            )
        };
        let (live_b, live_f) = live_ticks
            .get(&(cx, cz))
            .map(|(b, f)| (b.as_slice(), f.as_slice()))
            .unwrap_or((&[][..], &[][..]));

        let merge_vec = |s_vec: &[SavedTick], l_vec: &[SavedTick]| -> Vec<SavedTick> {
            let facts = game.res.facts();
            let mut out = Vec::new();
            for st in s_vec {
                let bname = facts
                    .get(game.world.block(st.pos.x, st.pos.y, st.pos.z))
                    .name
                    .as_ref();
                let affect = plan.eval_block_affect_ticks(
                    dim_id,
                    [st.pos.x, st.pos.y, st.pos.z],
                    bname,
                );
                if affect != Some(false) {
                    out.push(*st);
                }
            }
            for st in l_vec {
                let bname = facts
                    .get(game.world.block(st.pos.x, st.pos.y, st.pos.z))
                    .name
                    .as_ref();
                let affect = plan.eval_block_affect_ticks(
                    dim_id,
                    [st.pos.x, st.pos.y, st.pos.z],
                    bname,
                );
                if affect == Some(false) {
                    out.push(*st);
                }
            }
            out
        };

        let merged_b = merge_vec(&snap_b, live_b);
        let merged_f = merge_vec(&snap_f, live_f);
        if merged_b != snap_b || merged_f != snap_f {
            if is_scrub {
                scrub_dirty_chunks.insert((cx, cz));
            }
        }
        let _ = game.block_ticks.add_chunk(
            cpos,
            ChunkTicks::from_saved(merged_b),
            ChunkTicks::from_saved(merged_f),
        );
    }
}
