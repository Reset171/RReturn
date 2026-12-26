use super::super::{ExperienceOrb, ItemEntity};
use super::scrub_server_cow::empty_carts;
use super::scrub_server_types::CowLevelPrev;
use horizon_client::{
    entities::{ArmorStand, Cushion, ItemFrame, Painting},
    join_seq::JoinList,
};
use horizon_gameplay::minecarts::Minecart;
use horizon_core::geometry::Vec3;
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

fn expected_pickup_delay_after(base_delay: i64, dt: i64) -> i64 {
    if dt > 0
        && base_delay > 0
        && base_delay != i64::from(i16::MAX)
        && base_delay != i64::from(u32::MAX)
    {
        (base_delay - dt).max(0)
    } else {
        base_delay
    }
}

fn resting_item_vy_after(base_vy: f64, base_ticks: u32, id: u32, dt: u32) -> Option<f64> {
    let rem = base_ticks.wrapping_add(id) & 3;
    let mut expect = 0.0_f64;
    for _ in 0..rem {
        expect -= 0.04_f64;
    }
    if base_vy.to_bits() != expect.to_bits() {
        return None;
    }
    if dt == 0 {
        return Some(base_vy);
    }
    let new_rem = base_ticks.wrapping_add(dt).wrapping_add(id) & 3;
    let mut out = 0.0_f64;
    for _ in 0..new_rem {
        out -= 0.04_f64;
    }
    Some(out)
}

fn item_idle_velocity_after(base: &ItemEntity, dt: u32) -> Option<Vec3> {
    if !base.on_ground
        || base.no_gravity
        || base.was_touching_water
        || base.stuck != Vec3::ZERO
        || !vec3_eq(base.position, base.previous)
    {
        return None;
    }
    if base.velocity.x == 0.0 && base.velocity.z == 0.0 {
        let vy = resting_item_vy_after(base.velocity.y, base.ticks, base.id, dt)?;
        return Some(Vec3::new(0.0, vy, 0.0));
    }
    let horiz = base.velocity.x * base.velocity.x + base.velocity.z * base.velocity.z;
    if horiz <= 1.0e-5 {
        let rem = base.ticks.wrapping_add(base.id) & 3;
        let total = rem.saturating_add(dt);
        let k = total >> 2;
        let new_rem = total & 3;
        if k == 0 {
            let mut vy = base.velocity.y;
            for _ in 0..dt {
                vy -= 0.04_f64;
            }
            return Some(Vec3::new(base.velocity.x, vy, base.velocity.z));
        }
        if base.velocity.y <= 0.0 {
            let f = f64::from(0.98_f32 * 0.6_f32);
            let mut vx = base.velocity.x;
            let mut vz = base.velocity.z;
            for _ in 0..k {
                vx *= f;
                vz *= f;
                if vx == 0.0 && vz == 0.0 {
                    break;
                }
            }
            let mut vy = 0.0_f64;
            for _ in 0..new_rem {
                vy -= 0.04_f64;
            }
            return Some(Vec3::new(vx, vy, vz));
        }
    }
    None
}

fn item_velocity_matches_at_dt(base: &ItemEntity, live: &ItemEntity, dt: u32) -> bool {
    if vec3_eq(base.velocity, live.velocity) {
        return true;
    }
    if dt > 0
        && live.on_ground
        && !live.no_gravity
        && !live.was_touching_water
        && live.stuck == Vec3::ZERO
    {
        return item_idle_velocity_after(base, dt).is_some_and(|want| vec3_eq(want, live.velocity));
    }
    false
}

