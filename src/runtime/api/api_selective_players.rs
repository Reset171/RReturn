use super::api_eval::ApiExecutionPlan;
use super::policy::RollbackPolicy;
use horizon_client::{effects::EffectInstance, items::ItemStack};
use rreturn::api as rr_api;

pub fn api_effective_player_policy(
    base_policy: RollbackPolicy,
    uuid: u128,
    name: Option<&str>,
    is_anchor: bool,
    plan: &ApiExecutionPlan,
) -> RollbackPolicy {
    if !plan.has_players {
        return base_policy;
    }
    plan.resolve_player_core_policy(base_policy, uuid, name, is_anchor)
}

pub fn api_eval_player_custom(
    plan: &ApiExecutionPlan,
    ctx: &rr_api::PlayerEvalCtx<'_>,
) -> Option<rr_api::PlayerResolution> {
    if !plan.has_players {
        return None;
    }
    for pr in plan.matching_player_rules(ctx.uuid, Some(ctx.name), ctx.is_anchor) {
        if let Some(ref cb) = pr.custom {
            return Some(cb(ctx));
        }
    }
    None
}

pub fn api_player_dimension_allowed(
    plan: &ApiExecutionPlan,
    uuid: u128,
    name: Option<&str>,
    is_anchor: bool,
    default_allow: bool,
) -> bool {
    if !plan.has_players {
        return default_allow;
    }
    let mut allowed = default_allow;
    for pr in plan.matching_player_rules(uuid, name, is_anchor).into_iter().rev() {
        if let Some(dim_flag) = pr.dimension {
            allowed = dim_flag;
        }
    }
    allowed
}

pub fn api_player_advancements_allowed(
    plan: &ApiExecutionPlan,
    uuid: u128,
    name: Option<&str>,
    is_anchor: bool,
) -> bool {
    let mut allowed = plan.ext_policy.advancements;
    if !plan.has_players {
        return allowed;
    }
    for pr in plan.matching_player_rules(uuid, name, is_anchor).into_iter().rev() {
        if let Some(adv) = pr.advancements {
            allowed = adv;
        }
    }
    allowed
}

pub fn api_player_field_actions(
    plan: &ApiExecutionPlan,
    uuid: u128,
    name: Option<&str>,
    is_anchor: bool,
) -> (
    rr_api::PlayerFieldAction,
    rr_api::PlayerFieldAction,
    rr_api::PlayerFieldAction,
) {
    let mut health = rr_api::PlayerFieldAction::Default;
    let mut hunger = rr_api::PlayerFieldAction::Default;
    let mut exp = rr_api::PlayerFieldAction::Default;
    if !plan.has_players {
        return (health, hunger, exp);
    }
    for pr in plan.matching_player_rules(uuid, name, is_anchor).into_iter().rev() {
        if pr.health != rr_api::PlayerFieldAction::Default {
            health = pr.health;
        }
        if pr.hunger != rr_api::PlayerFieldAction::Default {
            hunger = pr.hunger;
        }
        if pr.experience != rr_api::PlayerFieldAction::Default {
            exp = pr.experience;
        }
    }
    (health, hunger, exp)
}

pub fn api_resolve_f32(
    action: rr_api::PlayerFieldAction,
    live: f32,
    snap: f32,
    default_restore: bool,
    is_death: bool,
) -> f32 {
    match action {
        rr_api::PlayerFieldAction::Overwrite => snap,
        rr_api::PlayerFieldAction::PreserveLive => live,
        rr_api::PlayerFieldAction::PreserveOnDeath => {
            if is_death {
                live
            } else if default_restore {
                snap
            } else {
                live
            }
        }
        rr_api::PlayerFieldAction::KeepHigher => live.max(snap),
        rr_api::PlayerFieldAction::KeepLower => live.min(snap),
        rr_api::PlayerFieldAction::Default => {
            if default_restore {
                snap
            } else {
                live
            }
        }
    }
}

