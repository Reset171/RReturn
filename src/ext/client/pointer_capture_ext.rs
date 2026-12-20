use super::*;

pub trait PointerCaptureExt {
    fn rreturn_pointer_captured(&self) -> bool;
    fn rreturn_clear_regrab_on_refocus(&mut self);
    fn rreturn_left_button_held(&self) -> bool;
    fn rreturn_set_cursor_pos(&mut self, gui_x: f32, gui_y: f32);
    fn rreturn_clear_mouse_deltas(&mut self);
    fn rreturn_sync_held_attack_use(&mut self);
    fn rreturn_sprint_held(&self) -> bool;
    fn rreturn_compute_target_fov_modifier(&self) -> f32;
}

impl PointerCaptureExt for Game<'_> {
    fn rreturn_pointer_captured(&self) -> bool {
        self.captured
    }

    fn rreturn_clear_regrab_on_refocus(&mut self) {
        self.regrab_on_refocus = false;
    }

    fn rreturn_left_button_held(&self) -> bool {
        self.physical_buttons.contains(&winit::event::MouseButton::Left) || self.left
    }

    fn rreturn_set_cursor_pos(&mut self, gui_x: f32, gui_y: f32) {
        if gui_x.is_finite() && gui_y.is_finite() {
            self.cursor = (gui_x, gui_y).into();
        }
    }

    fn rreturn_clear_mouse_deltas(&mut self) {
        let look = self.look_options();
        let time = self.started.elapsed().as_secs_f64();
        let _ = self.mouse.handle_accumulated_movement(time, false, false, look);
        if self.captured {
            self.mouse.set_ignore_first_move();
        }
    }

    fn rreturn_sync_held_attack_use(&mut self) {
        if !self.settings.toggle_attack {
            self.left = self.physical_buttons.contains(&winit::event::MouseButton::Left)
                || self.agent_mouse_holds[0]
                || self.input_holds("key.attack");
        }
        if !self.settings.toggle_use {
            self.right = self.physical_buttons.contains(&winit::event::MouseButton::Right)
                || self.agent_mouse_holds[1]
                || self.input_holds("key.use");
        }
    }

    fn rreturn_sprint_held(&self) -> bool {
        self.input_holds("key.forward") && self.input_holds("key.sprint")
    }

    fn rreturn_compute_target_fov_modifier(&self) -> f32 {
        let Some(p) = self.player.as_ref() else {
            return 1.0;
        };
        let using = self.using.and_then(|(slot, ticks)| {
            let stack = self.stack_in(slot)?;
            let item = match &*stack.item {
                "minecraft:bow" => horizon_client::camera::UseItem::Bow,
                "minecraft:spyglass" => horizon_client::camera::UseItem::Spyglass,
                _ => horizon_client::camera::UseItem::Other,
            };
            Some((item, ticks as i32))
        });
        let player = horizon_client::camera::FovPlayer {
            flying: p.flying,
            walking_speed: self.remote_walking_speed(),
            movement_speed: f64::from(p.speed),
            using,
        };
        let fov = horizon_client::camera::field_of_view_modifier(
            &player,
            self.camera_type.is_first_person(),
            self.fov_effect_scale(),
        );
        if fov.is_finite() {
            fov.clamp(0.1, 2.5)
        } else {
            1.0
        }
    }
}
