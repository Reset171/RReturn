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

pub fn who_to_bool(who: Option<Who>) -> Option<(bool, u32)> {
    who.map(|w| match w {
        Who::Player => (false, 0),
        Who::Mob(id) => (true, id),
    })
}

pub fn bool_to_who(val: Option<(bool, u32)>) -> Option<Who> {
    val.map(|(is_mob, id)| if is_mob { Who::Mob(id) } else { Who::Player })
}

pub fn who_to_u8(who: Option<Who>) -> Option<(u8, u32)> {
    who.map(|w| match w {
        Who::Player => (0, 0),
        Who::Mob(id) => (1, id),
    })
}

pub fn u8_to_who(val: Option<(u8, u32)>) -> Option<Who> {
    val.map(|(k, id)| if k == 0 { Who::Player } else { Who::Mob(id) })
}

pub fn shulker_status_to_u8(s: ShulkerStatus) -> u8 {
    match s {
        ShulkerStatus::Closed => 0,
        ShulkerStatus::Opening => 1,
        ShulkerStatus::Opened => 2,
        ShulkerStatus::Closing => 3,
    }
}

pub fn u8_to_shulker_status(v: u8) -> ShulkerStatus {
    match v {
        1 => ShulkerStatus::Opening,
        2 => ShulkerStatus::Opened,
        3 => ShulkerStatus::Closing,
        _ => ShulkerStatus::Closed,
    }
}

pub fn portal_to_disk(st: PortalState) -> (i32, Option<([i32; 3], i32, bool)>) {
    (
        st.cooldown,
        st.process
            .map(|p| ([p.entry.x, p.entry.y, p.entry.z], p.time, p.inside)),
    )
}

pub fn disk_to_portal(d: (i32, Option<([i32; 3], i32, bool)>)) -> PortalState {
    PortalState {
        cooldown: d.0,
        process: d.1.map(|(pos, time, inside)| PortalProcess {
            entry: BlockPos::new(pos[0], pos[1], pos[2]),
            time,
            inside,
        }),
    }
}

fn boat_status_to_u8(s: BoatStatus) -> u8 {
    match s {
        BoatStatus::InWater => 0,
        BoatStatus::UnderWater => 1,
        BoatStatus::UnderFlowingWater => 2,
        BoatStatus::OnLand => 3,
        BoatStatus::InAir => 4,
    }
}

fn u8_to_boat_status(v: u8) -> BoatStatus {
    match v {
        0 => BoatStatus::InWater,
        1 => BoatStatus::UnderWater,
        2 => BoatStatus::UnderFlowingWater,
        3 => BoatStatus::OnLand,
        _ => BoatStatus::InAir,
    }
}

pub fn block_name_at(
    pos: (i32, i32, i32),
    chunks: &HashMap<(i32, i32), &Chunk>,
    facts: &BlockFacts,
) -> String {
    if pos.1 == CART_KEY_Y {
        return "minecraft:chest".to_owned();
    }
    chunks
        .get(&(pos.0 >> 4, pos.2 >> 4))
        .map(|c| {
            facts
                .get(c.block(pos.0 & 15, pos.1, pos.2 & 15))
                .name
                .as_ref()
                .to_owned()
        })
        .unwrap_or_else(|| "minecraft:stone".to_owned())
}

pub fn encode_be_for_disk(
    pos: (i32, i32, i32),
    be: &BlockEntity,
    bname: &str,
) -> ([i32; 3], String, Vec<u8>) {
    let resolved = if pos.1 == CART_KEY_Y && matches!(be, BlockEntity::Chest(_)) {
        "minecraft:chest"
    } else {
        bname
    };
    let tag = block_entity_encode::encode(pos, be, resolved);
    ([pos.0, pos.1, pos.2], resolved.to_owned(), pack_tag_bytes(&tag))
}

pub fn decode_be_from_disk(bname: &str, bytes: &[u8]) -> Option<((i32, i32, i32), BlockEntity)> {
    let tag = unpack_tag_bytes(bytes)?;
    decode_block_entity_for_block(&tag, bname)
        .or_else(|| horizon_client::save::decode_block_entity(&tag))
}

