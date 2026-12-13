use super::policy::*;
use rreturn::api as rr_api;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct ApiExtendedPolicy {
    pub core: RollbackPolicy,
    pub entity_attachments: bool,
    pub player_attachments: bool,
    pub guest_attachments: bool,
    pub be_attachments: bool,
    pub world_attachments: bool,
    pub scheduled_functions: bool,
    pub command_storage: bool,
    pub stopwatches: bool,
    pub wandering_trader: bool,
    pub sculk: bool,
    pub unloaded_chunks: bool,
    pub future_region_files: bool,
    pub advancements: bool,
    pub client_ui: bool,
    pub client_chat: bool,
    pub client_camera: bool,
    pub vehicle_mounts: bool,
    pub det_rng: bool,
}

impl ApiExtendedPolicy {
    pub fn from_core(core: RollbackPolicy) -> Self {
        Self {
            core,
            entity_attachments: true,
            player_attachments: true,
            guest_attachments: true,
            be_attachments: true,
            world_attachments: true,
            scheduled_functions: true,
            command_storage: core.world_scoreboard,
            stopwatches: core.world_scoreboard,
            wandering_trader: true,
            sculk: true,
            unloaded_chunks: true,
            future_region_files: true,
            advancements: true,
            client_ui: true,
            client_chat: true,
            client_camera: true,
            vehicle_mounts: core.entities_presence,
            det_rng: core.world_level_rng,
        }
    }

    pub fn apply_key(&mut self, key: &str, val: bool) -> bool {
        if self.core.set_field(key, val) {
            match key.trim().to_ascii_lowercase().replace('.', "_").as_str() {
                "world_scoreboard" | "scoreboard" => {
                    self.command_storage = val;
                    self.stopwatches = val;
                }
                "entities_presence" | "entities" => self.vehicle_mounts = val,
                "world_level_rng" | "level_rng" | "rng" => self.det_rng = val,
                _ => {}
            }
            return true;
        }
        let norm = key.trim().to_ascii_lowercase().replace('.', "_");
        match norm.as_str() {
            "entity_attachments" => self.entity_attachments = val,
            "player_attachments" => self.player_attachments = val,
            "guest_attachments" => self.guest_attachments = val,
            "be_attachments" | "block_entity_attachments" => self.be_attachments = val,
            "world_attachments" | "level_attachments" => self.world_attachments = val,
            "attachments" => {
                self.entity_attachments = val;
                self.player_attachments = val;
                self.guest_attachments = val;
                self.be_attachments = val;
                self.world_attachments = val;
            }
            "scheduled_functions" | "schedule" => self.scheduled_functions = val,
            "command_storage" | "storage" => self.command_storage = val,
            "stopwatches" => self.stopwatches = val,
            "wandering_trader" | "trader" => self.wandering_trader = val,
            "sculk" => self.sculk = val,
            "unloaded_chunks" => self.unloaded_chunks = val,
            "future_region_files" | "region_files" => self.future_region_files = val,
            "advancements" => self.advancements = val,
            "client_ui" | "ui" => self.client_ui = val,
            "client_chat" | "chat" => self.client_chat = val,
            "client_camera" | "camera" | "perspective" => self.client_camera = val,
            "vehicle_mounts" | "vehicles" => self.vehicle_mounts = val,
            "det_rng" => self.det_rng = val,
            _ => return false,
        }
        true
    }

    pub fn apply_map(&mut self, map: &rr_api::PolicyOverrideMap) {
        for (k, &v) in &map.values {
            let _ = self.apply_key(k, v);
        }
    }

    pub fn to_map(&self) -> BTreeMap<String, bool> {
        let mut out = BTreeMap::new();
        if let serde_json::Value::Object(map) = self.core.to_json() {
            for (k, v) in map {
                if let Some(b) = v.as_bool() {
                    out.insert(k, b);
                }
            }
        }
        for (k, v) in [
            ("entity_attachments", self.entity_attachments),
            ("player_attachments", self.player_attachments),
            ("guest_attachments", self.guest_attachments),
            ("be_attachments", self.be_attachments),
            ("world_attachments", self.world_attachments),
            ("scheduled_functions", self.scheduled_functions),
            ("command_storage", self.command_storage),
            ("stopwatches", self.stopwatches),
            ("wandering_trader", self.wandering_trader),
            ("sculk", self.sculk),
            ("unloaded_chunks", self.unloaded_chunks),
            ("future_region_files", self.future_region_files),
            ("advancements", self.advancements),
            ("client_ui", self.client_ui),
            ("client_chat", self.client_chat),
            ("client_camera", self.client_camera),
            ("vehicle_mounts", self.vehicle_mounts),
            ("det_rng", self.det_rng),
        ] {
            out.insert(k.to_owned(), v);
        }
        out
    }
}

