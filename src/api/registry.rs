use super::hooks::*;
use super::rules::*;
use super::selectors::{Scope, TimelineMode};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub type ActionCompletion = Box<dyn FnOnce(ActionOutcome) + Send>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSummary {
    pub id: String,
    pub mod_id: String,
    pub priority: i32,
    pub enabled: bool,
    pub mode: TimelineMode,
    pub scope: Scope,
    pub policy_count: usize,
    pub block_rules: usize,
    pub block_entity_rules: usize,
    pub entity_rules: usize,
    pub player_rules: usize,
    pub attachment_rules: usize,
    pub global_rules: usize,
}

impl From<&RuleSpec> for RuleSummary {
    fn from(r: &RuleSpec) -> Self {
        Self {
            id: r.id.clone(),
            mod_id: r.mod_id.clone(),
            priority: r.priority,
            enabled: r.enabled,
            mode: r.mode,
            scope: r.scope,
            policy_count: r.policy.values.len(),
            block_rules: r.blocks.len(),
            block_entity_rules: r.block_entities.len(),
            entity_rules: r.entities.len(),
            player_rules: r.players.len(),
            attachment_rules: r.attachments.len(),
            global_rules: r.globals.len(),
        }
    }
}

pub enum PendingServerAction {
    Save {
        request_id: u64,
        slot: String,
        options: SaveRequestOptions,
        on_done: Option<ActionCompletion>,
    },
    Rollback {
        request_id: u64,
        slot: String,
        options: RollbackRequestOptions,
        on_done: Option<ActionCompletion>,
    },
    DeleteSlot {
        request_id: u64,
        slot: String,
        on_done: Option<ActionCompletion>,
    },
    CopySlot {
        request_id: u64,
        from: String,
        to: String,
        on_done: Option<ActionCompletion>,
    },
    Commit {
        request_id: u64,
        branch: Option<String>,
        message: String,
        queue_disk: bool,
        on_done: Option<ActionCompletion>,
    },
    SwitchBranch {
        request_id: u64,
        branch: String,
        create: bool,
        on_done: Option<ActionCompletion>,
    },
    CheckoutRevision {
        request_id: u64,
        revision: String,
        on_done: Option<ActionCompletion>,
    },
}

pub enum PendingClientAction {
    ScrubStart {
        request_id: u64,
        on_done: Option<ActionCompletion>,
    },
    ScrubSeek {
        request_id: u64,
        tick: f64,
        on_done: Option<ActionCompletion>,
    },
    ScrubCommit {
        request_id: u64,
        overrides: Option<RollbackOverrides>,
        on_done: Option<ActionCompletion>,
    },
    ScrubCancel {
        request_id: u64,
        on_done: Option<ActionCompletion>,
    },
}

struct RegisteredRule {
    seq: u64,
    spec: RuleSpec,
}

struct RegisteredInterceptor {
    seq: u64,
    handler: Arc<dyn TimelineInterceptor>,
}

#[derive(Default)]
struct HubState {
    next_seq: u64,
    rules: Vec<RegisteredRule>,
    interceptors: Vec<RegisteredInterceptor>,
    providers: Vec<Arc<dyn StateProvider>>,
    server_actions: Vec<PendingServerAction>,
    client_actions: Vec<PendingClientAction>,
    status: RuntimeStatusSnapshot,
}

static HUB: OnceLock<Mutex<HubState>> = OnceLock::new();
static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);
static HAS_RULES: AtomicBool = AtomicBool::new(false);
static HAS_INTERCEPTORS: AtomicBool = AtomicBool::new(false);
static HAS_PROVIDERS: AtomicBool = AtomicBool::new(false);
static HAS_SERVER_ACTIONS: AtomicBool = AtomicBool::new(false);
static HAS_CLIENT_ACTIONS: AtomicBool = AtomicBool::new(false);

fn hub() -> &'static Mutex<HubState> {
    HUB.get_or_init(|| Mutex::new(HubState::default()))
}