pub fn boat_to_disk_server(b: &Boat) -> DiskBoatServer {
    DiskBoatServer {
        id: b.id,
        wood: b.wood.as_ref().to_owned(),
        pos: [b.position.x, b.position.y, b.position.z],
        previous: [b.previous.x, b.previous.y, b.previous.z],
        vel: [b.velocity.x, b.velocity.y, b.velocity.z],
        yaw: b.yaw,
        previous_yaw: b.previous_yaw,
        pitch: b.pitch,
        delta_rotation: b.delta_rotation,
        status: boat_status_to_u8(b.status),
        old_status: boat_status_to_u8(b.old_status),
        status_known: b.status_known,
        water_level: b.water_level,
        land_friction: b.land_friction,
        out_of_control: b.out_of_control,
        bubble_time: b.bubble_time,
        above_bubble_column: b.above_bubble_column,
        bubble_down: b.bubble_down,
        eject_riders: b.eject_riders,
        tick_count: b.tick_count,
        bubble_multiplier: b.bubble_multiplier,
        bubble_angle: b.bubble_angle,
        bubble_angle_old: b.bubble_angle_old,
        hurt_time: b.hurt_time,
        hurt_dir: b.hurt_dir,
        damage: b.damage,
        fire_ticks: b.fire_ticks,
        ticks_frozen: b.ticks_frozen,
        no_gravity: b.no_gravity,
        paddles: b.paddles,
        paddling: b.paddling,
        paddle_controller: b.paddle_controller,
        input: b.input,
        on_ground: b.on_ground,
        fall_distance: b.fall_distance,
        stuck: [b.stuck.x, b.stuck.y, b.stuck.z],
        chest: b.chest,
        items: items_to_raw_nbt(&b.items),
        age: b.age,
    }
}

pub fn disk_server_to_boat(d: &DiskBoatServer) -> Boat {
    let mut b = Boat::new(
        d.id,
        Arc::from(d.wood.as_str()),
        Vec3::new(d.pos[0], d.pos[1], d.pos[2]),
        d.yaw,
    );
    b.previous = Vec3::new(d.previous[0], d.previous[1], d.previous[2]);
    b.velocity = Vec3::new(d.vel[0], d.vel[1], d.vel[2]);
    b.previous_yaw = d.previous_yaw;
    b.pitch = d.pitch;
    b.delta_rotation = d.delta_rotation;
    b.status = u8_to_boat_status(d.status);
    b.old_status = u8_to_boat_status(d.old_status);
    b.status_known = d.status_known;
    b.water_level = d.water_level;
    b.land_friction = d.land_friction;
    b.out_of_control = d.out_of_control;
    b.bubble_time = d.bubble_time;
    b.above_bubble_column = d.above_bubble_column;
    b.bubble_down = d.bubble_down;
    b.eject_riders = d.eject_riders;
    b.tick_count = d.tick_count;
    b.bubble_multiplier = d.bubble_multiplier;
    b.bubble_angle = d.bubble_angle;
    b.bubble_angle_old = d.bubble_angle_old;
    b.hurt_time = d.hurt_time;
    b.hurt_dir = d.hurt_dir;
    b.damage = d.damage;
    b.fire_ticks = d.fire_ticks;
    b.ticks_frozen = d.ticks_frozen;
    b.no_gravity = d.no_gravity;
    b.paddles = d.paddles;
    b.paddling = d.paddling;
    b.paddle_controller = d.paddle_controller;
    b.input = d.input;
    b.on_ground = d.on_ground;
    b.fall_distance = d.fall_distance;
    b.stuck = Vec3::new(d.stuck[0], d.stuck[1], d.stuck[2]);
    b.chest = d.chest;
    b.items = items_from_raw_nbt(&d.items);
    b.age = d.age;
    b
}