fn item_matches_at_dt(base: &ItemEntity, live: &ItemEntity, dt: i64) -> bool {
    if dt < 0 || dt > u32::MAX as i64 {
        return false;
    }
    let delta = dt as u32;
    let want_age = base.age.checked_add(delta as i32);
    let want_ticks = base.ticks.checked_add(delta);
    let want_delay = expected_pickup_delay_after(base.pickup_delay, dt);
    want_age == Some(live.age)
        && want_ticks == Some(live.ticks)
        && want_delay == live.pickup_delay
        && base.id == live.id
        && base.join == live.join
        && base.section_order == live.section_order
        && f32_eq(base.rotation[0], live.rotation[0])
        && f32_eq(base.rotation[1], live.rotation[1])
        && base.health == live.health
        && base.fire_ticks == live.fire_ticks
        && f32_eq(base.bob_offset, live.bob_offset)
        && base.needs_sync == live.needs_sync
        && base.thrower == live.thrower
        && base.target == live.target
        && vec3_eq(base.position, live.position)
        && vec3_eq(base.previous, live.previous)
        && item_velocity_matches_at_dt(base, live, delta)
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

fn cart_matches_at_dt(
    base: &Minecart,
    live: &Minecart,
    dt: i64,
) -> bool {
    if dt < 0 || dt > i32::MAX as i64 {
        return false;
    }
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
    let want_tc = base.tick_count.checked_add(dt as i32);
    let want_lt = if dt == 0 {
        base.last_tick
    } else {
        base.last_tick.and_then(|lt| lt.checked_add(dt as u64))
    };
    if want_tc != Some(live.tick_count) || live.last_tick != want_lt {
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

pub fn cow_capture_dropped_sparse(
    live: &JoinList<ItemEntity>,
    game_time: i64,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> (
    Vec<(u32, Option<(Arc<ItemEntity>, i64, bool)>)>,
    Option<Arc<Vec<u32>>>,
    bool,
) {
    let st = live.stamp();
    if live.is_empty() {
        let was_non_empty = !prev.dropped_map.is_empty() || !prev.dropped_order.is_empty();
        prev.dropped_stamp = Some(st);
        if force_full {
            prev.dropped_map.clear();
            prev.dropped_order.clear();
            return (Vec::new(), Some(empty_u32_order()), true);
        }
        if was_non_empty {
            let mut changes = Vec::with_capacity(prev.dropped_order.len());
            for id in prev.dropped_order.drain(..) {
                changes.push((id, None));
            }
            prev.dropped_map.clear();
            return (changes, Some(empty_u32_order()), false);
        }
        return (Vec::new(), None, false);
    }
    if !force_full && prev.dropped_stamp == Some(st) && !prev.dropped_map.is_empty() {
        return (Vec::new(), None, false);
    }
    if force_full && prev.dropped_stamp == Some(st) && !prev.dropped_map.is_empty() {
        let changes = prev
            .dropped_order
            .iter()
            .filter_map(|id| {
                prev.dropped_map
                    .get(id)
                    .map(|(arc, bgt, ticking)| (*id, Some((Arc::clone(arc), *bgt, *ticking))))
            })
            .collect();
        return (changes, Some(Arc::new(prev.dropped_order.clone())), true);
    }
    let mut changes = Vec::new();
    let mut new_order = Vec::with_capacity(live.len());
    let mut seen = std::collections::HashSet::with_capacity(live.len());
    for it in live.iter() {
        seen.insert(it.id);
        new_order.push(it.id);
        let unchanged = prev.dropped_map.get(&it.id).is_some_and(|(base, bgt, ticking)| {
            let dt = if *ticking { game_time - *bgt } else { 0 };
            item_matches_at_dt(base, it, dt)
        });
        if !unchanged {
            let next_ticking = if let Some((base, bgt, was_ticking)) = prev.dropped_map.get(&it.id)
                && game_time > *bgt
            {
                if *was_ticking && item_matches_at_dt(base, it, 0) {
                    false
                } else {
                    true
                }
            } else {
                true
            };
            let arc = prev
                .dropped_map
                .get(&it.id)
                .filter(|(base, _, _)| item_matches_at_dt(base, it, 0))
                .map(|(base, _, _)| Arc::clone(base))
                .unwrap_or_else(|| Arc::new(it.clone()));
            prev.dropped_map
                .insert(it.id, (Arc::clone(&arc), game_time, next_ticking));
            if !force_full {
                changes.push((it.id, Some((arc, game_time, next_ticking))));
            }
        }
    }
    let mut removed = Vec::new();
    for &id in prev.dropped_map.keys() {
        if !seen.contains(&id) {
            removed.push(id);
        }
    }
    for id in removed {
        prev.dropped_map.remove(&id);
        if !force_full {
            changes.push((id, None));
        }
    }
    let order_changed = if force_full {
        prev.dropped_order = new_order;
        Some(Arc::new(prev.dropped_order.clone()))
    } else if prev.dropped_order != new_order {
        prev.dropped_order = new_order;
        Some(Arc::new(prev.dropped_order.clone()))
    } else {
        None
    };
    prev.dropped_stamp = Some(st);
    if force_full {
        let full_entries = prev
            .dropped_order
            .iter()
            .filter_map(|id| {
                prev.dropped_map
                    .get(id)
                    .map(|(arc, bgt, ticking)| (*id, Some((Arc::clone(arc), *bgt, *ticking))))
            })
            .collect();
        (full_entries, order_changed, true)
    } else {
        (changes, order_changed, false)
    }
}

fn empty_u32_order() -> Arc<Vec<u32>> {
    static E: std::sync::OnceLock<Arc<Vec<u32>>> = std::sync::OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn apply_dropped_delta(
    is_full: bool,
    changes: &[(u32, Option<(Arc<ItemEntity>, i64, bool)>)],
    order_changed: Option<&Vec<u32>>,
    map: &mut std::collections::HashMap<u32, (Arc<ItemEntity>, i64, bool)>,
    order: &mut Vec<u32>,
) {
    if is_full {
        map.clear();
        order.clear();
    }
    for (id, opt) in changes {
        match opt {
            Some((arc, bgt, ticking)) => {
                map.insert(*id, (Arc::clone(arc), *bgt, *ticking));
            }
            None => {
                map.remove(id);
            }
        }
    }
    if let Some(new_ord) = order_changed {
        *order = new_ord.clone();
    }
}

pub fn materialize_dropped_from_map(
    map: &std::collections::HashMap<u32, (Arc<ItemEntity>, i64, bool)>,
    order: &[u32],
    target_tick: i64,
) -> Arc<JoinList<ItemEntity>> {
    if map.is_empty() {
        return empty_dropped();
    }
    let mut out = JoinList::default();
    let mut used = std::collections::HashSet::with_capacity(order.len());
    for &id in order {
        if let Some((base, bgt, ticking)) = map.get(&id) {
            used.insert(id);
            let dt = if *ticking { target_tick - *bgt } else { 0 };
            out.push(advance_item_entity(base, dt));
        }
    }
    for (&id, (base, bgt, ticking)) in map {
        if !used.contains(&id) {
            let dt = if *ticking { target_tick - *bgt } else { 0 };
            out.push(advance_item_entity(base, dt));
        }
    }
    Arc::new(out)
}

fn advance_item_entity(base: &ItemEntity, dt: i64) -> ItemEntity {
    let mut it = base.clone();
    if dt > 0 {
        let d_u32 = dt.min(u32::MAX as i64) as u32;
        if let Some(new_vel) = item_idle_velocity_after(base, d_u32) {
            it.velocity = new_vel;
        }
        it.age = it.age.wrapping_add(d_u32 as i32);
        it.ticks = it.ticks.wrapping_add(d_u32);
        it.pickup_delay = expected_pickup_delay_after(it.pickup_delay, dt);
    }
    it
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

pub fn cow_capture_carts_sparse(
    live: &JoinList<Minecart, false>,
    game_time: i64,
    prev: &mut CowLevelPrev,
    force_full: bool,
) -> (
    Vec<(u32, Option<(Arc<Minecart>, i64, bool)>)>,
    Option<Arc<Vec<u32>>>,
    bool,
) {
    let st = live.stamp();
    if live.is_empty() {
        let was_non_empty = !prev.carts_map.is_empty() || !prev.carts_order.is_empty();
        prev.carts_stamp = Some(st);
        if force_full {
            prev.carts_map.clear();
            prev.carts_order.clear();
            return (Vec::new(), Some(empty_u32_order()), true);
        }
        if was_non_empty {
            let mut changes = Vec::with_capacity(prev.carts_order.len());
            for id in prev.carts_order.drain(..) {
                changes.push((id, None));
            }
            prev.carts_map.clear();
            return (changes, Some(empty_u32_order()), false);
        }
        return (Vec::new(), None, false);
    }
    if !force_full && prev.carts_stamp == Some(st) && !prev.carts_map.is_empty() {
        return (Vec::new(), None, false);
    }
    if force_full && prev.carts_stamp == Some(st) && !prev.carts_map.is_empty() {
        let changes = prev
            .carts_order
            .iter()
            .filter_map(|id| {
                prev.carts_map
                    .get(id)
                    .map(|(arc, bgt, ticking)| (*id, Some((Arc::clone(arc), *bgt, *ticking))))
            })
            .collect();
        return (changes, Some(Arc::new(prev.carts_order.clone())), true);
    }
    let mut changes = Vec::new();
    let mut new_order = Vec::with_capacity(live.len());
    let mut seen = std::collections::HashSet::with_capacity(live.len());
    for c in live.iter() {
        seen.insert(c.id);
        new_order.push(c.id);
        let unchanged = prev.carts_map.get(&c.id).is_some_and(|(base, bgt, ticking)| {
            let dt = if *ticking { game_time - *bgt } else { 0 };
            cart_matches_at_dt(base, c, dt)
        });
        if !unchanged {
            let next_ticking = if let Some((base, bgt, was_ticking)) = prev.carts_map.get(&c.id)
                && game_time > *bgt
            {
                let dt_full = game_time - *bgt;
                if *was_ticking && cart_matches_at_dt(base, c, 0) {
                    false
                } else if !*was_ticking && cart_matches_at_dt(base, c, dt_full) {
                    true
                } else {
                    c.last_tick.is_some()
                }
            } else {
                false
            };
            let arc = prev
                .carts_map
                .get(&c.id)
                .filter(|(base, _, _)| cart_matches_at_dt(base, c, 0))
                .map(|(base, _, _)| Arc::clone(base))
                .unwrap_or_else(|| Arc::new(c.clone()));
            prev.carts_map
                .insert(c.id, (Arc::clone(&arc), game_time, next_ticking));
            if !force_full {
                changes.push((c.id, Some((arc, game_time, next_ticking))));
            }
        }
    }
    let mut removed = Vec::new();
    for &id in prev.carts_map.keys() {
        if !seen.contains(&id) {
            removed.push(id);
        }
    }
    for id in removed {
        prev.carts_map.remove(&id);
        if !force_full {
            changes.push((id, None));
        }
    }
    let order_changed = if force_full {
        prev.carts_order = new_order;
        Some(Arc::new(prev.carts_order.clone()))
    } else if prev.carts_order != new_order {
        prev.carts_order = new_order;
        Some(Arc::new(prev.carts_order.clone()))
    } else {
        None
    };
    prev.carts_stamp = Some(st);
    if force_full {
        let full_entries = prev
            .carts_order
            .iter()
            .filter_map(|id| {
                prev.carts_map
                    .get(id)
                    .map(|(arc, bgt, ticking)| (*id, Some((Arc::clone(arc), *bgt, *ticking))))
            })
            .collect();
        (full_entries, order_changed, true)
    } else {
        (changes, order_changed, false)
    }
}

pub fn apply_carts_delta(
    is_full: bool,
    changes: &[(u32, Option<(Arc<Minecart>, i64, bool)>)],
    order_changed: Option<&Vec<u32>>,
    map: &mut std::collections::HashMap<u32, (Arc<Minecart>, i64, bool)>,
    order: &mut Vec<u32>,
) {
    if is_full {
        map.clear();
        order.clear();
    }
    for (id, opt) in changes {
        match opt {
            Some((arc, bgt, ticking)) => {
                map.insert(*id, (Arc::clone(arc), *bgt, *ticking));
            }
            None => {
                map.remove(id);
            }
        }
    }
    if let Some(new_ord) = order_changed {
        *order = new_ord.clone();
    }
}

pub fn materialize_carts_from_map(
    map: &std::collections::HashMap<u32, (Arc<Minecart>, i64, bool)>,
    order: &[u32],
    target_tick: i64,
) -> Arc<JoinList<Minecart, false>> {
    if map.is_empty() {
        return empty_carts();
    }
    let mut out = JoinList::default();
    let mut used = std::collections::HashSet::with_capacity(order.len());
    for &id in order {
        if let Some((base, bgt, ticking)) = map.get(&id) {
            used.insert(id);
            let dt = if *ticking { target_tick - *bgt } else { 0 };
            out.push(advance_cart_entity(base, dt));
        }
    }
    for (&id, (base, bgt, ticking)) in map {
        if !used.contains(&id) {
            let dt = if *ticking { target_tick - *bgt } else { 0 };
            out.push(advance_cart_entity(base, dt));
        }
    }
    Arc::new(out)
}

fn advance_cart_entity(base: &Minecart, dt: i64) -> Minecart {
    let mut c = base.clone();
    if dt > 0 {
        c.tick_count = c.tick_count.wrapping_add(dt as i32);
        if let Some(lt) = c.last_tick {
            c.last_tick = Some(lt.wrapping_add(dt as u64));
        }
    }
    c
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
