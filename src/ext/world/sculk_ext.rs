use super::*;
use horizon_client::fast_hash::FxHashSet;

pub type SculkStepsSnap = (u32, u32, [u64; 3], bool, bool);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SculkRuntimeSnapshot {
    pub index_order: Vec<(i32, i32, i32)>,
    pub steps: Vec<(Option<u32>, SculkStepsSnap)>,
    pub vehicle_steps: Vec<(u32, SculkStepsSnap)>,
    pub falling_items: Vec<u32>,
    pub mounts: Vec<(Option<u32>, u32, [u64; 3])>,
    pub damaged: Vec<(u32, u64)>,
    pub teleported: Vec<u32>,
    pub last_health_bits: Option<u32>,
    pub ticks: u32,
    pub trackers_primed: bool,
}

fn who_to_opt(w: Who) -> Option<u32> {
    match w {
        Who::Player => None,
        Who::Mob(id) => Some(id),
    }
}

fn opt_to_who(o: Option<u32>) -> Who {
    match o {
        None => Who::Player,
        Some(id) => Who::Mob(id),
    }
}

fn steps_to_snap(s: Steps) -> SculkStepsSnap {
    (
        s.move_dist.to_bits(),
        s.next_step.to_bits(),
        [s.last[0].to_bits(), s.last[1].to_bits(), s.last[2].to_bits()],
        s.on_ground,
        s.in_water,
    )
}

fn snap_to_steps(s: SculkStepsSnap) -> Steps {
    Steps {
        move_dist: f32::from_bits(s.0),
        next_step: f32::from_bits(s.1),
        last: [
            f64::from_bits(s.2[0]),
            f64::from_bits(s.2[1]),
            f64::from_bits(s.2[2]),
        ],
        on_ground: s.3,
        in_water: s.4,
    }
}

pub trait SculkExt {
    fn rreturn_capture_sculk_runtime(&self) -> Option<SculkRuntimeSnapshot>;
    fn rreturn_restore_sculk_for_rollback(
        &mut self,
        snap: Option<&SculkRuntimeSnapshot>,
        changed_chunks: &[(i32, i32)],
        removed_chunks: &[(i32, i32)],
        full_rescan: bool,
    );
    fn rreturn_reset_sculk_for_rollback(
        &mut self,
        changed_chunks: &[(i32, i32)],
        removed_chunks: &[(i32, i32)],
        full_rescan: bool,
    );
}