fn sync_fast_flags(st: &HubState) {
    HAS_RULES.store(st.rules.iter().any(|r| r.spec.enabled), Ordering::Release);
    HAS_INTERCEPTORS.store(!st.interceptors.is_empty(), Ordering::Release);
    HAS_PROVIDERS.store(!st.providers.is_empty(), Ordering::Release);
    HAS_SERVER_ACTIONS.store(!st.server_actions.is_empty(), Ordering::Release);
    HAS_CLIENT_ACTIONS.store(!st.client_actions.is_empty(), Ordering::Release);
}

#[inline]
pub fn has_active_rules() -> bool {
    HAS_RULES.load(Ordering::Acquire)
}

#[inline]
pub fn has_interceptors() -> bool {
    HAS_INTERCEPTORS.load(Ordering::Acquire)
}

#[inline]
pub fn has_state_providers() -> bool {
    HAS_PROVIDERS.load(Ordering::Acquire)
}

#[inline]
pub fn has_pending_server_actions() -> bool {
    HAS_SERVER_ACTIONS.load(Ordering::Acquire)
}

#[inline]
pub fn has_pending_client_actions() -> bool {
    HAS_CLIENT_ACTIONS.load(Ordering::Acquire)
}

/// Handle returned by [`register_rule`]. Does not unregister automatically on drop unless `unregister()` is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleHandle {
    pub id: String,
}

impl RuleHandle {
    pub fn set_enabled(&self, enabled: bool) -> bool {
        set_rule_enabled(&self.id, enabled)
    }

    pub fn unregister(&self) -> bool {
        unregister_rule(&self.id)
    }
}

/// Registers or replaces a rule by `spec.id`. Higher `priority` runs first.
pub fn register_rule(spec: RuleSpec) -> RuleHandle {
    let id = spec.id.clone();
    if let Ok(mut st) = hub().lock() {
        st.next_seq += 1;
        let seq = st.next_seq;
        if let Some(slot) = st.rules.iter_mut().find(|r| r.spec.id == id) {
            slot.seq = seq;
            slot.spec = spec;
        } else {
            st.rules.push(RegisteredRule { seq, spec });
        }
        st.rules.sort_by(|a, b| {
            b.spec
                .priority
                .cmp(&a.spec.priority)
                .then_with(|| a.seq.cmp(&b.seq))
        });
        sync_fast_flags(&st);
    }
    RuleHandle { id }
}

pub fn set_rule_enabled(id: &str, enabled: bool) -> bool {
    let Ok(mut st) = hub().lock() else {
        return false;
    };
    let mut found = false;
    for r in &mut st.rules {
        if r.spec.id == id {
            r.spec.enabled = enabled;
            found = true;
        }
    }
    sync_fast_flags(&st);
    found
}

pub fn unregister_rule(id: &str) -> bool {
    let Ok(mut st) = hub().lock() else {
        return false;
    };
    let before = st.rules.len();
    st.rules.retain(|r| r.spec.id != id);
    let removed = st.rules.len() != before;
    sync_fast_flags(&st);
    removed
}

pub fn unregister_mod_rules(mod_id: &str) -> usize {
    let Ok(mut st) = hub().lock() else {
        return 0;
    };
    let before = st.rules.len();
    st.rules.retain(|r| r.spec.mod_id != mod_id);
    let removed = before - st.rules.len();
    sync_fast_flags(&st);
    removed
}

pub fn clear_rules() {
    if let Ok(mut st) = hub().lock() {
        st.rules.clear();
        sync_fast_flags(&st);
    }
}

pub fn list_rules() -> Vec<RuleSummary> {
    let Ok(st) = hub().lock() else {
        return Vec::new();
    };
    st.rules.iter().map(|r| RuleSummary::from(&r.spec)).collect()
}

pub fn snapshot_rules(is_scrub: bool) -> Vec<RuleSpec> {
    if !has_active_rules() {
        return Vec::new();
    }
    let Ok(st) = hub().lock() else {
        return Vec::new();
    };
    st.rules
        .iter()
        .filter(|r| r.spec.enabled && r.spec.mode.matches(is_scrub))
        .map(|r| r.spec.clone())
        .collect()
}

