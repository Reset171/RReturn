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
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub fn cow_field_if_changed<T, R>(
    prev: Option<&Arc<T>>,
    cur: &Arc<T>,
    encode: impl FnOnce(&T) -> R,
) -> Option<R> {
    if prev.is_some_and(|p| Arc::ptr_eq(p, cur)) {
        None
    } else {
        Some(encode(cur))
    }
}

pub fn cow_decode_or_prev_with<T, R>(
    prev: Option<&Arc<T>>,
    opt: Option<&R>,
    decode: impl FnOnce(&R) -> T,
    fallback: impl FnOnce() -> T,
) -> Arc<T> {
    if let Some(raw) = opt {
        Arc::new(decode(raw))
    } else if let Some(p) = prev {
        Arc::clone(p)
    } else {
        Arc::new(fallback())
    }
}

pub fn cow_decode_or_prev<T: Default, R>(
    prev: Option<&Arc<T>>,
    opt: Option<&R>,
    decode: impl FnOnce(&R) -> T,
) -> Arc<T> {
    cow_decode_or_prev_with(prev, opt, decode, T::default)
}

pub fn cow_level_to_disk(
    game: &Game<'_>,
    dim: Dim,
    l: &CowLevelRecord,
    prev: Option<&CowLevelRecord>,
    game_time: i64,
    chunk_cache: &mut HashMap<(i32, i32), Arc<Chunk>>,
    dropped_cache: &mut (
        HashMap<u32, (Arc<super::super::ItemEntity>, i64, bool)>,
        Vec<u32>,
    ),
    carts_cache: &mut (
        HashMap<u32, (Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>,
        Vec<u32>,
    ),
    sec_pool: &mut DiskSectionPoolEncoder,
    omit_mob_ids: Option<&HashSet<u32>>,
) -> DiskCowLevel {
    let lr = &l.rare;
    let pr = prev.map(|p| &p.rare);
    for &(pos, ref ch) in l.chunk_changes() {
        if let Some(c) = ch {
            chunk_cache.insert(pos, Arc::clone(c));
        } else {
            chunk_cache.remove(&pos);
        }
    }
    let facts = game.res.facts();
    let live_chunks = if game.dim == dim {
        Some(&game.world.chunks)
    } else {
        game.levels.parked.get(&dim).map(|p| &p.world.chunks)
    };
    let resolve_bname = |pos: (i32, i32, i32)| -> String {
        if pos.1 == horizon_gameplay::minecarts::CART_KEY_Y {
            return "minecraft:chest".to_owned();
        }
        let key = (pos.0 >> 4, pos.2 >> 4);
        if let Some(c) = chunk_cache.get(&key) {
            return facts
                .get(c.block(pos.0 & 15, pos.1, pos.2 & 15))
                .name
                .as_ref()
                .to_owned();
        }
        if let Some(ch) = live_chunks.and_then(|map| map.get(&key)) {
            return facts
                .get(ch.block(pos.0 & 15, pos.1, pos.2 & 15))
                .name
                .as_ref()
                .to_owned();
        }
        "minecraft:stone".to_owned()
    };
    let reg = Some(game.pack.assets.registry);
    let chunk_tick_changes = l
        .chunk_tick_changes()
        .iter()
        .map(|&(pos, ref pair)| {
            let enc = pair.as_ref().map(|arc_pair| {
                let bt = encode_chunk_ticks_entry(pos.0, pos.1, &arc_pair.0, game_time)
                    .into_iter()
                    .collect();
                let ft = encode_chunk_ticks_entry(pos.0, pos.1, &arc_pair.1, game_time)
                    .into_iter()
                    .collect();
                (bt, ft)
            });
            (pos, enc)
        })
        .collect();
    DiskCowLevel {
        chunk_changes: l
            .chunk_changes()
            .iter()
            .map(|(p, c)| (*p, c.as_deref().map(|ch| pooled_chunk_to_disk(ch, sec_pool))))
            .collect(),
        be_changes: l
            .be_changes()
            .iter()
            .map(|&(pos, ref be_opt)| {
                let enc = be_opt.as_ref().map(|be| {
                    let bn = resolve_bname(pos);
                    let (_, rname, bytes) = encode_be_for_disk(pos, be, &bn);
                    (rname, bytes)
                });
                ([pos.0, pos.1, pos.2], enc)
            })
            .collect(),
        be_ticker_order: cow_field_if_changed(
            pr.map(|p| &p.be_ticker_order),
            &lr.be_ticker_order,
            |v| v.iter().map(|&(x, y, z)| [x, y, z]).collect(),
        ),
        be_asleep: cow_field_if_changed(pr.map(|p| &p.be_asleep), &lr.be_asleep, |v| {
            v.iter().map(|&(x, y, z)| [x, y, z]).collect()
        }),
        block_names: cow_field_if_changed(pr.map(|p| &p.block_names), &lr.block_names, |m| {
            m.iter().map(|(&(x, y, z), t)| ([x, y, z], pack_tag_bytes(t))).collect()
        }),
        be_attachments: cow_field_if_changed(
            pr.map(|p| &p.be_attachments),
            &lr.be_attachments,
            |m| {
                m.iter()
                    .map(|((x, y, z), att)| ([*x, *y, *z], pack_tag_bytes(&Tag::Compound(att.to_nbt()))))
                    .collect()
            },
        ),
        world_attachments_nbt: cow_field_if_changed(
            pr.map(|p| &p.world_attachments),
            &lr.world_attachments,
            |wa| pack_tag_bytes(&Tag::Compound(wa.to_nbt())),
        ),
        chest_openers: cow_field_if_changed(pr.map(|p| &p.chest_openers), &lr.chest_openers, |m| {
            m.iter()
                .map(|&((x, y, z), (c, r))| ([x, y, z], c, r.to_bits()))
                .collect()
        }),
        border_nbt: cow_field_if_changed(pr.map(|p| &p.border), &lr.border, |b| {
            pack_tag_bytes(&b.pack())
        }),
        shulker_anims: lr
            .shulker_anims
            .iter()
            .map(|(pos, s)| {
                (
                    *pos,
                    s.open_count,
                    shulker_status_to_u8(s.status),
                    s.progress,
                    s.progress_old,
                )
            })
            .collect(),
        gateway_anims: lr
            .gateway_anims
            .iter()
            .map(|&(pos, gw)| (pos, gw.age, gw.teleport_cooldown))
            .collect(),
        fangs: cow_field_if_changed(pr.map(|p| &p.fangs), &lr.fangs, |v| {
            v.iter()
                .map(|fg| DiskFangsEntry {
                    id: fg.id,
                    pos: fg.pos,
                    yaw: fg.yaw,
                    warmup: fg.warmup,
                    life: fg.life,
                    owner: fg.owner,
                    owner_uuid: fg.owner_uuid,
                    started: fg.started,
                    velocity: fg.velocity.map(|vel| [vel.x, vel.y, vel.z]),
                })
                .collect()
        }),
        ominous_spawners: cow_field_if_changed(
            pr.map(|p| &p.ominous_spawners),
            &lr.ominous_spawners,
            |v| v.iter().map(|(id, t)| (*id, pack_tag_bytes(t))).collect(),
        ),
        portals_entities: cow_field_if_changed(
            pr.map(|p| &p.portals_entities),
            &lr.portals_entities,
            |m| {
                m.iter()
                    .map(|(&id, &st)| {
                        let (cd, proc) = portal_to_disk(st);
                        (id, cd, proc)
                    })
                    .collect()
            },
        ),
        lectern_pulses: cow_field_if_changed(
            pr.map(|p| &p.lectern_pulses),
            &lr.lectern_pulses,
            |m| m.iter().map(|&((x, y, z), t)| ([x, y, z], t)).collect(),
        ),
        lid_openers: cow_field_if_changed(pr.map(|p| &p.lid_openers), &lr.lid_openers, |m| {
            m.iter().map(|(&(x, y, z), &c)| ([x, y, z], c)).collect()
        }),
        inhabited_changes: l.inhabited_changes().to_vec(),
        inhabited_ticking: cow_field_if_changed(
            pr.map(|p| &p.inhabited_ticking),
            &lr.inhabited_ticking,
            |v| v.clone(),
        ),
        beehive_ticking: cow_field_if_changed(
            pr.map(|p| &p.beehive_ticking),
            &lr.beehive_ticking,
            |v| v.iter().map(|&(x, y, z)| [x, y, z]).collect(),
        ),
        end_clock: l.end_clock,
        random_state: l.random.state(),
        random_gauss: l.random.cached_gaussian().map(f64::to_bits),
        forced_chunks: cow_field_if_changed(
            pr.map(|p| &p.forced_chunks),
            &lr.forced_chunks,
            |s| s.iter().copied().collect(),
        ),
        chunk_tick_changes,
        random_tick_value: l.random_tick_value,
        comparator_outputs: cow_field_if_changed(
            pr.map(|p| &p.comparator_outputs),
            &lr.comparator_outputs,
            |m| m.iter().map(|(p, &v)| ([p.x, p.y, p.z], v)).collect(),
        ),
        torch_toggles: cow_field_if_changed(
            pr.map(|p| &p.torch_toggles),
            &lr.torch_toggles,
            |v| v.iter().map(|&(p, t)| ([p.x, p.y, p.z], t)).collect(),
        ),
        moving_pistons: cow_field_if_changed(
            pr.map(|p| &p.moving_pistons),
            &lr.moving_pistons,
            |m| {
                m.iter()
                    .map(|(p, mp)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp)))
                    .collect()
            },
        ),
        piston_pushes: cow_field_if_changed(
            pr.map(|p| &p.piston_pushes),
            &lr.piston_pushes,
            |v| {
                v.iter()
                    .map(|(p, mp, np)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp), *np))
                    .collect()
            },
        ),
        block_events: cow_field_if_changed(
            pr.map(|p| &p.block_events),
            &lr.block_events,
            |q| {
                q.iter()
                    .map(|e| ([e.pos.x, e.pos.y, e.pos.z], e.block.0, e.param_a, e.param_b))
                    .collect()
            },
        ),
        hoppers: cow_field_if_changed(pr.map(|p| &p.hoppers), &lr.hoppers, |m| {
            m.iter()
                .map(|(&(x, y, z), h)| ([x, y, z], h.cooldown))
                .collect()
        }),
        mob_changes: l
            .mob_changes()
            .iter()
            .filter(|(id, opt)| !(opt.is_some() && omit_mob_ids.is_some_and(|s| s.contains(id))))
            .map(|(id, opt)| (*id, opt.as_deref().map(|m| mob_full_to_disk(m, None, reg))))
            .collect(),
        mob_order_changed: l.mob_order_changed().map(|v| (**v).clone()),
        dropped_nbt: {
            let was_non_empty = !dropped_cache.0.is_empty();
            apply_dropped_delta(
                l.dropped_is_full,
                l.dropped_changes(),
                l.dropped_order_changed().map(|v| &**v),
                &mut dropped_cache.0,
                &mut dropped_cache.1,
            );
            let mat = materialize_dropped_from_map(&dropped_cache.0, &dropped_cache.1, game_time);
            if mat.is_empty() && !was_non_empty {
                None
            } else {
                Some(mat.iter().map(item_entity_to_disk_server).collect())
            }
        },
        orbs_nbt: {
            let mat = materialize_orbs(&lr.orbs, l.orbs_age_delta);
            let p = prev
                .filter(|p| p.orbs_age_delta == 0 && l.orbs_age_delta == 0)
                .map(|p| &p.rare.orbs);
            cow_field_if_changed(p, &mat, |j| j.iter().map(orb_to_disk_server).collect())
        },
        projectiles_nbt: cow_field_if_changed(
            pr.map(|p| &p.projectiles),
            &lr.projectiles,
            |j| j.iter().map(projectile_to_disk_server).collect(),
        ),
        boats_nbt: cow_field_if_changed(pr.map(|p| &p.boats), &lr.boats, |j| {
            j.iter().map(boat_to_disk_server).collect()
        }),
        carts_nbt: {
            let was_non_empty = !carts_cache.0.is_empty();
            apply_carts_delta(
                l.carts_is_full,
                l.carts_changes(),
                l.carts_order_changed().map(|v| &**v),
                &mut carts_cache.0,
                &mut carts_cache.1,
            );
            let mat = materialize_carts_from_map(&carts_cache.0, &carts_cache.1, game_time);
            if mat.is_empty() && !was_non_empty {
                None
            } else {
                Some(mat.iter().map(cart_to_disk_server).collect())
            }
        },
        tnts_nbt: cow_field_if_changed(pr.map(|p| &p.tnts), &lr.tnts, |j| {
            j.iter().map(tnt_to_disk_server).collect()
        }),
        falling_nbt: cow_field_if_changed(pr.map(|p| &p.falling), &lr.falling, |j| {
            j.iter().map(|f| falling_to_disk_server(f)).collect()
        }),
        paintings_nbt: cow_field_if_changed(pr.map(|p| &p.paintings), &lr.paintings, |j| {
            j.iter()
                .map(|p| {
                    (
                        p.id,
                        pack_tag_bytes(&entity_nbt::painting_to_nbt(p, [0; 4], None)),
                        p.pos,
                        p.facing,
                        p.variant.as_ref().to_owned(),
                        p.width,
                        p.height,
                        p.check_interval,
                    )
                })
                .collect()
        }),
        item_frames_nbt: cow_field_if_changed(
            pr.map(|p| &p.item_frames),
            &lr.item_frames,
            |j| {
                j.iter()
                    .map(|fr| {
                        (
                            fr.id,
                            fr.pos,
                            fr.facing,
                            fr.glow,
                            pack_opt_item(&fr.item),
                            fr.rotation,
                            fr.drop_chance,
                        )
                    })
                    .collect()
            },
        ),
        armor_stands_nbt: cow_field_if_changed(
            pr.map(|p| &p.armor_stands),
            &lr.armor_stands,
            |j| {
                j.iter()
                    .map(|a| {
                        (
                            a.id,
                            pack_tag_bytes(&entity_nbt::armor_stand_to_nbt(a, [0; 4], None)),
                            [a.position.x, a.position.y, a.position.z],
                            a.yaw,
                            a.pitch,
                        )
                    })
                    .collect()
            },
        ),
        cushions_nbt: {
            let mat = materialize_cushions(&lr.cushions, l.cushions_check_delta);
            let p = prev
                .filter(|p| p.cushions_check_delta == 0 && l.cushions_check_delta == 0)
                .map(|p| &p.rare.cushions);
            cow_field_if_changed(p, &mat, |j| {
                j.iter()
                    .map(|c| {
                        (
                            c.id,
                            [c.position.x, c.position.y, c.position.z],
                            c.pos,
                            c.yaw,
                            c.color,
                        )
                    })
                    .collect()
            })
        },
        others: cow_field_if_changed(pr.map(|p| &p.others), &lr.others, |j| {
            j.iter()
                .map(|o| DiskOtherEntityEntry {
                    id: o.id,
                    kind: o.kind.clone(),
                    pos: [o.position.x, o.position.y, o.position.z],
                    yaw: o.yaw,
                    pitch: o.pitch,
                    raw_nbt: Some(pack_tag_bytes(&game.other_to_nbt(o, [0; 4]))),
                })
                .collect()
        }),
        dragon: lr.dragon.as_ref().map(|d| (d.id, pack_tag_bytes(&d.tag))),
        tridents: cow_field_if_changed(pr.map(|p| &p.tridents), &lr.tridents, |j| {
            j.iter()
                .map(|t| {
                    (
                        t.id,
                        pack_tag_bytes(&t.nbt),
                        [t.previous.x, t.previous.y, t.previous.z],
                        t.in_ground_time,
                        t.no_physics,
                        t.owner,
                        t.guest,
                    )
                })
                .collect()
        }),
        rockets: cow_field_if_changed(pr.map(|p| &p.rockets), &lr.rockets, |j| {
            j.iter()
                .map(|r| {
                    (
                        r.id,
                        pack_tag_bytes(&r.nbt),
                        r.attached,
                        r.guest,
                        who_to_u8(r.owner),
                        r.attached_to,
                    )
                })
                .collect()
        }),
        breath_clouds: cow_field_if_changed(
            pr.map(|p| &p.breath_clouds),
            &lr.breath_clouds,
            |v| {
                v.iter()
                    .map(|b| DiskBreathEntry {
                        id: b.id,
                        nbt: pack_tag_bytes(&b.nbt),
                        at: b.at,
                        motion: b.motion,
                        radius: b.radius,
                        age: b.age,
                        duration: b.duration,
                        from_dragon: b.from_dragon,
                        potion_none: b.potion_none,
                        victims: potion_victims_to_disk(&b.victims),
                    })
                    .collect()
            },
        ),
        thrown_potions: cow_field_if_changed(
            pr.map(|p| &p.thrown_potions),
            &lr.thrown_potions,
            |tp| tp.to_disk(),
        ),
        crystals: cow_field_if_changed(pr.map(|p| &p.crystals), &lr.crystals, |j| {
            j.iter()
                .map(|c| DiskCrystalEntry {
                    id: c.id,
                    pos: [c.position.x, c.position.y, c.position.z],
                    show_bottom: c.show_bottom,
                    time: c.time,
                    beam: c.beam,
                    invulnerable: c.invulnerable,
                    fire_ticks: c.fire_ticks,
                    fall: c.fall,
                    motion: [c.motion.x, c.motion.y, c.motion.z],
                    rot: c.rotation,
                })
                .collect()
        }),
        knot_ids: cow_field_if_changed(pr.map(|p| &p.knot_ids), &lr.knot_ids, |m| {
            m.iter().map(|(&k, &v)| (k, v)).collect()
        }),
        persist_uuid_changes: l.persist_uuid_changes().to_vec(),
        persist_raw_changes: l
            .persist_raw_changes()
            .iter()
            .map(|(id, t)| (*id, t.as_deref().map(pack_tag_bytes)))
            .collect(),
        persist_passenger_slots: cow_field_if_changed(
            pr.map(|p| &p.persist_passenger_slots),
            &lr.persist_passenger_slots,
            encode_passenger_slots,
        ),
        raids_nbt: lr.raids_mem.as_ref().map(|r| pack_tag_bytes(&r.to_nbt())),
        raid_runtime: cow_field_if_changed(
            pr.map(|p| &p.raid_runtime),
            &lr.raid_runtime,
            |rr| DiskRaidRuntime {
                present: rr.present,
                loaded: rr.loaded,
                unseeded: rr
                    .unseeded
                    .as_ref()
                    .map(|v| v.iter().map(|&(id, p)| (id, p as u32)).collect()),
                bar_hurts: rr.bar_hurts.clone(),
                homes: rr
                    .homes
                    .iter()
                    .map(|(id, at, beds)| (*id, *at, (**beds).clone()))
                    .collect(),
            },
        ),
        last_hurt_by_player: cow_field_if_changed(
            pr.map(|p| &p.last_hurt_by_player),
            &lr.last_hurt_by_player,
            |m| m.iter().map(|(&k, v)| (k, v.0)).collect(),
        ),
        love_cause: cow_field_if_changed(pr.map(|p| &p.love_cause), &lr.love_cause, |m| {
            m.iter().map(|(&k, &v)| (k, v)).collect()
        }),
        died: cow_field_if_changed(pr.map(|p| &p.died), &lr.died, |s| {
            s.iter().copied().collect()
        }),
    }
}

