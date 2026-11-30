use super::*;

pub trait PerspectiveExt {
    fn rreturn_camera_type(&self) -> u8;
    fn rreturn_set_camera_type(&mut self, mode: u8);
}

impl PerspectiveExt for Game<'_> {
    fn rreturn_camera_type(&self) -> u8 {
        match self.requested_camera_type.get().unwrap_or(self.camera_type) {
            horizon_client::camera::CameraType::FirstPerson => 0,
            horizon_client::camera::CameraType::ThirdPersonBack => 1,
            horizon_client::camera::CameraType::ThirdPersonFront => 2,
        }
    }

    fn rreturn_set_camera_type(&mut self, mode: u8) {
        let target = match mode {
            1 => horizon_client::camera::CameraType::ThirdPersonBack,
            2 => horizon_client::camera::CameraType::ThirdPersonFront,
            _ => horizon_client::camera::CameraType::FirstPerson,
        };
        if self.requested_camera_type.get().unwrap_or(self.camera_type) != target {
            self.apply_camera_type(target);
        } else {
            self.requested_camera_type.take();
        }
    }
}