pub fn cart_to_disk_server(c: &Minecart) -> DiskCartServer {
    let tag = c.to_nbt([0; 4], None);
    DiskCartServer {
        id: c.id,
        kind: c.kind.id().to_owned(),
        nbt: pack_tag_bytes(&tag),
        pos: [c.position.x, c.position.y, c.position.z],
        previous: [c.previous.x, c.previous.y, c.previous.z],
        vel: [c.velocity.x, c.velocity.y, c.velocity.z],
        yaw: c.yaw,
        pitch: c.pitch,
        on_ground: c.on_ground,
        no_gravity: c.no_gravity,
        fall_distance: c.fall_distance,
    }
}

pub fn disk_server_to_cart(d: &DiskCartServer) -> Option<Minecart> {
    let kind = CartKind::from_id(&d.kind)?;
    let tag = unpack_tag_bytes(&d.nbt)?;
    let mut c = Minecart::from_nbt(&tag, d.id, kind)?;
    c.id = d.id;
    c.position = Vec3::new(d.pos[0], d.pos[1], d.pos[2]);
    c.previous = Vec3::new(d.previous[0], d.previous[1], d.previous[2]);
    c.velocity = Vec3::new(d.vel[0], d.vel[1], d.vel[2]);
    c.yaw = d.yaw;
    c.pitch = d.pitch;
    c.on_ground = d.on_ground;
    c.no_gravity = d.no_gravity;
    c.fall_distance = d.fall_distance;
    Some(c)
}

pub fn tnt_to_disk_server(t: &PrimedTnt) -> DiskTntServer {
    DiskTntServer {
        id: t.id,
        rot: t.rotation,
        pos: [t.position.x, t.position.y, t.position.z],
        previous: [t.previous.x, t.previous.y, t.previous.z],
        vel: [t.velocity.x, t.velocity.y, t.velocity.z],
        ticks: t.ticks,
        fuse: t.fuse,
        on_ground: t.on_ground,
        fall_distance: t.fall_distance,
        stuck: [t.stuck.x, t.stuck.y, t.stuck.z],
        in_water: t.in_water,
        no_gravity: t.no_gravity,
        power: t.power,
        used_portal: t.used_portal,
        block_state: t.block_state.map(|s| s.0),
        owner: who_to_bool(t.owner),
        guest: t.guest,
        primer: t.primer,
    }
}

pub fn disk_server_to_tnt(d: &DiskTntServer) -> PrimedTnt {
    PrimedTnt {
        attachment_lifetime: Default::default(),
        rotation: d.rot,
        join: Default::default(),
        id: d.id,
        position: Vec3::new(d.pos[0], d.pos[1], d.pos[2]),
        previous: Vec3::new(d.previous[0], d.previous[1], d.previous[2]),
        velocity: Vec3::new(d.vel[0], d.vel[1], d.vel[2]),
        ticks: d.ticks,
        fuse: d.fuse,
        on_ground: d.on_ground,
        support: Default::default(),
        fall_distance: d.fall_distance,
        stuck: Vec3::new(d.stuck[0], d.stuck[1], d.stuck[2]),
        in_water: d.in_water,
        owner: bool_to_who(d.owner),
        guest: d.guest,
        primer: d.primer,
        no_gravity: d.no_gravity,
        power: d.power,
        used_portal: d.used_portal,
        block_state: d.block_state.map(BlockStateId),
        size_answer: None,
    }
}

pub fn falling_to_disk_server(f: &FallingBlock) -> DiskFallingServer {
    DiskFallingServer {
        id: f.id,
        rot: f.rotation,
        state: f.state.0,
        start_pos: [f.start_pos.x, f.start_pos.y, f.start_pos.z],
        pos: [f.position.x, f.position.y, f.position.z],
        previous: [f.previous.x, f.previous.y, f.previous.z],
        vel: [f.velocity.x, f.velocity.y, f.velocity.z],
        age: f.age,
        no_gravity: f.no_gravity,
        drop_item: f.drop_item,
        fall_distance: f.fall_distance,
        touched_water: f.touched_water,
        stuck: [f.stuck.x, f.stuck.y, f.stuck.z],
        hurt_entities: f.damage.hurt_entities,
        cancel_drop: f.damage.cancel_drop,
        damage_per_dist: f.damage.per_distance,
        damage_max: f.damage.max,
        on_ground: f.on_ground,
        portal: portal_to_disk(f.portal),
        saved: f.saved.as_ref().map(|b| (b.0, pack_tag_bytes(&b.1))),
    }
}

