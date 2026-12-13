use super::super::{Dim, Game};
use super::api_eval::ApiExecutionPlan;
use super::snapshots::get_rollback_epoch;
use super::types::{is_valid_slot_name, with_state};
use rreturn::api as rr_api;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug)]
pub struct ClientPolicyHint {
    pub epoch: u64,
    pub client_ui: bool,
    pub client_chat: bool,
    pub client_camera: bool,
    pub skip_client_ui: bool,
    pub silent_chat: bool,
}

impl ClientPolicyHint {
    pub fn from_plan(epoch: u64, plan: &ApiExecutionPlan) -> Self {
        Self {
            epoch,
            client_ui: plan.ext_policy.client_ui,
            client_chat: plan.ext_policy.client_chat,
            client_camera: plan.ext_policy.client_camera,
            skip_client_ui: plan.skip_client_ui,
            silent_chat: plan.silent_chat,
        }
    }
}

thread_local! {
    static SAVE_REASON_STACK: RefCell<Vec<rr_api::SaveReason>> = const { RefCell::new(Vec::new()) };
    static ROLLBACK_CTX_STACK: RefCell<Vec<(rr_api::RollbackReason, Option<rr_api::RollbackOverrides>)>> = const { RefCell::new(Vec::new()) };
    static ACTIVE_API_PLAN: RefCell<Option<Arc<ApiExecutionPlan>>> = const { RefCell::new(None) };
}

static PENDING_SCRUB_OVERRIDES: OnceLock<Mutex<Option<rr_api::RollbackOverrides>>> =
    OnceLock::new();
static LAST_CLIENT_HINT: OnceLock<Mutex<Option<ClientPolicyHint>>> = OnceLock::new();
static PENDING_CLIENT_SYNC: OnceLock<Mutex<Option<(String, ClientPolicyHint)>>> = OnceLock::new();
static DEATH_DEDUP: OnceLock<Mutex<Option<(u128, std::time::Instant, DeathDecisionCached)>>> =
    OnceLock::new();
static PENDING_DEATH_CTX: OnceLock<Mutex<Option<(Option<String>, Option<rr_api::RollbackOverrides>)>>> =
    OnceLock::new();

#[derive(Clone)]
pub enum DeathDecisionCached {
    Proceed {
        slot_override: Option<String>,
        overrides: Option<rr_api::RollbackOverrides>,
    },
    Cancel,
}

fn death_dedup_lock() -> &'static Mutex<Option<(u128, std::time::Instant, DeathDecisionCached)>> {
    DEATH_DEDUP.get_or_init(|| Mutex::new(None))
}

fn pending_death_ctx_lock() -> &'static Mutex<Option<(Option<String>, Option<rr_api::RollbackOverrides>)>> {
    PENDING_DEATH_CTX.get_or_init(|| Mutex::new(None))
}

pub fn api_intercept_death_once(
    victim_uuid: u128,
    victim_name: &str,
    is_anchor: bool,
    active_slot: &str,
    game_time: i64,
) -> DeathInterceptOutcome {
    if !rr_api::has_interceptors() {
        return DeathInterceptOutcome::Proceed {
            slot_override: None,
            overrides: None,
        };
    }
    if let Ok(g) = death_dedup_lock().lock()
        && let Some((u, at, ref cached)) = *g
        && u == victim_uuid
        && at.elapsed().as_millis() < 500
    {
        return match cached {
            DeathDecisionCached::Proceed {
                slot_override,
                overrides,
            } => DeathInterceptOutcome::Proceed {
                slot_override: slot_override.clone(),
                overrides: overrides.clone(),
            },
            DeathDecisionCached::Cancel => DeathInterceptOutcome::Cancel,
        };
    }
    let out = api_on_death_intercepted(victim_uuid, victim_name, is_anchor, active_slot, game_time);
    let cached = match &out {
        DeathInterceptOutcome::Proceed {
            slot_override,
            overrides,
        } => DeathDecisionCached::Proceed {
            slot_override: slot_override.clone(),
            overrides: overrides.clone(),
        },
        DeathInterceptOutcome::Cancel => DeathDecisionCached::Cancel,
    };
    if let Ok(mut g) = death_dedup_lock().lock() {
        *g = Some((victim_uuid, std::time::Instant::now(), cached));
    }
    out
}

pub fn clear_death_intercept_dedup() {
    if let Ok(mut g) = death_dedup_lock().lock() {
        *g = None;
    }
}