#[derive(Clone)]
pub struct ApiExecutionPlan {
    pub is_scrub: bool,
    pub is_death_rollback: bool,
    pub ext_policy: ApiExtendedPolicy,
    pub rules: Vec<rr_api::RuleSpec>,
    pub has_blocks: bool,
    pub has_block_entities: bool,
    pub has_entities: bool,
    pub has_players: bool,
    pub has_attachments: bool,
    pub has_globals: bool,
    pub skip_client_ui: bool,
    pub silent_chat: bool,
    pub suppress_unloaded_chunks: bool,
}

impl ApiExecutionPlan {
    pub fn build(
        base: RollbackPolicy,
        is_scrub: bool,
        is_death_rollback: bool,
        overrides: Option<&rr_api::RollbackOverrides>,
    ) -> Self {
        let mut rules = rr_api::snapshot_rules(is_scrub);
        let mut ext_policy = ApiExtendedPolicy::from_core(base);
        if let Some(ov) = overrides {
            for extra in &ov.extra_rules {
                if extra.enabled && extra.mode.matches(is_scrub) {
                    rules.push(extra.clone());
                }
            }
            rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
        }
        // Apply lowest-priority policy maps first so higher-priority rules win.
        for r in rules.iter().rev() {
            ext_policy.apply_map(&r.policy);
        }
        if let Some(ov) = overrides {
            ext_policy.apply_map(&ov.policy);
        }
        let has_blocks = rules.iter().any(|r| !r.blocks.is_empty());
        let has_block_entities = rules.iter().any(|r| !r.block_entities.is_empty());
        let has_entities = rules.iter().any(|r| !r.entities.is_empty());
        let has_players = rules.iter().any(|r| !r.players.is_empty());
        let has_attachments = rules.iter().any(|r| !r.attachments.is_empty());
        let has_globals = rules.iter().any(|r| !r.globals.is_empty());
        let skip_client_ui = overrides
            .and_then(|o| o.skip_client_ui)
            .unwrap_or(!ext_policy.client_ui);
        let silent_chat = overrides.is_some_and(|o| o.silent_chat);
        let suppress_unloaded_chunks = overrides.is_some_and(|o| o.suppress_unloaded_chunks)
            || !ext_policy.unloaded_chunks;
        Self {
            is_scrub,
            is_death_rollback,
            ext_policy,
            rules,
            has_blocks,
            has_block_entities,
            has_entities,
            has_players,
            has_attachments,
            has_globals,
            skip_client_ui,
            silent_chat,
            suppress_unloaded_chunks,
        }
    }

    pub fn needs_selective_chunk_blocks(&self) -> bool {
        self.has_blocks
    }

    pub fn chunk_may_need_selective_blocks(&self, dim_id: &str, cx: i32, cz: i32) -> bool {
        if !self.has_blocks {
            return false;
        }
        for r in &self.rules {
            for br in &r.blocks {
                if br.region.may_intersect_chunk(dim_id, cx, cz) {
                    return true;
                }
            }
        }
        false
    }

    pub fn eval_block(
        &self,
        dim_id: &str,
        pos: [i32; 3],
        live_block_id: &str,
        snap_block_id: &str,
    ) -> rr_api::BlockResolution {
        for r in &self.rules {
            for br in &r.blocks {
                if !br.region.contains_block(dim_id, pos) {
                    continue;
                }
                if !br.live_block.matches(live_block_id)
                    || !br.snapshot_block.matches(snap_block_id)
                {
                    continue;
                }
                let res = match &br.action {
                    rr_api::BlockAction::Default => rr_api::BlockResolution::Default,
                    rr_api::BlockAction::RestoreSnapshot => {
                        rr_api::BlockResolution::RestoreSnapshot
                    }
                    rr_api::BlockAction::PreserveLive => rr_api::BlockResolution::PreserveLive,
                    rr_api::BlockAction::SetBlockId(id) => {
                        rr_api::BlockResolution::SetBlockId(id.clone())
                    }
                    rr_api::BlockAction::Callback(cb) => cb(&rr_api::BlockEvalCtx {
                        dim: dim_id,
                        pos,
                        live_block_id,
                        snapshot_block_id: snap_block_id,
                        is_scrub: self.is_scrub,
                    }),
                };
                if res != rr_api::BlockResolution::Default {
                    return res;
                }
            }
        }
        rr_api::BlockResolution::Default
    }

