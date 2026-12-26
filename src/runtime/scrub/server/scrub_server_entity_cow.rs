use super::super::{ExperienceOrb, ItemEntity};
use super::scrub_server_cow::empty_carts;
use super::scrub_server_types::CowLevelPrev;
use horizon_client::{
    entities::{ArmorStand, Cushion, ItemFrame, Painting},
    join_seq::JoinList,
};
use horizon_gameplay::minecarts::Minecart;
use std::sync::Arc;

#[inline]
fn f32_eq(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

#[inline]
fn f64_eq(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

#[inline]
fn vec3_eq(a: horizon_core::geometry::Vec3, b: horizon_core::geometry::Vec3) -> bool {
    f64_eq(a.x, b.x) && f64_eq(a.y, b.y) && f64_eq(a.z, b.z)
}

#[inline]
fn rng_eq(
    a: &horizon_core::random::EntityRandom,
    b: &horizon_core::random::EntityRandom,
) -> bool {
    a.state() == b.state()
        && a.cached_gaussian().map(f64::to_bits) == b.cached_gaussian().map(f64::to_bits)
}

fn item_matches_with_delta(base: &ItemEntity, live: &ItemEntity, delta: u32) -> bool {
    let want_age = base.age.checked_add(delta as i32);
    let want_ticks = base.ticks.checked_add(delta);
    want_age == Some(live.age)
        && want_ticks == Some(live.ticks)
        && base.id == live.id
        && base.join == live.join
        && base.section_order == live.section_order
        && f32_eq(base.rotation[0], live.rotation[0])
        && f32_eq(base.rotation[1], live.rotation[1])
        && base.health == live.health
        && base.fire_ticks == live.fire_ticks
        && base.pickup_delay == live.pickup_delay
        && f32_eq(base.bob_offset, live.bob_offset)
        && base.needs_sync == live.needs_sync
        && base.thrower == live.thrower
        && base.target == live.target
        && vec3_eq(base.position, live.position)
        && vec3_eq(base.previous, live.previous)
        && vec3_eq(base.velocity, live.velocity)
        && base.on_ground == live.on_ground
        && base.support == live.support
        && f64_eq(base.fall_distance, live.fall_distance)
        && vec3_eq(base.stuck, live.stuck)
        && base.was_touching_water == live.was_touching_water
        && base.no_gravity == live.no_gravity
        && base.vertical_collision == live.vertical_collision
        && base.horizontal_collision == live.horizontal_collision
        && base.size_answer == live.size_answer
        && rng_eq(&base.random, &live.random)
        && base.stack == live.stack
}

fn orb_matches_with_delta(base: &ExperienceOrb, live: &ExperienceOrb, delta: u32) -> bool {
    let want_age = base.age.checked_add(delta as i32);
    let want_ticks = base.ticks.checked_add(delta);
    want_age == Some(live.age)
        && want_ticks == Some(live.ticks)
        && base.id == live.id
        && base.join == live.join
        && base.section_order == live.section_order
        && f32_eq(base.rotation[0], live.rotation[0])
        && f32_eq(base.rotation[1], live.rotation[1])
        && vec3_eq(base.position, live.position)
        && vec3_eq(base.previous, live.previous)
        && vec3_eq(base.velocity, live.velocity)
        && base.value == live.value
        && base.on_ground == live.on_ground
        && base.support == live.support
        && base.count == live.count
        && base.health == live.health
        && base.air == live.air
        && base.fire_ticks == live.fire_ticks
        && base.following == live.following
        && base.first_tick == live.first_tick
        && f64_eq(base.fall_distance, live.fall_distance)
        && base.no_gravity == live.no_gravity
        && base.size_answer == live.size_answer
}

fn cart_matches_with_delta(
    base: &Minecart,
    live: &Minecart,
    tick_delta: i32,
    expected_last_tick: Option<Option<u64>>,
) -> bool {
    if base.spawner.is_some()
        || live.spawner.is_some()
        || !base.lerp_steps.is_empty()
        || !live.lerp_steps.is_empty()
        || !base.rider_falls.is_empty()
        || !live.rider_falls.is_empty()
        || base.near_carts.is_some()
        || live.near_carts.is_some()
        || base.ignition.is_some()
        || live.ignition.is_some()
        || base.command_due
        || live.command_due
        || !base.command.command.is_empty()
        || !live.command.command.is_empty()
    {
        return false;
    }
    if base.tick_count.checked_add(tick_delta) != Some(live.tick_count) {
        return false;
    }
    if let Some(want_lt) = expected_last_tick
        && live.last_tick != want_lt
    {
        return false;
    }
    base.id == live.id
        && base.join == live.join
        && base.kind == live.kind
        && vec3_eq(base.position, live.position)
        && vec3_eq(base.previous, live.previous)
        && vec3_eq(base.velocity, live.velocity)
        && f32_eq(base.yaw, live.yaw)
        && f32_eq(base.previous_yaw, live.previous_yaw)
        && f32_eq(base.pitch, live.pitch)
        && f32_eq(base.previous_pitch, live.previous_pitch)
        && f32_eq(base.rotation_offset, live.rotation_offset)
        && f32_eq(base.player_rotation_offset, live.player_rotation_offset)
        && f32_eq(base.passenger_yaw_delta, live.passenger_yaw_delta)
        && base.flipped == live.flipped
        && base.on_rails == live.on_rails
        && base.on_ground == live.on_ground
        && base.support == live.support
        && base.horizontal_collision == live.horizontal_collision
        && f64_eq(base.fall_distance, live.fall_distance)
        && base.fall_blast.map(f64::to_bits) == live.fall_blast.map(f64::to_bits)
        && vec3_eq(base.stuck, live.stuck)
        && base.hurt_time == live.hurt_time
        && base.hurt_dir == live.hurt_dir
        && f32_eq(base.damage, live.damage)
        && base.no_gravity == live.no_gravity
        && base.ticks_frozen == live.ticks_frozen
        && base.cactus_hits == live.cactus_hits
        && base.lava_cauldron_hits == live.lava_cauldron_hits
        && base.items == live.items
        && base.fuel == live.fuel
        && vec3_eq(base.push, live.push)
        && base.fuse == live.fuse
        && f32_eq(base.explosion_power, live.explosion_power)
        && f32_eq(base.explosion_speed_factor, live.explosion_speed_factor)
        && base.enabled == live.enabled
        && base.loot == live.loot
        && base.first_tick == live.first_tick
        && base.first_tick_now == live.first_tick_now
        && base.fire_move_at.map(|v| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()])
            == live.fire_move_at.map(|v| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()])
        && base.in_water == live.in_water
        && base.last_activated == live.last_activated
        && base.synced_command == live.synced_command
        && base.synced_output == live.synced_output
        && base.custom_display == live.custom_display
        && base.custom_offset == live.custom_offset
        && rng_eq(&base.random, &live.random)
        && base.size_answer == live.size_answer
}

