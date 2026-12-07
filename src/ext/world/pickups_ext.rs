use super::*;

#[derive(Clone)]
pub enum TakenVisualSnapshot {
    Item(ItemEntity),
    Orb(ExperienceOrb),
    Arrow(Projectile),
    Trident {
        id: u32,
        nbt: horizon_core::nbt::Tag,
        position: horizon_core::geometry::Vec3,
        yaw: f32,
        pitch: f32,
    },
}

#[derive(Clone)]
pub struct PickupVisualSnapshot {
    pub entity_id: u32,
    pub taken: TakenVisualSnapshot,
    pub collector_mob: Option<u32>,
    pub life: u32,
    pub target: [f64; 3],
    pub target_old: [f64; 3],
}

impl PartialEq for PickupVisualSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.entity_id == other.entity_id
            && self.collector_mob == other.collector_mob
            && self.life == other.life
            && self.target[0].to_bits() == other.target[0].to_bits()
            && self.target[1].to_bits() == other.target[1].to_bits()
            && self.target[2].to_bits() == other.target[2].to_bits()
            && self.target_old[0].to_bits() == other.target_old[0].to_bits()
            && self.target_old[1].to_bits() == other.target_old[1].to_bits()
            && self.target_old[2].to_bits() == other.target_old[2].to_bits()
    }
}

fn taken_to_live(
    taken: &TakenVisualSnapshot,
    registry: &horizon_world::registry::BlockRegistry,
) -> Option<Taken> {
    match taken {
        TakenVisualSnapshot::Item(i) => Some(Taken::Item(Box::new(i.clone()))),
        TakenVisualSnapshot::Orb(o) => Some(Taken::Orb(Box::new(o.clone()))),
        TakenVisualSnapshot::Arrow(a) => Some(Taken::Arrow(Box::new(a.clone()))),
        TakenVisualSnapshot::Trident {
            id,
            nbt,
            position,
            yaw,
            pitch,
        } => {
            let n = horizon_client::entity_nbt::trident_from_nbt(nbt)?;
            let mut tr = horizon_gameplay::trident::ThrownTrident::from_nbt(n, nbt, registry);
            tr.id = *id;
            tr.position = *position;
            tr.previous = *position;
            tr.yaw = *yaw;
            tr.pitch = *pitch;
            Some(Taken::Trident(Box::new(tr)))
        }
    }
}

pub trait PickupsExt {
    fn rreturn_capture_pickups(&self) -> Vec<PickupVisualSnapshot>;
    fn rreturn_restore_pickups_exact(&mut self, snaps: &[PickupVisualSnapshot]);
    fn rreturn_apply_pickups_preview(
        &mut self,
        left: &[PickupVisualSnapshot],
        right: &[PickupVisualSnapshot],
        alpha: f32,
    );
}

impl PickupsExt for Game<'_> {
    fn rreturn_capture_pickups(&self) -> Vec<PickupVisualSnapshot> {
        let registry = self.pack.assets.registry;
        let mut out = Vec::with_capacity(self.pickups.live.len() + self.pickups.added.len());
        for p in self.pickups.live.iter().chain(self.pickups.added.iter()) {
            let taken = match &p.taken {
                Taken::Item(i) => TakenVisualSnapshot::Item((**i).clone()),
                Taken::Orb(o) => TakenVisualSnapshot::Orb((**o).clone()),
                Taken::Arrow(a) => TakenVisualSnapshot::Arrow((**a).clone()),
                Taken::Trident(t) => TakenVisualSnapshot::Trident {
                    id: t.id,
                    nbt: t.to_nbt([0; 4], registry, None),
                    position: t.position,
                    yaw: t.yaw,
                    pitch: t.pitch,
                },
            };
            let collector_mob = match p.collector {
                Collector::Player => None,
                Collector::Mob(id) => Some(id),
            };
            out.push(PickupVisualSnapshot {
                entity_id: p.taken.entity_id(),
                taken,
                collector_mob,
                life: p.life,
                target: p.target,
                target_old: p.target_old,
            });
        }
        out
    }

    fn rreturn_restore_pickups_exact(&mut self, snaps: &[PickupVisualSnapshot]) {
        let registry = self.pack.assets.registry;
        self.pickups.live.clear();
        self.pickups.added.clear();
        for s in snaps {
            if let Some(taken) = taken_to_live(&s.taken, registry) {
                self.pickups.live.push(Pickup {
                    taken,
                    collector: match s.collector_mob {
                        None => Collector::Player,
                        Some(id) => Collector::Mob(id),
                    },
                    life: s.life,
                    target: s.target,
                    target_old: s.target_old,
                });
            }
        }
    }

    fn rreturn_apply_pickups_preview(
        &mut self,
        left: &[PickupVisualSnapshot],
        right: &[PickupVisualSnapshot],
        alpha: f32,
    ) {
        let registry = self.pack.assets.registry;
        self.pickups.live.clear();
        self.pickups.added.clear();
        let mut seen = std::collections::HashSet::with_capacity(left.len().max(right.len()));
        for l in left {
            seen.insert(l.entity_id);
            let Some(taken) = taken_to_live(&l.taken, registry) else {
                continue;
            };
            let (target_old, target) = if let Some(r) =
                right.iter().find(|r| r.entity_id == l.entity_id)
            {
                (l.target, r.target)
            } else {
                (l.target_old, l.target)
            };
            self.pickups.live.push(Pickup {
                taken,
                collector: match l.collector_mob {
                    None => Collector::Player,
                    Some(id) => Collector::Mob(id),
                },
                life: l.life,
                target,
                target_old,
            });
        }
        if alpha > 0.5 {
            for r in right {
                if seen.contains(&r.entity_id) {
                    continue;
                }
                if let Some(taken) = taken_to_live(&r.taken, registry) {
                    self.pickups.live.push(Pickup {
                        taken,
                        collector: match r.collector_mob {
                            None => Collector::Player,
                            Some(id) => Collector::Mob(id),
                        },
                        life: r.life,
                        target: r.target,
                        target_old: r.target_old,
                    });
                }
            }
        }
    }
}