pub fn disk_server_to_falling(d: &DiskFallingServer) -> FallingBlock {
    FallingBlock {
        attachment_lifetime: Default::default(),
        rotation: d.rot,
        join: Default::default(),
        id: d.id,
        state: BlockStateId(d.state),
        start_pos: BlockPos::new(d.start_pos[0], d.start_pos[1], d.start_pos[2]),
        position: Vec3::new(d.pos[0], d.pos[1], d.pos[2]),
        previous: Vec3::new(d.previous[0], d.previous[1], d.previous[2]),
        velocity: Vec3::new(d.vel[0], d.vel[1], d.vel[2]),
        age: d.age,
        no_gravity: d.no_gravity,
        portal: disk_to_portal(d.portal),
        drop_item: d.drop_item,
        fall_distance: d.fall_distance,
        touched_water: d.touched_water,
        on_ground: d.on_ground,
        support: Default::default(),
        stuck: Vec3::new(d.stuck[0], d.stuck[1], d.stuck[2]),
        damage: FallingDamage {
            hurt_entities: d.hurt_entities,
            cancel_drop: d.cancel_drop,
            per_distance: d.damage_per_dist,
            max: d.damage_max,
        },
        saved: d
            .saved
            .as_ref()
            .and_then(|(u, bytes)| unpack_tag_bytes(bytes).map(|t| Box::new((*u, t)))),
        size_answer: None,
    }
}

pub fn projectile_to_disk_server(p: &Projectile) -> DiskProjectileServer {
    let bullet_target = match &p.kind {
        ProjectileKind::ShulkerBullet { target, .. } => who_to_bool(*target),
        _ => None,
    };
    let (kind_tag, tag_opt) = match &p.kind {
        ProjectileKind::Arrow { .. } => (0u8, entity_nbt::arrow_to_nbt(p, [0; 4], p.owner_uuid, None, None)),
        ProjectileKind::Trident { critical } => (
            1u8,
            Some(Tag::compound([
                (
                    "item",
                    horizon_client::save::item_to_nbt(
                        &p.arrow
                            .as_ref()
                            .map(|a| a.pickup_item.clone())
                            .unwrap_or_else(|| horizon_client::items::ItemStack::new("minecraft:trident", 1)),
                    ),
                ),
                ("crit", Tag::Byte(i8::from(*critical))),
            ])),
        ),
        ProjectileKind::LlamaSpit | ProjectileKind::ShulkerBullet { .. } => {
            (2u8, entity_nbt::spit_or_bullet_to_nbt(p, [0; 4], p.owner_uuid, None, None))
        }
        ProjectileKind::SmallFireball
        | ProjectileKind::LargeFireball { .. }
        | ProjectileKind::DragonFireball
        | ProjectileKind::WindCharge
        | ProjectileKind::BreezeWindCharge
        | ProjectileKind::WitherSkull { .. } => {
            (3u8, entity_nbt::fireball_to_nbt(p, [0; 4], p.owner_uuid, None))
        }
        ProjectileKind::Snowball
        | ProjectileKind::IceBall
        | ProjectileKind::Egg
        | ProjectileKind::EnderPearl
        | ProjectileKind::Potion(..)
        | ProjectileKind::ExperienceBottle
        | ProjectileKind::Thrown(_) => {
            (4u8, entity_nbt::throwable_to_nbt(p, [0; 4], p.owner_uuid, None))
        }
    };
    let nbt = tag_opt.map(|t| pack_tag_bytes(&t)).unwrap_or_default();
    DiskProjectileServer {
        id: p.id,
        kind_tag,
        kind_id: p.kind.id().to_owned(),
        nbt,
        pos: [p.position.x, p.position.y, p.position.z],
        previous: [p.previous.x, p.previous.y, p.previous.z],
        vel: [p.velocity.x, p.velocity.y, p.velocity.z],
        yaw: p.yaw,
        pitch: p.pitch,
        previous_yaw: p.previous_yaw,
        previous_pitch: p.previous_pitch,
        age: p.age,
        stuck: p.stuck,
        stuck_speed: [p.stuck_speed.x, p.stuck_speed.y, p.stuck_speed.z],
        left_owner: p.left_owner,
        has_been_shot: p.has_been_shot,
        acceleration: p.acceleration,
        owner: who_to_bool(p.owner),
        owner_vehicle: p.owner_vehicle,
        owner_uuid: p.owner_uuid,
        guest: p.guest,
        bonus_damage: p.bonus.damage,
        bonus_punch: p.bonus.punch,
        bonus_pierce: p.bonus.pierce,
        no_deflect_ticks: p.no_deflect_ticks,
        ender_pearl_ticket_timer: p.ender_pearl_ticket_timer,
        in_block_state_id: p.arrow.as_ref().and_then(|a| a.last_state.map(|s| s.0)),
        bullet_target,
    }
}