pub fn api_resolve_i32(
    action: rr_api::PlayerFieldAction,
    live: i32,
    snap: i32,
    default_restore: bool,
    is_death: bool,
) -> i32 {
    match action {
        rr_api::PlayerFieldAction::Overwrite => snap,
        rr_api::PlayerFieldAction::PreserveLive => live,
        rr_api::PlayerFieldAction::PreserveOnDeath => {
            if is_death {
                live
            } else if default_restore {
                snap
            } else {
                live
            }
        }
        rr_api::PlayerFieldAction::KeepHigher => live.max(snap),
        rr_api::PlayerFieldAction::KeepLower => live.min(snap),
        rr_api::PlayerFieldAction::Default => {
            if default_restore {
                snap
            } else {
                live
            }
        }
    }
}

pub fn api_player_inv_modes(
    plan: &ApiExecutionPlan,
    uuid: u128,
    name: Option<&str>,
    is_anchor: bool,
) -> (
    rr_api::InventoryRestoreMode,
    rr_api::InventoryRestoreMode,
    rr_api::EffectsRestoreMode,
) {
    let mut inv = rr_api::InventoryRestoreMode::Default;
    let mut ec = rr_api::InventoryRestoreMode::Default;
    let mut eff = rr_api::EffectsRestoreMode::Default;
    if !plan.has_players {
        return (inv, ec, eff);
    }
    for pr in plan.matching_player_rules(uuid, name, is_anchor).into_iter().rev() {
        if !matches!(pr.inventory, rr_api::InventoryRestoreMode::Default) {
            inv = pr.inventory.clone();
        }
        if !matches!(pr.ender_chest, rr_api::InventoryRestoreMode::Default) {
            ec = pr.ender_chest.clone();
        }
        if !matches!(pr.effects, rr_api::EffectsRestoreMode::Default) {
            eff = pr.effects.clone();
        }
    }
    (inv, ec, eff)
}

pub fn api_merge_inventory_slots(
    mode: &rr_api::InventoryRestoreMode,
    player_uuid: u128,
    is_ender_chest: bool,
    live: &[Option<ItemStack>],
    snap: &[Option<ItemStack>],
    default_restore: bool,
    is_scrub: bool,
) -> Vec<Option<ItemStack>> {
    let len = live.len().max(snap.len());
    let mut out = Vec::with_capacity(len);
    for idx in 0..len {
        let l = live.get(idx).and_then(|o| o.as_ref());
        let s = snap.get(idx).and_then(|o| o.as_ref());
        let chosen: Option<ItemStack> = match mode {
            rr_api::InventoryRestoreMode::Default => {
                if default_restore { s.cloned() } else { l.cloned() }
            }
            rr_api::InventoryRestoreMode::Overwrite => s.cloned(),
            rr_api::InventoryRestoreMode::PreserveLive => l.cloned(),
            rr_api::InventoryRestoreMode::KeepMatchingItems(matcher) => {
                if let Some(st) = l
                    && matcher.matches(&st.item.to_string())
                {
                    Some(st.clone())
                } else {
                    s.cloned()
                }
            }
            rr_api::InventoryRestoreMode::KeepSlots(slots) => {
                if slots.contains(&idx) { l.cloned() } else { s.cloned() }
            }
            rr_api::InventoryRestoreMode::RestoreOnlySlots(slots) => {
                if slots.contains(&idx) { s.cloned() } else { l.cloned() }
            }
            rr_api::InventoryRestoreMode::KeepHotbar => {
                if !is_ender_chest && idx < 9 { l.cloned() } else { s.cloned() }
            }
            rr_api::InventoryRestoreMode::KeepArmorAndOffhand => s.cloned(),
            rr_api::InventoryRestoreMode::Callback(cb) => {
                let li_id = l.map(|st| st.item.to_string());
                let si_id = s.map(|st| st.item.to_string());
                let ctx = rr_api::InventoryEvalCtx {
                    player_uuid,
                    slot: idx,
                    is_ender_chest,
                    live_item: l.map(|st| rr_api::InventoryItemInfo {
                        slot: idx,
                        item_id: li_id.as_deref().unwrap_or(""),
                        count: st.count,
                    }),
                    snapshot_item: s.map(|st| rr_api::InventoryItemInfo {
                        slot: idx,
                        item_id: si_id.as_deref().unwrap_or(""),
                        count: st.count,
                    }),
                    is_scrub,
                };
                match cb(&ctx) {
                    rr_api::InventorySlotResolution::KeepLive => l.cloned(),
                    rr_api::InventorySlotResolution::UseSnapshot => s.cloned(),
                    rr_api::InventorySlotResolution::Clear => None,
                    rr_api::InventorySlotResolution::Default => {
                        if default_restore { s.cloned() } else { l.cloned() }
                    }
                }
            }
        };
        out.push(chosen);
    }
    out
}

