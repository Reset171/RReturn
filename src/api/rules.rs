use super::nbt::ApiTag;
use super::selectors::*;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Flexible boolean policy overrides keyed by canonical domain name
/// (all built-in `RollbackPolicy` keys plus attachments, UI, chat, storage, etc.).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PolicyOverrideMap {
    pub values: BTreeMap<String, bool>,
}

impl PolicyOverrideMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(mut self, key: impl Into<String>, allow_rollback: bool) -> Self {
        self.values.insert(key.into(), allow_rollback);
        self
    }

    pub fn insert(&mut self, key: impl Into<String>, allow_rollback: bool) {
        self.values.insert(key.into(), allow_rollback);
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Evaluation input passed to a custom block restore callback.
#[derive(Clone, Debug)]
pub struct BlockEvalCtx<'a> {
    pub dim: &'a str,
    pub pos: [i32; 3],
    pub live_block_id: &'a str,
    pub snapshot_block_id: &'a str,
    pub is_scrub: bool,
}

/// Resolution returned by a custom block restore callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockResolution {
    Default,
    RestoreSnapshot,
    PreserveLive,
    SetBlockId(String),
}

pub type BlockEvalCallback = Arc<dyn Fn(&BlockEvalCtx<'_>) -> BlockResolution + Send + Sync>;

/// Strategy controlling how a matched block position is handled during rollback/scrub.
#[derive(Clone, Default)]
pub enum BlockAction {
    #[default]
    Default,
    RestoreSnapshot,
    PreserveLive,
    SetBlockId(String),
    Callback(BlockEvalCallback),
}

/// Granular block filter rule.
#[derive(Clone)]
pub struct BlockRule {
    pub region: RegionSelector,
    pub live_block: IdMatcher,
    pub snapshot_block: IdMatcher,
    pub action: BlockAction,
    pub affect_block_entities: Option<bool>,
    pub affect_ticks: Option<bool>,
}

/// Evaluation input passed to a custom block-entity callback.
#[derive(Clone, Debug)]
pub struct BlockEntityEvalCtx<'a> {
    pub dim: &'a str,
    pub pos: [i32; 3],
    pub block_id: &'a str,
    pub live_nbt: Option<&'a ApiTag>,
    pub snapshot_nbt: Option<&'a ApiTag>,
    pub is_scrub: bool,
}

/// Resolution returned by a custom block-entity callback.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockEntityResolution {
    Default,
    RestoreSnapshot,
    PreserveLive,
    ReplaceNbt(ApiTag),
}

pub type BlockEntityCallback =
    Arc<dyn Fn(&BlockEntityEvalCtx<'_>) -> BlockEntityResolution + Send + Sync>;

/// Strategy controlling how a matched block entity's state and NBT are restored.
#[derive(Clone, Default)]
pub enum BlockEntityAction {
    #[default]
    Default,
    RestoreSnapshot,
    PreserveLive,
    /// Restore the block entity from snapshot, keeping these top-level or dotted NBT keys from live.
    KeepNbtKeys(Vec<String>),
    /// Keep live block entity, overwriting only these top-level or dotted NBT keys from snapshot.
    RestoreOnlyNbtKeys(Vec<String>),
    /// Restore block state/properties from snapshot while preserving live container `Items` list.
    KeepItems,
    /// Preserve live block entity state while restoring `Items` list from snapshot.
    RestoreItemsKeepOther,
    Callback(BlockEntityCallback),
}

/// Granular block-entity filter and merge rule.
#[derive(Clone)]
pub struct BlockEntityRule {
    pub region: RegionSelector,
    pub block_id: IdMatcher,
    pub action: BlockEntityAction,
}

/// Evaluation input passed to a custom entity restore callback.
#[derive(Clone, Debug)]
pub struct EntityEvalCtx<'a> {
    pub dim: &'a str,
    pub entity_id: u32,
    pub uuid: Option<u128>,
    pub family: EntityFamily,
    pub entity_type: &'a str,
    pub exists_live: bool,
    pub exists_in_snapshot: bool,
    pub live_pos: Option<[f64; 3]>,
    pub snapshot_pos: Option<[f64; 3]>,
    pub live_health: Option<f32>,
    pub snapshot_health: Option<f32>,
    pub custom_name: Option<&'a str>,
    pub tags: &'a [String],
    pub live_nbt: Option<&'a ApiTag>,
    pub snapshot_nbt: Option<&'a ApiTag>,
    pub is_scrub: bool,
}

