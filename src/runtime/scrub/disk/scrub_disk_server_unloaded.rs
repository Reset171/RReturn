use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
    fangs::Fangs,
    persist::PassengerSlot,
};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::mob_disk_extra::DiskMobExtra;
use super::potions_ext::{potion_victims_from_disk, potion_victims_to_disk};
use super::scrub_disk_codec::*;
use super::scrub_disk_types::*;
use super::snapshots::*;
use super::types::UnloadedChunkEntities;
use horizon_client::{
    arrows::ArrowState,
    block_entity_anim::{Shulker, ShulkerStatus},
    blocks::BlockFacts,
    chunk::Chunk,
    containers::BlockEntity,
    entities::{ArmorStand, Cushion, ItemFrame, Painting},
    entity_nbt,
    falling_block::Damage as FallingDamage,
    mobs::Who,
    nether_portal::{PortalState, Process as PortalProcess},
    projectiles::{Projectile, ProjectileKind, thrown_type},
    save::{block_entity_encode, decode_block_entity_for_block},
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    random::{EntityRandom, LegacyRandom},
};
use horizon_gameplay::{
    boats::{Boat, Status as BoatStatus},
    minecarts::{CartKind, Minecart, CART_KEY_Y},
    tnt::PrimedTnt,
};
use horizon_world::registry::BlockStateId;
use std::collections::HashMap;
use std::sync::Arc;

use super::scrub_disk_server_entities::*;

pub fn entities_bundle_to_disk(game: &Game<'_>, e: &UnloadedChunkEntities) -> DiskEntitiesBundle {
    let reg = Some(game.pack.assets.registry);
    DiskEntitiesBundle {
        mobs: e
            .mobs
            .iter()
            .map(|m| mob_full_to_disk(m, e.persist_raw.get(&m.id), reg))
            .collect(),
        dropped: e.dropped.iter().map(item_entity_to_disk_server).collect(),
        orbs: e.orbs.iter().map(orb_to_disk_server).collect(),
        projectiles: e.projectiles.iter().map(projectile_to_disk_server).collect(),
        boats: e.boats.iter().map(boat_to_disk_server).collect(),
        carts: e.carts.iter().map(cart_to_disk_server).collect(),
        tnts: e.tnts.iter().map(tnt_to_disk_server).collect(),
        falling: e.falling.iter().map(falling_to_disk_server).collect(),
        paintings: e
            .paintings
            .iter()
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
            .collect(),
        item_frames: e
            .item_frames
            .iter()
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
            .collect(),
        armor_stands: e
            .armor_stands
            .iter()
            .map(|a| {
                (
                    a.id,
                    pack_tag_bytes(&entity_nbt::armor_stand_to_nbt(a, [0; 4], None)),
                    [a.position.x, a.position.y, a.position.z],
                    a.yaw,
                    a.pitch,
                )
            })
            .collect(),
        cushions: e
            .cushions
            .iter()
            .map(|c| {
                (
                    c.id,
                    [c.position.x, c.position.y, c.position.z],
                    c.pos,
                    c.yaw,
                    c.color,
                )
            })
            .collect(),
        others: e
            .others
            .iter()
            .map(|o| DiskOtherEntityEntry {
                id: o.id,
                kind: o.kind.clone(),
                pos: [o.position.x, o.position.y, o.position.z],
                yaw: o.yaw,
                pitch: o.pitch,
                raw_nbt: Some(pack_tag_bytes(&game.other_to_nbt(o, [0; 4]))),
            })
            .collect(),
        crystals: e
            .crystals
            .iter()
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
            .collect(),
        tridents: e
            .tridents
            .iter()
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
            .collect(),
        rockets: e
            .rockets
            .iter()
            .map(|r| {
                (
                    r.id,
                    pack_tag_bytes(&r.nbt),
                    r.attached,
                    r.guest,
                    who_to_bool(r.owner),
                    r.attached_to,
                )
            })
            .collect(),
        breath_clouds: e
            .breath_clouds
            .iter()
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
            .collect(),
        fangs: e
            .fangs
            .iter()
            .map(|fg| DiskFangsEntry {
                id: fg.id,
                pos: fg.pos,
                yaw: fg.yaw,
                warmup: fg.warmup,
                life: fg.life,
                owner: fg.owner,
                owner_uuid: fg.owner_uuid,
                started: fg.started,
                velocity: fg.velocity.map(|v| [v.x, v.y, v.z]),
            })
            .collect(),
        ominous_spawners: e
            .ominous_spawners
            .iter()
            .map(|(id, tag)| (*id, pack_tag_bytes(tag)))
            .collect(),
        persist_uuids: e.persist_uuids.iter().map(|(&id, &u)| (id, u)).collect(),
        persist_raw: e
            .persist_raw
            .iter()
            .map(|(&id, t)| (id, pack_tag_bytes(t)))
            .collect(),
        persist_passenger_slots: encode_passenger_slots(&e.persist_passenger_slots),
    }
}