pub fn disk_server_to_projectile(d: &DiskProjectileServer) -> Option<Projectile> {
    let owner = bool_to_who(d.owner);
    let pos = Vec3::new(d.pos[0], d.pos[1], d.pos[2]);
    let mut p = match d.kind_tag {
        0 => {
            let tag = unpack_tag_bytes(&d.nbt)?;
            let (pr, _) = entity_nbt::arrow_from_nbt(&tag, None, super::super::dispenser::tipped_effect)?;
            pr
        }
        1 => {
            let tag = unpack_tag_bytes(&d.nbt);
            let critical = tag
                .as_ref()
                .and_then(|t| t.get("crit"))
                .and_then(|c| match c {
                    Tag::Byte(b) => Some(*b != 0),
                    _ => None,
                })
                .unwrap_or(false);
            let mut pr = Projectile::new(ProjectileKind::Trident { critical }, pos, owner);
            if let Some(a) = pr.arrow.as_mut()
                && let Some(item_tag) = tag.as_ref().and_then(|t| t.get("item").or(Some(t)))
                && let Some(it) = horizon_client::save::item_from_nbt(item_tag)
            {
                a.pickup_item = it;
            }
            pr
        }
        2 => {
            let tag = unpack_tag_bytes(&d.nbt)?;
            let target = bool_to_who(d.bullet_target);
            entity_nbt::spit_or_bullet_from_nbt(&tag, None, target)?
        }
        3 => {
            let tag = unpack_tag_bytes(&d.nbt)?;
            entity_nbt::fireball_from_nbt(&tag, None)?
        }
        _ => {
            if let Some(tag) = unpack_tag_bytes(&d.nbt)
                && let Some(pr) = entity_nbt::throwable_from_nbt(&tag, None)
            {
                pr
            } else if let Some(tt) = thrown_type(&d.kind_id) {
                Projectile::new(ProjectileKind::Thrown(tt), pos, owner)
            } else {
                return None;
            }
        }
    };
    p.id = d.id;
    p.owner = owner;
    p.owner_vehicle = d.owner_vehicle;
    p.owner_uuid = d.owner_uuid;
    p.guest = d.guest;
    p.position = pos;
    p.previous = Vec3::new(d.previous[0], d.previous[1], d.previous[2]);
    p.velocity = Vec3::new(d.vel[0], d.vel[1], d.vel[2]);
    p.yaw = d.yaw;
    p.pitch = d.pitch;
    p.previous_yaw = d.previous_yaw;
    p.previous_pitch = d.previous_pitch;
    p.age = d.age;
    p.stuck = d.stuck;
    p.stuck_speed = Vec3::new(d.stuck_speed[0], d.stuck_speed[1], d.stuck_speed[2]);
    p.left_owner = d.left_owner;
    p.has_been_shot = d.has_been_shot;
    p.acceleration = d.acceleration;
    p.bonus.damage = d.bonus_damage;
    p.bonus.punch = d.bonus_punch;
    p.bonus.pierce = d.bonus_pierce;
    p.no_deflect_ticks = d.no_deflect_ticks;
    p.ender_pearl_ticket_timer = d.ender_pearl_ticket_timer;
    if let Some(a) = p.arrow.as_mut() {
        a.last_state = d.in_block_state_id.map(BlockStateId);
    }
    Some(p)
}

