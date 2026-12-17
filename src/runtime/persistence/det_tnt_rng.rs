use super::super::Game;
use super::det_rng::det_rng_active;
use super::types::det_tnt_impulse_enabled;
use horizon_client::fast_hash::FxHashMap;
use horizon_core::{
    geometry::Vec3,
    position::BlockPos,
    random::{LegacyRandom, RandomSource},
};
use std::{cell::RefCell, sync::Arc};

pub type TntSeqList = Vec<(u64, [i32; 3], u32)>;

thread_local! {
    static TNT_SEQ_MAP: RefCell<FxHashMap<(u64, BlockPos), u32>> =
        RefCell::new(FxHashMap::default());
    static TNT_SEQ_CACHE: RefCell<Option<Arc<TntSeqList>>> = const { RefCell::new(None) };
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

fn det_tnt_impulse_seed(seed: i64, dim_hash: u64, pos: BlockPos, seq: u32) -> i64 {
    let mut h = splitmix64(seed as u64 ^ 0x544E_545F_494D_5055);
    h = splitmix64(h ^ dim_hash);
    h = splitmix64(h ^ (((pos.x as u32 as u64) << 32) | (pos.z as u32 as u64)));
    h = splitmix64(h ^ (((pos.y as u32 as u64) << 32) | u64::from(seq)));
    h as i64
}

pub fn capture_tnt_seq_snapshot() -> Arc<TntSeqList> {
    if let Some(cached) = TNT_SEQ_CACHE.with(|c| c.borrow().as_ref().map(Arc::clone)) {
        return cached;
    }
    let mut list: TntSeqList = TNT_SEQ_MAP.with(|m| {
        m.borrow()
            .iter()
            .map(|(&(dh, pos), &seq)| (dh, [pos.x, pos.y, pos.z], seq))
            .collect()
    });
    list.sort_unstable();
    let arc = Arc::new(list);
    TNT_SEQ_CACHE.with(|c| *c.borrow_mut() = Some(Arc::clone(&arc)));
    arc
}

pub fn restore_tnt_seq_snapshot(snap: &Arc<TntSeqList>) {
    TNT_SEQ_MAP.with(|m| {
        let mut map = m.borrow_mut();
        map.clear();
        for &(dh, p, seq) in snap.iter() {
            map.insert((dh, BlockPos::new(p[0], p[1], p[2])), seq);
        }
    });
    TNT_SEQ_CACHE.with(|c| *c.borrow_mut() = Some(Arc::clone(snap)));
}

pub fn reset_tnt_det_all() {
    TNT_SEQ_MAP.with(|m| m.borrow_mut().clear());
    TNT_SEQ_CACHE.with(|c| *c.borrow_mut() = None);
}

pub fn det_tnt_on_primed(game: &mut Game<'_>, pos: BlockPos) {
    if !det_rng_active() || !det_tnt_impulse_enabled() {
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
    let seq = TNT_SEQ_MAP.with(|m| {
        let mut map = m.borrow_mut();
        let entry = map.entry((dim_hash, pos)).or_insert(0);
        let cur = *entry;
        *entry = cur.wrapping_add(1);
        cur
    });
    TNT_SEQ_CACHE.with(|c| *c.borrow_mut() = None);

    let seed = det_tnt_impulse_seed(game.level.seed, dim_hash, pos, seq);
    let mut random = LegacyRandom::new(seed);
    let rot = random.next_double() * f64::from(std::f32::consts::TAU);
    tnt.velocity = Vec3::new(-rot.sin() * 0.02, f64::from(0.2f32), -rot.cos() * 0.02);
    if tnt.fuse < 80 {
        tnt.fuse = random.next_int_bound(20).unwrap_or(0) + 10;
    }
}