pub fn disk_to_unloaded_entities(game: &Game<'_>, d: &DiskEntitiesBundle) -> UnloadedChunkEntities {
    let _ = game.res.mob_types();
    UnloadedChunkEntities {
        mobs: d
            .mobs
            .iter()
            .filter_map(|m| disk_full_to_mob(m, game, false))
            .collect(),
        dropped: d
            .dropped
            .iter()
            .filter_map(|(id, nbt, rt)| disk_server_to_item_entity(*id, nbt, rt))
            .collect(),
        orbs: d
            .orbs
            .iter()
            .filter_map(|(id, nbt, ticks)| disk_server_to_orb(*id, nbt, *ticks))
            .collect(),
        projectiles: d
            .projectiles
            .iter()
            .filter_map(disk_server_to_projectile)
            .collect(),
        boats: d.boats.iter().map(disk_server_to_boat).collect(),
        carts: d.carts.iter().filter_map(disk_server_to_cart).collect(),
        tnts: d.tnts.iter().map(disk_server_to_tnt).collect(),
        falling: d.falling.iter().map(disk_server_to_falling).collect(),
        paintings: d
            .paintings
            .iter()
            .map(|(id, _, pos, facing, var, w, h, ci)| Painting {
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
            .collect(),
        item_frames: d
            .item_frames
            .iter()
            .map(|(id, pos, facing, glow, it, rot, dc)| ItemFrame {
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
                random: EntityRandom::own(LegacyRandom::from((0, None))),
                size_answer: None,
            })
            .collect(),
        armor_stands: d
            .armor_stands
            .iter()
            .filter_map(|(id, nbt, _, _, _)| {
                let tag = unpack_tag_bytes(nbt)?;
                entity_nbt::armor_stand_from_nbt(&tag, *id)
            })
            .collect(),
        cushions: d
            .cushions
            .iter()
            .map(|&(id, pos_v, bp, yaw, color)| Cushion {
                attachment_lifetime: Default::default(),
                join: Default::default(),
                id,
                position: Vec3::new(pos_v[0], pos_v[1], pos_v[2]),
                pos: bp,
                yaw,
                color,
                check_interval: 0,
                custom_name: None,
                size_answer: None,
            })
            .collect(),
        others: d
            .others
            .iter()
            .filter_map(|o| {
                let mut tag = o.raw_nbt.as_deref().and_then(unpack_tag_bytes)?;
                Game::other_from_nbt(&mut tag, o.id, &o.kind)
            })
            .collect(),
        crystals: d
            .crystals
            .iter()
            .map(|c| Crystal {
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
            .collect(),
        tridents: d
            .tridents
            .iter()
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
            .collect(),
        rockets: d
            .rockets
            .iter()
            .filter_map(|(id, nbt, att, gu, ow, at)| {
                Some(RocketSnapshot {
                    id: *id,
                    nbt: unpack_tag_bytes(nbt)?,
                    attached: *att,
                    guest: *gu,
                    owner: bool_to_who(*ow),
                    attached_to: *at,
                })
            })
            .collect(),
        breath_clouds: d
            .breath_clouds
            .iter()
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
            .collect(),
        fangs: d
            .fangs
            .iter()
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
            .collect(),
        ominous_spawners: d
            .ominous_spawners
            .iter()
            .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
            .collect(),
        persist_uuids: d.persist_uuids.iter().copied().collect(),
        persist_raw: d
            .persist_raw
            .iter()
            .filter_map(|(id, bytes)| unpack_tag_bytes(bytes).map(|t| (*id, t)))
            .collect(),
        persist_passenger_slots: decode_passenger_slots(&d.persist_passenger_slots),
    }
}
