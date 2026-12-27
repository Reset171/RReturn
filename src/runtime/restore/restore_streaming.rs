use super::super::{Dim, Game};
use super::benchmark::*;
use super::capture::capture_level_snapshot;
use super::det_rng::*;
use super::disk_persist::*;
use super::hydration::hydrate_slot_from_disk_on_server;
use super::restore_level::{
    apply_level_snapshot_in_place_opts, LevelRestoreDiff,
};
use super::restore_players::{restore_offline_files, restore_players_on_rollback};
use super::snapshots::*;
use super::storage::{restore_disk_files_for_slot_report, slot_dir};
use super::tracker::loop_tracker;
use super::types::*;
use horizon_client::{
    bossbar::BossBars,
    fast_hash::FxHashSet,
};
use std::{
    collections::HashSet,
    fs,
    sync::Arc,
};

pub fn resolve_rollback_target_dim(
    game: &Game<'_>,
    snap: &TimelineSnapshot,
    live_policy: &RollbackPolicy,
    is_scrub: bool,
) -> Dim {
    let primary_ident = find_local_player_identity(game);
    let primary_keeps_pos_raw = with_state(|st| {
        if let Some((u, n)) = &primary_ident {
            !resolve_player_effective_policy(st, live_policy, is_scrub, *u, Some(n.as_str()))
                .player_position
        } else {
            !live_policy.player_position
        }
    });
    let allow_dim = with_active_api_plan(|p| match p {
        Some(plan) if plan.has_players => {
            if let Some((u, n)) = &primary_ident {
                api_player_dimension_allowed(plan, *u, Some(n.as_str()), true, !primary_keeps_pos_raw)
            } else {
                !primary_keeps_pos_raw
            }
        }
        _ => !primary_keeps_pos_raw,
    });
    if !allow_dim {
        game.dim
    } else {
        snap.guests
            .values()
            .next()
            .map(|g| Dim::from_id(&g.dimension))
            .unwrap_or_else(|| snap.levels.keys().copied().next().unwrap_or(Dim::Overworld))
    }
}


fn sync_streaming_lit_keys(
    game: &mut Game<'_>,
    lit_adopt: Vec<Arc<horizon_client::chunk::Chunk>>,
    fallback_insert: Vec<((i32, i32), Arc<horizon_client::chunk::Chunk>)>,
    release_first: bool,
) -> bool {
    if release_first && !lit_adopt.is_empty() {
        let keys: Vec<(i32, i32)> = lit_adopt.iter().map(|c| (c.x, c.z)).collect();
        let _ = game.streaming.release_columns(keys);
    }
    if !lit_adopt.is_empty() {
        game.streaming.adopt_columns(lit_adopt.iter());
    }
    if fallback_insert.is_empty() {
        return false;
    }
    let prev_generated = game.streaming.generated_total;
    for (pos, orig_arc) in fallback_insert {
        let chunk_clone = (*orig_arc).clone();
        game.streaming.insert_remote(&mut game.world, chunk_clone);
        // Preserve original Arc<Chunk> so Arc::ptr_eq stays valid for CoW rollbacks.
        game.world.chunks.insert(pos, orig_arc);
    }
    game.streaming.generated_total = prev_generated;
    if !game.streaming.mesh {
        game.world.dirty_sections.clear();
    }
    true
}

pub fn sync_streaming_lit_for_chunks(game: &mut Game<'_>, keys: &[(i32, i32)]) -> bool {
    if keys.is_empty() {
        return false;
    }
    let is_client_mesh = game.streaming.mesh;
    let client_busy = is_client_mesh && game.streaming.busy();
    let mut lit_adopt: Vec<Arc<horizon_client::chunk::Chunk>> = Vec::new();
    let mut fallback_insert: Vec<((i32, i32), Arc<horizon_client::chunk::Chunk>)> = Vec::new();
    for &pos in keys {
        let Some(chunk) = game.world.chunks.get(&pos) else {
            continue;
        };
        let is_lit_now = game.streaming.is_lit(pos.0, pos.1);
        if !is_client_mesh {
            if chunk.lit {
                lit_adopt.push(Arc::clone(chunk));
            } else if !is_lit_now && chunk.light_loaded {
                fallback_insert.push((pos, Arc::clone(chunk)));
            }
        } else if !is_lit_now {
            if chunk.lit {
                lit_adopt.push(Arc::clone(chunk));
            } else if chunk.light_loaded {
                fallback_insert.push((pos, Arc::clone(chunk)));
            }
        } else if client_busy && (chunk.lit || chunk.light_loaded) {
            fallback_insert.push((pos, Arc::clone(chunk)));
        }
    }
    sync_streaming_lit_keys(game, lit_adopt, fallback_insert, !is_client_mesh)
}

