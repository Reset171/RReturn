use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
};
use super::disk_schema::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::entities::{ArmorStand, Cushion, ItemFrame, Painting};
use horizon_core::{geometry::Vec3, random::LegacyRandom};
use horizon_gameplay::{boats::Boat, minecarts::Minecart, tnt::PrimedTnt};
use horizon_world::{nbt::Tag, registry::BlockStateId};
use std::collections::{HashMap, HashSet};

pub struct HydratedEntitiesResult {
    pub mobs: horizon_client::join_seq::JoinList<Mob>,
    pub dropped: horizon_client::join_seq::JoinList<ItemEntity>,
    pub orbs: horizon_client::join_seq::JoinList<ExperienceOrb>,
    pub projectiles:
        horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>,
    pub boats: horizon_client::join_seq::JoinList<Boat, false>,
    pub carts: horizon_client::join_seq::JoinList<Minecart, false>,
    pub tnts: horizon_client::join_seq::JoinList<PrimedTnt>,
    pub falling: horizon_client::join_seq::JoinList<Box<FallingBlock>, false>,
    pub paintings: horizon_client::join_seq::JoinList<Painting>,
    pub item_frames: horizon_client::join_seq::JoinList<ItemFrame>,
    pub armor_stands: horizon_client::join_seq::JoinList<ArmorStand>,
    pub cushions: horizon_client::join_seq::JoinList<Cushion>,
    pub others: horizon_client::join_seq::ResidentList<OtherEntity>,
    pub crystals: horizon_client::join_seq::JoinList<Crystal>,
    pub dragon: Option<DragonSnapshot>,
    pub tridents: Vec<TridentSnapshot>,
    pub rockets: Vec<RocketSnapshot>,
    pub breath_clouds: Vec<BreathSnapshot>,
    pub fangs: horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>,
    pub ominous_spawners: Vec<(u32, Tag)>,
    pub knot_ids: HashMap<[i32; 3], u32>,
    pub persist_uuids: HashMap<u32, [i32; 4]>,
    pub persist_raw: HashMap<u32, Tag>,
    pub persist_passenger_slots: HashMap<u32, Vec<super::super::persist::PassengerSlot>>,
    pub portals_entities: HashMap<u32, horizon_client::nether_portal::PortalState>,
    pub last_hurt_by_player: HashMap<u32, super::super::combat::PlayerCredit>,
    pub love_cause: HashMap<u32, Option<u32>>,
    pub died: HashSet<u32>,
}

fn tag_uuid_i32(tag: &Tag) -> Option<[i32; 4]> {
    match tag.get("UUID") {
        Some(Tag::IntArray(v)) if v.len() == 4 => Some([v[0], v[1], v[2], v[3]]),
        _ => None,
    }
}