pub fn store_pending_death_ctx(
    slot_override: Option<String>,
    overrides: Option<rr_api::RollbackOverrides>,
) {
    if let Ok(mut g) = pending_death_ctx_lock().lock() {
        *g = Some((slot_override, overrides));
    }
}

pub fn take_pending_death_ctx() -> Option<(Option<String>, Option<rr_api::RollbackOverrides>)> {
    pending_death_ctx_lock().lock().ok().and_then(|mut g| g.take())
}

fn scrub_overrides_lock() -> &'static Mutex<Option<rr_api::RollbackOverrides>> {
    PENDING_SCRUB_OVERRIDES.get_or_init(|| Mutex::new(None))
}

fn client_hint_lock() -> &'static Mutex<Option<ClientPolicyHint>> {
    LAST_CLIENT_HINT.get_or_init(|| Mutex::new(None))
}

fn pending_client_sync_lock() -> &'static Mutex<Option<(String, ClientPolicyHint)>> {
    PENDING_CLIENT_SYNC.get_or_init(|| Mutex::new(None))
}

pub struct ApiSaveReasonGuard {
    active: bool,
}

impl ApiSaveReasonGuard {
    pub fn push(reason: rr_api::SaveReason) -> Self {
        SAVE_REASON_STACK.with(|s| s.borrow_mut().push(reason));
        Self { active: true }
    }
}

impl Drop for ApiSaveReasonGuard {
    fn drop(&mut self) {
        if self.active {
            SAVE_REASON_STACK.with(|s| {
                let _ = s.borrow_mut().pop();
            });
        }
    }
}

pub struct ApiRollbackCtxGuard {
    active: bool,
}

impl ApiRollbackCtxGuard {
    pub fn push(
        reason: rr_api::RollbackReason,
        overrides: Option<rr_api::RollbackOverrides>,
    ) -> Self {
        ROLLBACK_CTX_STACK.with(|s| s.borrow_mut().push((reason, overrides)));
        Self { active: true }
    }
}

impl Drop for ApiRollbackCtxGuard {
    fn drop(&mut self) {
        if self.active {
            ROLLBACK_CTX_STACK.with(|s| {
                let _ = s.borrow_mut().pop();
            });
        }
    }
}

pub struct ApiActivePlanGuard {
    prev: Option<Arc<ApiExecutionPlan>>,
}

impl ApiActivePlanGuard {
    pub fn push(plan: Arc<ApiExecutionPlan>) -> Self {
        let prev = ACTIVE_API_PLAN.with(|cell| cell.borrow_mut().replace(plan));
        Self { prev }
    }
}

impl Drop for ApiActivePlanGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        ACTIVE_API_PLAN.with(|cell| *cell.borrow_mut() = prev);
    }
}

pub fn current_save_reason(default_reason: rr_api::SaveReason) -> rr_api::SaveReason {
    SAVE_REASON_STACK.with(|s| s.borrow().last().cloned().unwrap_or(default_reason))
}

pub fn current_rollback_ctx(
    is_scrub: bool,
    target_game_time: i64,
    is_death: bool,
    victim_uuid: Option<u128>,
) -> (rr_api::RollbackReason, Option<rr_api::RollbackOverrides>) {
    ROLLBACK_CTX_STACK.with(|s| {
        if let Some((r, o)) = s.borrow().last() {
            return (r.clone(), o.clone());
        }
        let default_reason = if is_scrub {
            rr_api::RollbackReason::ScrubCommit {
                target_tick: target_game_time,
            }
        } else if is_death {
            rr_api::RollbackReason::DeathRollback { victim_uuid }
        } else {
            rr_api::RollbackReason::CommandLoad
        };
        (default_reason, None)
    })
}

pub fn with_active_api_plan<R>(f: impl FnOnce(Option<&ApiExecutionPlan>) -> R) -> R {
    ACTIVE_API_PLAN.with(|cell| {
        let borrowed = cell.borrow();
        f(borrowed.as_deref())
    })
}

pub fn publish_client_policy_hint(epoch: u64, plan: &ApiExecutionPlan) {
    let hint = ClientPolicyHint::from_plan(epoch, plan);
    if let Ok(mut g) = client_hint_lock().lock() {
        *g = Some(hint);
    }
}

pub fn current_client_policy_hint(game: &Game<'_>, is_scrub: bool) -> ClientPolicyHint {
    let epoch = get_rollback_epoch();
    if let Ok(g) = client_hint_lock().lock()
        && let Some(h) = *g
        && h.epoch == epoch
    {
        return h;
    }
    let base = with_state(|st| if is_scrub { st.scrub_policy } else { st.policy });
    let plan = ApiExecutionPlan::build(base, is_scrub, false, None);
    ClientPolicyHint::from_plan(epoch, &plan)
}