pub fn sync_streaming_lit_from_world(game: &mut Game<'_>) -> bool {
    let mut lit_adopt: Vec<Arc<horizon_client::chunk::Chunk>> = Vec::new();
    let mut fallback_insert: Vec<((i32, i32), Arc<horizon_client::chunk::Chunk>)> = Vec::new();
    for (&pos, chunk) in game.world.chunks.iter() {
        if game.streaming.is_lit(pos.0, pos.1) {
            continue;
        }
        if chunk.lit {
            lit_adopt.push(Arc::clone(chunk));
        } else if chunk.light_loaded {
            fallback_insert.push((pos, Arc::clone(chunk)));
        }
    }
    sync_streaming_lit_keys(game, lit_adopt, fallback_insert, false)
}


fn copy_streaming_settings_from(
    dst: &mut horizon_client::streaming::Streaming,
    src: &horizon_client::streaming::Streaming,
    fallback_radius: i32,
) {
    dst.center = src.center;
    dst.radius = if src.radius >= 0 {
        src.radius
    } else {
        fallback_radius
    };
    dst.extra = src.extra.clone();
    dst.mesh = src.mesh;
    dst.paused = src.paused;
    dst.forced = src.forced.clone();
    dst.biome_zoom = src.biome_zoom;
    dst.biome_blend = src.biome_blend;
    dst.smooth_lighting = src.smooth_lighting;
    dst.cutout_leaves = src.cutout_leaves;
    dst.better_grass_mode = src.better_grass_mode;
    dst.opaque_ice = src.opaque_ice;
    dst.distant_detail.from = src.distant_detail.from;
    dst.leaf_culling = src.leaf_culling;
    dst.sky_light = src.sky_light;
    dst.nether_shading = src.nether_shading;
    dst.shader_pack = src.shader_pack;
    dst.shader_pack_lighting = src.shader_pack_lighting;
    dst.separate_ao = src.separate_ao;
    dst.looks = src.looks;
    dst.ray_looks = src.ray_looks;
    dst.translucent_layers = Arc::clone(&src.translucent_layers);
    dst.block_layers = Arc::clone(&src.block_layers);
}

