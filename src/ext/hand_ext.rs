use super::*;

#[derive(Clone, Debug)]
pub struct ClientHandContinuitySnapshot {
    pub swing: horizon_client::first_person::SwingState,
    pub swings_started: u32,
    pub heights: horizon_client::first_person::HandHeights,
    pub sway: horizon_client::first_person::HandSway,
    pub hand_strength: horizon_client::attack_strength::AttackStrength,
    pub visible_hands: [(usize, Option<ItemStack>); 2],
    pub hands_replaced: [bool; 2],
    pub clicks: horizon_client::first_person::Clicks<Option<ItemStack>>,
    pub attack_ticks: u32,
    pub attack_item: Option<std::sync::Arc<str>>,
    pub hotbar_pop: [u8; 10],
    pub mining: Option<([i32; 3], f32, f32, u32)>,
    pub destroy_delay: u32,
    pub destroying: std::collections::HashMap<i32, ([i32; 3], u8, i64)>,
    pub using: Option<(usize, u32)>,
    pub use_duration: i32,
    pub use_delay: u32,
    pub use_start_ticks_set: bool,
    pub use_start_item: Option<ItemStack>,
    pub avatar: horizon_client::camera::AvatarBob,
    pub player_ground: Option<horizon_world::ground_support::GroundState>,
    pub player_velocity: Option<Vec3>,
}

pub trait HandExt {
    fn rreturn_hand_visual_state(
        &self,
    ) -> ([(usize, Option<ItemStack>); 2], [bool; 2]);
    fn rreturn_set_hand_visual_state(
        &mut self,
        visible: [(usize, Option<ItemStack>); 2],
        replaced: [bool; 2],
    );
    fn rreturn_sync_hands_to_inventory(&mut self);
    fn rreturn_capture_hand_continuity(&self) -> ClientHandContinuitySnapshot;
    fn rreturn_restore_hand_continuity(
        &mut self,
        snap: &ClientHandContinuitySnapshot,
        align_prev: bool,
    );
}

impl HandExt for Game<'_> {
    fn rreturn_hand_visual_state(
        &self,
    ) -> ([(usize, Option<ItemStack>); 2], [bool; 2]) {
        (self.visible_hands.clone(), self.hands_replaced)
    }

    fn rreturn_set_hand_visual_state(
        &mut self,
        visible: [(usize, Option<ItemStack>); 2],
        replaced: [bool; 2],
    ) {
        self.visible_hands = visible;
        self.hands_replaced = replaced;
    }

    fn rreturn_sync_hands_to_inventory(&mut self) {
        self.reset_studio_hand_state();
    }

    fn rreturn_capture_hand_continuity(&self) -> ClientHandContinuitySnapshot {
        ClientHandContinuitySnapshot {
            swing: self.swing,
            swings_started: self.swings_started,
            heights: self.heights,
            sway: self.sway,
            hand_strength: self.hand_strength.clone(),
            visible_hands: self.visible_hands.clone(),
            hands_replaced: self.hands_replaced,
            clicks: self.clicks.clone(),
            attack_ticks: self.attack_ticks,
            attack_item: self.attack_item.clone(),
            hotbar_pop: self.hotbar_pop,
            mining: self
                .mining
                .as_ref()
                .map(|m| (m.pos, m.progress, m.per_tick, m.ticks)),
            destroy_delay: self.destroy_delay,
            destroying: self.destroying.clone(),
            using: self.using,
            use_duration: self.use_duration,
            use_delay: self.use_delay,
            use_start_ticks_set: self.use_start.ticks_set,
            use_start_item: self.use_start.item.clone(),
            avatar: self.avatar,
            player_ground: self.player.as_ref().map(|p| p.ground),
            player_velocity: self.player.as_ref().map(|p| p.velocity),
        }
    }

    fn rreturn_restore_hand_continuity(
        &mut self,
        snap: &ClientHandContinuitySnapshot,
        align_prev: bool,
    ) {
        self.swing = snap.swing;
        self.swings_started = snap.swings_started;
        self.heights = snap.heights;
        self.sway = snap.sway;
        self.hand_strength = snap.hand_strength.clone();
        self.visible_hands = snap.visible_hands.clone();
        self.hands_replaced = snap.hands_replaced;
        self.clicks = snap.clicks.clone();
        self.attack_ticks = snap.attack_ticks;
        self.attack_item = snap.attack_item.clone();
        self.hotbar_pop = snap.hotbar_pop;
        self.mining = snap.mining.map(|(pos, progress, per_tick, ticks)| Mining {
            pos,
            progress,
            per_tick,
            ticks,
        });
        self.destroy_delay = snap.destroy_delay;
        self.destroying = snap.destroying.clone();
        self.using = snap.using;
        self.use_duration = snap.use_duration;
        self.use_delay = snap.use_delay;
        self.use_start = super::super::using_item::UseStart {
            ticks_set: snap.use_start_ticks_set,
            item: snap.use_start_item.clone(),
        };
        self.avatar = snap.avatar;
        if align_prev {
            self.swing.old_animation = self.swing.animation;
            self.heights.old_main = self.heights.main;
            self.heights.old_off = self.heights.off;
            self.sway.x_bob_o = self.sway.x_bob;
            self.sway.y_bob_o = self.sway.y_bob;
            self.avatar.walk_dist_o = self.avatar.walk_dist;
            self.avatar.bob_o = self.avatar.bob;
            self.avatar.cloak_o = self.avatar.cloak;
            if let Some(p) = self.player.as_mut() {
                if let Some(g) = snap.player_ground {
                    p.ground = g;
                }
                if let Some(v) = snap.player_velocity {
                    p.velocity = v;
                }
            }
        }
    }
}
