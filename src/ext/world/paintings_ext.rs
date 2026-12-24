use super::*;
use horizon_core::random::RandomSource;

pub trait PaintingsDetExt {
    fn rreturn_place_painting_det(&mut self, hit: &Hit, stack: &ItemStack) -> std::ops::ControlFlow<bool>;
}

impl PaintingsDetExt for Game<'_> {
    fn rreturn_place_painting_det(&mut self, hit: &Hit, stack: &ItemStack) -> std::ops::ControlFlow<bool> {
        if !crate::game::autosave::rreturn::det_rng_active() {
            return std::ops::ControlFlow::Continue(());
        }
        if &*stack.item != "minecraft:painting" {
            return std::ops::ControlFlow::Break(false);
        }
        let Some(facing) = painting_facing(hit.face) else {
            self.use_failed = true;
            return std::ops::ControlFlow::Break(true);
        };
        let pos = [
            hit.pos[0] + hit.face[0],
            hit.pos[1],
            hit.pos[2] + hit.face[2],
        ];
        self.next_entity += 1;
        let mut candidate = horizon_gameplay::paintings::candidate(self.next_entity, pos, facing);
        let mut fitting = Vec::new();
        for id in self.painting_variants().placeable.clone() {
            let Some(v) = self.painting_variants().get(&id).cloned() else {
                continue;
            };
            (candidate.width, candidate.height) = (v.width, v.height);
            if self.painting_survives(&candidate) {
                fitting.push((v.id, v.width, v.height));
            }
        }
        let Some(largest) = fitting.iter().map(|&(_, w, h)| w * h).max() else {
            self.award_stat("used", &stack.item, 1);
            return std::ops::ControlFlow::Break(true);
        };
        fitting.retain(|&(_, w, h)| w * h >= largest);
        let pick = match crate::game::autosave::rreturn::step_det_rng_uniquifier() {
            Some(seed) => horizon_core::random::LegacyRandom::new(seed)
                .next_int_bound(fitting.len() as i32)
                .unwrap_or(0) as usize,
            None => horizon_client::random_source::entity()
                .next_int_bound(fitting.len() as i32)
                .unwrap_or(0) as usize,
        };
        let (id, width, height) = fitting[pick].clone();
        (candidate.variant, candidate.width, candidate.height) = (id, width, height);
        if let Some(v) = self.painting_variants().of_stack(stack).cloned() {
            (candidate.variant, candidate.width, candidate.height) = (v.id, v.width, v.height);
            if !self.painting_survives(&candidate) {
                self.award_stat("used", &stack.item, 1);
                return std::ops::ControlFlow::Break(true);
            }
        }
        let own = horizon_client::entity_nbt::painting_to_nbt(&candidate, [0; 4], None);
        let items = match (&self.server_items, &self.world_tables) {
            (Some(items), _) => &**items,
            (None, Some(t)) => &t.items,
            (None, None) => self.res.items(),
        };
        let mut raw = horizon_client::block_entity_item::stack_configured_entity_by(
            stack,
            items.get(&stack.item),
            "minecraft:painting",
            &own,
            false,
        );
        if let Some((_, _, Some(variant))) = horizon_client::entity_nbt::painting_from_nbt(&raw)
            && *candidate.variant != *variant
            && let Some(v) = self
                .painting_variants()
                .get(&horizon_world::datafix::dynamic::namespaced(&variant))
                .cloned()
        {
            (candidate.variant, candidate.width, candidate.height) = (v.id, v.width, v.height);
            if !self.painting_survives(&candidate) {
                self.award_stat("used", &stack.item, 1);
                return std::ops::ControlFlow::Break(true);
            }
        }
        if let horizon_core::nbt::Tag::Compound(map) = &mut raw {
            map.remove(&"UUID".into());
        }
        if self.hanging_place_cancelled("minecraft:painting", pos) {
            return std::ops::ControlFlow::Break(true);
        }
        Self::normalize_loaded_tags(&mut raw);
        self.persist.raw.insert(candidate.id, raw);
        let (lo, hi) = candidate.bounds();
        let at = [
            (lo[0] + hi[0]) / 2.0,
            (lo[1] + hi[1]) / 2.0,
            (lo[2] + hi[2]) / 2.0,
        ];
        self.audio
            .play("minecraft:entity.painting.place", Some(at), 1.0, 1.0);
        let ctx = self.player_context(None);
        self.post_game_event("minecraft:entity_place", at, ctx);
        self.paintings.push(candidate);
        self.world.mark_dirty((pos[0] >> 4, pos[2] >> 4));
        if !self.creative {
            self.consume_held_for_transfer();
        }
        self.award_stat("used", &stack.item, 1);
        self.swing_arm();
        std::ops::ControlFlow::Break(true)
    }
}