pub fn push_pending_scrub_commit_overrides(overrides: Option<rr_api::RollbackOverrides>) {
    if let Ok(mut g) = scrub_overrides_lock().lock() {
        *g = overrides;
    }
}

pub fn take_pending_scrub_commit_overrides() -> Option<rr_api::RollbackOverrides> {
    scrub_overrides_lock().lock().ok().and_then(|mut g| g.take())
}

pub fn queue_client_rollback_sync(slot: &str, hint: ClientPolicyHint) {
    if let Ok(mut g) = pending_client_sync_lock().lock() {
        *g = Some((slot.to_owned(), hint));
    }
}

pub fn take_pending_client_rollback_sync() -> Option<(String, ClientPolicyHint)> {
    pending_client_sync_lock()
        .lock()
        .ok()
        .and_then(|mut g| g.take())
}

pub fn api_before_save(
    game: &Game<'_>,
    reason: &rr_api::SaveReason,
    slot: &str,
    queue_disk: bool,
    silent_chat: bool,
) -> Result<(bool, bool), String> {
    if !rr_api::has_interceptors() {
        return Ok((queue_disk, silent_chat));
    }
    let player_count = game
        .lan
        .as_ref()
        .map_or(usize::from(game.player.is_some()), |h| h.hub.guests.len());
    let mut ctx = rr_api::PreSaveContext {
        reason: reason.clone(),
        slot: slot.to_owned(),
        game_time: game.world.game_time,
        day_time: game.world.day_time,
        active_dim: game.dim.id().to_owned(),
        queue_disk,
        player_count,
        silent_chat,
    };
    for handler in rr_api::snapshot_interceptors() {
        if let rr_api::Decision::Cancel(msg) = handler.before_save(&mut ctx) {
            return Err(msg);
        }
    }
    Ok((ctx.queue_disk, ctx.silent_chat))
}

pub fn api_after_save(
    reason: &rr_api::SaveReason,
    slot: &str,
    game_time: i64,
    success: bool,
    chunks_captured: usize,
    entities_captured: usize,
    duration_ms: f64,
) {
    if !rr_api::has_interceptors() {
        return;
    }
    let ctx = rr_api::PostSaveContext {
        reason: reason.clone(),
        slot: slot.to_owned(),
        game_time,
        success,
        chunks_captured,
        entities_captured,
        duration_ms,
    };
    for handler in rr_api::snapshot_interceptors() {
        handler.after_save(&ctx);
    }
}

pub fn api_before_rollback(
    game: &Game<'_>,
    reason: &rr_api::RollbackReason,
    slot: &str,
    target_game_time: i64,
    target_dim_id: &str,
    is_scrub: bool,
    initial_overrides: Option<rr_api::RollbackOverrides>,
) -> Result<(String, Option<Dim>, rr_api::RollbackOverrides), String> {
    let mut overrides = initial_overrides.unwrap_or_default();
    if !rr_api::has_interceptors() {
        let eff_slot = overrides
            .slot_override
            .clone()
            .unwrap_or_else(|| slot.to_owned());
        let eff_dim = overrides
            .target_dim_override
            .as_deref()
            .map(Dim::from_id);
        return Ok((eff_slot, eff_dim, overrides));
    }
    let mut ctx = rr_api::PreRollbackContext {
        reason: reason.clone(),
        slot: slot.to_owned(),
        target_game_time,
        live_game_time: game.world.game_time,
        live_dim: game.dim.id().to_owned(),
        target_dim: target_dim_id.to_owned(),
        is_scrub,
        overrides,
    };
    for handler in rr_api::snapshot_interceptors() {
        let dec = if is_scrub {
            handler.before_scrub_commit(&mut ctx)
        } else {
            handler.before_rollback(&mut ctx)
        };
        if let rr_api::Decision::Cancel(msg) = dec {
            return Err(msg);
        }
    }
    overrides = ctx.overrides;
    let eff_slot = overrides
        .slot_override
        .clone()
        .unwrap_or(ctx.slot);
    let eff_dim = overrides
        .target_dim_override
        .as_deref()
        .or_else(|| {
            (ctx.target_dim != target_dim_id).then_some(ctx.target_dim.as_str())
        })
        .map(Dim::from_id);
    Ok((eff_slot, eff_dim, overrides))
}