/// Fine-grained patch returned by a custom entity callback.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityPatch {
    pub position: Option<[f64; 3]>,
    pub velocity: Option<[f64; 3]>,
    pub health: Option<f32>,
    pub replace_nbt: Option<ApiTag>,
}

/// Resolution returned by a custom entity restore callback.
#[derive(Clone, Debug, PartialEq)]
pub enum EntityResolution {
    Default,
    RestoreSnapshot,
    PreserveLive,
    Remove,
    ApplyPatch(EntityPatch),
}

pub type EntityEvalCallback = Arc<dyn Fn(&EntityEvalCtx<'_>) -> EntityResolution + Send + Sync>;

/// Partial field selection when rolling back surviving entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntityFieldMask {
    pub presence: bool,
    pub position: bool,
    pub velocity: bool,
    pub rotation: bool,
    pub health: bool,
    pub ai_and_brain: bool,
    pub nbt_and_equipment: bool,
}

impl Default for EntityFieldMask {
    fn default() -> Self {
        Self {
            presence: true,
            position: true,
            velocity: true,
            rotation: true,
            health: true,
            ai_and_brain: true,
            nbt_and_equipment: true,
        }
    }
}

/// Strategy controlling how matched entities behave across rollback/scrub.
#[derive(Clone, Default)]
pub enum EntityAction {
    #[default]
    Default,
    /// Full deterministic rewind.
    RestoreFull,
    /// Completely immune to rollback: surviving entities stay as-is, new ones stay, dead don't respawn.
    PreserveLive,
    /// Entities spawned after the checkpoint are NOT despawned, while earlier entities still rewind.
    SkipDespawn,
    /// Surviving entities stay untouched; deleted snapshot entities still respawn.
    RestoreMissingOnly,
    /// Purge matching entities from both live and restored timeline.
    RemoveBoth,
    /// Roll back only selected sub-fields (e.g. position without resetting health/AI).
    Partial(EntityFieldMask),
    Callback(EntityEvalCallback),
}

/// Granular entity filter and restoration strategy.
#[derive(Clone)]
pub struct EntityRule {
    pub selector: EntitySelector,
    pub action: EntityAction,
}

/// Mode controlling inventory slot restoration or merging.
#[derive(Clone, Default)]
pub enum InventoryRestoreMode {
    #[default]
    Default,
    Overwrite,
    PreserveLive,
    /// Restore inventory normally, EXCEPT keep live items whose item ID matches `IdMatcher`.
    KeepMatchingItems(IdMatcher),
    /// Restore inventory normally, EXCEPT keep these specific inventory indices (`0..=35`).
    KeepSlots(Vec<usize>),
    /// Keep live inventory, overwriting ONLY these specific inventory indices (`0..=35`).
    RestoreOnlySlots(Vec<usize>),
    /// Keep live hotbar (`0..9`), rewind rest of inventory.
    KeepHotbar,
    /// Keep live armor and offhand while rewinding main inventory.
    KeepArmorAndOffhand,
    Callback(InventoryEvalCallback),
}

#[derive(Clone, Debug)]
pub struct InventoryItemInfo<'a> {
    pub slot: usize,
    pub item_id: &'a str,
    pub count: u32,
}

#[derive(Clone, Debug)]
pub struct InventoryEvalCtx<'a> {
    pub player_uuid: u128,
    pub slot: usize,
    pub is_ender_chest: bool,
    pub live_item: Option<InventoryItemInfo<'a>>,
    pub snapshot_item: Option<InventoryItemInfo<'a>>,
    pub is_scrub: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InventorySlotResolution {
    Default,
    UseSnapshot,
    KeepLive,
    Clear,
}

pub type InventoryEvalCallback =
    Arc<dyn Fn(&InventoryEvalCtx<'_>) -> InventorySlotResolution + Send + Sync>;

/// Mode controlling player potion effects restoration.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum EffectsRestoreMode {
    #[default]
    Default,
    Overwrite,
    PreserveLive,
    KeepMatching(IdMatcher),
    ExcludeMatching(IdMatcher),
}

/// Mode for scalar player attributes such as health, hunger, or XP.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlayerFieldAction {
    #[default]
    Default,
    Overwrite,
    PreserveLive,
    PreserveOnDeath,
    KeepHigher,
    KeepLower,
}

