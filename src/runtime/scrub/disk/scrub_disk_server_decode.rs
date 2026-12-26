use super::super::{Dim, Game, chat::WorldClock};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::lan_play_ext::GuestPlayContinuitySnapshot;
use super::ordered_ext::OrderedStateSnapshot;
use super::persistence::encode_chunk_ticks_entry;
use super::policy::RollbackPolicy;
use super::rrtl::RrtlBlob;
use super::scrub_disk_codec::*;
use super::scrub_disk_server_entities::*;
use super::scrub_disk_server_level_codec::*;
use super::scrub_disk_types::*;
use super::scrub_server_journal::{ChunkBaseline, ChunkHistoryEntry, UnloadedChunkJournal};
use super::scrub_server_types::*;
use super::snapshots::*;
use super::types::UnloadedChunkEntities;
use horizon_client::{
    advancements::Progress,
    chunk::{Chunk, Light, Section, BIOME_STRATEGY},
    command_storage::CommandStorage,
    containers::BlockEntity,
    cooldowns::Cooldowns,
    effects::{PlayerEffects, SavedEffect},
    fast_hash::FxHashMap,
    first_person::{SwingAnimation, SwingDescription, SwingState},
    gamerules::GameRules,
    items::ItemStack,
    nether_portal::PortalState,
    random_sequences::RandomSequences,
    recipe_book::Settings as RecipeBookSettings,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::HealthRules,
    worldborder::WorldBorder,
};
use horizon_core::{geometry::Vec3, nbt::Tag, position::BlockPos, ticks::ChunkTicks};
use horizon_mod_runtime::attachments::{Attachments, ResidentAttachments};
use horizon_world::ground_support::GroundState;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::scrub_disk_server_codec::*;
use super::scrub_disk_server_level_decode::*;
use super::scrub_disk_server_types::*;

