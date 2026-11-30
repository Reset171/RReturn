use super::*;

pub trait PointerCaptureExt {
    fn rreturn_pointer_captured(&self) -> bool;
    fn rreturn_clear_regrab_on_refocus(&mut self);
    fn rreturn_left_button_held(&self) -> bool;
    fn rreturn_set_cursor_pos(&mut self, gui_x: f32, gui_y: f32);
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
}