impl SculkExt for Game<'_> {
    fn rreturn_capture_sculk_runtime(&self) -> Option<SculkRuntimeSnapshot> {
        let sc = &self.sculk;
        if !sc.trackers_primed
            && sc.index.order.is_empty()
            && sc.steps.is_empty()
            && sc.vehicle_steps.is_empty()
            && sc.falling_items.is_empty()
            && sc.mounts.is_empty()
            && sc.damaged.is_empty()
            && sc.teleported.is_empty()
            && sc.last_health.is_none()
        {
            return None;
        }
        let mut steps: Vec<(Option<u32>, SculkStepsSnap)> = sc
            .steps
            .iter()
            .map(|(&w, &s)| (who_to_opt(w), steps_to_snap(s)))
            .collect();
        steps.sort_unstable_by_key(|(w, _)| *w);
        let mut vehicle_steps: Vec<(u32, SculkStepsSnap)> = sc
            .vehicle_steps
            .iter()
            .map(|(&id, &s)| (id, steps_to_snap(s)))
            .collect();
        vehicle_steps.sort_unstable_by_key(|(id, _)| *id);
        let mut falling_items: Vec<u32> = sc.falling_items.iter().copied().collect();
        falling_items.sort_unstable();
        let mut mounts: Vec<(Option<u32>, u32, [u64; 3])> = sc
            .mounts
            .iter()
            .map(|(&w, &(vid, at))| {
                (
                    who_to_opt(w),
                    vid,
                    [at[0].to_bits(), at[1].to_bits(), at[2].to_bits()],
                )
            })
            .collect();
        mounts.sort_unstable_by_key(|(w, _, _)| *w);
        let mut damaged: Vec<(u32, u64)> = sc.damaged.iter().map(|(&id, &c)| (id, c)).collect();
        damaged.sort_unstable_by_key(|(id, _)| *id);
        let mut teleported: Vec<u32> = sc.teleported.iter().copied().collect();
        teleported.sort_unstable();
        Some(SculkRuntimeSnapshot {
            index_order: sc.index.order.clone(),
            steps,
            vehicle_steps,
            falling_items,
            mounts,
            damaged,
            teleported,
            last_health_bits: sc.last_health.map(f32::to_bits),
            ticks: sc.ticks,
            trackers_primed: sc.trackers_primed,
        })
    }

    fn rreturn_restore_sculk_for_rollback(
        &mut self,
        snap: Option<&SculkRuntimeSnapshot>,
        changed_chunks: &[(i32, i32)],
        removed_chunks: &[(i32, i32)],
        full_rescan: bool,
    ) {
        let Some(sr) = snap else {
            self.rreturn_reset_sculk_for_rollback(changed_chunks, removed_chunks, full_rescan);
            return;
        };
        self.sculk.steps.clear();
        for &(w, s) in &sr.steps {
            self.sculk.steps.insert(opt_to_who(w), snap_to_steps(s));
        }
        self.sculk.vehicle_steps.clear();
        for &(id, s) in &sr.vehicle_steps {
            self.sculk.vehicle_steps.insert(id, snap_to_steps(s));
        }
        self.sculk.falling_items.clear();
        self.sculk.falling_items.extend(sr.falling_items.iter().copied());
        self.sculk.mounts.clear();
        for &(w, vid, at) in &sr.mounts {
            self.sculk.mounts.insert(
                opt_to_who(w),
                (
                    vid,
                    [
                        f64::from_bits(at[0]),
                        f64::from_bits(at[1]),
                        f64::from_bits(at[2]),
                    ],
                ),
            );
        }
        self.sculk.damaged.clear();
        for &(id, c) in &sr.damaged {
            self.sculk.damaged.insert(id, c);
        }
        self.sculk.teleported.clear();
        self.sculk.teleported.extend(sr.teleported.iter().copied());
        self.sculk.mob_slots = None;
        self.sculk.last_health = sr.last_health_bits.map(f32::from_bits);
        self.sculk.actor = None;
        self.sculk.ticks = sr.ticks;
        self.sculk.shrieker = Default::default();
        self.sculk.heard = None;
        self.sculk.thrower = None;
        self.sculk.listeners.clear();
        self.sculk.listeners_of = None;
        self.sculk.trackers_primed = sr.trackers_primed;
        self.world.watched_writes.clear();

        if !self.sculk.tables.built {
            self.sculk_prepare();
        }
        self.sculk.index = Default::default();
        for &pos in &sr.index_order {
            if self.world.chunks.contains_key(&(pos.0 >> 4, pos.2 >> 4)) {
                self.sculk.index.insert(pos);
            }
        }
        self.sculk.known.clear();
        self.sculk.known.extend(self.world.chunks.keys().copied());
        self.sculk.known_revision = Some(self.world.chunks.membership_revision());
    }

    fn rreturn_reset_sculk_for_rollback(
        &mut self,
        changed_chunks: &[(i32, i32)],
        removed_chunks: &[(i32, i32)],
        full_rescan: bool,
    ) {
        self.sculk.steps.clear();
        self.sculk.vehicle_steps.clear();
        self.sculk.falling_items.clear();
        self.sculk.mounts.clear();
        self.sculk.damaged.clear();
        self.sculk.teleported.clear();
        self.sculk.mob_slots = None;
        self.sculk.last_health = None;
        self.sculk.actor = None;
        self.sculk.ticks = 0;
        self.sculk.shrieker = Default::default();
        self.sculk.heard = None;
        self.sculk.thrower = None;
        self.sculk.listeners.clear();
        self.sculk.listeners_of = None;
        self.sculk.trackers_primed = false;
        self.world.watched_writes.clear();

        if !self.sculk.tables.built {
            self.sculk_prepare();
        }

        if full_rescan || self.sculk.known_revision.is_none() {
            self.sculk.index = Default::default();
            self.sculk.known.clear();
            self.sculk.known_revision = None;
            self.sculk_sync_index();
            return;
        }

        if !changed_chunks.is_empty() || !removed_chunks.is_empty() {
            let mut dirty_chunks =
                FxHashSet::with_capacity_and_hasher(changed_chunks.len() + removed_chunks.len(), Default::default());
            for &key in changed_chunks {
                dirty_chunks.insert(key);
                self.sculk.known.remove(&key);
            }
            for &key in removed_chunks {
                dirty_chunks.insert(key);
                self.sculk.known.remove(&key);
            }
            if !self.sculk.index.set.is_empty() {
                self.sculk
                    .index
                    .retain(|p| !dirty_chunks.contains(&(p.0 >> 4, p.2 >> 4)));
            }
            for &key in changed_chunks {
                if self.world.chunks.contains_key(&key) {
                    self.sculk_scan_chunk(key);
                    self.sculk.known.insert(key);
                }
            }
        }

        if self.sculk.known.len() != self.world.chunks.len() {
            self.sculk.known_revision = None;
            self.sculk_sync_index();
        } else {
            self.sculk.known_revision = Some(self.world.chunks.membership_revision());
        }
    }
}
