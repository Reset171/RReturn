use super::*;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskPotionVictim {
    pub kind: u8,
    pub id: u32,
    pub ticks: i32,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskThrownPotion {
    pub id: u32,
    pub kind: String,
    pub stack_nbt: Option<Vec<u8>>,
    pub previous: [f64; 3],
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub age: u32,
    pub owner_text: Option<String>,
    pub thrower: Option<(u8, u32)>,
    pub guest: Option<u32>,
    pub left_owner: bool,
    pub last_deflected_by: Option<u32>,
    pub rng_state: u64,
    pub rng_gaussian: Option<f64>,
}

pub fn potion_victims_to_disk(v: &[(Victim, i32)]) -> Vec<DiskPotionVictim> {
    v.iter()
        .map(|(vic, ticks)| match vic {
            Victim::Mob(id) => DiskPotionVictim {
                kind: 0,
                id: *id,
                ticks: *ticks,
            },
            Victim::Player(FightWho::Host) => DiskPotionVictim {
                kind: 1,
                id: 0,
                ticks: *ticks,
            },
            Victim::Player(FightWho::Guest(conn)) => DiskPotionVictim {
                kind: 2,
                id: *conn,
                ticks: *ticks,
            },
        })
        .collect()
}

pub fn potion_victims_from_disk(v: &[DiskPotionVictim]) -> Vec<(Victim, i32)> {
    v.iter()
        .map(|d| {
            let vic = match d.kind {
                0 => Victim::Mob(d.id),
                1 => Victim::Player(FightWho::Host),
                _ => Victim::Player(FightWho::Guest(d.id)),
            };
            (vic, d.ticks)
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct ThrownPotionsSnapshot {
    thrown: Vec<ThrownPotion>,
}

impl ThrownPotionsSnapshot {
    pub fn to_disk(&self) -> Vec<DiskThrownPotion> {
        self.thrown
            .iter()
            .map(|t| {
                let tag = horizon_client::save::item_to_nbt(&t.stack);
                let stack_nbt = horizon_core::nbt::write_network(
                    &tag,
                    horizon_core::nbt::Limits::saved(),
                )
                .ok();
                DiskThrownPotion {
                    id: t.id,
                    kind: t.kind.to_owned(),
                    stack_nbt,
                    previous: [t.previous.x, t.previous.y, t.previous.z],
                    position: [t.position.x, t.position.y, t.position.z],
                    velocity: [t.velocity.x, t.velocity.y, t.velocity.z],
                    age: t.age,
                    owner_text: t.owner.as_ref().map(|o| o.plain().to_owned()),
                    thrower: t.thrower.map(|w| match w {
                        Who::Player => (0, 0),
                        Who::Mob(id) => (1, id),
                    }),
                    guest: t.guest,
                    left_owner: t.left_owner,
                    last_deflected_by: t.last_deflected_by,
                    rng_state: t.random.state(),
                    rng_gaussian: t.random.cached_gaussian(),
                }
            })
            .collect()
    }

    pub fn from_disk(items: &[DiskThrownPotion]) -> Self {
        let mut thrown = Vec::with_capacity(items.len());
        for d in items {
            let stack = d
                .stack_nbt
                .as_deref()
                .and_then(|b| {
                    horizon_core::nbt::read_network(b, horizon_core::nbt::Limits::saved())
                        .ok()
                        .map(|(t, _)| t)
                })
                .and_then(|tag| horizon_client::save::item_from_nbt(&tag))
                .unwrap_or_else(|| ItemStack::new("minecraft:splash_potion", 1));
            let kind = if d.kind.is_empty() {
                thrown_kind(stack.item.as_ref())
            } else {
                thrown_kind(&d.kind)
            };
            thrown.push(ThrownPotion {
                join: Default::default(),
                id: d.id,
                kind,
                stack,
                previous: Vec3::new(d.previous[0], d.previous[1], d.previous[2]),
                position: Vec3::new(d.position[0], d.position[1], d.position[2]),
                velocity: Vec3::new(d.velocity[0], d.velocity[1], d.velocity[2]),
                age: d.age,
                owner: d.owner_text.as_deref().map(horizon_client::text::Text::literal),
                thrower: d.thrower.map(|(k, id)| if k == 0 { Who::Player } else { Who::Mob(id) }),
                guest: d.guest,
                left_owner: d.left_owner,
                last_deflected_by: d.last_deflected_by,
                random: horizon_core::random::EntityRandom::own(
                    horizon_core::random::LegacyRandom::from((d.rng_state, d.rng_gaussian)),
                ),
            });
        }
        Self { thrown }
    }

    pub fn is_empty(&self) -> bool {
        self.thrown.is_empty()
    }

    pub fn merge_from(&mut self, current: &Self) {
        for t in &current.thrown {
            if let Some(slot) = self.thrown.iter_mut().find(|existing| existing.id == t.id) {
                *slot = t.clone();
            } else {
                self.thrown.push(t.clone());
            }
        }
    }

    pub fn clear(&mut self) {
        self.thrown.clear();
    }
}

pub trait PotionStateExt {
    fn rreturn_capture_thrown(&self) -> ThrownPotionsSnapshot;
    fn rreturn_restore_thrown(&mut self, snap: &ThrownPotionsSnapshot);
    fn rreturn_thrown_poses(&self) -> Vec<(u32, [f64; 3], [f64; 3], u32)>;
    fn rreturn_apply_thrown_preview(
        &mut self,
        pool: &ThrownPotionsSnapshot,
        poses: &[(u32, [f64; 3], u32)],
    );
}

impl PotionStateExt for PotionState {
    fn rreturn_capture_thrown(&self) -> ThrownPotionsSnapshot {
        ThrownPotionsSnapshot {
            thrown: self.thrown.clone(),
        }
    }

    fn rreturn_restore_thrown(&mut self, snap: &ThrownPotionsSnapshot) {
        self.thrown = snap.thrown.clone();
    }

    fn rreturn_thrown_poses(&self) -> Vec<(u32, [f64; 3], [f64; 3], u32)> {
        self.thrown
            .iter()
            .map(|t| {
                (
                    t.id,
                    [t.position.x, t.position.y, t.position.z],
                    [t.velocity.x, t.velocity.y, t.velocity.z],
                    t.age,
                )
            })
            .collect()
    }

    fn rreturn_apply_thrown_preview(
        &mut self,
        pool: &ThrownPotionsSnapshot,
        poses: &[(u32, [f64; 3], u32)],
    ) {
        self.thrown.clear();
        for &(id, pos, age) in poses {
            if let Some(template) = pool.thrown.iter().find(|t| t.id == id) {
                let mut t = template.clone();
                let v = Vec3::new(pos[0], pos[1], pos[2]);
                t.position = v;
                t.previous = v;
                t.velocity = Vec3::ZERO;
                t.age = age;
                self.thrown.push(t);
            }
        }
    }
}