pub fn register_interceptor(handler: Arc<dyn TimelineInterceptor>) -> String {
    let id = handler.id().to_owned();
    if let Ok(mut st) = hub().lock() {
        st.next_seq += 1;
        let seq = st.next_seq;
        st.interceptors.retain(|i| i.handler.id() != id);
        st.interceptors.push(RegisteredInterceptor { seq, handler });
        st.interceptors.sort_by(|a, b| {
            b.handler
                .priority()
                .cmp(&a.handler.priority())
                .then_with(|| a.seq.cmp(&b.seq))
        });
        sync_fast_flags(&st);
    }
    id
}

pub fn unregister_interceptor(id: &str) -> bool {
    let Ok(mut st) = hub().lock() else {
        return false;
    };
    let before = st.interceptors.len();
    st.interceptors.retain(|i| i.handler.id() != id);
    let removed = st.interceptors.len() != before;
    sync_fast_flags(&st);
    removed
}

pub fn snapshot_interceptors() -> Vec<Arc<dyn TimelineInterceptor>> {
    if !has_interceptors() {
        return Vec::new();
    }
    let Ok(st) = hub().lock() else {
        return Vec::new();
    };
    st.interceptors
        .iter()
        .map(|i| Arc::clone(&i.handler))
        .collect()
}

pub fn register_state_provider(provider: Arc<dyn StateProvider>) -> String {
    let id = provider.id().to_owned();
    if let Ok(mut st) = hub().lock() {
        st.providers.retain(|p| p.id() != id);
        st.providers.push(provider);
        sync_fast_flags(&st);
    }
    id
}

pub fn unregister_state_provider(id: &str) -> bool {
    let Ok(mut st) = hub().lock() else {
        return false;
    };
    let before = st.providers.len();
    st.providers.retain(|p| p.id() != id);
    let removed = st.providers.len() != before;
    sync_fast_flags(&st);
    removed
}

pub fn snapshot_state_providers() -> Vec<Arc<dyn StateProvider>> {
    if !has_state_providers() {
        return Vec::new();
    }
    let Ok(st) = hub().lock() else {
        return Vec::new();
    };
    st.providers.clone()
}

pub fn preview_plan(
    slot: &str,
    is_scrub: bool,
    extra: Option<&RollbackOverrides>,
) -> PlanPreview {
    let mut rules = snapshot_rules(is_scrub);
    if let Some(ov) = extra {
        rules.extend(ov.extra_rules.iter().filter(|r| r.enabled).cloned());
        rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
    }
    let mut policy_overrides = BTreeMap::new();
    let mut block_rule_count = 0usize;
    let mut block_entity_rule_count = 0usize;
    let mut entity_rule_count = 0usize;
    let mut player_rule_count = 0usize;
    let mut attachment_rule_count = 0usize;
    let mut global_rule_count = 0usize;
    let mut active_rules = Vec::with_capacity(rules.len());
    for r in rules.iter().rev() {
        for (k, &v) in &r.policy.values {
            policy_overrides.insert(k.clone(), v);
        }
    }
    if let Some(ov) = extra {
        for (k, &v) in &ov.policy.values {
            policy_overrides.insert(k.clone(), v);
        }
    }
    for r in &rules {
        active_rules.push(r.id.clone());
        block_rule_count += r.blocks.len();
        block_entity_rule_count += r.block_entities.len();
        entity_rule_count += r.entities.len();
        player_rule_count += r.players.len();
        attachment_rule_count += r.attachments.len();
        global_rule_count += r.globals.len();
    }
    PlanPreview {
        slot: slot.to_owned(),
        mode: if is_scrub { "scrub" } else { "checkpoint" }.to_owned(),
        active_rules,
        policy_overrides,
        block_rule_count,
        block_entity_rule_count,
        entity_rule_count,
        player_rule_count,
        attachment_rule_count,
        global_rule_count,
    }
}

