use super::*;
use horizon_client::fast_hash::FxHashSet;

pub trait SculkExt {
    fn rreturn_reset_sculk_for_rollback(
        &mut self,
        changed_chunks: &[(i32, i32)],
        removed_chunks: &[(i32, i32)],
        full_rescan: bool,
    );
}

impl SculkExt for Game<'_> {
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
