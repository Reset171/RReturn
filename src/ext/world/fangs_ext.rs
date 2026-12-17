use super::*;

pub trait FangsExt {
    fn rreturn_clone_for_disk(&self) -> (u32, [f64; 3], f32, i32, i32, u32, Option<[i32; 4]>, bool, Option<[f64; 3]>);
}

impl FangsExt for Fangs {
    fn rreturn_clone_for_disk(&self) -> (u32, [f64; 3], f32, i32, i32, u32, Option<[i32; 4]>, bool, Option<[f64; 3]>) {
        (
            self.id,
            self.pos,
            self.yaw,
            self.warmup,
            self.life,
            self.owner,
            self.owner_uuid,
            self.started,
            self.velocity.map(|v| [v.x, v.y, v.z]),
        )
    }
}

pub fn rreturn_build_fangs(
    id: u32,
    pos: [f64; 3],
    yaw: f32,
    warmup: i32,
    life: i32,
    owner: u32,
    owner_uuid: Option<[i32; 4]>,
    started: bool,
    velocity: Option<[f64; 3]>,
) -> Fangs {
    Fangs {
        attachment_lifetime: Default::default(),
        join: Default::default(),
        id,
        pos,
        yaw,
        warmup,
        life,
        owner,
        owner_uuid,
        started,
        velocity: velocity.map(|v| Vec3::new(v[0], v[1], v[2])),
        random: horizon_client::mobs::entity_random(id, Vec3::new(pos[0], pos[1], pos[2])),
    }
}
