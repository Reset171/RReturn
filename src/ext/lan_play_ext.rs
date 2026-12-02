use super::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuestPlayContinuitySnapshot {
    pub mining: Option<([i32; 3], f32, f32, u32)>,
    pub destroy_delay: u32,
    pub digging: Option<([i32; 3], [i32; 3])>,
    pub dig_elapsed: u64,
    pub has_dig_clock: bool,
    pub destroy_pos: Option<[i32; 3]>,
    pub delayed: Option<([i32; 3], u64)>,
    pub last_progress: i32,
    pub attack_ticks: u32,
    pub attack_item: Option<std::sync::Arc<str>>,
    pub swing: horizon_client::first_person::SwingState,
    pub using: Option<(usize, u32)>,
    pub use_duration: i32,
    pub use_delay: u32,
    pub use_ticks_set: bool,
    pub use_start_item: Option<ItemStack>,
}

pub trait LanPlayExt {
    fn rreturn_capture_guest_play_continuity(
        &self,
        conn: u32,
    ) -> Option<GuestPlayContinuitySnapshot>;
    fn rreturn_restore_guest_play_continuity(
        &mut self,
        conn: u32,
        snap: Option<&GuestPlayContinuitySnapshot>,
    );
}

impl LanPlayExt for LanHost {
    fn rreturn_capture_guest_play_continuity(
        &self,
        conn: u32,
    ) -> Option<GuestPlayContinuitySnapshot> {
        let play = self.play.get(&conn)?;
        let hub_ticks = self.hub.ticks;
        let has_dig_clock = play.dig_start > 0
            || play.digging.is_some()
            || play.destroy_pos.is_some()
            || play.delayed.is_some();
        Some(GuestPlayContinuitySnapshot {
            mining: play
                .mining
                .as_ref()
                .map(|m| (m.pos, m.progress, m.per_tick, m.ticks)),
            destroy_delay: play.destroy_delay,
            digging: play.digging,
            dig_elapsed: if has_dig_clock {
                hub_ticks.saturating_sub(play.dig_start)
            } else {
                0
            },
            has_dig_clock,
            destroy_pos: play.destroy_pos,
            delayed: play
                .delayed
                .map(|(pos, start)| (pos, hub_ticks.saturating_sub(start))),
            last_progress: play.last_progress,
            attack_ticks: play.attack_ticks,
            attack_item: play.attack_item.clone(),
            swing: play.swing,
            using: play.using,
            use_duration: play.use_duration,
            use_delay: play.use_delay,
            use_ticks_set: play.use_start.ticks_set,
            use_start_item: play.use_start.item.clone(),
        })
    }

    fn rreturn_restore_guest_play_continuity(
        &mut self,
        conn: u32,
        snap: Option<&GuestPlayContinuitySnapshot>,
    ) {
        let hub_ticks = self.hub.ticks;
        let play = self.play.entry(conn).or_default();
        if let Some(s) = snap {
            play.mining = s.mining.map(|(pos, progress, per_tick, ticks)| Mining {
                pos,
                progress,
                per_tick,
                ticks,
            });
            play.destroy_delay = s.destroy_delay;
            play.digging = s.digging;
            play.dig_start = if s.has_dig_clock {
                hub_ticks.saturating_sub(s.dig_elapsed)
            } else {
                0
            };
            play.destroy_pos = s.destroy_pos;
            play.delayed = s
                .delayed
                .map(|(pos, elapsed)| (pos, hub_ticks.saturating_sub(elapsed)));
            play.last_progress = s.last_progress;
            play.attack_ticks = s.attack_ticks;
            play.attack_item = s.attack_item.clone();
            play.swing = s.swing;
            play.using = s.using;
            play.use_duration = s.use_duration;
            play.use_delay = s.use_delay;
            play.use_start = super::super::using_item::UseStart {
                ticks_set: s.use_ticks_set,
                item: s.use_start_item.clone(),
            };
        } else {
            play.mining = None;
            play.destroy_delay = 0;
            play.digging = None;
            play.dig_start = 0;
            play.destroy_pos = None;
            play.delayed = None;
            play.last_progress = -1;
            play.attack_ticks = 0;
            play.attack_item = None;
            play.swing = Default::default();
            play.using = None;
            play.use_duration = 0;
            play.use_delay = 0;
            play.use_start = Default::default();
        }
    }
}