pub fn api_merge_armor_and_offhand(
    mode: &rr_api::InventoryRestoreMode,
    live_armor: &[Option<ItemStack>; 4],
    snap_armor: &[Option<ItemStack>; 4],
    live_offhand: &Option<ItemStack>,
    snap_offhand: &Option<ItemStack>,
    default_restore: bool,
) -> ([Option<ItemStack>; 4], Option<ItemStack>) {
    let pick = |l: Option<&ItemStack>, s: Option<&ItemStack>| -> Option<ItemStack> {
        match mode {
            rr_api::InventoryRestoreMode::PreserveLive
            | rr_api::InventoryRestoreMode::KeepArmorAndOffhand => l.cloned(),
            rr_api::InventoryRestoreMode::Overwrite => s.cloned(),
            rr_api::InventoryRestoreMode::KeepMatchingItems(matcher) => {
                if let Some(st) = l
                    && matcher.matches(&st.item.to_string())
                {
                    Some(st.clone())
                } else {
                    s.cloned()
                }
            }
            rr_api::InventoryRestoreMode::RestoreOnlySlots(_) => l.cloned(),
            _ => {
                if default_restore {
                    s.cloned()
                } else {
                    l.cloned()
                }
            }
        }
    };
    let armor = std::array::from_fn(|i| pick(live_armor[i].as_ref(), snap_armor[i].as_ref()));
    let off = pick(live_offhand.as_ref(), snap_offhand.as_ref());
    (armor, off)
}

fn effect_id_matches(matcher: &rr_api::IdMatcher, eff_id: &str) -> bool {
    if matcher.matches(eff_id) {
        return true;
    }
    if !eff_id.contains(':') {
        let full = format!("minecraft:{eff_id}");
        if matcher.matches(&full) {
            return true;
        }
    }
    false
}

pub fn api_merge_potion_effects(
    mode: &rr_api::EffectsRestoreMode,
    live: &[EffectInstance],
    snap: &[EffectInstance],
    default_restore: bool,
) -> Vec<EffectInstance> {
    match mode {
        rr_api::EffectsRestoreMode::Default => {
            if default_restore { snap.to_vec() } else { live.to_vec() }
        }
        rr_api::EffectsRestoreMode::Overwrite => snap.to_vec(),
        rr_api::EffectsRestoreMode::PreserveLive => live.to_vec(),
        rr_api::EffectsRestoreMode::KeepMatching(matcher) => {
            let mut out: Vec<EffectInstance> = snap
                .iter()
                .filter(|e| !effect_id_matches(matcher, e.id))
                .cloned()
                .collect();
            for e in live {
                if effect_id_matches(matcher, e.id) {
                    out.push(e.clone());
                }
            }
            out
        }
        rr_api::EffectsRestoreMode::ExcludeMatching(matcher) => snap
            .iter()
            .filter(|e| !effect_id_matches(matcher, e.id))
            .cloned()
            .collect(),
    }
}