    pub fn eval_block_entity_preserve_or_action<'a>(
        &'a self,
        dim_id: &str,
        pos: [i32; 3],
        block_id: &str,
    ) -> Option<&'a rr_api::BlockEntityAction> {
        for r in &self.rules {
            for ber in &r.block_entities {
                if ber.region.contains_block(dim_id, pos) && ber.block_id.matches(block_id) {
                    if !matches!(ber.action, rr_api::BlockEntityAction::Default) {
                        return Some(&ber.action);
                    }
                }
            }
        }
        None
    }

    pub fn eval_block_preserve_be(&self, dim_id: &str, pos: [i32; 3], block_id: &str) -> Option<bool> {
        for r in &self.rules {
            for br in &r.blocks {
                if let Some(affect) = br.affect_block_entities
                    && br.region.contains_block(dim_id, pos)
                    && (br.live_block.matches(block_id) || br.snapshot_block.matches(block_id))
                {
                    return Some(affect);
                }
            }
        }
        None
    }

    pub fn has_block_tick_rules(&self) -> bool {
        self.has_blocks
            && self
                .rules
                .iter()
                .any(|r| r.blocks.iter().any(|br| br.affect_ticks.is_some()))
    }

    pub fn eval_block_affect_ticks(&self, dim_id: &str, pos: [i32; 3], block_id: &str) -> Option<bool> {
        for r in &self.rules {
            for br in &r.blocks {
                if let Some(affect) = br.affect_ticks
                    && br.region.contains_block(dim_id, pos)
                    && (br.live_block.matches(block_id) || br.snapshot_block.matches(block_id))
                {
                    return Some(affect);
                }
            }
        }
        None
    }

    pub fn eval_attachment(
        &self,
        holder_kind: rr_api::AttachmentHolderKind,
        dim_id: &str,
        namespace: &str,
        name: &str,
        block_pos: Option<[i32; 3]>,
        chunk: Option<[i32; 2]>,
        entity_uuid: Option<u128>,
        live_tag: Option<&rr_api::ApiTag>,
        snap_tag: Option<&rr_api::ApiTag>,
    ) -> rr_api::AttachmentResolution {
        for r in &self.rules {
            for ar in &r.attachments {
                let sel = &ar.selector;
                if sel.holder_kind != rr_api::AttachmentHolderKind::Any
                    && sel.holder_kind != holder_kind
                {
                    continue;
                }
                if !sel.dim.matches(dim_id)
                    || !sel.namespace.matches(namespace)
                    || !sel.name.matches(name)
                {
                    continue;
                }
                if sel.block_pos.is_some() && sel.block_pos != block_pos {
                    continue;
                }
                if sel.chunk.is_some() && sel.chunk != chunk {
                    continue;
                }
                if sel.entity_uuid.is_some() && sel.entity_uuid != entity_uuid {
                    continue;
                }
                let res = match &ar.action {
                    rr_api::AttachmentAction::Default => rr_api::AttachmentResolution::Default,
                    rr_api::AttachmentAction::RestoreSnapshot => {
                        rr_api::AttachmentResolution::RestoreSnapshot
                    }
                    rr_api::AttachmentAction::PreserveLive => {
                        rr_api::AttachmentResolution::PreserveLive
                    }
                    rr_api::AttachmentAction::Clear => rr_api::AttachmentResolution::Clear,
                    rr_api::AttachmentAction::Callback(cb) => cb(&rr_api::AttachmentEvalCtx {
                        holder_kind,
                        dim: dim_id,
                        namespace,
                        name,
                        block_pos,
                        chunk,
                        entity_uuid,
                        live_tag,
                        snapshot_tag: snap_tag,
                        is_scrub: self.is_scrub,
                    }),
                };
                if res != rr_api::AttachmentResolution::Default {
                    return res;
                }
            }
        }
        rr_api::AttachmentResolution::Default
    }

    pub fn eval_global(
        &self,
        match_target: impl Fn(&rr_api::GlobalTarget) -> bool,
    ) -> rr_api::GlobalAction {
        for r in &self.rules {
            for gr in &r.globals {
                if match_target(&gr.target) && gr.action != rr_api::GlobalAction::Default {
                    return gr.action;
                }
            }
        }
        rr_api::GlobalAction::Default
    }

    pub fn matching_player_rules(
        &self,
        uuid: u128,
        name: Option<&str>,
        is_anchor: bool,
    ) -> Vec<&rr_api::PlayerRule> {
        if !self.has_players {
            return Vec::new();
        }
        let mut out = Vec::new();
        for r in &self.rules {
            for pr in &r.players {
                if pr.selector.matches(uuid, name, is_anchor) {
                    out.push(pr);
                }
            }
        }
        out
    }

    pub fn resolve_player_core_policy(
        &self,
        base_for_player: RollbackPolicy,
        uuid: u128,
        name: Option<&str>,
        is_anchor: bool,
    ) -> RollbackPolicy {
        let mut ext = ApiExtendedPolicy::from_core(base_for_player);
        for pr in self.matching_player_rules(uuid, name, is_anchor).into_iter().rev() {
            ext.apply_map(&pr.fields);
            if let Some(pos) = pr.position {
                ext.core.player_position = pos;
            }
            if let Some(mot) = pr.motion {
                ext.core.player_motion = mot;
            }
            if let Some(cd) = pr.cooldowns {
                ext.core.player_cooldowns = cd;
            }
            if let Some(ab) = pr.abilities {
                ext.core.player_abilities = ab;
            }
            if let Some(rb) = pr.recipe_book {
                ext.core.player_recipe_book = rb;
            }
            if let Some(sp) = pr.spawn_point {
                ext.core.player_spawn_point = sp;
            }
            if let Some(st) = pr.stats {
                ext.core.player_stats = st;
            }
            match pr.health {
                rr_api::PlayerFieldAction::PreserveLive => ext.core.player_health = false,
                rr_api::PlayerFieldAction::PreserveOnDeath if self.is_death_rollback => {
                    ext.core.player_health = false;
                }
                rr_api::PlayerFieldAction::Overwrite => ext.core.player_health = true,
                _ => {}
            }
            match pr.hunger {
                rr_api::PlayerFieldAction::PreserveLive => ext.core.player_hunger = false,
                rr_api::PlayerFieldAction::PreserveOnDeath if self.is_death_rollback => {
                    ext.core.player_hunger = false;
                }
                rr_api::PlayerFieldAction::Overwrite => ext.core.player_hunger = true,
                _ => {}
            }
            match pr.experience {
                rr_api::PlayerFieldAction::PreserveLive => ext.core.player_experience = false,
                rr_api::PlayerFieldAction::PreserveOnDeath if self.is_death_rollback => {
                    ext.core.player_experience = false;
                }
                rr_api::PlayerFieldAction::Overwrite => ext.core.player_experience = true,
                _ => {}
            }
            match &pr.inventory {
                rr_api::InventoryRestoreMode::PreserveLive => ext.core.player_inventory = false,
                rr_api::InventoryRestoreMode::Overwrite => ext.core.player_inventory = true,
                rr_api::InventoryRestoreMode::Default => {}
                _ => ext.core.player_inventory = true,
            }
            match &pr.ender_chest {
                rr_api::InventoryRestoreMode::PreserveLive => ext.core.player_ender_chest = false,
                rr_api::InventoryRestoreMode::Overwrite => ext.core.player_ender_chest = true,
                rr_api::InventoryRestoreMode::Default => {}
                _ => ext.core.player_ender_chest = true,
            }
            match &pr.effects {
                rr_api::EffectsRestoreMode::PreserveLive => ext.core.player_potion_effects = false,
                rr_api::EffectsRestoreMode::Overwrite => ext.core.player_potion_effects = true,
                rr_api::EffectsRestoreMode::Default => {}
                _ => ext.core.player_potion_effects = true,
            }
        }
        ext.core
    }
}
