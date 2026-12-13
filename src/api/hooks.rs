use super::rules::{PolicyOverrideMap, RuleSpec};
use super::selectors::Scope;
use std::collections::BTreeMap;

/// Cause of a checkpoint/slot save operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveReason {
    Hotkey,
    Command,
    SlotSave,
    Autosave,
    BossDefeat,
    Api { caller_mod: String, tag: String },
}

/// Cause of a timeline restore / scrub commit operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RollbackReason {
    DeathRollback { victim_uuid: Option<u128> },
    HotkeyLoad,
    CommandLoad,
    SlotLoad,
    ScrubCommit { target_tick: i64 },
    Api { caller_mod: String, tag: String },
}

/// Decision returned by pre-execution interceptors.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Decision {
    #[default]
    Allow,
    Cancel(String),
}

/// Decision returned by death rollback interception hooks.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum DeathDecision {
    #[default]
    Proceed,
    CancelRollback(String),
    RedirectSlot(String),
}

/// Per-operation overrides attached either programmatically or in `before_rollback`.
#[derive(Clone, Default, Debug)]
pub struct RollbackOverrides {
    pub slot_override: Option<String>,
    pub target_dim_override: Option<String>,
    pub policy: PolicyOverrideMap,
    pub extra_rules: Vec<RuleSpec>,
    pub skip_client_ui: Option<bool>,
    pub silent_chat: bool,
    pub suppress_unloaded_chunks: bool,
}

#[derive(Clone, Debug)]
pub struct PreSaveContext {
    pub reason: SaveReason,
    pub slot: String,
    pub game_time: i64,
    pub day_time: i64,
    pub active_dim: String,
    pub queue_disk: bool,
    pub player_count: usize,
    pub silent_chat: bool,
}