#[derive(Clone, Debug)]
pub struct PlayerEvalCtx<'a> {
    pub uuid: u128,
    pub name: &'a str,
    pub is_anchor: bool,
    pub is_death_rollback: bool,
    pub is_scrub: bool,
    pub live_dim: &'a str,
    pub snapshot_dim: &'a str,
    pub live_pos: [f64; 3],
    pub snapshot_pos: [f64; 3],
    pub live_health: f32,
    pub snapshot_health: f32,
    pub live_xp_total: i32,
    pub snapshot_xp_total: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerResolution {
    pub restore_position: Option<bool>,
    pub restore_dimension: Option<bool>,
    pub restore_motion: Option<bool>,
    pub override_pos: Option<[f64; 3]>,
    pub override_health: Option<f32>,
    pub restore_inventory: Option<bool>,
    pub restore_ender_chest: Option<bool>,
    pub restore_effects: Option<bool>,
    pub restore_experience: Option<bool>,
}

pub type PlayerEvalCallback = Arc<dyn Fn(&PlayerEvalCtx<'_>) -> PlayerResolution + Send + Sync>;

/// Granular per-player restoration policy.
#[derive(Clone, Default)]
pub struct PlayerRule {
    pub selector: PlayerSelector,
    pub fields: PolicyOverrideMap,
    pub dimension: Option<bool>,
    pub position: Option<bool>,
    pub motion: Option<bool>,
    pub health: PlayerFieldAction,
    pub hunger: PlayerFieldAction,
    pub experience: PlayerFieldAction,
    pub inventory: InventoryRestoreMode,
    pub ender_chest: InventoryRestoreMode,
    pub effects: EffectsRestoreMode,
    pub cooldowns: Option<bool>,
    pub abilities: Option<bool>,
    pub recipe_book: Option<bool>,
    pub spawn_point: Option<bool>,
    pub advancements: Option<bool>,
    pub stats: Option<bool>,
    pub custom: Option<PlayerEvalCallback>,
}

#[derive(Clone, Debug)]
pub struct AttachmentEvalCtx<'a> {
    pub holder_kind: AttachmentHolderKind,
    pub dim: &'a str,
    pub namespace: &'a str,
    pub name: &'a str,
    pub block_pos: Option<[i32; 3]>,
    pub chunk: Option<[i32; 2]>,
    pub entity_uuid: Option<u128>,
    pub live_tag: Option<&'a ApiTag>,
    pub snapshot_tag: Option<&'a ApiTag>,
    pub is_scrub: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttachmentResolution {
    Default,
    RestoreSnapshot,
    PreserveLive,
    Clear,
    Replace(ApiTag),
}

pub type AttachmentEvalCallback =
    Arc<dyn Fn(&AttachmentEvalCtx<'_>) -> AttachmentResolution + Send + Sync>;

/// Strategy for Horizon mod attachments `(namespace, name)`.
#[derive(Clone, Default)]
pub enum AttachmentAction {
    #[default]
    Default,
    RestoreSnapshot,
    PreserveLive,
    Clear,
    Callback(AttachmentEvalCallback),
}

/// Granular rule targeting Horizon mod attachment storage.
#[derive(Clone)]
pub struct AttachmentRule {
    pub selector: AttachmentSelector,
    pub action: AttachmentAction,
}

/// Granular sub-items inside world/server globals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlobalTarget {
    GameRule(IdMatcher),
    ScoreboardObjective(IdMatcher),
    CommandStorage(IdMatcher),
    Stopwatch(IdMatcher),
    BossBar(IdMatcher),
    ScheduledFunction(IdMatcher),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalAction {
    Default,
    RestoreSnapshot,
    PreserveLive,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalRule {
    pub target: GlobalTarget,
    pub action: GlobalAction,
}

/// Full declarative + callback rule entry registered in `rreturn::api`.
#[derive(Clone)]
pub struct RuleSpec {
    pub id: String,
    pub mod_id: String,
    pub priority: i32,
    pub enabled: bool,
    pub mode: TimelineMode,
    pub scope: Scope,
    pub policy: PolicyOverrideMap,
    pub blocks: Vec<BlockRule>,
    pub block_entities: Vec<BlockEntityRule>,
    pub entities: Vec<EntityRule>,
    pub players: Vec<PlayerRule>,
    pub attachments: Vec<AttachmentRule>,
    pub globals: Vec<GlobalRule>,
}

impl std::fmt::Debug for RuleSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuleSpec")
            .field("id", &self.id)
            .field("mod_id", &self.mod_id)
            .field("priority", &self.priority)
            .field("enabled", &self.enabled)
            .field("mode", &self.mode)
            .field("scope", &self.scope)
            .field("policy", &self.policy.values.len())
            .field("blocks", &self.blocks.len())
            .field("block_entities", &self.block_entities.len())
            .field("entities", &self.entities.len())
            .field("players", &self.players.len())
            .field("attachments", &self.attachments.len())
            .field("globals", &self.globals.len())
            .finish()
    }
}

/// Fluent builder for constructing a `RuleSpec`.
pub struct RuleBuilder {
    spec: RuleSpec,
}

impl RuleBuilder {
    pub fn new(mod_id: impl Into<String>, rule_name: impl Into<String>) -> Self {
        let m = mod_id.into();
        let n = rule_name.into();
        let full_id = if n.contains(':') {
            n
        } else {
            format!("{m}:{n}")
        };
        Self {
            spec: RuleSpec {
                id: full_id,
                mod_id: m,
                priority: 0,
                enabled: true,
                mode: TimelineMode::Both,
                scope: Scope::Process,
                policy: PolicyOverrideMap::default(),
                blocks: Vec::new(),
                block_entities: Vec::new(),
                entities: Vec::new(),
                players: Vec::new(),
                attachments: Vec::new(),
                globals: Vec::new(),
            },
        }
    }

    pub fn priority(mut self, priority: i32) -> Self {
        self.spec.priority = priority;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.spec.enabled = enabled;
        self
    }

    pub fn mode(mut self, mode: TimelineMode) -> Self {
        self.spec.mode = mode;
        self
    }

    pub fn scope(mut self, scope: Scope) -> Self {
        self.spec.scope = scope;
        self
    }

    pub fn policy(mut self, key: impl Into<String>, allow_rollback: bool) -> Self {
        self.spec.policy.insert(key, allow_rollback);
        self
    }

    pub fn block_rule(mut self, rule: BlockRule) -> Self {
        self.spec.blocks.push(rule);
        self
    }

    pub fn preserve_blocks_in_box(
        mut self,
        dim: Option<String>,
        min: [i32; 3],
        max: [i32; 3],
    ) -> Self {
        self.spec.blocks.push(BlockRule {
            region: RegionSelector::box_region(dim, min, max),
            live_block: IdMatcher::Any,
            snapshot_block: IdMatcher::Any,
            action: BlockAction::PreserveLive,
            affect_block_entities: Some(false),
            affect_ticks: Some(false),
        });
        self
    }

    pub fn preserve_block_type(mut self, block_id: IdMatcher) -> Self {
        self.spec.blocks.push(BlockRule {
            region: RegionSelector::All,
            live_block: block_id.clone(),
            snapshot_block: block_id,
            action: BlockAction::PreserveLive,
            affect_block_entities: Some(false),
            affect_ticks: Some(false),
        });
        self
    }

    pub fn block_entity_rule(mut self, rule: BlockEntityRule) -> Self {
        self.spec.block_entities.push(rule);
        self
    }

    pub fn entity_rule(mut self, rule: EntityRule) -> Self {
        self.spec.entities.push(rule);
        self
    }

    pub fn preserve_entities(mut self, selector: EntitySelector) -> Self {
        self.spec.entities.push(EntityRule {
            selector,
            action: EntityAction::PreserveLive,
        });
        self
    }

    pub fn player_rule(mut self, rule: PlayerRule) -> Self {
        self.spec.players.push(rule);
        self
    }

    pub fn attachment_rule(mut self, rule: AttachmentRule) -> Self {
        self.spec.attachments.push(rule);
        self
    }

    pub fn preserve_attachment(mut self, namespace: &str, name: &str) -> Self {
        self.spec.attachments.push(AttachmentRule {
            selector: AttachmentSelector {
                namespace: IdMatcher::pattern(namespace),
                name: IdMatcher::pattern(name),
                ..Default::default()
            },
            action: AttachmentAction::PreserveLive,
        });
        self
    }

    pub fn global_rule(mut self, target: GlobalTarget, action: GlobalAction) -> Self {
        self.spec.globals.push(GlobalRule { target, action });
        self
    }

    pub fn build(self) -> RuleSpec {
        self.spec
    }
}
