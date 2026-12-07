use super::super::Game;
use super::det_rng::det_rng_active;
use super::types::tnt_rng_window_ticks;
use horizon_client::fast_hash::FxHashMap;
use horizon_core::{
    geometry::Vec3,
    position::BlockPos,
    random::{LegacyRandom, RandomSource},
};
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy)]
struct PriorTntIgnition {
    tick: i64,
    dim_hash: u64,
    pos: BlockPos,
    seq: u32,
    vel: Vec3,
}

thread_local! {
    static TNT_WINDOW_ANCHOR_TICK: Cell<i64> = const { Cell::new(0) };
    static TNT_WINDOW_SEQ_MAP: RefCell<FxHashMap<(u64, BlockPos), u32>> =
        RefCell::new(FxHashMap::default());
    static TNT_OUTSIDE_SEQ_MAP: RefCell<FxHashMap<(u64, BlockPos), (i64, u32)>> =
        RefCell::new(FxHashMap::default());
    static TNT_PRIOR_IGNITIONS: RefCell<Vec<PriorTntIgnition>> =
        const { RefCell::new(Vec::new()) };
}

fn hash_dim_id(dim_id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in dim_id.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn det_tnt_window_seed(seed: i64, anchor: i64, dim_hash: u64, pos: BlockPos, seq: u32) -> i64 {
    let mut h = splitmix64(seed as u64 ^ 0x544E_545F_5749_4E44);
    h = splitmix64(h ^ anchor as u64);
    h = splitmix64(h ^ dim_hash);
    h = splitmix64(h ^ ((pos.x as u64) << 32 | (pos.z as u32 as u64)));
    h = splitmix64(h ^ ((pos.y as u64) << 32 | u64::from(seq)));
    h as i64
}

pub fn set_tnt_window_anchor(anchor_tick: i64) {
    TNT_WINDOW_ANCHOR_TICK.with(|c| c.set(anchor_tick));
    TNT_WINDOW_SEQ_MAP.with(|m| m.borrow_mut().clear());
}

pub fn reset_tnt_window_all() {
    TNT_WINDOW_ANCHOR_TICK.with(|c| c.set(0));
    TNT_WINDOW_SEQ_MAP.with(|m| m.borrow_mut().clear());
    TNT_OUTSIDE_SEQ_MAP.with(|m| m.borrow_mut().clear());
    TNT_PRIOR_IGNITIONS.with(|v| v.borrow_mut().clear());
}

pub fn det_tnt_on_primed(game: &mut Game<'_>, pos: BlockPos) {
    if !det_rng_active() {
        return;
    }
    let window_ticks = tnt_rng_window_ticks();
    if window_ticks <= 0 {
        return;
    }
    let target_id = game.next_entity;
    let Some(tnt) = game.tnts.last_mut() else {
        return;
    };
    if tnt.id != target_id {
        return;
    }

    let dim_hash = hash_dim_id(game.dim.id());
    let now = game.world.game_time;
    let anchor = TNT_WINDOW_ANCHOR_TICK.with(|c| c.get());

    if now >= anchor && now - anchor <= window_ticks {
        let seq = TNT_WINDOW_SEQ_MAP.with(|m| {
            let mut map = m.borrow_mut();
            let entry = map.entry((dim_hash, pos)).or_insert(0);
            let cur = *entry;
            *entry = cur.wrapping_add(1);
            cur
        });
        let prior_vel = TNT_PRIOR_IGNITIONS.with(|v| {
            v.borrow()
                .iter()
                .rev()
                .find(|p| {
                    p.dim_hash == dim_hash
                        && p.pos == pos
                        && p.seq == seq
                        && (now - p.tick).abs() <= window_ticks
                })
                .map(|p| p.vel)
        });
        if let Some(vel) = prior_vel {
            tnt.velocity = vel;
            return;
        }
        let seed = det_tnt_window_seed(game.level.seed, anchor, dim_hash, pos, seq);
        let mut random = LegacyRandom::new(seed);
        let rot = random.next_double() * f64::from(std::f32::consts::TAU);
        tnt.velocity = Vec3::new(-rot.sin() * 0.02, f64::from(0.2f32), -rot.cos() * 0.02);
        return;
    }

    let outside_seq = TNT_OUTSIDE_SEQ_MAP.with(|m| {
        let mut map = m.borrow_mut();
        if map.len() > 256 {
            map.retain(|_, (t, _)| (now - *t).abs() <= window_ticks);
        }
        let entry = map.entry((dim_hash, pos)).or_insert((now, 0));
        if (now - entry.0).abs() > window_ticks {
            *entry = (now, 0);
        }
        let cur = entry.1;
        entry.0 = now;
        entry.1 = cur.wrapping_add(1);
        cur
    });
    let vel = tnt.velocity;
    TNT_PRIOR_IGNITIONS.with(|v| {
        let mut list = v.borrow_mut();
        if list.len() >= 128 {
            list.retain(|p| (now - p.tick).abs() <= window_ticks * 2);
            if list.len() >= 128 {
                let excess = list.len() - 96;
                list.drain(..excess);
            }
        }
        list.push(PriorTntIgnition {
            tick: now,
            dim_hash,
            pos,
            seq: outside_seq,
            vel,
        });
    });
}