fn try_rebuild_streaming_reusing_terrain(
    game: &mut Game<'_>,
    target_dim: Dim,
    alias: &horizon_core::chunk_alias::LevelAlias,
) -> bool {
    if game.dim != target_dim || game.options.test_terrain {
        return false;
    }
    let Some(terrain) = game.end.locator() else {
        return false;
    };
    if terrain.is_flat() {
        return false;
    }
    let Ok(mut save) = horizon_client::save::SaveDir::for_world(
        &game.world_root,
        target_dim.id(),
        game.world.shape,
    ) else {
        return false;
    };
    save.enable_trusted_fluid_load();
    if let Some(tables) = game.save.tables.get() {
        let _ = save.tables.set(Arc::clone(tables));
    } else if let Some(tables) = super::super::world_loading::build_save_tables(
        &game.pack.assets,
        &game.options.resources,
        &game.res.core.item_data,
        game.options.dedicated.is_none(),
    ) {
        let _ = save.tables.set(Arc::new(tables));
    } else {
        let tables = Arc::new(horizon_client::save::SaveTables::new(&game.pack.assets));
        let _ = save.tables.set(tables);
    }
    save.share_section_palettes(&game.save);
    save.set_provenance(game.save.provenance_on());
    if target_dim == Dim::End {
        let _ = save.migrate_end_gateway_exits();
    }
    let fresh_save = Arc::new(save);
    if target_dim == Dim::Overworld {
        let old = Arc::new(horizon_client::old_world::SavedOldWorld::new(
            Arc::clone(&fresh_save),
            Arc::clone(&game.pack.assets),
            Arc::clone(game.res.biomes()),
            Arc::clone(terrain.generator_data()),
        ));
        let weak = Arc::downgrade(&old);
        fresh_save.set_blending_lookup(Box::new(move |x, z| {
            weak.upgrade().and_then(|o| o.calculated(x, z))
        }));
        terrain.set_old_world(old);
    }
    terrain.set_alias(alias.clone());
    let save_ref = Arc::clone(&fresh_save);
    terrain.set_saved_references(Arc::new(move |name, x, z| {
        save_ref.start_references(x, z, name)
    }));
    let mut fresh_streaming = horizon_client::streaming::Streaming::new(
        Arc::new(horizon_client::save::Persistent {
            inner: terrain,
            save: Arc::clone(&fresh_save),
            registry: Arc::clone(&game.pack.assets),
            biomes: Arc::clone(game.res.biomes()),
        }),
        game.pack.context_with(Arc::clone(game.res.biomes())),
        game.res.threads(),
    );
    fresh_streaming.set_alias(alias.clone());
    let slot_of = |id: &str| mod_api::TicketController::from_id(id).map(|c| c.slot());
    fresh_streaming.load_forced(
        fresh_save.load_forced_chunks(),
        fresh_save.load_mod_tickets(slot_of),
    );
    if fresh_save.carries_mod_tickets().is_none() {
        fresh_streaming.track_released_mod_tickets();
    }
    let fallback_radius = if game.options.execution_role.is_dedicated_server() {
        -1
    } else {
        game.settings.render_distance
    };
    copy_streaming_settings_from(&mut fresh_streaming, &game.streaming, fallback_radius);
    game.streaming = fresh_streaming;
    game.save = fresh_save;
    true
}

pub fn rebuild_streaming_with_fresh_save(game: &mut Game<'_>, target_dim: Dim) {
    let alias = horizon_core::chunk_alias::LevelAlias::new(
        super::super::chunk_alias::level_chunk_alias_for(target_dim.id(), game.level.seed),
    );
    if try_rebuild_streaming_reusing_terrain(game, target_dim, &alias) {
        return;
    }
    if let Ok((mut fresh_streaming, fresh_save, _, _)) =
        super::super::world_loading::make_streaming(
            &game.res,
            &game.pack,
            &game.options,
            &game.settings,
            &game.world_root,
            target_dim,
            game.world.shape,
            horizon_world::worldgen::decoration::DecorationSeeds::salted(
                game.level.seed,
                game.levels.feature_seed_salt(),
            ),
            game.levels.structure_seed_salt(),
            &game.level.enabled_features,
            game.res.biomes().clone(),
            None,
            Some(&game.save),
            &alias,
            game.level.world_gen_settings.as_ref(),
            None,
        )
    {
        let fallback_radius = fresh_streaming.radius;
        copy_streaming_settings_from(&mut fresh_streaming, &game.streaming, fallback_radius);
        if let Some(tables) = game.save.tables.get() {
            let _ = fresh_save.tables.set(Arc::clone(tables));
        } else {
            let tables = Arc::new(horizon_client::save::SaveTables::new(&game.pack.assets));
            let _ = fresh_save.tables.set(tables);
        }
        game.streaming = fresh_streaming;
        game.save = fresh_save;
    }
}

