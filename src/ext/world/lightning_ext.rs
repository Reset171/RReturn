use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct BoltVisualSnapshot {
    pub id: u32,
    pub uuid: Option<[i32; 4]>,
    pub at: [f64; 3],
    pub life: i32,
    pub flashes: i32,
    pub seed: i64,
    pub visual_only: bool,
    pub cause: Option<Option<u32>>,
}

pub trait LightningExt {
    fn rreturn_capture_bolts(&self) -> Vec<BoltVisualSnapshot>;
    fn rreturn_restore_bolts_preview(&mut self, bolts: &[BoltVisualSnapshot]);
}

impl LightningExt for Game<'_> {
    fn rreturn_capture_bolts(&self) -> Vec<BoltVisualSnapshot> {
        self.bolts
            .iter()
            .map(|b| BoltVisualSnapshot {
                id: b.id,
                uuid: b.uuid,
                at: b.at,
                life: b.life,
                flashes: b.flashes,
                seed: b.seed,
                visual_only: b.visual_only,
                cause: b.cause,
            })
            .collect()
    }

    fn rreturn_restore_bolts_preview(&mut self, bolts: &[BoltVisualSnapshot]) {
        self.bolts.clear();
        for b in bolts {
            self.bolts.push(Bolt {
                id: b.id,
                uuid: b.uuid,
                at: b.at,
                life: b.life,
                flashes: b.flashes,
                seed: b.seed,
                random: EntityRandom::own(horizon_core::random::LegacyRandom::new(b.seed)),
                visual_only: b.visual_only,
                converted: Vec::new(),
                hit: Vec::new(),
                hit_items: Vec::new(),
                spared: Vec::new(),
                fires: 0,
                cause: b.cause,
            });
        }
    }
}