pub fn request_save(
    slot: impl Into<String>,
    options: SaveRequestOptions,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::Save {
            request_id,
            slot: slot.into(),
            options,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_rollback(
    slot: impl Into<String>,
    options: RollbackRequestOptions,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::Rollback {
            request_id,
            slot: slot.into(),
            options,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_slot_delete(
    slot: impl Into<String>,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::DeleteSlot {
            request_id,
            slot: slot.into(),
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_slot_copy(
    from: impl Into<String>,
    to: impl Into<String>,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::CopySlot {
            request_id,
            from: from.into(),
            to: to.into(),
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

/// Queue a commit on `branch` (or current HEAD when `branch` is `None`).
pub fn request_commit(
    branch: Option<impl Into<String>>,
    message: impl Into<String>,
    queue_disk: bool,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::Commit {
            request_id,
            branch: branch.map(Into::into),
            message: message.into(),
            queue_disk,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

/// Queue switching to an existing branch (with rollback) or creating+switching (`create = true`, no rollback).
pub fn request_switch_branch(
    branch: impl Into<String>,
    create: bool,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::SwitchBranch {
            request_id,
            branch: branch.into(),
            create,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

/// Queue checking out a branch, `HEAD~N` revision, or commit ID (and rolling back).
pub fn request_checkout(
    revision: impl Into<String>,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.server_actions.push(PendingServerAction::CheckoutRevision {
            request_id,
            revision: revision.into(),
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_scrub_start(on_done: Option<ActionCompletion>) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.client_actions.push(PendingClientAction::ScrubStart {
            request_id,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_scrub_seek(tick: f64, on_done: Option<ActionCompletion>) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.client_actions.push(PendingClientAction::ScrubSeek {
            request_id,
            tick,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_scrub_commit(
    overrides: Option<RollbackOverrides>,
    on_done: Option<ActionCompletion>,
) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.client_actions.push(PendingClientAction::ScrubCommit {
            request_id,
            overrides,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn request_scrub_cancel(on_done: Option<ActionCompletion>) -> u64 {
    let request_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut st) = hub().lock() {
        st.client_actions.push(PendingClientAction::ScrubCancel {
            request_id,
            on_done,
        });
        sync_fast_flags(&st);
    }
    request_id
}

pub fn take_pending_server_actions() -> Vec<PendingServerAction> {
    if !has_pending_server_actions() {
        return Vec::new();
    }
    let Ok(mut st) = hub().lock() else {
        return Vec::new();
    };
    let out = std::mem::take(&mut st.server_actions);
    sync_fast_flags(&st);
    out
}

pub fn take_pending_client_actions() -> Vec<PendingClientAction> {
    if !has_pending_client_actions() {
        return Vec::new();
    }
    let Ok(mut st) = hub().lock() else {
        return Vec::new();
    };
    let out = std::mem::take(&mut st.client_actions);
    sync_fast_flags(&st);
    out
}

pub fn update_runtime_status(mut status: RuntimeStatusSnapshot) {
    if let Ok(mut st) = hub().lock() {
        status.active_rule_count = st.rules.iter().filter(|r| r.spec.enabled).count();
        status.state_provider_count = st.providers.len();
        status.interceptor_count = st.interceptors.len();
        st.status = status;
    }
}

pub fn runtime_status() -> RuntimeStatusSnapshot {
    let Ok(st) = hub().lock() else {
        return RuntimeStatusSnapshot::default();
    };
    let mut out = st.status.clone();
    out.active_rule_count = st.rules.iter().filter(|r| r.spec.enabled).count();
    out.state_provider_count = st.providers.len();
    out.interceptor_count = st.interceptors.len();
    out
}

pub fn prune_world_scoped() {
    if let Ok(mut st) = hub().lock() {
        st.rules.retain(|r| r.spec.scope != Scope::CurrentWorld);
        st.interceptors
            .retain(|i| i.handler.scope() != Scope::CurrentWorld);
        st.providers.retain(|p| p.scope() != Scope::CurrentWorld);
        st.server_actions.clear();
        st.client_actions.clear();
        st.status = RuntimeStatusSnapshot::default();
        sync_fast_flags(&st);
    }
}