pub fn item_entity_to_disk_server(d: &ItemEntity) -> (u32, Vec<u8>, DiskItemRtEntry) {
    let tag = entity_nbt::item_entity_to_nbt(d, [0; 4], None);
    let rt = DiskItemRtEntry {
        id: d.id,
        ticks: d.ticks,
        bob_offset_bits: d.bob_offset.to_bits(),
        rng_state: d.random.state(),
        rng_gaussian_bits: d.random.cached_gaussian().map(f64::to_bits),
        extra: Some(DiskItemExtra::from_item(d)),
    };
    (d.id, pack_tag_bytes(&tag), rt)
}

pub fn disk_server_to_item_entity(id: u32, nbt: &[u8], rt: &DiskItemRtEntry) -> Option<ItemEntity> {
    let tag = unpack_tag_bytes(nbt)?;
    let mut item = entity_nbt::item_entity_from_nbt(&tag, id, f32::from_bits(rt.bob_offset_bits))?;
    item.id = id;
    item.ticks = rt.ticks;
    if rt.rng_state != 0 || rt.rng_gaussian_bits.is_some() {
        item.random = EntityRandom::own(LegacyRandom::from((
            rt.rng_state,
            rt.rng_gaussian_bits.map(f64::from_bits),
        )));
    }
    if let Some(extra) = &rt.extra {
        extra.apply_to_item(&mut item);
    }
    Some(item)
}

pub fn orb_to_disk_server(o: &ExperienceOrb) -> (u32, Vec<u8>, u32) {
    let tag = entity_nbt::orb_to_nbt(o, [0; 4]);
    (o.id, pack_tag_bytes(&tag), o.ticks)
}

pub fn disk_server_to_orb(id: u32, nbt: &[u8], ticks: u32) -> Option<ExperienceOrb> {
    let tag = unpack_tag_bytes(nbt)?;
    let mut orbs = entity_nbt::orbs_from_nbt(&tag);
    let mut o = orbs.pop()?;
    o.id = id;
    o.ticks = ticks;
    Some(o)
}

pub fn encode_passenger_slots(
    slots: &HashMap<u32, Vec<PassengerSlot>>,
) -> Vec<(u32, Vec<(bool, u32, Option<Vec<u8>>)>)> {
    slots
        .iter()
        .map(|(&vid, list)| {
            let enc = list
                .iter()
                .map(|s| match s {
                    PassengerSlot::Live(pid) => (true, *pid, None),
                    PassengerSlot::Saved(tag) => (false, 0, Some(pack_tag_bytes(tag))),
                })
                .collect();
            (vid, enc)
        })
        .collect()
}

pub fn decode_passenger_slots(
    raw: &[(u32, Vec<(bool, u32, Option<Vec<u8>>)>)],
) -> HashMap<u32, Vec<PassengerSlot>> {
    raw.iter()
        .map(|(vid, list)| {
            let dec = list
                .iter()
                .filter_map(|(is_live, pid, bytes)| {
                    if *is_live {
                        Some(PassengerSlot::Live(*pid))
                    } else {
                        bytes
                            .as_deref()
                            .and_then(unpack_tag_bytes)
                            .map(PassengerSlot::Saved)
                    }
                })
                .collect();
            (*vid, dec)
        })
        .collect()
}