pub fn api_after_rollback(
    reason: &rr_api::RollbackReason,
    slot: &str,
    target_game_time: i64,
    target_dim_id: &str,
    is_scrub: bool,
    success: bool,
    chunks_changed: usize,
    entities_present: usize,
    duration_ms: f64,
) {
    if !rr_api::has_interceptors() {
        return;
    }
    let ctx = rr_api::PostRollbackContext {
        reason: reason.clone(),
        slot: slot.to_owned(),
        target_game_time,
        target_dim: target_dim_id.to_owned(),
        is_scrub,
        success,
        chunks_changed,
        entities_present,
        duration_ms,
    };
    for handler in rr_api::snapshot_interceptors() {
        if is_scrub {
            handler.after_scrub_commit(&ctx);
        } else {
            handler.after_rollback(&ctx);
        }
    }
}

pub enum DeathInterceptOutcome {
    Proceed {
        slot_override: Option<String>,
        overrides: Option<rr_api::RollbackOverrides>,
    },
    Cancel,
}

pub fn api_on_death_intercepted(
    victim_uuid: u128,
    victim_name: &str,
    is_anchor: bool,
    active_slot: &str,
    game_time: i64,
) -> DeathInterceptOutcome {
    if !rr_api::has_interceptors() {
        return DeathInterceptOutcome::Proceed {
            slot_override: None,
            overrides: None,
        };
    }
    let mut ctx = rr_api::DeathInterceptContext {
        victim_uuid,
        victim_name: victim_name.to_owned(),
        is_anchor,
        active_slot: active_slot.to_owned(),
        game_time,
        overrides: None,
    };
    let mut slot_override = None;
    for handler in rr_api::snapshot_interceptors() {
        match handler.on_death_intercepted(&mut ctx) {
            rr_api::DeathDecision::Proceed => {}
            rr_api::DeathDecision::CancelRollback(_) => return DeathInterceptOutcome::Cancel,
            rr_api::DeathDecision::RedirectSlot(s) => {
                if is_valid_slot_name(s.trim()) {
                    slot_override = Some(s.trim().to_owned());
                }
            }
        }
    }
    DeathInterceptOutcome::Proceed {
        slot_override,
        overrides: ctx.overrides,
    }
}

pub fn api_before_scrub_start(
    anchor_tick: i64,
    min_tick: i64,
    max_tick: i64,
    active_dim: &str,
) -> Result<(), String> {
    if !rr_api::has_interceptors() {
        return Ok(());
    }
    let mut ctx = rr_api::ScrubStartContext {
        anchor_tick,
        min_tick,
        max_tick,
        active_dim: active_dim.to_owned(),
    };
    for handler in rr_api::snapshot_interceptors() {
        if let rr_api::Decision::Cancel(msg) = handler.before_scrub_start(&mut ctx) {
            return Err(msg);
        }
    }
    Ok(())
}

pub fn api_on_scrub_seek(
    anchor_tick: i64,
    current_tick: f64,
    min_tick: i64,
    max_tick: i64,
    playing: bool,
    speed: f64,
) {
    if !rr_api::has_interceptors() {
        return;
    }
    let ctx = rr_api::ScrubSeekContext {
        anchor_tick,
        current_tick,
        min_tick,
        max_tick,
        playing,
        speed,
    };
    for handler in rr_api::snapshot_interceptors() {
        handler.on_scrub_seek(&ctx);
    }
}

pub fn api_on_scrub_cancel(anchor_tick: i64, abandoned_tick: f64) {
    if !rr_api::has_interceptors() {
        return;
    }
    let ctx = rr_api::ScrubCancelContext {
        anchor_tick,
        abandoned_tick,
    };
    for handler in rr_api::snapshot_interceptors() {
        handler.on_scrub_cancel(&ctx);
    }
}

pub fn api_on_slot_deleted(slot: &str) {
    if !rr_api::has_interceptors() {
        return;
    }
    for handler in rr_api::snapshot_interceptors() {
        handler.on_slot_deleted(slot);
    }
}

pub fn publish_client_hint_from_last() -> Option<ClientPolicyHint> {
    client_hint_lock().lock().ok().and_then(|g| *g)
}

pub fn api_resolve_rollback_dim_with_plan_inner(
    game: &Game<'_>,
    snap_active_dim_is_present: bool,
    fallback_dim: Dim,
    plan: &ApiExecutionPlan,
    dim_override: Option<Dim>,
) -> Dim {
    if let Some(d) = dim_override {
        return d;
    }
    let _ = snap_active_dim_is_present;
    if plan.ext_policy.core.player_position {
        fallback_dim
    } else {
        game.dim
    }
}