pub fn restore_future_mca_and_streaming(
    game: &mut Game<'_>,
    snap: &TimelineSnapshot,
    origin: &RollbackOrigin<'_>,
    policy: &RollbackPolicy,
    target_dim: Dim,
    need_disk_restore: bool,
    _is_hot_rollback: bool,
    disk_mca_changed: bool,
    is_scrub: bool,
) -> (bool, bool) {
    let t_mca = std::time::Instant::now();
    let (allow_future_mca, allow_unloaded) = with_active_api_plan(|p| {
        p.map_or((true, true), |plan| {
            (
                plan.ext_policy.future_region_files,
                !plan.suppress_unloaded_chunks,
            )
        })
    });
    let mut deleted_region_files = false;
    let mut restored_unloaded_count = 0usize;
    if let RollbackOrigin::Commit { commit_id, .. } = *origin
        && need_disk_restore
        && allow_future_mca
    {
        let keep_opt = if !snap.region_files.is_empty() {
            Some(snap.region_files.clone())
        } else {
            get_commit_disk_region_files(commit_id)
        };
        if let Some(keep_files) = keep_opt {
            let subfolders = ["region", "entities", "poi"];
            let dims = [
                "dimensions/minecraft/overworld",
                "dimensions/minecraft/the_nether",
                "dimensions/minecraft/the_end",
            ];
            for dim_path in dims {
                for sub in subfolders {
                    let rdir = game.world_root.join(dim_path).join(sub);
                    if let Ok(entries) = fs::read_dir(rdir) {
                        for e in entries.flatten() {
                            let p = e.path();
                            if p.is_file() && !keep_files.contains(&p) {
                                let _ = fs::remove_file(&p);
                                deleted_region_files = true;
                            }
                        }
                    }
                }
            }
        }
    } else if let RollbackOrigin::ScrubSnapshot {
        ref touched_unloaded,
        ref future_region_files,
        ..
    } = *origin
    {
        if allow_unloaded
            && !touched_unloaded.is_empty()
            && (policy.blocks || policy.biomes || policy.block_entities || policy.entities_presence)
        {
            let mut by_dim: HashMap<Dim, Vec<&UnloadedChunkRestore>> = HashMap::new();
            for item in touched_unloaded {
                by_dim.entry(item.dim).or_default().push(item);
            }
            let saved_dim = game.dim;
            for (dim, items) in by_dim {
                if game.dim != dim && game.enter_level(dim).is_err() {
                    continue;
                }
                let mut temp_keys = Vec::new();
                let mut temp_items: Vec<&UnloadedChunkRestore> = Vec::new();
                for item in items {
                    if let Some(chunk) = &item.chunk {
                        if !game.world.chunks.contains_key(&item.pos) {
                            game.world.chunks.insert(item.pos, Arc::clone(chunk));
                            if !item.block_entities.is_empty() {
                                game.world
                                    .block_entities
                                    .load_chunk(item.block_entities.clone());
                            }
                            for (pos, name) in &item.block_names {
                                game.world.block_names.insert(*pos, name.clone());
                            }
                            temp_keys.push(item.pos);
                            temp_items.push(item);
                        }
                    }
                }
                if !temp_keys.is_empty() {
                    if policy.blocks || policy.biomes || policy.block_entities {
                        let chunks_to_write = game.with_entities(
                            temp_keys.iter().filter_map(|k| game.world.chunks.get(k)),
                        );
                        let _ = game.save.save_later(
                            &chunks_to_write,
                            game.pack.assets.registry,
                            game.res.biomes(),
                        );
                    }
                    if policy.entities_presence {
                        let saved_mobs = std::mem::take(&mut game.mobs);
                        let saved_dropped = std::mem::take(&mut game.dropped);
                        let saved_orbs = std::mem::take(&mut game.orbs);
                        let saved_proj = std::mem::take(&mut game.creatures.projectiles);
                        let saved_boats = std::mem::take(&mut game.boats);
                        let saved_carts = std::mem::take(&mut game.carts);
                        let saved_tnts = std::mem::take(&mut game.tnts);
                        let saved_falling = std::mem::take(&mut game.falling);
                        let saved_paintings = std::mem::take(&mut game.paintings);
                        let saved_frames = std::mem::take(&mut game.item_frames);
                        let saved_stands = std::mem::take(&mut game.armor_stands);
                        let saved_cushions = std::mem::take(&mut game.cushions);
                        let saved_others = std::mem::take(&mut game.others);
                        let saved_crystals = std::mem::take(&mut game.crystals);
                        let saved_tridents = std::mem::take(&mut game.tridents);
                        let saved_rockets = std::mem::take(&mut game.rockets);
                        let saved_breath = std::mem::take(&mut game.breath_clouds);
                        let saved_fangs = std::mem::take(&mut game.fangs.list);
                        let saved_ominous = std::mem::take(&mut game.ominous_spawners);
                        let saved_persist = std::mem::take(&mut game.persist);
                        let saved_next = game.next_entity;

                        let registry = game.pack.assets.registry;
                        for item in &temp_items {
                            let ent = &item.entities;
                            for m in &ent.mobs {
                                game.mobs.push(m.clone());
                            }
                            for d in &ent.dropped {
                                game.dropped.push(d.clone());
                            }
                            for o in &ent.orbs {
                                game.orbs.push(o.clone());
                            }
                            for p in &ent.projectiles {
                                game.creatures.projectiles.push(p.clone());
                            }
                            for b in &ent.boats {
                                game.boats.push(b.clone());
                            }
                            for c in &ent.carts {
                                game.carts.push(c.clone());
                            }
                            for t in &ent.tnts {
                                game.tnts.push(t.clone());
                            }
                            for f in &ent.falling {
                                game.falling.push(Box::new(f.clone()));
                            }
                            for p in &ent.paintings {
                                game.paintings.push(p.clone());
                            }
                            for f in &ent.item_frames {
                                game.item_frames.push(f.clone());
                            }
                            for a in &ent.armor_stands {
                                game.armor_stands.push(a.clone());
                            }
                            for c in &ent.cushions {
                                game.cushions.push(c.clone());
                            }
                            for o in &ent.others {
                                game.others.push(o.clone());
                            }
                            for c in &ent.crystals {
                                game.crystals.push(c.clone());
                            }
                            for ts in &ent.tridents {
                                if let Some(n) = horizon_client::entity_nbt::trident_from_nbt(&ts.nbt)
                                {
                                    let mut t = horizon_gameplay::trident::ThrownTrident::from_nbt(
                                        n, &ts.nbt, registry,
                                    );
                                    t.id = ts.id;
                                    t.previous = ts.previous;
                                    t.in_ground_time = ts.in_ground_time;
                                    t.no_physics = ts.no_physics;
                                    t.owner = ts.owner;
                                    t.guest = ts.guest;
                                    game.tridents.push(t);
                                }
                            }
                            for rs in &ent.rockets {
                                if let Some(rn) =
                                    horizon_client::entity_nbt::firework_rocket_from_nbt(
                                        &rs.nbt, None,
                                    )
                                {
                                    let mut r = horizon_gameplay::fireworks::Rocket::from_nbt(rn);
                                    r.id = rs.id;
                                    r.attached = rs.attached;
                                    r.guest = rs.guest;
                                    r.owner = rs.owner;
                                    r.attached_to = rs.attached_to;
                                    game.rockets.push(r);
                                }
                            }
                            for bs in &ent.breath_clouds {
                                if let Some((_, mut cloud)) =
                                    super::super::potions::potion_cloud_from_nbt(&bs.nbt)
                                {
                                    cloud.id = bs.id;
                                    cloud.motion = bs.motion;
                                    cloud.from_dragon = bs.from_dragon;
                                    cloud.victims = bs.victims.clone();
                                    game.breath_clouds.push(cloud);
                                }
                            }
                            for f in &ent.fangs {
                                game.fangs.list.push(f.clone());
                            }
                            for (oid, onbt) in &ent.ominous_spawners {
                                game.load_ominous_item_spawner(onbt.clone());
                                if !game.ominous_spawners.is_empty() {
                                    let last = game.ominous_spawners.len() - 1;
                                    game.ominous_spawners.update(last, |o| o.id = *oid);
                                }
                            }
                            for (&id, &u) in &ent.persist_uuids {
                                game.persist.uuids.insert(id, u);
                            }
                            for (&id, tag) in &ent.persist_raw {
                                game.persist.raw.insert(id, tag.clone());
                            }
                            for (&id, slots) in &ent.persist_passenger_slots {
                                game.persist.passenger_slots.insert(id, slots.clone());
                            }
                        }

                        let key_set: HashSet<(i32, i32)> = temp_keys.iter().copied().collect();
                        let mut ent_chunks = game.entity_chunks(&key_set, false);
                        let mut present_keys: HashSet<(i32, i32)> =
                            HashSet::with_capacity(ent_chunks.len());
                        for &((cx, cz), ref list) in &ent_chunks {
                            present_keys.insert((cx, cz));
                            if list.is_empty() {
                                let _ = game.save.load_entities(cx, cz);
                            }
                        }
                        for &(cx, cz) in &temp_keys {
                            if !present_keys.contains(&(cx, cz)) {
                                let _ = game.save.load_entities(cx, cz);
                                ent_chunks.push(((cx, cz), Vec::new()));
                            }
                        }
                        let _ = game.save.save_entities_later(ent_chunks);

                        game.mobs = saved_mobs;
                        game.dropped = saved_dropped;
                        game.orbs = saved_orbs;
                        game.creatures.projectiles = saved_proj;
                        game.boats = saved_boats;
                        game.carts = saved_carts;
                        game.tnts = saved_tnts;
                        game.falling = saved_falling;
                        game.paintings = saved_paintings;
                        game.item_frames = saved_frames;
                        game.armor_stands = saved_stands;
                        game.cushions = saved_cushions;
                        game.others = saved_others;
                        game.crystals = saved_crystals;
                        game.tridents = saved_tridents;
                        game.rockets = saved_rockets;
                        game.breath_clouds = saved_breath;
                        game.fangs.list = saved_fangs;
                        game.ominous_spawners = saved_ominous;
                        game.persist = saved_persist;
                        game.next_entity = saved_next;
                    }
                    let _ = game.save.flush();
                    restored_unloaded_count += temp_keys.len();
                    for k in &temp_keys {
                        let _ = game.world.unload_chunk(*k);
                        game.world.block_entities.unload_chunks(&[*k]);
                    }
                }
            }
            if game.dim != saved_dim {
                let _ = game.enter_level(saved_dim);
            }
        }
        if allow_future_mca {
            for p in future_region_files {
                if p.is_file() {
                    let _ = fs::remove_file(p);
                    deleted_region_files = true;
                }
            }
        }
    }
    bench_accum(Phase::FutureMca, t_mca);

    if matches!(*origin, RollbackOrigin::Commit { .. })
        && need_disk_restore
        && !snap.offline_player_data.is_empty()
    {
        restore_offline_files(&snap.offline_player_data, policy, is_scrub);
    }

    let streaming_active = game.streaming.busy()
        || game.streaming.terrain_loading()
        || game.streaming.pending() > 0;
    let need_fresh_save_dir = target_dim != game.dim
        || !snap.levels.contains_key(&target_dim)
        || deleted_region_files
        || restored_unloaded_count > 0
        || disk_mca_changed;
    let need_streaming_rebuild = need_fresh_save_dir || streaming_active;
    if need_streaming_rebuild {
        let t_stream = std::time::Instant::now();
        game.streaming.abort_generation();
        if game.dim != target_dim {
            let _ = game.enter_level(target_dim);
        }
        if !need_fresh_save_dir {
            let mut fresh_streaming = game.streaming.fork();
            let slot_of = |id: &str| mod_api::TicketController::from_id(id).map(|c| c.slot());
            fresh_streaming.load_forced(
                game.save.load_forced_chunks(),
                game.save.load_mod_tickets(slot_of),
            );
            if game.save.carries_mod_tickets().is_none() {
                fresh_streaming.track_released_mod_tickets();
            }
            let fallback_radius = if game.options.execution_role.is_dedicated_server() {
                -1
            } else {
                game.settings.render_distance
            };
            copy_streaming_settings_from(&mut fresh_streaming, &game.streaming, fallback_radius);
            game.streaming = fresh_streaming;
        } else {
            rebuild_streaming_with_fresh_save(game, target_dim);
        }
        bench_accum(Phase::SaveDirStreaming, t_stream);
    }

    (deleted_region_files, need_streaming_rebuild)
}
