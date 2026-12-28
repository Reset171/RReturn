use super::super::{Dim, Game, combat::PlayerCredit};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::hydration_chunks::decode_chunk_ticks_bin;
use super::persistence::encode_chunk_ticks_entry;
use super::potions_ext::{ThrownPotionsSnapshot, potion_victims_from_disk, potion_victims_to_disk};
use super::scrub_disk_codec::*;
use super::scrub_disk_server_entities::*;
use super::scrub_disk_types::*;
use super::scrub_server_types::*;
use super::snapshots::*;
use horizon_client::{
    block_entity_anim::EndGateway,
    chunk::{Chunk, Section},
    entity_nbt,
    raid::Raids,
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    random::{LegacyRandom, LevelRandom},
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::level::{BlockEventData, BlockId};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::scrub_disk_server_level_codec::*;

pub fn disk_to_cow_level(
    game: &Game<'_>,
    d: &DiskCowLevel,
    prev: Option<&CowLevelRecord>,
    game_time: i64,
    sec_pool: &[Arc<Section>],
    world_seed: i64,
) -> CowLevelRecord {
    let pr = prev.map(|p| &p.rare);
    let mut chunk_tick_changes = Vec::with_capacity(d.chunk_tick_changes.len());
    for &(pos, ref opt) in &d.chunk_tick_changes {
        let pair = opt.as_ref().map(|(bt_vec, ft_vec)| {
            let bt = decode_chunk_ticks_bin(bt_vec).remove(&pos).unwrap_or_default();
            let ft = decode_chunk_ticks_bin(ft_vec).remove(&pos).unwrap_or_default();
            Arc::new((bt, ft))
        });
        chunk_tick_changes.push((pos, pair));
    }
    let chunk_changes: Vec<((i32, i32), Option<Arc<Chunk>>)> = d
        .chunk_changes
        .iter()
        .map(|(p, opt)| {
            (
                *p,
                opt.as_ref()
                    .and_then(|pc| disk_to_pooled_chunk(pc, sec_pool))
                    .map(Arc::new),
            )
        })
        .collect();
    let be_changes: Vec<((i32, i32, i32), Option<Arc<BlockEntity>>)> = d
        .be_changes
        .iter()
        .map(|&(pos, ref enc)| {
            let be = enc
                .as_ref()
                .and_then(|(bn, bytes)| decode_be_from_disk(bn, bytes))
                .map(|(_, be)| Arc::new(be));
            ((pos[0], pos[1], pos[2]), be)
        })
        .collect();
    let mob_changes: Vec<(u32, Option<Arc<super::super::Mob>>)> = d
        .mob_changes
        .iter()
        .map(|(id, opt)| {
            (
                *id,
                opt.as_ref()
                    .and_then(|m| disk_full_to_mob(m, game, false))
                    .map(Arc::new),
            )
        })
        .collect();
    let mob_order_changed = d.mob_order_changed.clone().map(Arc::new);
    let dropped_changes = match d.dropped_nbt.as_ref() {
        Some(v) => v
            .iter()
            .filter_map(|(id, nbt, rt)| {
                disk_server_to_item_entity(*id, nbt, rt)
                    .map(|it| (it.id, Some((Arc::new(it), game_time, true))))
            })
            .collect(),
        None => Vec::new(),
    };
    let dropped_order_changed = d.dropped_nbt.as_ref().map(|v| {
        Arc::new(
            v.iter()
                .filter_map(|(id, nbt, rt)| {
                    disk_server_to_item_entity(*id, nbt, rt).map(|it| it.id)
                })
                .collect(),
        )
    });
    let carts_changes = match d.carts_nbt.as_ref() {
        Some(v) => v
            .iter()
            .filter_map(|raw| {
                disk_server_to_cart(raw).map(|c| (c.id, Some((Arc::new(c), game_time, false))))
            })
            .collect(),
        None => Vec::new(),
    };
    let carts_order_changed = d.carts_nbt.as_ref().map(|v| {
        Arc::new(
            v.iter()
                .filter_map(|raw| disk_server_to_cart(raw).map(|c| c.id))
                .collect(),
        )
    });
    let persist_raw_changes: Vec<(u32, Option<Arc<Tag>>)> = d
        .persist_raw_changes
        .iter()
        .map(|(id, opt)| (*id, opt.as_deref().and_then(unpack_tag_bytes).map(Arc::new)))
        .collect();

    let rare_cand = CowLevelRare {
        be_ticker_order: cow_decode_or_prev(
            pr.map(|p| &p.be_ticker_order),
            d.be_ticker_order.as_ref(),
            |v| v.iter().map(|p| (p[0], p[1], p[2])).collect(),
        ),
        be_asleep: cow_decode_or_prev(
            pr.map(|p| &p.be_asleep),
            d.be_asleep.as_ref(),
            |v| v.iter().map(|p| (p[0], p[1], p[2])).collect(),
        ),
        block_names: cow_decode_or_prev(
            pr.map(|p| &p.block_names),
            d.block_names.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(p, bytes)| {
                        unpack_tag_bytes(bytes).map(|t| ((p[0], p[1], p[2]), t))
                    })
                    .collect()
            },
        ),
        be_attachments: cow_decode_or_prev(
            pr.map(|p| &p.be_attachments),
            d.be_attachments.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(p, bytes)| {
                        if let Some(Tag::Compound(c)) = unpack_tag_bytes(bytes) {
                            Some(((p[0], p[1], p[2]), Attachments::from_nbt(c)))
                        } else {
                            None
                        }
                    })
                    .collect()
            },
        ),
        world_attachments: cow_decode_or_prev(
            pr.map(|p| &p.world_attachments),
            d.world_attachments_nbt.as_ref(),
            |bytes| match unpack_tag_bytes(bytes) {
                Some(Tag::Compound(c)) => Attachments::from_nbt(c),
                _ => Attachments::default(),
            },
        ),
        chest_openers: cow_decode_or_prev(
            pr.map(|p| &p.chest_openers),
            d.chest_openers.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, c, bits)| ((p[0], p[1], p[2]), (c, f64::from_bits(bits))))
                    .collect()
            },
        ),
        border: cow_decode_or_prev(pr.map(|p| &p.border), d.border_nbt.as_ref(), |bytes| {
            unpack_tag_bytes(bytes)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default()
        }),
        shulker_anims: if d.shulker_anims.is_empty() {
            empty_shulker_anims()
        } else {
            Arc::new(
                d.shulker_anims
                    .iter()
                    .map(|&(pos, oc, st, pr_v, po)| {
                        (
                            pos,
                            horizon_client::block_entity_anim::Shulker {
                                open_count: oc,
                                status: u8_to_shulker_status(st),
                                progress: pr_v,
                                progress_old: po,
                            },
                        )
                    })
                    .collect(),
            )
        },
        gateway_anims: if d.gateway_anims.is_empty() {
            empty_gateway_anims()
        } else {
            Arc::new(
                d.gateway_anims
                    .iter()
                    .map(|&(pos, age, cd)| (pos, EndGateway { age, teleport_cooldown: cd }))
                    .collect(),
            )
        },
        fangs: cow_decode_or_prev(pr.map(|p| &p.fangs), d.fangs.as_ref(), |v| {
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
            pr.map(|p| &p.ominous_spawners),
            d.ominous_spawners.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
                    .collect()
            },
        ),
        portals_entities: cow_decode_or_prev(
            pr.map(|p| &p.portals_entities),
            d.portals_entities.as_ref(),
            |v| {
                v.iter()
                    .map(|&(id, cd, proc)| (id, disk_to_portal((cd, proc))))
                    .collect()
            },
        ),
        lectern_pulses: cow_decode_or_prev(
            pr.map(|p| &p.lectern_pulses),
            d.lectern_pulses.as_ref(),
            |v| v.iter().map(|&(p, t)| ((p[0], p[1], p[2]), t)).collect(),
        ),
        lid_openers: cow_decode_or_prev(
            pr.map(|p| &p.lid_openers),
            d.lid_openers.as_ref(),
            |v| v.iter().map(|&(p, c)| ((p[0], p[1], p[2]), c)).collect(),
        ),
        inhabited_ticking: cow_decode_or_prev(
            pr.map(|p| &p.inhabited_ticking),
            d.inhabited_ticking.as_ref(),
            |v| v.clone(),
        ),
        beehive_ticking: cow_decode_or_prev(
            pr.map(|p| &p.beehive_ticking),
            d.beehive_ticking.as_ref(),
            |v| v.iter().map(|p| (p[0], p[1], p[2])).collect(),
        ),
        forced_chunks: cow_decode_or_prev(
            pr.map(|p| &p.forced_chunks),
            d.forced_chunks.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        comparator_outputs: cow_decode_or_prev(
            pr.map(|p| &p.comparator_outputs),
            d.comparator_outputs.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, val)| (BlockPos::new(p[0], p[1], p[2]), val))
                    .collect()
            },
        ),
        torch_toggles: cow_decode_or_prev(
            pr.map(|p| &p.torch_toggles),
            d.torch_toggles.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, t)| (BlockPos::new(p[0], p[1], p[2]), t))
                    .collect()
            },
        ),
        moving_pistons: cow_decode_or_prev(
            pr.map(|p| &p.moving_pistons),
            d.moving_pistons.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, mp)| (BlockPos::new(p[0], p[1], p[2]), mp.to_live()))
                    .collect()
            },
        ),
        piston_pushes: cow_decode_or_prev(
            pr.map(|p| &p.piston_pushes),
            d.piston_pushes.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, mp, np)| (BlockPos::new(p[0], p[1], p[2]), mp.to_live(), np))
                    .collect()
            },
        ),
        block_events: cow_decode_or_prev(
            pr.map(|p| &p.block_events),
            d.block_events.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, b, pa, pb)| BlockEventData {
                        pos: BlockPos::new(p[0], p[1], p[2]),
                        block: BlockId(b),
                        param_a: pa,
                        param_b: pb,
                        note_override: None,
                    })
                    .collect::<VecDeque<_>>()
            },
        ),
        hoppers: cow_decode_or_prev(pr.map(|p| &p.hoppers), d.hoppers.as_ref(), |v| {
            v.iter()
                .map(|&(p, cd)| {
                    (
                        (p[0], p[1], p[2]),
                        super::super::machines::HopperState::with_cooldown(cd),
                    )
                })
                .collect()
        }),
        orbs: cow_decode_or_prev(pr.map(|p| &p.orbs), d.orbs_nbt.as_ref(), |v| {
            v.iter()
                .filter_map(|(id, nbt, ticks)| disk_server_to_orb(*id, nbt, *ticks))
                .collect()
        }),
        projectiles: cow_decode_or_prev(
            pr.map(|p| &p.projectiles),
            d.projectiles_nbt.as_ref(),
            |v| v.iter().filter_map(disk_server_to_projectile).collect(),
        ),
        boats: cow_decode_or_prev(pr.map(|p| &p.boats), d.boats_nbt.as_ref(), |v| {
            v.iter().map(disk_server_to_boat).collect()
        }),
        tnts: cow_decode_or_prev(pr.map(|p| &p.tnts), d.tnts_nbt.as_ref(), |v| {
            v.iter().map(disk_server_to_tnt).collect()
        }),
        falling: cow_decode_or_prev(pr.map(|p| &p.falling), d.falling_nbt.as_ref(), |v| {
            v.iter()
                .map(|df| Box::new(disk_server_to_falling(df)))
                .collect()
        }),
        paintings: cow_decode_or_prev(pr.map(|p| &p.paintings), d.paintings_nbt.as_ref(), |v| {
            v.iter()
                .map(|(id, _, pos, facing, var, w, h, ci)| horizon_client::entities::Painting {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id: *id,
                    pos: *pos,
                    facing: *facing,
                    variant: Arc::from(var.as_str()),
                    width: *w,
                    height: *h,
                    check_interval: *ci,
                    size_answer: None,
                })
                .collect()
        }),
        item_frames: cow_decode_or_prev(
            pr.map(|p| &p.item_frames),
            d.item_frames_nbt.as_ref(),
            |v| {
                v.iter()
                    .map(|(id, pos, facing, glow, it, rot, dc)| {
                        horizon_client::entities::ItemFrame {
                            attachment_lifetime: Default::default(),
                            join: Default::default(),
                            id: *id,
                            pos: *pos,
                            facing: *facing,
                            glow: *glow,
                            item: unpack_opt_item(it),
                            rotation: *rot,
                            drop_chance: *dc,
                            fixed: false,
                            invisible: false,
                            check_interval: 0,
                            custom_name: None,
                            random: horizon_core::random::EntityRandom::own(
                                LegacyRandom::from((0, None)),
                            ),
                            size_answer: None,
                        }
                    })
                    .collect()
            },
        ),
        armor_stands: cow_decode_or_prev(
            pr.map(|p| &p.armor_stands),
            d.armor_stands_nbt.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, nbt, _, _, _)| {
                        let tag = unpack_tag_bytes(nbt)?;
                        entity_nbt::armor_stand_from_nbt(&tag, *id)
                    })
                    .collect()
            },
        ),
        cushions: cow_decode_or_prev(pr.map(|p| &p.cushions), d.cushions_nbt.as_ref(), |v| {
            v.iter()
                .map(|&(id, pv, bp, yaw, col)| horizon_client::entities::Cushion {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id,
                    position: Vec3::new(pv[0], pv[1], pv[2]),
                    pos: bp,
                    yaw,
                    color: col,
                    check_interval: 0,
                    custom_name: None,
                    size_answer: None,
                })
                .collect()
        }),
        others: cow_decode_or_prev(pr.map(|p| &p.others), d.others.as_ref(), |v| {
            v.iter()
                .filter_map(|o| {
                    let mut tag = o.raw_nbt.as_deref().and_then(unpack_tag_bytes)?;
                    Game::other_from_nbt(&mut tag, o.id, &o.kind)
                })
                .collect()
        }),
        crystals: cow_decode_or_prev(pr.map(|p| &p.crystals), d.crystals.as_ref(), |v| {
            v.iter()
                .map(|c| super::super::dragon::Crystal {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id: c.id,
                    position: Vec3::new(c.pos[0], c.pos[1], c.pos[2]),
                    show_bottom: c.show_bottom,
                    time: c.time,
                    beam: c.beam,
                    invulnerable: c.invulnerable,
                    fire_ticks: c.fire_ticks,
                    fall: c.fall,
                    motion: Vec3::new(c.motion[0], c.motion[1], c.motion[2]),
                    rotation: c.rot,
                })
                .collect()
        }),
        dragon: d.dragon.as_ref().and_then(|(id, bytes)| {
            Some(Arc::new(DragonSnapshot {
                id: *id,
                tag: unpack_tag_bytes(bytes)?,
                nearest_crystal: None,
            }))
        }),
        tridents: cow_decode_or_prev(pr.map(|p| &p.tridents), d.tridents.as_ref(), |v| {
            v.iter()
                .filter_map(|(id, nbt, prev, ig, np, ow, gu)| {
                    Some(TridentSnapshot {
                        join: Default::default(),
                        id: *id,
                        nbt: unpack_tag_bytes(nbt)?,
                        previous: Vec3::new(prev[0], prev[1], prev[2]),
                        in_ground_time: *ig,
                        no_physics: *np,
                        owner: *ow,
                        guest: *gu,
                    })
                })
                .collect()
        }),
        rockets: cow_decode_or_prev(pr.map(|p| &p.rockets), d.rockets.as_ref(), |v| {
            v.iter()
                .filter_map(|(id, nbt, att, gu, ow, at)| {
                    Some(RocketSnapshot {
                        id: *id,
                        nbt: unpack_tag_bytes(nbt)?,
                        attached: *att,
                        guest: *gu,
                        owner: u8_to_who(*ow),
                        attached_to: *at,
                    })
                })
                .collect()
        }),
        breath_clouds: cow_decode_or_prev(
            pr.map(|p| &p.breath_clouds),
            d.breath_clouds.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|b| {
                        Some(BreathSnapshot {
                            id: b.id,
                            nbt: unpack_tag_bytes(&b.nbt)?,
                            at: b.at,
                            motion: b.motion,
                            radius: b.radius,
                            age: b.age,
                            duration: b.duration,
                            from_dragon: b.from_dragon,
                            potion_none: b.potion_none,
                            victims: potion_victims_from_disk(&b.victims),
                        })
                    })
                    .collect()
            },
        ),
        thrown_potions: cow_decode_or_prev(
            pr.map(|p| &p.thrown_potions),
            d.thrown_potions.as_ref(),
            |v| ThrownPotionsSnapshot::from_disk(v),
        ),
        knot_ids: cow_decode_or_prev(pr.map(|p| &p.knot_ids), d.knot_ids.as_ref(), |v| {
            v.iter().copied().collect()
        }),
        persist_passenger_slots: cow_decode_or_prev(
            pr.map(|p| &p.persist_passenger_slots),
            d.persist_passenger_slots.as_ref(),
            |v| decode_passenger_slots(v),
        ),
        raids_mem: d
            .raids_nbt
            .as_deref()
            .and_then(unpack_tag_bytes)
            .map(|t| Arc::new(Raids::from_nbt(&t, world_seed))),
        raid_runtime: cow_decode_or_prev(
            pr.map(|p| &p.raid_runtime),
            d.raid_runtime.as_ref(),
            |rr| RaidRuntimeSnapshot {
                present: rr.present,
                loaded: rr.loaded,
                unseeded: rr
                    .unseeded
                    .as_ref()
                    .map(|v| v.iter().map(|&(id, p)| (id, p as usize)).collect()),
                bar_hurts: rr.bar_hurts.clone(),
                homes: rr
                    .homes
                    .iter()
                    .map(|(id, at, beds)| (*id, *at, Arc::new(beds.clone())))
                    .collect(),
            },
        ),
        last_hurt_by_player: cow_decode_or_prev(
            pr.map(|p| &p.last_hurt_by_player),
            d.last_hurt_by_player.as_ref(),
            |v| v.iter().map(|&(k, val)| (k, PlayerCredit(val))).collect(),
        ),
        love_cause: cow_decode_or_prev(
            pr.map(|p| &p.love_cause),
            d.love_cause.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        died: cow_decode_or_prev(pr.map(|p| &p.died), d.died.as_ref(), |v| {
            v.iter().copied().collect()
        }),
        spawn_tracker_history: empty_spawn_tracker_history_arc(),
        sculk_runtime: None,
    };
    let rare = if let Some(prev_r) = pr
        && cow_level_rare_ptr_eq(prev_r, &rare_cand)
    {
        Arc::clone(prev_r)
    } else {
        Arc::new(rare_cand)
    };
    CowLevelRecord {
        end_clock: d.end_clock,
        random: LevelRandom::for_level(LegacyRandom::from((
            d.random_state,
            d.random_gauss.map(f64::from_bits),
        ))),
        random_tick_value: d.random_tick_value,
        orbs_age_delta: 0,
        cushions_check_delta: 0,
        dropped_is_full: d.dropped_nbt.is_some(),
        carts_is_full: d.carts_nbt.is_some(),
        light_edits: Vec::new(),
        dirty_light: Vec::new(),
        seam_light: Vec::new(),
        rare,
        deltas: CowLevelDeltas::from_vecs(
            chunk_changes,
            be_changes,
            d.inhabited_changes.clone(),
            chunk_tick_changes,
            mob_changes,
            mob_order_changed,
            dropped_changes,
            dropped_order_changed,
            carts_changes,
            carts_order_changed,
            d.persist_uuid_changes.clone(),
            persist_raw_changes,
        ),
    }
}