pub fn hydrate_entities_from_disk(
    game: &mut Game<'_>,
    cp_save: &horizon_client::save::SaveDir,
    dim: Dim,
    snap: &TimelineSnapshot,
    chunk_keys: &[(i32, i32)],
    level_meta: Option<&DiskLevelMeta>,
    id_stride: u32,
    fresh_cursor: &mut u32,
    slot_orig_to_fresh: &mut HashMap<u32, u32>,
) -> HydratedEntitiesResult {
    let mut disk_last_hurt_by_player = HashMap::new();
    let mut disk_love_cause = HashMap::new();
    let mut disk_died = HashSet::new();
    let mut has_disk_died = false;
    let mut disk_uuid_to_id: HashMap<[i32; 4], u32> = HashMap::new();
    let mut disk_mob_rt: HashMap<u32, &DiskMobRtEntry> = HashMap::new();
    let mut disk_mob_order: HashMap<u32, usize> = HashMap::new();
    let mut disk_item_rt: HashMap<u32, &DiskItemRtEntry> = HashMap::new();
    let mut disk_item_order: HashMap<u32, usize> = HashMap::new();
    let mut disk_orb_rt: HashMap<u32, u32> = HashMap::new();
    let mut disk_portals_entities: HashMap<u32, horizon_client::nether_portal::PortalState> =
        HashMap::new();
    let mut disk_boat_velocities: HashMap<u32, Vec3> = HashMap::new();
    let mut disk_cart_velocities: HashMap<u32, Vec3> = HashMap::new();

    if let Some(lm) = level_meta {
        for &(k, cred) in &lm.last_hurt_by_player {
            disk_last_hurt_by_player.insert(k, super::super::combat::PlayerCredit(cred));
        }
        for &(k, v) in &lm.love_cause {
            disk_love_cause.insert(k, v);
        }
        has_disk_died = true;
        for &id in &lm.died {
            disk_died.insert(id);
        }
        for &(id, u) in &lm.persist_uuids {
            disk_uuid_to_id.insert(u, id);
        }
        for (idx, rt) in lm.mob_runtime.iter().enumerate() {
            disk_mob_order.insert(rt.id, idx);
            disk_mob_rt.insert(rt.id, rt);
        }
        for (idx, rt) in lm.item_runtime.iter().enumerate() {
            disk_item_order.insert(rt.id, idx);
            disk_item_rt.insert(rt.id, rt);
        }
        for &(id, ticks) in &lm.orb_runtime {
            disk_orb_rt.insert(id, ticks);
        }
        for &(id, cd) in &lm.portals_entities {
            let mut st = horizon_client::nether_portal::PortalState::default();
            st.cooldown = cd;
            disk_portals_entities.insert(id, st);
        }
        for &(id, v) in &lm.boat_velocities {
            disk_boat_velocities.insert(id, Vec3::new(v[0], v[1], v[2]));
        }
        for &(id, v) in &lm.cart_velocities {
            disk_cart_velocities.insert(id, Vec3::new(v[0], v[1], v[2]));
        }
    } else if dim == Dim::Overworld {
        disk_portals_entities = snap.portals_entities.clone();
    }

    let disk_tnts: &[DiskTntEntry] = level_meta.map_or(&[], |lm| lm.tnts.as_slice());
    let disk_falling: &[DiskFallingEntry] = level_meta.map_or(&[], |lm| lm.falling.as_slice());
    let disk_projectiles: &[DiskProjectileEntry] =
        level_meta.map_or(&[], |lm| lm.projectiles.as_slice());

    let saved_game_time = game.world.game_time;
    let saved_random = game.world.random.clone();
    let saved_next_entity = game.next_entity;
    let saved_loaded_entities = std::mem::take(&mut game.world.loaded_entities);
    let saved_mobs = std::mem::take(&mut game.mobs);
    let saved_dropped = std::mem::take(&mut game.dropped);
    let saved_orbs = std::mem::take(&mut game.orbs);
    let saved_projectiles = std::mem::take(&mut game.creatures.projectiles);
    let saved_boats = std::mem::take(&mut game.boats);
    let saved_carts = std::mem::take(&mut game.carts);
    let saved_tnts = std::mem::take(&mut game.tnts);
    let saved_falling = std::mem::take(&mut game.falling);
    let saved_paintings = std::mem::take(&mut game.paintings);
    let saved_item_frames = std::mem::take(&mut game.item_frames);
    let saved_armor_stands = std::mem::take(&mut game.armor_stands);
    let saved_cushions = std::mem::take(&mut game.cushions);
    let saved_others = std::mem::take(&mut game.others);
    let saved_crystals = std::mem::take(&mut game.crystals);
    let saved_dragon = game.dragon.extract();
    let saved_knot_ids = std::mem::take(&mut game.knot_ids);
    let saved_persist = std::mem::take(&mut game.persist);
    let saved_tridents = std::mem::take(&mut game.tridents);
    let saved_rockets = std::mem::take(&mut game.rockets);
    let saved_breath = std::mem::take(&mut game.breath_clouds);
    let saved_fangs = std::mem::take(&mut game.fangs.list);
    let saved_ominous = std::mem::take(&mut game.ominous_spawners);
    let saved_died = std::mem::take(&mut game.died);

    game.world.game_time = snap.game_time;
    let session_ceiling = session_entity_ceiling();
    let base_min = session_ceiling.max(saved_next_entity);
    let target_snap_next = snap.next_entity.saturating_add(id_stride);
    let mut used_det_ids: HashSet<u32> = HashSet::new();
    let mut overflow_tags: HashMap<(i32, i32), Vec<Tag>> = HashMap::new();
    let mut max_spawned = 0u32;

    for &(cx, cz) in chunk_keys {
        let tags = cp_save.load_entities(cx, cz);
        for tag in tags {
            let has_passengers = matches!(
                tag.get("Passengers"),
                Some(Tag::List(l)) if !l.is_empty()
            );
            let det_id = if !has_passengers {
                tag_uuid_i32(&tag)
                    .and_then(|u| disk_uuid_to_id.get(&u).copied())
                    .filter(|&oid| {
                        oid > 0
                            && oid <= snap.next_entity
                            && oid.checked_add(id_stride).is_some_and(|did| did > base_min)
                    })
                    .map(|oid| oid + id_stride)
                    .filter(|&did| used_det_ids.insert(did))
            } else {
                None
            };
            if let Some(did) = det_id {
                game.next_entity = did - 1;
                game.world.queue_entity_nbt((cx, cz), vec![tag]);
                game.spawn_loaded_entities();
                max_spawned = max_spawned.max(game.next_entity);
            } else {
                overflow_tags.entry((cx, cz)).or_default().push(tag);
            }
        }
    }

    let mut next_fresh = (*fresh_cursor)
        .max(target_snap_next)
        .max(base_min)
        .max(max_spawned);
    if !overflow_tags.is_empty() {
        game.next_entity = next_fresh;
        for (key, tags) in overflow_tags {
            if !tags.is_empty() {
                game.world.queue_entity_nbt(key, tags);
            }
        }
        game.spawn_loaded_entities();
        next_fresh = next_fresh.max(game.next_entity);
    }
    let mut orig_to_fresh: HashMap<u32, u32> = HashMap::new();
    let mut spawned_to_orig: HashMap<u32, u32> = HashMap::new();
    for (&spawned_id, uuid) in game.persist.uuids.iter() {
        if let Some(&orig_id) = disk_uuid_to_id.get(uuid) {
            orig_to_fresh.insert(orig_id, spawned_id);
            spawned_to_orig.insert(spawned_id, orig_id);
        }
    }

    for m in game.mobs.iter_mut() {
        let rt_id = spawned_to_orig.get(&m.id).copied().unwrap_or(m.id);
        if let Some(rt) = disk_mob_rt.get(&rt_id) {
            m.age = rt.age;
            m.invulnerable = rt.invulnerable;
            m.last_hurt = f32::from_bits(rt.last_hurt_bits);
            m.swell = rt.swell;
            m.previous_swell = rt.previous_swell;
            m.ambient_timer = rt.ambient_timer;
            if rt.rng_state != 0 || rt.rng_gaussian_bits.is_some() {
                m.random = horizon_core::random::EntityRandom::own(LegacyRandom::from((
                    rt.rng_state,
                    rt.rng_gaussian_bits.map(f64::from_bits),
                )));
            }
            m.extra.anger = rt.anger;
            m.extra.anger_end = rt.anger_end;
            m.extra.anger_stamp = rt.anger_stamp;
            m.extra.counter = rt.counter;
            m.extra.counter2 = rt.counter2;
            m.extra.anim_ticks = rt.anim_ticks;
            m.extra.egg_time = rt.egg_time;
            m.extra.flag = rt.flag;
            m.extra.flag2 = rt.flag2;
            m.extra.vector = [
                f64::from_bits(rt.vector_bits[0]),
                f64::from_bits(rt.vector_bits[1]),
                f64::from_bits(rt.vector_bits[2]),
            ];
            m.extra.ints = rt.ints;
            if let Some(extra) = &rt.extra {
                extra.apply_to_mob_with_orig(m, rt_id);
            }
            if rt.body_adopted {
                horizon_client::mobs::sulfur_cube::adopt_body(m);
            }
        }
    }
    if !disk_mob_order.is_empty() {
        let mut mobs_vec: Vec<Mob> = game.mobs.drain(..).collect();
        mobs_vec.sort_by_key(|m| {
            let rt_id = spawned_to_orig.get(&m.id).copied().unwrap_or(m.id);
            disk_mob_order.get(&rt_id).copied().unwrap_or(usize::MAX)
        });
        game.mobs.extend(mobs_vec);
    }
    for d in game.dropped.iter_mut() {
        let rt_id = spawned_to_orig.get(&d.id).copied().unwrap_or(d.id);
        if let Some(rt) = disk_item_rt.get(&rt_id) {
            d.ticks = rt.ticks;
            d.bob_offset = f32::from_bits(rt.bob_offset_bits);
            if rt.rng_state != 0 || rt.rng_gaussian_bits.is_some() {
                d.random = horizon_core::random::EntityRandom::own(LegacyRandom::from((
                    rt.rng_state,
                    rt.rng_gaussian_bits.map(f64::from_bits),
                )));
            }
            if let Some(extra) = &rt.extra {
                extra.apply_to_item(d);
            }
        }
    }
    if !disk_item_order.is_empty() {
        let mut drops_vec: Vec<ItemEntity> = game.dropped.drain(..).collect();
        drops_vec.sort_by_key(|d| {
            let rt_id = spawned_to_orig.get(&d.id).copied().unwrap_or(d.id);
            disk_item_order.get(&rt_id).copied().unwrap_or(usize::MAX)
        });
        game.dropped.extend(drops_vec);
    }
    for o in game.orbs.iter_mut() {
        let rt_id = spawned_to_orig.get(&o.id).copied().unwrap_or(o.id);
        if let Some(&ticks) = disk_orb_rt.get(&rt_id) {
            o.ticks = ticks;
        }
    }
    game.boats.for_each_mut(|b| {
        let rt_id = spawned_to_orig.get(&b.id).copied().unwrap_or(b.id);
        if let Some(&vel) = disk_boat_velocities.get(&rt_id) {
            b.velocity = vel;
        }
    });
    game.carts.for_each_mut(|c| {
        let rt_id = spawned_to_orig.get(&c.id).copied().unwrap_or(c.id);
        if let Some(&vel) = disk_cart_velocities.get(&rt_id) {
            c.velocity = vel;
        }
    });

    let vec3_dist_sq = |a: Vec3, b: Vec3| -> f64 {
        let dx = a.x - b.x;
        let dy = a.y - b.y;
        let dz = a.z - b.z;
        dx * dx + dy * dy + dz * dz
    };

    for tnt_val in disk_tnts {
        let tpos = Vec3::new(tnt_val.pos[0], tnt_val.pos[1], tnt_val.pos[2]);
        let tvel = Vec3::new(tnt_val.vel[0], tnt_val.vel[1], tnt_val.vel[2]);
        let existing_id = orig_to_fresh
            .get(&tnt_val.id)
            .copied()
            .filter(|nid| game.tnts.iter().any(|t| t.id == *nid))
            .or_else(|| {
                game.tnts
                    .iter()
                    .find(|t| t.fuse == tnt_val.fuse && vec3_dist_sq(t.position, tpos) < 1e-6)
                    .map(|t| t.id)
            });
        if let Some(id) = existing_id {
            orig_to_fresh.insert(tnt_val.id, id);
        } else {
            let fresh_id = tnt_val
                .id
                .checked_add(id_stride)
                .filter(|&did| {
                    did > base_min && did <= target_snap_next && used_det_ids.insert(did)
                })
                .unwrap_or_else(|| {
                    next_fresh = next_fresh.saturating_add(1);
                    next_fresh
                });
            orig_to_fresh.insert(tnt_val.id, fresh_id);
            game.tnts.push(horizon_gameplay::tnt::PrimedTnt {
                attachment_lifetime: Default::default(),
                id: fresh_id,
                position: tpos,
                previous: tpos,
                velocity: tvel,
                ticks: 0,
                fuse: tnt_val.fuse,
                power: tnt_val.power,
                no_gravity: tnt_val.no_gravity,
                on_ground: tnt_val.on_ground,
                support: Default::default(),
                fall_distance: tnt_val.fall_distance,
                rotation: tnt_val.rot,
                used_portal: false,
                join: Default::default(),
                stuck: Vec3::ZERO,
                in_water: false,
                owner: None,
                guest: None,
                primer: None,
                block_state: None,
                size_answer: None,
            });
        }
    }
    for fb in disk_falling {
        let fpos = Vec3::new(fb.pos[0], fb.pos[1], fb.pos[2]);
        let fvel = Vec3::new(fb.vel[0], fb.vel[1], fb.vel[2]);
        let fstate = BlockStateId(fb.state);
        let existing_id = orig_to_fresh
            .get(&fb.id)
            .copied()
            .filter(|nid| game.falling.iter().any(|f| f.id == *nid))
            .or_else(|| {
                game.falling
                    .iter()
                    .find(|f| {
                        f.state == fstate && f.age == fb.age && vec3_dist_sq(f.position, fpos) < 1e-6
                    })
                    .map(|f| f.id)
            });
        if let Some(id) = existing_id {
            orig_to_fresh.insert(fb.id, id);
        } else {
            let block_name = game
                .pack
                .assets
                .registry
                .state(fstate)
                .map(|s| s.name.as_str())
                .unwrap_or("minecraft:sand");
            let tag = Tag::compound([
                ("id", Tag::String("minecraft:falling_block".into())),
                (
                    "Pos",
                    Tag::List(vec![
                        Tag::Double(fpos.x.to_bits()),
                        Tag::Double(fpos.y.to_bits()),
                        Tag::Double(fpos.z.to_bits()),
                    ]),
                ),
                (
                    "Motion",
                    Tag::List(vec![
                        Tag::Double(fvel.x.to_bits()),
                        Tag::Double(fvel.y.to_bits()),
                        Tag::Double(fvel.z.to_bits()),
                    ]),
                ),
                ("Time", Tag::Int(fb.age)),
                (
                    "BlockState",
                    Tag::compound([("Name", Tag::String(block_name.into()))]),
                ),
                ("DropItem", Tag::Byte(i8::from(fb.drop_item))),
                ("NoGravity", Tag::Byte(i8::from(fb.no_gravity))),
                ("FallDistance", Tag::Float((fb.fall_distance as f32).to_bits())),
                ("OnGround", Tag::Byte(i8::from(fb.on_ground))),
            ]);
            let try_det = fb.id.checked_add(id_stride).filter(|&did| {
                did > base_min && did <= target_snap_next && used_det_ids.insert(did)
            });
            game.next_entity = try_det.map_or(next_fresh, |did| did - 1);
            game.load_falling(tag, None);
            if !game.falling.is_empty() {
                let last_idx = game.falling.len() - 1;
                let mut assigned = 0u32;
                game.falling.update(last_idx, |last| {
                    if let Some(did) = try_det.filter(|&did| last.id == did) {
                        assigned = did;
                    } else {
                        if last.id <= next_fresh {
                            next_fresh = next_fresh.saturating_add(1);
                            last.id = next_fresh;
                        } else {
                            next_fresh = last.id;
                        }
                        assigned = last.id;
                    }
                    last.rotation = fb.rot;
                });
                next_fresh = next_fresh.max(game.next_entity);
                if assigned != 0 {
                    orig_to_fresh.insert(fb.id, assigned);
                }
            }
        }
    }
    for pr in disk_projectiles {
        let ppos = Vec3::new(pr.pos[0], pr.pos[1], pr.pos[2]);
        let pvel = Vec3::new(pr.vel[0], pr.vel[1], pr.vel[2]);
        let existing_id = orig_to_fresh
            .get(&pr.id)
            .copied()
            .filter(|nid| game.creatures.projectiles.iter().any(|p| p.id == *nid))
            .or_else(|| {
                game.creatures
                    .projectiles
                    .iter()
                    .find(|p| {
                        p.kind.id() == pr.kind
                            && p.age == pr.age
                            && vec3_dist_sq(p.position, ppos) < 1e-6
                    })
                    .map(|p| p.id)
            });
        if let Some(id) = existing_id {
            orig_to_fresh.insert(pr.id, id);
        } else {
            let tag = Tag::compound([
                ("id", Tag::String((&pr.kind[..]).into())),
                (
                    "Pos",
                    Tag::List(vec![
                        Tag::Double(ppos.x.to_bits()),
                        Tag::Double(ppos.y.to_bits()),
                        Tag::Double(ppos.z.to_bits()),
                    ]),
                ),
                (
                    "Motion",
                    Tag::List(vec![
                        Tag::Double(pvel.x.to_bits()),
                        Tag::Double(pvel.y.to_bits()),
                        Tag::Double(pvel.z.to_bits()),
                    ]),
                ),
                (
                    "Rotation",
                    Tag::List(vec![
                        Tag::Float(pr.yaw.to_bits()),
                        Tag::Float(pr.pitch.to_bits()),
                    ]),
                ),
                ("Age", Tag::Int(pr.age as i32)),
                ("inGround", Tag::Byte(i8::from(pr.stuck))),
            ]);
            let try_det = pr.id.checked_add(id_stride).filter(|&did| {
                did > base_min && did <= target_snap_next && used_det_ids.insert(did)
            });
            game.next_entity = try_det.map_or(next_fresh, |did| did - 1);
            let _ = game.load_listed(&pr.kind, None, None, tag);
            if !game.creatures.projectiles.is_empty() {
                let last_idx = game.creatures.projectiles.len() - 1;
                let mut assigned = 0u32;
                game.creatures.projectiles.update(last_idx, |last| {
                    if let Some(did) = try_det.filter(|&did| last.id == did) {
                        assigned = did;
                    } else {
                        if last.id <= next_fresh {
                            next_fresh = next_fresh.saturating_add(1);
                            last.id = next_fresh;
                        } else {
                            next_fresh = last.id;
                        }
                        assigned = last.id;
                    }
                });
                next_fresh = next_fresh.max(game.next_entity);
                if assigned != 0 {
                    orig_to_fresh.insert(pr.id, assigned);
                }
            }
        }
    }

    let map_level_id = |id: u32| -> Option<u32> {
        orig_to_fresh
            .get(&id)
            .copied()
            .or_else(|| (id > session_ceiling).then_some(id))
    };
    let remapped_portals_entities: HashMap<u32, horizon_client::nether_portal::PortalState> =
        disk_portals_entities
            .into_iter()
            .filter_map(|(id, st)| map_level_id(id).map(|nid| (nid, st)))
            .collect();
    let remapped_last_hurt_by_player: HashMap<u32, super::super::combat::PlayerCredit> =
        disk_last_hurt_by_player
            .into_iter()
            .filter_map(|(id, cred)| map_level_id(id).map(|nid| (nid, cred)))
            .collect();
    let remapped_love_cause: HashMap<u32, Option<u32>> = disk_love_cause
        .into_iter()
        .filter_map(|(id, parent)| {
            map_level_id(id).map(|nid| (nid, parent.and_then(map_level_id)))
        })
        .collect();
    let remapped_disk_died: Option<HashSet<u32>> =
        has_disk_died.then(|| disk_died.into_iter().filter_map(map_level_id).collect());
    for m in game.mobs.iter_mut() {
        let rt_id = spawned_to_orig.get(&m.id).copied().unwrap_or(m.id);
        if let Some(rt) = disk_mob_rt.get(&rt_id)
            && let Some(extra) = &rt.extra
        {
            extra.apply_id_refs(m, &map_level_id);
            if let Some(ext) = &extra.ext
                && let Some(vb) = &ext.villager_brain
            {
                ext.apply_villager_brain(
                    m,
                    rt_id,
                    snap.game_time,
                    snap.day_time,
                    &map_level_id,
                    vb,
                );
            }
        }
    }
    *fresh_cursor = next_fresh;
    slot_orig_to_fresh.extend(orig_to_fresh);

    let registry = game.pack.assets.registry;
    let tridents = game
        .tridents
        .iter()
        .map(|t| {
            let uuid = game.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&t.id);
            TridentSnapshot {
                join: t.join,
                id: t.id,
                nbt: t.to_nbt(uuid, registry, raw),
                previous: t.previous,
                in_ground_time: t.in_ground_time,
                no_physics: t.no_physics,
                owner: t.owner,
                guest: t.guest,
            }
        })
        .collect();
    let rockets = game
        .rockets
        .iter()
        .map(|r| {
            let uuid = game.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&r.id);
            RocketSnapshot {
                id: r.id,
                nbt: r.to_nbt(uuid, None, raw),
                attached: r.attached,
                guest: r.guest,
                owner: r.owner,
                attached_to: r.attached_to,
            }
        })
        .collect();
    let breath_clouds = game
        .breath_clouds
        .iter()
        .map(|c| {
            let uuid = game.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&c.id);
            BreathSnapshot {
                id: c.id,
                nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                at: c.at,
                motion: c.motion,
                radius: c.radius,
                age: c.age,
                duration: c.duration,
                from_dragon: c.from_dragon,
                potion_none: c.potion.is_none(),
                victims: c.victims.clone(),
            }
        })
        .collect();
    let ominous_spawners = game
        .ominous_spawners
        .iter()
        .map(|s| {
            (
                s.id,
                horizon_client::entity_nbt::ominous_item_spawner_to_nbt(
                    &s.item,
                    Vec3::new(s.position[0], s.position[1], s.position[2]),
                    s.spawn_item_after,
                    s.uuid,
                    s.raw.as_deref(),
                ),
            )
        })
        .collect();
    let fangs = std::mem::replace(&mut game.fangs.list, saved_fangs);

    let mobs = std::mem::replace(&mut game.mobs, saved_mobs);
    let dropped = std::mem::replace(&mut game.dropped, saved_dropped);
    let orbs = std::mem::replace(&mut game.orbs, saved_orbs);
    let projectiles = std::mem::replace(&mut game.creatures.projectiles, saved_projectiles);
    let boats = std::mem::replace(&mut game.boats, saved_boats);
    let carts = std::mem::replace(&mut game.carts, saved_carts);
    let tnts = std::mem::replace(&mut game.tnts, saved_tnts);
    let falling = std::mem::replace(&mut game.falling, saved_falling);
    let paintings = std::mem::replace(&mut game.paintings, saved_paintings);
    let item_frames = std::mem::replace(&mut game.item_frames, saved_item_frames);
    let armor_stands = std::mem::replace(&mut game.armor_stands, saved_armor_stands);
    let cushions = std::mem::replace(&mut game.cushions, saved_cushions);
    let others = std::mem::replace(&mut game.others, saved_others);
    let crystals = std::mem::replace(&mut game.crystals, saved_crystals);
    let dragon = game.dragon.extract().as_ref().map(DragonSnapshot::from_live);
    if let Some(d) = saved_dragon {
        game.dragon.replace(d);
    } else {
        game.dragon.discard();
    }
    let knot_ids = std::mem::replace(&mut game.knot_ids, saved_knot_ids);
    let persist_mem = std::mem::replace(&mut game.persist, saved_persist);
    let hydrated_died = std::mem::replace(&mut game.died, saved_died);
    let remapped_died: HashSet<u32> =
        remapped_disk_died.unwrap_or_else(|| hydrated_died.into_iter().collect());
    game.tridents = saved_tridents;
    game.rockets = saved_rockets;
    game.breath_clouds = saved_breath;
    game.ominous_spawners = saved_ominous;
    game.world.loaded_entities = saved_loaded_entities;
    game.world.game_time = saved_game_time;
    game.world.random = saved_random;
    game.next_entity = saved_next_entity;
    let _ = (next_fresh, dim);

    HydratedEntitiesResult {
        mobs,
        dropped,
        orbs,
        projectiles,
        boats,
        carts,
        tnts,
        falling,
        paintings,
        item_frames,
        armor_stands,
        cushions,
        others,
        crystals,
        dragon,
        tridents,
        rockets,
        breath_clouds,
        fangs,
        ominous_spawners,
        knot_ids,
        persist_uuids: (*persist_mem.uuids).clone(),
        persist_raw: persist_mem.raw,
        persist_passenger_slots: (*persist_mem.passenger_slots).clone(),
        portals_entities: remapped_portals_entities,
        last_hurt_by_player: remapped_last_hurt_by_player,
        love_cause: remapped_love_cause,
        died: remapped_died,
    }
}