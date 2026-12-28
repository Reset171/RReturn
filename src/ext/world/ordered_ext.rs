use super::*;

#[derive(Clone, Default)]
pub struct OrderedStateSnapshot {
    pub restarts: TickRestarts,
    pub born: JoinSeq,
    pub done: Option<JoinSeq>,
    pub announced: JoinSeq,
}

impl OrderedStateSnapshot {
    pub fn eq_snapshot(&self, other: &Self) -> bool {
        self.born == other.born
            && self.done == other.done
            && self.announced == other.announced
            && self.restarts.idle_clock == other.restarts.idle_clock
            && self.restarts.idle == other.restarts.idle
            && self.restarts.restarted == other.restarts.restarted
    }
}

pub trait OrderedExt {
    fn rreturn_capture_ordered_state(&self) -> OrderedStateSnapshot;
    fn rreturn_restore_ordered_state(&mut self, snap: &OrderedStateSnapshot);
    fn rreturn_clear_ordered_restarts(&mut self);
}

impl OrderedExt for Game<'_> {
    fn rreturn_capture_ordered_state(&self) -> OrderedStateSnapshot {
        OrderedStateSnapshot {
            restarts: self.ordered.restarts.clone(),
            born: self.ordered.born,
            done: self.ordered.done,
            announced: self.ordered.announced,
        }
    }

    fn rreturn_restore_ordered_state(&mut self, snap: &OrderedStateSnapshot) {
        self.ordered.restarts = snap.restarts.clone();
        self.ordered.born = snap.born;
        self.ordered.done = snap.done;
        self.ordered.announced = snap.announced;
        self.ordered.late_stand_cut = None;
        self.ordered.lava_random = None;
        self.ordered.falling_ticked.clear();
    }

    fn rreturn_clear_ordered_restarts(&mut self) {
        self.ordered.restarts = TickRestarts::default();
        self.ordered.done = None;
        self.ordered.late_stand_cut = None;
        self.ordered.lava_random = None;
        self.ordered.falling_ticked.clear();
    }
}
