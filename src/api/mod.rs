/// Public Horizon-facing Mod API for RReturn.
///
/// External native mods declare `rreturn = "^0.2"` under `[dependencies]` in `horizon-mod.toml`
/// and use this module to selectively control what RReturn captures, preserves, merges, vetoes,
/// or restores across checkpoints, slots, death rollbacks, and interactive time scrubbing.
pub const API_VERSION: u32 = 1;

pub mod hooks;
pub mod nbt;
pub mod registry;
pub mod rules;
pub mod selectors;

#[cfg(test)]
mod tests;

pub use hooks::*;
pub use nbt::*;
pub use registry::*;
pub use rules::*;
pub use selectors::*;

pub mod prelude {
    pub use super::{
        API_VERSION, ActionOutcome, ApiTag, AttachmentAction, AttachmentHolderKind,
        AttachmentRule, AttachmentSelector, BlockAction, BlockEntityAction, BlockEntityResolution,
        BlockEntityRule, BlockResolution, BlockRule, CaptureStateContext, Decision, DeathDecision,
        DeathInterceptContext, DimSelector, EffectsRestoreMode, EntityAction, EntityFamily,
        EntityFieldMask, EntityPatch, EntityResolution, EntityRule, EntitySelector, GlobalAction,
        GlobalRule, GlobalTarget, IdMatcher, InventoryRestoreMode, InventorySlotResolution,
        PlanPreview, PlayerFieldAction, PlayerResolution, PlayerRule, PlayerSelector,
        PolicyOverrideMap, PostRollbackContext, PostSaveContext, PreRollbackContext,
        PreSaveContext, RegionSelector, RestoreStateContext, RollbackOverrides, RollbackReason,
        RollbackRequestOptions, RuleBuilder, RuleHandle, RuleSpec, RuleSummary,
        RuntimeStatusSnapshot, SaveReason, SaveRequestOptions, Scope, ScrubCancelContext,
        ScrubSeekContext, ScrubStartContext, StateProvider, TimelineInterceptor, TimelineMode,
        clear_rules, list_rules, preview_plan, register_interceptor, register_rule,
        register_state_provider, request_checkout, request_commit, request_rollback, request_save,
        request_scrub_cancel, request_scrub_commit, request_scrub_seek, request_scrub_start,
        request_slot_copy, request_slot_delete, request_switch_branch, runtime_status,
        set_rule_enabled, unregister_interceptor, unregister_mod_rules, unregister_rule,
        unregister_state_provider,
    };
}