#[derive(Clone, Debug)]
pub struct PostSaveContext {
    pub reason: SaveReason,
    pub slot: String,
    pub game_time: i64,
    pub success: bool,
    pub chunks_captured: usize,
    pub entities_captured: usize,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct PreRollbackContext {
    pub reason: RollbackReason,
    pub slot: String,
    pub target_game_time: i64,
    pub live_game_time: i64,
    pub live_dim: String,
    pub target_dim: String,
    pub is_scrub: bool,
    pub overrides: RollbackOverrides,
}

#[derive(Clone, Debug)]
pub struct PostRollbackContext {
    pub reason: RollbackReason,
    pub slot: String,
    pub target_game_time: i64,
    pub target_dim: String,
    pub is_scrub: bool,
    pub success: bool,
    pub chunks_changed: usize,
    pub entities_present: usize,
    pub duration_ms: f64,
}

#[derive(Clone, Debug)]
pub struct DeathInterceptContext {
    pub victim_uuid: u128,
    pub victim_name: String,
    pub is_anchor: bool,
    pub active_slot: String,
    pub game_time: i64,
    pub overrides: Option<RollbackOverrides>,
}

#[derive(Clone, Debug)]
pub struct ScrubStartContext {
    pub anchor_tick: i64,
    pub min_tick: i64,
    pub max_tick: i64,
    pub active_dim: String,
}

#[derive(Clone, Debug)]
pub struct ScrubSeekContext {
    pub anchor_tick: i64,
    pub current_tick: f64,
    pub min_tick: i64,
    pub max_tick: i64,
    pub playing: bool,
    pub speed: f64,
}

#[derive(Clone, Debug)]
pub struct ScrubCancelContext {
    pub anchor_tick: i64,
    pub abandoned_tick: f64,
}

/// Context passed when capturing a custom mod state payload alongside a checkpoint.
#[derive(Clone, Debug)]
pub struct CaptureStateContext {
    pub slot: String,
    pub reason: SaveReason,
    pub game_time: i64,
    pub day_time: i64,
    pub active_dim: String,
    pub is_scrub: bool,
}

/// Context passed when restoring a custom mod state payload during rollback/scrub commit.
#[derive(Clone, Debug)]
pub struct RestoreStateContext {
    pub slot: String,
    pub reason: RollbackReason,
    pub target_game_time: i64,
    pub active_dim: String,
    pub is_scrub: bool,
}

/// Lifecycle interceptor trait for inspecting, vetoing, or dynamically customizing timeline actions.
#[allow(unused_variables)]
pub trait TimelineInterceptor: Send + Sync {
    fn id(&self) -> &str;
    fn priority(&self) -> i32 {
        0
    }
    fn scope(&self) -> Scope {
        Scope::Process
    }
    fn before_save(&self, ctx: &mut PreSaveContext) -> Decision {
        Decision::Allow
    }
    fn after_save(&self, ctx: &PostSaveContext) {}
    fn before_rollback(&self, ctx: &mut PreRollbackContext) -> Decision {
        Decision::Allow
    }
    fn after_rollback(&self, ctx: &PostRollbackContext) {}
    fn on_death_intercepted(&self, ctx: &mut DeathInterceptContext) -> DeathDecision {
        DeathDecision::Proceed
    }
    fn before_scrub_start(&self, ctx: &mut ScrubStartContext) -> Decision {
        Decision::Allow
    }
    fn on_scrub_seek(&self, ctx: &ScrubSeekContext) {}
    fn before_scrub_commit(&self, ctx: &mut PreRollbackContext) -> Decision {
        Decision::Allow
    }
    fn after_scrub_commit(&self, ctx: &PostRollbackContext) {}
    fn on_scrub_cancel(&self, ctx: &ScrubCancelContext) {}
    fn on_slot_deleted(&self, slot: &str) {}
}

/// Synchronized state contributor allowing any mod to participate natively in checkpoints,
/// disk persistence, rollbacks, and time scrubbing.
#[allow(unused_variables)]
pub trait StateProvider: Send + Sync {
    /// Namespaced ID such as `"mymod:mana_network"`.
    fn id(&self) -> &str;
    fn scope(&self) -> Scope {
        Scope::Process
    }
    /// Captures arbitrary binary state for checkpoints and disk saves.
    fn capture(&self, ctx: &CaptureStateContext) -> Option<Vec<u8>>;
    /// Restores state when rolling back to a checkpoint or committing a scrub frame.
    fn restore(&self, ctx: &RestoreStateContext, payload: Option<&[u8]>);
    /// Optional per-tick capture during live play when time scrubbing is active.
    fn capture_scrub_tick(&self, tick: i64) -> Option<Vec<u8>> {
        None
    }
    /// Optional live preview update while user scrubs frames interactively.
    fn preview_scrub_tick(&self, tick: i64, payload: Option<&[u8]>) {}
}

/// Options for programmatic save requests.
#[derive(Clone, Debug, Default)]
pub struct SaveRequestOptions {
    pub caller_mod: String,
    pub tag: String,
    pub queue_disk: bool,
    pub select_slot: bool,
    pub silent_chat: bool,
}

impl SaveRequestOptions {
    pub fn new(caller_mod: impl Into<String>) -> Self {
        Self {
            caller_mod: caller_mod.into(),
            tag: String::new(),
            queue_disk: true,
            select_slot: true,
            silent_chat: true,
        }
    }
}

/// Options for programmatic rollback requests.
#[derive(Clone, Default)]
pub struct RollbackRequestOptions {
    pub caller_mod: String,
    pub tag: String,
    pub select_slot: bool,
    pub overrides: RollbackOverrides,
}

impl RollbackRequestOptions {
    pub fn new(caller_mod: impl Into<String>) -> Self {
        Self {
            caller_mod: caller_mod.into(),
            tag: String::new(),
            select_slot: true,
            overrides: RollbackOverrides::default(),
        }
    }
}

/// Result delivered when a queued API command completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOutcome {
    pub request_id: u64,
    pub ok: bool,
    pub message: String,
    pub target_tick: Option<i64>,
}

/// Dry-run preview summarizing what active rules and overrides will be applied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanPreview {
    pub slot: String,
    pub mode: String,
    pub active_rules: Vec<String>,
    pub policy_overrides: BTreeMap<String, bool>,
    pub block_rule_count: usize,
    pub block_entity_rule_count: usize,
    pub entity_rule_count: usize,
    pub player_rule_count: usize,
    pub attachment_rule_count: usize,
    pub global_rule_count: usize,
}

/// Read-only snapshot of live RReturn engine state.
#[derive(Clone, Debug, Default)]
pub struct RuntimeStatusSnapshot {
    pub world_active: bool,
    pub game_time: i64,
    pub day_time: i64,
    pub active_dim: String,
    pub current_slot: String,
    pub head_state: String,
    pub current_branch: Option<String>,
    pub head_commit: Option<String>,
    pub has_checkpoint: bool,
    pub has_autosave: bool,
    pub memory_slots: Vec<String>,
    pub scrub_enabled: bool,
    pub is_scrubbing: bool,
    pub scrub_range: Option<(i64, i64)>,
    pub scrub_cursor: Option<f64>,
    pub active_rule_count: usize,
    pub state_provider_count: usize,
    pub interceptor_count: usize,
    pub last_rollback_ms: Option<f64>,
    pub last_save_ms: Option<f64>,
}
