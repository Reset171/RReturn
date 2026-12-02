use super::*;

pub trait PointerCaptureExt {
    fn rreturn_pointer_captured(&self) -> bool;
    fn rreturn_clear_regrab_on_refocus(&mut self);
    fn rreturn_left_button_held(&self) -> bool;
    fn rreturn_set_cursor_pos(&mut self, gui_x: f32, gui_y: f32);
    fn rreturn_clear_mouse_deltas(&mut self);
    fn rreturn_sync_held_attack_use(&mut self);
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
            self.cursor = (gui_x, gui_y);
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
        if !self.settings.toggle_attack
            && (self.physical_buttons.contains(&winit::event::MouseButton::Left)
                || self.agent_mouse_holds[0]
                || self.input_holds("key.attack"))
        {
            self.left = true;
        }
        if !self.settings.toggle_use
            && (self.physical_buttons.contains(&winit::event::MouseButton::Right)
                || self.agent_mouse_holds[1]
                || self.input_holds("key.use"))
        {
            self.right = true;
        }
    }
}