pub fn disk_to_server_tick(
    game: &Game<'_>,
    d: &DiskServerTick,
    prev: Option<&ServerTickRecord>,
    sec_pool: &[Arc<Section>],
    world_seed: i64,
) -> ServerTickRecord {
    let pg = prev.map(|p| &p.globals);
    let rules = cow_decode_or_prev_with(
        pg.map(|p| &p.rules),
        d.rules_nbt.as_ref(),
        |bytes| {
            let mut r = unpack_tag_bytes(bytes)
                .map(|t| GameRules::from_nbt(&t))
                .unwrap_or_default();
            r.rebind_registry(Arc::clone(game.ui.rules.registry()));
            r
        },
        || {
            let mut r = GameRules::default();
            r.rebind_registry(Arc::clone(game.ui.rules.registry()));
            r
        },
    );
    let player_attachments = cow_decode_or_prev(
        pg.map(|p| &p.player_attachments),
        d.player_attachments.as_ref(),
        |bytes| {
            let mut pa = ResidentAttachments::default();
            if let Some(Tag::Compound(c)) = unpack_tag_bytes(bytes) {
                *pa = Attachments::from_nbt(c);
            }
            pa
        },
    );
    let command_storage = cow_decode_or_prev(
        pg.map(|p| &p.command_storage),
        d.command_storage.as_ref(),
        |list| {
            let mut cs = CommandStorage::default();
            for (k, bytes) in list {
                if let Some(t) = unpack_tag_bytes(bytes) {
                    cs.set(k, t);
                }
            }
            cs
        },
    );
    let globals = Arc::new(ServerTickGlobals {
        anchor_ids: Arc::new(d.anchor_ids.iter().copied().collect()),
        policy: RollbackPolicy::from(d.policy),
        health_rules: d.health_rules.to_live(d.difficulty),
        rules,
        border: cow_decode_or_prev(pg.map(|p| &p.border), d.border_nbt.as_ref(), |bytes| {
            unpack_tag_bytes(bytes)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default()
        }),
        bossbars: cow_decode_or_prev_with(
            pg.map(|p| &p.bossbars),
            d.bossbars_nbt.as_ref(),
            |bytes| unpack_tag_bytes(bytes).unwrap_or_else(|| Tag::Compound(Default::default())),
            || Tag::Compound(Default::default()),
        ),
        sculk_darkness: d.sculk_darkness,
        fight_tag: Arc::new(d.fight_tag.as_deref().and_then(unpack_tag_bytes)),
        trader_tag: Arc::new(d.trader_tag.as_deref().and_then(unpack_tag_bytes)),
        rand_sequences: cow_decode_or_prev(
            pg.map(|p| &p.rand_sequences),
            d.rand_sequences_nbt.as_ref(),
            |bytes| {
                unpack_tag_bytes(bytes)
                    .map(|t| RandomSequences::from_nbt(&t))
                    .unwrap_or_default()
            },
        ),
        difficulty: d.difficulty,
        difficulty_locked: d.difficulty_locked,
        clock_rate: d.clock_rate,
        clock_frozen: d.clock_frozen,
        time_rate: d.time_rate,
        time_partial: d.time_partial,
        time_paused: d.time_paused,
        command_clocks: Arc::new(
            d.command_clocks
                .iter()
                .map(|(k, ticks, partial, rate, paused)| {
                    (
                        k.clone(),
                        (
                            *ticks,
                            WorldClock {
                                partial: *partial,
                                rate: *rate,
                                paused: *paused,
                            },
                        ),
                    )
                })
                .collect(),
        ),
        command_clocks_ticking: empty_command_clocks_ticking(),
        world_spawn: d.world_spawn,
        world_spawn_angle: d.world_spawn_angle,
        tnt_seq: Arc::new(d.tnt_seq.clone()),
        village_siege: VillageSiegeSnapshot {
            tonight: d.village_siege.tonight,
            set_up: d.village_siege.set_up,
            zombies_to_spawn: d.village_siege.zombies_to_spawn,
            next_spawn_time: d.village_siege.next_spawn_time,
            spot: d.village_siege.spot,
        },
        player_extra: Arc::new(d.player_extra.as_deref().and_then(unpack_tag_bytes)),
        shoulder_time: Arc::new(d.shoulder_time.iter().copied().collect()),
        fangs: cow_decode_or_prev(pg.map(|p| &p.fangs), d.fangs.as_ref(), |v| {
            v.iter()
                .map(|fg| {
                    rreturn_build_fangs(
                        fg.id,
                        fg.pos,
                        fg.yaw,
                        fg.warmup,
                        fg.life,
                        fg.owner,
                        fg.owner_uuid,
                        fg.started,
                        fg.velocity,
                    )
                })
                .collect()
        }),
        ominous_spawners: cow_decode_or_prev(
            pg.map(|p| &p.ominous_spawners),
            d.ominous_spawners.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
                    .collect()
            },
        ),
        portals_entities: cow_decode_or_prev(
            pg.map(|p| &p.portals_entities),
            d.portals_entities.as_ref(),
            |v| {
                v.iter()
                    .map(|&(id, cd, proc)| (id, disk_to_portal((cd, proc))))
                    .collect()
            },
        ),
        end_gateway_cooldowns: cow_decode_or_prev(
            pg.map(|p| &p.end_gateway_cooldowns),
            d.end_gateway_cooldowns.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        lectern_pulses: cow_decode_or_prev(
            pg.map(|p| &p.lectern_pulses),
            d.lectern_pulses.as_ref(),
            |v| v.iter().map(|&(p, t)| ((p[0], p[1], p[2]), t)).collect(),
        ),
        player_beds: Arc::new(
            d.player_beds
                .iter()
                .map(|(dim, p)| (Dim::from_id(dim), *p))
                .collect(),
        ),
        sleep_seen: d.sleep_seen,
        lead_killers: cow_decode_or_prev(
            pg.map(|p| &p.lead_killers),
            d.lead_killers.as_ref(),
            |v| {
                v.iter()
                    .map(|(id, u, dim)| (*id, (*u, Dim::from_id(dim))))
                    .collect()
            },
        ),
        lid_openers: cow_decode_or_prev(
            pg.map(|p| &p.lid_openers),
            d.lid_openers.as_ref(),
            |v| v.iter().map(|&(p, c)| ((p[0], p[1], p[2]), c)).collect(),
        ),
        entity_attachments: cow_decode_or_prev(
            pg.map(|p| &p.entity_attachments),
            d.entity_attachments.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| match unpack_tag_bytes(bytes) {
                        Some(Tag::Compound(c)) => Some((*id, Attachments::from_nbt(c))),
                        _ => None,
                    })
                    .collect()
            },
        ),
        player_attachments,
        guest_attachments: cow_decode_or_prev(
            pg.map(|p| &p.guest_attachments),
            d.guest_attachments.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(u, bytes)| match unpack_tag_bytes(bytes) {
                        Some(Tag::Compound(c)) => Some((*u, Attachments::from_nbt(c))),
                        _ => None,
                    })
                    .collect()
            },
        ),
        scheduled_events: cow_decode_or_prev(
            pg.map(|p| &p.scheduled_events),
            d.scheduled_events.as_ref(),
            |v| {
                v.iter()
                    .map(|(id, time, seq)| Scheduled {
                        id: id.clone(),
                        time: *time,
                        seq: *seq,
                    })
                    .collect()
            },
        ),
        scoreboard: cow_decode_or_prev(
            pg.map(|p| &p.scoreboard),
            d.scoreboard_nbt.as_ref(),
            |bytes| {
                unpack_tag_bytes(bytes)
                    .map(|t| Scoreboard::unpack(&t))
                    .unwrap_or_default()
            },
        ),
        command_storage,
        stopwatches_elapsed: cow_decode_or_prev(
            pg.map(|p| &p.stopwatches_elapsed),
            d.stopwatches_elapsed.as_ref(),
            |s| s.clone(),
        ),
        cmd_post_effects: cow_decode_or_prev(
            pg.map(|p| &p.cmd_post_effects),
            d.cmd_post_effects.as_ref(),
            |v| v.clone(),
        ),
        mob_players: cow_decode_or_prev(
            pg.map(|p| &p.mob_players),
            d.mob_players.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        client_using: d.client_using,
        client_use_duration: d.client_use_duration,
        client_crossbow_sounds: d.client_crossbow_sounds,
    });
    let levels_vec: Vec<(Dim, CowLevelRecord)> = d
        .levels
        .iter()
        .map(|(dim, dl)| {
            let d_id = Dim::from_id(dim);
            let prev_lvl = prev.and_then(|p| p.levels.iter().find(|(pd, _)| *pd == d_id).map(|(_, l)| l));
            (
                d_id,
                disk_to_cow_level(game, dl, prev_lvl, d.game_time, sec_pool, world_seed),
            )
        })
        .collect();
    ServerTickRecord {
        game_time: d.game_time,
        day_time: d.day_time,
        weather: disk_to_weather(&d.weather),
        sculk_tracker: unpack_tag_bytes(&d.sculk_tracker_nbt)
            .map(|t| WardenSpawnTracker::from_nbt(&t))
            .unwrap_or_default(),
        next_entity: d.next_entity,
        ticked_entities_through: d.ticked_entities_through,
        det_rng_uniquifier: d.det_rng_uniquifier,
        ordered_state: Arc::new(OrderedStateSnapshot::default()),
        cat_tick: d.cat_tick,
        phantom_tick: d.phantom_tick,
        patrol_next_tick: d.patrol_next_tick,
        trader_tick_delay: d.trader_tick_delay,
        trader_dirty: d.trader_dirty,
        command_clocks_delta: 0,
        globals,
        guests: Arc::from(
            d.guests
                .iter()
                .map(disk_to_cow_guest)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        levels: TickLevels::from_vec(levels_vec),
    }
}