fn cushion_matches_with_delta(base: &Cushion, live: &Cushion, delta: u32) -> bool {
    base.check_interval.checked_add(delta) == Some(live.check_interval)
        && base.id == live.id
        && base.join == live.join
        && vec3_eq(base.position, live.position)
        && base.pos == live.pos
        && f32_eq(base.yaw, live.yaw)
        && base.color == live.color
        && base.custom_name == live.custom_name
        && base.size_answer == live.size_answer
}

fn painting_eq(a: &Painting, b: &Painting) -> bool {
    a.id == b.id
        && a.join == b.join
        && a.pos == b.pos
        && a.facing == b.facing
        && a.variant == b.variant
        && a.width == b.width
        && a.height == b.height
        && a.check_interval == b.check_interval
        && a.size_answer == b.size_answer
}

fn item_frame_eq(a: &ItemFrame, b: &ItemFrame) -> bool {
    a.id == b.id
        && a.join == b.join
        && a.pos == b.pos
        && a.facing == b.facing
        && a.glow == b.glow
        && a.item == b.item
        && a.rotation == b.rotation
        && f32_eq(a.drop_chance, b.drop_chance)
        && a.fixed == b.fixed
        && a.invisible == b.invisible
        && a.check_interval == b.check_interval
        && a.custom_name == b.custom_name
        && rng_eq(&a.random, &b.random)
        && a.size_answer == b.size_answer
}

