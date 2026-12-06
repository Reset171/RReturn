use super::super::{Dim, Game, combat::PlayerCredit, functions::Scheduled};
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
    sec_pool: &mut DiskSectionPoolEncoder,
) -> DiskCowLevel {
    for &(pos, ref ch) in &l.chunk_changes {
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
        .chunk_tick_changes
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
            .chunk_changes
            .iter()
            .map(|(p, c)| (*p, c.as_deref().map(|ch| pooled_chunk_to_disk(ch, sec_pool))))
            .collect(),
        be_changes: l
            .be_changes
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
        be_ticker_order: cow_field_if_changed(prev.map(|p| &p.be_ticker_order), &l.be_ticker_order, |v| {
            v.iter().map(|&(x, y, z)| [x, y, z]).collect()
        }),
        be_asleep: cow_field_if_changed(prev.map(|p| &p.be_asleep), &l.be_asleep, |v| {
            v.iter().map(|&(x, y, z)| [x, y, z]).collect()
        }),
        block_names: cow_field_if_changed(prev.map(|p| &p.block_names), &l.block_names, |m| {
            m.iter().map(|(&(x, y, z), t)| ([x, y, z], pack_tag_bytes(t))).collect()
        }),
        be_attachments: cow_field_if_changed(prev.map(|p| &p.be_attachments), &l.be_attachments, |m| {
            m.iter()
                .map(|((x, y, z), att)| ([*x, *y, *z], pack_tag_bytes(&Tag::Compound(att.to_nbt()))))
                .collect()
        }),
        world_attachments_nbt: cow_field_if_changed(
            prev.map(|p| &p.world_attachments),
            &l.world_attachments,
            |wa| pack_tag_bytes(&Tag::Compound(wa.to_nbt())),
        ),
        chest_openers: cow_field_if_changed(prev.map(|p| &p.chest_openers), &l.chest_openers, |m| {
            m.iter()
                .map(|&((x, y, z), (c, r))| ([x, y, z], c, r.to_bits()))
                .collect()
        }),
        border_nbt: cow_field_if_changed(prev.map(|p| &p.border), &l.border, |b| {
            pack_tag_bytes(&b.pack())
        }),
        shulker_anims: l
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
        gateway_anims: l
            .gateway_anims
            .iter()
            .map(|&(pos, gw)| (pos, gw.age, gw.teleport_cooldown))
            .collect(),
        fangs: cow_field_if_changed(prev.map(|p| &p.fangs), &l.fangs, |v| {
            v.iter()
                .map(|fg| DiskFangsEntry {
                    id: fg.id,
                    pos: fg.pos,
                    yaw: fg.yaw,
                    warmup: fg.warmup,
                    life: fg.life,
                    owner: fg.owner,
                    started: fg.started,
                    velocity: fg.velocity.map(|vel| [vel.x, vel.y, vel.z]),
                })
                .collect()
        }),
        ominous_spawners: cow_field_if_changed(
            prev.map(|p| &p.ominous_spawners),
            &l.ominous_spawners,
            |v| v.iter().map(|(id, t)| (*id, pack_tag_bytes(t))).collect(),
        ),
        portals_entities: cow_field_if_changed(
            prev.map(|p| &p.portals_entities),
            &l.portals_entities,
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
            prev.map(|p| &p.lectern_pulses),
            &l.lectern_pulses,
            |m| m.iter().map(|&((x, y, z), t)| ([x, y, z], t)).collect(),
        ),
        lid_openers: cow_field_if_changed(prev.map(|p| &p.lid_openers), &l.lid_openers, |m| {
            m.iter().map(|(&(x, y, z), &c)| ([x, y, z], c)).collect()
        }),
        inhabited_changes: l.inhabited_changes.clone(),
        end_clock: l.end_clock,
        random_state: l.random.state(),
        random_gauss: l.random.cached_gaussian().map(f64::to_bits),
        forced_chunks: cow_field_if_changed(
            prev.map(|p| &p.forced_chunks),
            &l.forced_chunks,
            |s| s.iter().copied().collect(),
        ),
        chunk_tick_changes,
        random_tick_value: l.random_tick_value,
        comparator_outputs: cow_field_if_changed(
            prev.map(|p| &p.comparator_outputs),
            &l.comparator_outputs,
            |m| m.iter().map(|(p, &v)| ([p.x, p.y, p.z], v)).collect(),
        ),
        torch_toggles: cow_field_if_changed(
            prev.map(|p| &p.torch_toggles),
            &l.torch_toggles,
            |v| v.iter().map(|&(p, t)| ([p.x, p.y, p.z], t)).collect(),
        ),
        moving_pistons: cow_field_if_changed(
            prev.map(|p| &p.moving_pistons),
            &l.moving_pistons,
            |m| {
                m.iter()
                    .map(|(p, mp)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp)))
                    .collect()
            },
        ),
        piston_pushes: cow_field_if_changed(
            prev.map(|p| &p.piston_pushes),
            &l.piston_pushes,
            |v| {
                v.iter()
                    .map(|(p, mp, np)| ([p.x, p.y, p.z], DiskMovingPiston::from_live(mp), *np))
                    .collect()
            },
        ),
        block_events: cow_field_if_changed(
            prev.map(|p| &p.block_events),
            &l.block_events,
            |q| {
                q.iter()
                    .map(|e| ([e.pos.x, e.pos.y, e.pos.z], e.block.0, e.param_a, e.param_b))
                    .collect()
            },
        ),
        hoppers: cow_field_if_changed(prev.map(|p| &p.hoppers), &l.hoppers, |m| {
            m.iter()
                .map(|(&(x, y, z), h)| ([x, y, z], h.cooldown))
                .collect()
        }),
        mob_changes: l
            .mob_changes
            .iter()
            .map(|(id, opt)| (*id, opt.as_deref().map(|m| mob_full_to_disk(m, None, reg))))
            .collect(),
        mob_order_changed: l.mob_order_changed.as_deref().cloned(),
        dropped_nbt: cow_field_if_changed(prev.map(|p| &p.dropped), &l.dropped, |j| {
            j.iter().map(item_entity_to_disk_server).collect()
        }),
        orbs_nbt: cow_field_if_changed(prev.map(|p| &p.orbs), &l.orbs, |j| {
            j.iter().map(orb_to_disk_server).collect()
        }),
        projectiles_nbt: cow_field_if_changed(
            prev.map(|p| &p.projectiles),
            &l.projectiles,
            |j| j.iter().map(projectile_to_disk_server).collect(),
        ),
        boats_nbt: cow_field_if_changed(prev.map(|p| &p.boats), &l.boats, |j| {
            j.iter().map(boat_to_disk_server).collect()
        }),
        carts_nbt: cow_field_if_changed(prev.map(|p| &p.carts), &l.carts, |j| {
            j.iter().map(cart_to_disk_server).collect()
        }),
        tnts_nbt: cow_field_if_changed(prev.map(|p| &p.tnts), &l.tnts, |j| {
            j.iter().map(tnt_to_disk_server).collect()
        }),
        falling_nbt: cow_field_if_changed(prev.map(|p| &p.falling), &l.falling, |j| {
            j.iter().map(falling_to_disk_server).collect()
        }),
        paintings_nbt: cow_field_if_changed(prev.map(|p| &p.paintings), &l.paintings, |j| {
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
            prev.map(|p| &p.item_frames),
            &l.item_frames,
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
            prev.map(|p| &p.armor_stands),
            &l.armor_stands,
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
        cushions_nbt: cow_field_if_changed(prev.map(|p| &p.cushions), &l.cushions, |j| {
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
        }),
        others: cow_field_if_changed(prev.map(|p| &p.others), &l.others, |j| {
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
        dragon: l.dragon.as_ref().map(|d| (d.id, pack_tag_bytes(&d.tag))),
        tridents: cow_field_if_changed(prev.map(|p| &p.tridents), &l.tridents, |j| {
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
        rockets: cow_field_if_changed(prev.map(|p| &p.rockets), &l.rockets, |j| {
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
            prev.map(|p| &p.breath_clouds),
            &l.breath_clouds,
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
            prev.map(|p| &p.thrown_potions),
            &l.thrown_potions,
            |tp| tp.to_disk(),
        ),
        crystals: cow_field_if_changed(prev.map(|p| &p.crystals), &l.crystals, |j| {
            j.iter()
                .map(|c| DiskCrystalEntry {
                    id: c.id,
                    pos: [c.position.x, c.position.y, c.position.z],
                    show_bottom: c.show_bottom,
                    time: c.time,
                    beam: c.beam,
                    invulnerable: c.invulnerable,
                    fall: c.fall,
                    motion: [c.motion.x, c.motion.y, c.motion.z],
                    rot: c.rotation,
                })
                .collect()
        }),
        knot_ids: cow_field_if_changed(prev.map(|p| &p.knot_ids), &l.knot_ids, |m| {
            m.iter().map(|(&k, &v)| (k, v)).collect()
        }),
        persist_uuid_changes: l.persist_uuid_changes.clone(),
        persist_raw_changes: l
            .persist_raw_changes
            .iter()
            .map(|(id, t)| (*id, t.as_deref().map(pack_tag_bytes)))
            .collect(),
        persist_passenger_slots: cow_field_if_changed(
            prev.map(|p| &p.persist_passenger_slots),
            &l.persist_passenger_slots,
            encode_passenger_slots,
        ),
        raids_nbt: l.raids_mem.as_ref().map(|r| pack_tag_bytes(&r.to_nbt())),
        raid_runtime: cow_field_if_changed(
            prev.map(|p| &p.raid_runtime),
            &l.raid_runtime,
            |rr| DiskRaidRuntime {
                present: rr.present,
                loaded: rr.loaded,
                omen_loaded: rr.omen_loaded,
                omen_position: rr.omen_position,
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
            prev.map(|p| &p.last_hurt_by_player),
            &l.last_hurt_by_player,
            |m| m.iter().map(|(&k, v)| (k, v.0)).collect(),
        ),
        love_cause: cow_field_if_changed(prev.map(|p| &p.love_cause), &l.love_cause, |m| {
            m.iter().map(|(&k, &v)| (k, v)).collect()
        }),
        died: cow_field_if_changed(prev.map(|p| &p.died), &l.died, |s| {
            s.iter().copied().collect()
        }),
    }
}

pub fn disk_to_cow_level(
    game: &Game<'_>,
    d: &DiskCowLevel,
    prev: Option<&CowLevelRecord>,
    sec_pool: &[Arc<Section>],
    world_seed: i64,
) -> CowLevelRecord {
    let mut chunk_tick_changes = Vec::with_capacity(d.chunk_tick_changes.len());
    for &(pos, ref opt) in &d.chunk_tick_changes {
        let pair = opt.as_ref().map(|(bt_vec, ft_vec)| {
            let bt = decode_chunk_ticks_bin(bt_vec).remove(&pos).unwrap_or_default();
            let ft = decode_chunk_ticks_bin(ft_vec).remove(&pos).unwrap_or_default();
            Arc::new((bt, ft))
        });
        chunk_tick_changes.push((pos, pair));
    }
    CowLevelRecord {
        chunk_changes: d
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
            .collect(),
        be_changes: d
            .be_changes
            .iter()
            .map(|&(pos, ref enc)| {
                let be = enc
                    .as_ref()
                    .and_then(|(bn, bytes)| decode_be_from_disk(bn, bytes))
                    .map(|(_, be)| Arc::new(be));
                ((pos[0], pos[1], pos[2]), be)
            })
            .collect(),
        be_ticker_order: cow_decode_or_prev(
            prev.map(|p| &p.be_ticker_order),
            d.be_ticker_order.as_ref(),
            |v| v.iter().map(|p| (p[0], p[1], p[2])).collect(),
        ),
        be_asleep: cow_decode_or_prev(
            prev.map(|p| &p.be_asleep),
            d.be_asleep.as_ref(),
            |v| v.iter().map(|p| (p[0], p[1], p[2])).collect(),
        ),
        block_names: cow_decode_or_prev(
            prev.map(|p| &p.block_names),
            d.block_names.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(p, bytes)| unpack_tag_bytes(bytes).map(|t| ((p[0], p[1], p[2]), t)))
                    .collect()
            },
        ),
        be_attachments: cow_decode_or_prev(
            prev.map(|p| &p.be_attachments),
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
            prev.map(|p| &p.world_attachments),
            d.world_attachments_nbt.as_ref(),
            |bytes| match unpack_tag_bytes(bytes) {
                Some(Tag::Compound(c)) => Attachments::from_nbt(c),
                _ => Attachments::default(),
            },
        ),
        chest_openers: cow_decode_or_prev(
            prev.map(|p| &p.chest_openers),
            d.chest_openers.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, c, bits)| ((p[0], p[1], p[2]), (c, f64::from_bits(bits))))
                    .collect()
            },
        ),
        border: cow_decode_or_prev(prev.map(|p| &p.border), d.border_nbt.as_ref(), |bytes| {
            unpack_tag_bytes(bytes)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default()
        }),
        shulker_anims: Arc::new(
            d.shulker_anims
                .iter()
                .map(|&(pos, oc, st, pr, po)| {
                    (
                        pos,
                        horizon_client::block_entity_anim::Shulker {
                            open_count: oc,
                            status: u8_to_shulker_status(st),
                            progress: pr,
                            progress_old: po,
                        },
                    )
                })
                .collect(),
        ),
        gateway_anims: Arc::new(
            d.gateway_anims
                .iter()
                .map(|&(pos, age, cd)| (pos, EndGateway { age, teleport_cooldown: cd }))
                .collect(),
        ),
        fangs: cow_decode_or_prev(prev.map(|p| &p.fangs), d.fangs.as_ref(), |v| {
            v.iter()
                .map(|fg| {
                    rreturn_build_fangs(
                        fg.id,
                        fg.pos,
                        fg.yaw,
                        fg.warmup,
                        fg.life,
                        fg.owner,
                        fg.started,
                        fg.velocity,
                    )
                })
                .collect()
        }),
        ominous_spawners: cow_decode_or_prev(
            prev.map(|p| &p.ominous_spawners),
            d.ominous_spawners.as_ref(),
            |v| {
                v.iter()
                    .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
                    .collect()
            },
        ),
        portals_entities: cow_decode_or_prev(
            prev.map(|p| &p.portals_entities),
            d.portals_entities.as_ref(),
            |v| {
                v.iter()
                    .map(|&(id, cd, proc)| (id, disk_to_portal((cd, proc))))
                    .collect()
            },
        ),
        lectern_pulses: cow_decode_or_prev(
            prev.map(|p| &p.lectern_pulses),
            d.lectern_pulses.as_ref(),
            |v| v.iter().map(|&(p, t)| ((p[0], p[1], p[2]), t)).collect(),
        ),
        lid_openers: cow_decode_or_prev(
            prev.map(|p| &p.lid_openers),
            d.lid_openers.as_ref(),
            |v| v.iter().map(|&(p, c)| ((p[0], p[1], p[2]), c)).collect(),
        ),
        inhabited_changes: d.inhabited_changes.clone(),
        end_clock: d.end_clock,
        random: LevelRandom::for_level(LegacyRandom::from((
            d.random_state,
            d.random_gauss.map(f64::from_bits),
        ))),
        forced_chunks: cow_decode_or_prev(
            prev.map(|p| &p.forced_chunks),
            d.forced_chunks.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        chunk_tick_changes,
        random_tick_value: d.random_tick_value,
        comparator_outputs: cow_decode_or_prev(
            prev.map(|p| &p.comparator_outputs),
            d.comparator_outputs.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, val)| (BlockPos::new(p[0], p[1], p[2]), val))
                    .collect()
            },
        ),
        torch_toggles: cow_decode_or_prev(
            prev.map(|p| &p.torch_toggles),
            d.torch_toggles.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, t)| (BlockPos::new(p[0], p[1], p[2]), t))
                    .collect()
            },
        ),
        moving_pistons: cow_decode_or_prev(
            prev.map(|p| &p.moving_pistons),
            d.moving_pistons.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, mp)| (BlockPos::new(p[0], p[1], p[2]), mp.to_live()))
                    .collect()
            },
        ),
        piston_pushes: cow_decode_or_prev(
            prev.map(|p| &p.piston_pushes),
            d.piston_pushes.as_ref(),
            |v| {
                v.iter()
                    .map(|&(p, mp, np)| (BlockPos::new(p[0], p[1], p[2]), mp.to_live(), np))
                    .collect()
            },
        ),
        block_events: cow_decode_or_prev(
            prev.map(|p| &p.block_events),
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
        hoppers: cow_decode_or_prev(prev.map(|p| &p.hoppers), d.hoppers.as_ref(), |v| {
            v.iter()
                .map(|&(p, cd)| {
                    (
                        (p[0], p[1], p[2]),
                        super::super::machines::HopperState::with_cooldown(cd),
                    )
                })
                .collect()
        }),
        mob_changes: d
            .mob_changes
            .iter()
            .map(|(id, opt)| (*id, opt.as_ref().and_then(|m| disk_full_to_mob(m, game, false)).map(Arc::new)))
            .collect(),
        mob_order_changed: d.mob_order_changed.clone().map(Arc::new),
        dropped: cow_decode_or_prev(prev.map(|p| &p.dropped), d.dropped_nbt.as_ref(), |v| {
            v.iter()
                .filter_map(|(id, nbt, rt)| disk_server_to_item_entity(*id, nbt, rt))
                .collect()
        }),
        orbs: cow_decode_or_prev(prev.map(|p| &p.orbs), d.orbs_nbt.as_ref(), |v| {
            v.iter()
                .filter_map(|(id, nbt, ticks)| disk_server_to_orb(*id, nbt, *ticks))
                .collect()
        }),
        projectiles: cow_decode_or_prev(
            prev.map(|p| &p.projectiles),
            d.projectiles_nbt.as_ref(),
            |v| v.iter().filter_map(disk_server_to_projectile).collect(),
        ),
        boats: cow_decode_or_prev(prev.map(|p| &p.boats), d.boats_nbt.as_ref(), |v| {
            v.iter().map(disk_server_to_boat).collect()
        }),
        carts: cow_decode_or_prev(prev.map(|p| &p.carts), d.carts_nbt.as_ref(), |v| {
            v.iter().filter_map(disk_server_to_cart).collect()
        }),
        tnts: cow_decode_or_prev(prev.map(|p| &p.tnts), d.tnts_nbt.as_ref(), |v| {
            v.iter().map(disk_server_to_tnt).collect()
        }),
        falling: cow_decode_or_prev(prev.map(|p| &p.falling), d.falling_nbt.as_ref(), |v| {
            v.iter().map(disk_server_to_falling).collect()
        }),
        paintings: cow_decode_or_prev(prev.map(|p| &p.paintings), d.paintings_nbt.as_ref(), |v| {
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
                })
                .collect()
        }),
        item_frames: cow_decode_or_prev(
            prev.map(|p| &p.item_frames),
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
                        }
                    })
                    .collect()
            },
        ),
        armor_stands: cow_decode_or_prev(
            prev.map(|p| &p.armor_stands),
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
        cushions: cow_decode_or_prev(prev.map(|p| &p.cushions), d.cushions_nbt.as_ref(), |v| {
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
                })
                .collect()
        }),
        others: cow_decode_or_prev(prev.map(|p| &p.others), d.others.as_ref(), |v| {
            v.iter()
                .filter_map(|o| {
                    let mut tag = o.raw_nbt.as_deref().and_then(unpack_tag_bytes)?;
                    Game::other_from_nbt(&mut tag, o.id, &o.kind)
                })
                .collect()
        }),
        crystals: cow_decode_or_prev(prev.map(|p| &p.crystals), d.crystals.as_ref(), |v| {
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
            }))
        }),
        tridents: cow_decode_or_prev(prev.map(|p| &p.tridents), d.tridents.as_ref(), |v| {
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
        rockets: cow_decode_or_prev(prev.map(|p| &p.rockets), d.rockets.as_ref(), |v| {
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
            prev.map(|p| &p.breath_clouds),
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
            prev.map(|p| &p.thrown_potions),
            d.thrown_potions.as_ref(),
            |v| ThrownPotionsSnapshot::from_disk(v),
        ),
        knot_ids: cow_decode_or_prev(prev.map(|p| &p.knot_ids), d.knot_ids.as_ref(), |v| {
            v.iter().copied().collect()
        }),
        persist_uuid_changes: d.persist_uuid_changes.clone(),
        persist_raw_changes: d
            .persist_raw_changes
            .iter()
            .map(|(id, opt)| (*id, opt.as_deref().and_then(unpack_tag_bytes).map(Arc::new)))
            .collect(),
        persist_passenger_slots: cow_decode_or_prev(
            prev.map(|p| &p.persist_passenger_slots),
            d.persist_passenger_slots.as_ref(),
            |v| decode_passenger_slots(v),
        ),
        raids_mem: d
            .raids_nbt
            .as_deref()
            .and_then(unpack_tag_bytes)
            .map(|t| Arc::new(Raids::from_nbt(&t, world_seed))),
        raid_runtime: cow_decode_or_prev(
            prev.map(|p| &p.raid_runtime),
            d.raid_runtime.as_ref(),
            |rr| RaidRuntimeSnapshot {
                present: rr.present,
                loaded: rr.loaded,
                omen_loaded: rr.omen_loaded,
                omen_position: rr.omen_position,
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
            prev.map(|p| &p.last_hurt_by_player),
            d.last_hurt_by_player.as_ref(),
            |v| v.iter().map(|&(k, val)| (k, PlayerCredit(val))).collect(),
        ),
        love_cause: cow_decode_or_prev(
            prev.map(|p| &p.love_cause),
            d.love_cause.as_ref(),
            |v| v.iter().copied().collect(),
        ),
        died: cow_decode_or_prev(prev.map(|p| &p.died), d.died.as_ref(), |v| {
            v.iter().copied().collect()
        }),
    }
}