pub fn empty_dropped() -> Arc<JoinList<ItemEntity>> {
    static E: std::sync::OnceLock<Arc<JoinList<ItemEntity>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_orbs() -> Arc<JoinList<ExperienceOrb>> {
    static E: std::sync::OnceLock<Arc<JoinList<ExperienceOrb>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_tnts() -> Arc<JoinList<horizon_gameplay::tnt::PrimedTnt>> {
    static E: std::sync::OnceLock<Arc<JoinList<horizon_gameplay::tnt::PrimedTnt>>> =
        std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_paintings() -> Arc<JoinList<Painting>> {
    static E: std::sync::OnceLock<Arc<JoinList<Painting>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_item_frames() -> Arc<JoinList<ItemFrame>> {
    static E: std::sync::OnceLock<Arc<JoinList<ItemFrame>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_armor_stands() -> Arc<JoinList<ArmorStand>> {
    static E: std::sync::OnceLock<Arc<JoinList<ArmorStand>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_cushions() -> Arc<JoinList<Cushion>> {
    static E: std::sync::OnceLock<Arc<JoinList<Cushion>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn empty_crystals() -> Arc<JoinList<super::super::dragon::Crystal>> {
    static E: std::sync::OnceLock<Arc<JoinList<super::super::dragon::Crystal>>> =
        std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(JoinList::default())))
}

pub fn cow_capture_dropped(
    live: &JoinList<ItemEntity>,
    prev: &mut CowLevelPrev,
) -> (Arc<JoinList<ItemEntity>>, u32) {
    if live.is_empty() {
        prev.dropped_stamp = Some(live.stamp());
        prev.dropped = None;
        return (empty_dropped(), 0);
    }
    let st = live.stamp();
    if let Some(base) = prev.dropped.as_ref() {
        if prev.dropped_stamp == Some(st) {
            return (Arc::clone(base), 0);
        }
        if base.len() == live.len() {
            let b0 = &base[0];
            let l0 = &live[0];
            if let Some(delta) = l0.ticks.checked_sub(b0.ticks)
                && base
                    .iter()
                    .zip(live.iter())
                    .all(|(b, l)| item_matches_with_delta(b, l, delta))
            {
                return (Arc::clone(base), delta);
            }
        }
    }
    let arc = Arc::new(live.clone());
    prev.dropped_stamp = Some(st);
    prev.dropped = Some(Arc::clone(&arc));
    (arc, 0)
}

pub fn cow_capture_orbs(
    live: &JoinList<ExperienceOrb>,
    prev: &mut CowLevelPrev,
) -> (Arc<JoinList<ExperienceOrb>>, u32) {
    if live.is_empty() {
        prev.orbs_stamp = Some(live.stamp());
        prev.orbs = None;
        return (empty_orbs(), 0);
    }
    let st = live.stamp();
    if let Some(base) = prev.orbs.as_ref() {
        if prev.orbs_stamp == Some(st) {
            return (Arc::clone(base), 0);
        }
        if base.len() == live.len() {
            let b0 = &base[0];
            let l0 = &live[0];
            if let Some(delta) = l0.ticks.checked_sub(b0.ticks)
                && base
                    .iter()
                    .zip(live.iter())
                    .all(|(b, l)| orb_matches_with_delta(b, l, delta))
            {
                return (Arc::clone(base), delta);
            }
        }
    }
    let arc = Arc::new(live.clone());
    prev.orbs_stamp = Some(st);
    prev.orbs = Some(Arc::clone(&arc));
    (arc, 0)
}

pub fn cow_capture_carts(
    live: &JoinList<Minecart, false>,
    prev: &mut CowLevelPrev,
) -> (Arc<JoinList<Minecart, false>>, i32, Option<Option<u64>>) {
    if live.is_empty() {
        prev.carts_stamp = Some(live.stamp());
        prev.carts = None;
        return (empty_carts(), 0, None);
    }
    let st = live.stamp();
    if let Some(base) = prev.carts.as_ref() {
        if prev.carts_stamp == Some(st) {
            return (Arc::clone(base), 0, None);
        }
        if base.len() == live.len() {
            let b0 = &base[0];
            let l0 = &live[0];
            if let Some(delta) = l0.tick_count.checked_sub(b0.tick_count)
                && delta >= 0
            {
                let same_last = base
                    .iter()
                    .zip(live.iter())
                    .all(|(b, l)| b.last_tick == l.last_tick);
                let expected_lt = if same_last { None } else { Some(l0.last_tick) };
                if base
                    .iter()
                    .zip(live.iter())
                    .all(|(b, l)| cart_matches_with_delta(b, l, delta, expected_lt))
                {
                    return (Arc::clone(base), delta, expected_lt);
                }
            }
        }
    }
    let arc = Arc::new(live.clone());
    prev.carts_stamp = Some(st);
    prev.carts = Some(Arc::clone(&arc));
    (arc, 0, None)
}

pub fn cow_capture_cushions(
    live: &JoinList<Cushion>,
    prev: &mut CowLevelPrev,
) -> (Arc<JoinList<Cushion>>, u32) {
    if live.is_empty() {
        prev.cushions_stamp = Some(live.stamp());
        prev.cushions = None;
        return (empty_cushions(), 0);
    }
    let st = live.stamp();
    if let Some(base) = prev.cushions.as_ref() {
        if prev.cushions_stamp == Some(st) {
            return (Arc::clone(base), 0);
        }
        if base.len() == live.len() {
            let b0 = &base[0];
            let l0 = &live[0];
            if let Some(delta) = l0.check_interval.checked_sub(b0.check_interval)
                && base
                    .iter()
                    .zip(live.iter())
                    .all(|(b, l)| cushion_matches_with_delta(b, l, delta))
            {
                return (Arc::clone(base), delta);
            }
        }
    }
    let arc = Arc::new(live.clone());
    prev.cushions_stamp = Some(st);
    prev.cushions = Some(Arc::clone(&arc));
    (arc, 0)
}

pub fn cow_capture_paintings(
    live: &JoinList<Painting>,
    prev: &mut CowLevelPrev,
) -> Arc<JoinList<Painting>> {
    if live.is_empty() {
        prev.paintings_stamp = Some(live.stamp());
        prev.paintings = None;
        return empty_paintings();
    }
    let st = live.stamp();
    if let Some(base) = prev.paintings.as_ref() {
        if prev.paintings_stamp == Some(st)
            || (base.len() == live.len()
                && base.iter().zip(live.iter()).all(|(a, b)| painting_eq(a, b)))
        {
            prev.paintings_stamp = Some(st);
            return Arc::clone(base);
        }
    }
    let arc = Arc::new(live.clone());
    prev.paintings_stamp = Some(st);
    prev.paintings = Some(Arc::clone(&arc));
    arc
}

pub fn cow_capture_item_frames(
    live: &JoinList<ItemFrame>,
    prev: &mut CowLevelPrev,
) -> Arc<JoinList<ItemFrame>> {
    if live.is_empty() {
        prev.frames_stamp = Some(live.stamp());
        prev.item_frames = None;
        return empty_item_frames();
    }
    let st = live.stamp();
    if let Some(base) = prev.item_frames.as_ref() {
        if prev.frames_stamp == Some(st)
            || (base.len() == live.len()
                && base
                    .iter()
                    .zip(live.iter())
                    .all(|(a, b)| item_frame_eq(a, b)))
        {
            prev.frames_stamp = Some(st);
            return Arc::clone(base);
        }
    }
    let arc = Arc::new(live.clone());
    prev.frames_stamp = Some(st);
    prev.item_frames = Some(Arc::clone(&arc));
    arc
}

pub fn materialize_dropped(
    base: &Arc<JoinList<ItemEntity>>,
    age_delta: u32,
) -> Arc<JoinList<ItemEntity>> {
    if age_delta == 0 {
        return Arc::clone(base);
    }
    let mut cloned = (**base).clone();
    let d_i32 = age_delta as i32;
    for it in cloned.iter_mut() {
        it.age = it.age.wrapping_add(d_i32);
        it.ticks = it.ticks.wrapping_add(age_delta);
    }
    Arc::new(cloned)
}

pub fn materialize_orbs(
    base: &Arc<JoinList<ExperienceOrb>>,
    age_delta: u32,
) -> Arc<JoinList<ExperienceOrb>> {
    if age_delta == 0 {
        return Arc::clone(base);
    }
    let mut cloned = (**base).clone();
    let d_i32 = age_delta as i32;
    for o in cloned.iter_mut() {
        o.age = o.age.wrapping_add(d_i32);
        o.ticks = o.ticks.wrapping_add(age_delta);
    }
    Arc::new(cloned)
}

pub fn materialize_carts(
    base: &Arc<JoinList<Minecart, false>>,
    tick_delta: i32,
    last_tick_override: Option<Option<u64>>,
) -> Arc<JoinList<Minecart, false>> {
    if tick_delta == 0 && last_tick_override.is_none() {
        return Arc::clone(base);
    }
    let mut out = JoinList::default();
    for c in base.iter() {
        let mut copy = c.clone();
        copy.tick_count = copy.tick_count.wrapping_add(tick_delta);
        if let Some(lt) = last_tick_override {
            copy.last_tick = lt;
        }
        out.push(copy);
    }
    Arc::new(out)
}

pub fn materialize_cushions(
    base: &Arc<JoinList<Cushion>>,
    check_delta: u32,
) -> Arc<JoinList<Cushion>> {
    if check_delta == 0 {
        return Arc::clone(base);
    }
    let mut cloned = (**base).clone();
    for c in cloned.iter_mut() {
        c.check_interval = c.check_interval.wrapping_add(check_delta);
    }
    Arc::new(cloned)
}
