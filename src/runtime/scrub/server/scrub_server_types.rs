use super::super::{Dim, Game};
use super::rrtl::*;
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    command_storage::CommandStorage,
    containers::BlockEntity,
    fast_hash::FxHashMap,
    gamerules::GameRules,
    items::ItemStack,
    raid::Raids,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    random::LevelRandom,
    ticks::ChunkTicks,
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::level::{BlockEventData, MovingPiston};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::Arc,
};

pub const MAX_SERVER_SCRUB_TICKS: usize = 24_000;
pub const SERVER_SEGMENT_TICKS: usize = RRTL_SEGMENT_TICKS;
pub const HOT_MOB_SEGMENTS: usize = 1;
pub const HOT_FULL_MOB_SEGMENTS: usize = 4;
pub const HEADER_KEYFRAME_STRIDE: usize = 24;
pub const HEADER_KEYFRAME_STRIDE_RAM: usize = 48;

#[derive(Clone)]
pub struct CowGuestRare {
    pub dimension: Arc<str>,
    pub game_mode: i32,
    pub previous_game_mode: Option<i32>,
    pub flying_speed: f32,
    pub allow_flight: bool,
    pub shoulders: [Option<i32>; 2],
    pub stuck: (i32, i32),
    pub bed: Option<[i32; 3]>,
    pub vehicle: Option<u32>,
    pub vehicle_order: i64,
    pub vehicle_good: Option<[f64; 3]>,
    pub spawn: Option<[f64; 3]>,
    pub respawn_elsewhere: Option<(String, [i32; 3], f32, f32, bool)>,
    pub last_death: Option<(String, [i32; 3])>,
    pub xp_level: i32,
    pub xp_progress: f32,
    pub xp_total: i32,
    pub xp_seed: i32,
    pub inventory: Arc<Vec<Option<ItemStack>>>,
    pub armor: Arc<[Option<ItemStack>; 4]>,
    pub offhand: Arc<Option<ItemStack>>,
    pub carried: Arc<Option<ItemStack>>,
    pub ender_items: Arc<Vec<Option<ItemStack>>>,
    pub craft_grid: Arc<[Option<ItemStack>; 4]>,
    pub craft_result: Arc<Option<ItemStack>>,
    pub effects: Arc<Vec<horizon_client::effects::EffectInstance>>,
    pub effects_changes: u32,
    pub cooldowns: Arc<horizon_client::cooldowns::Cooldowns>,
    pub recipe_book: Arc<horizon_client::recipe_book::Settings>,
    pub advancements: Arc<horizon_client::advancements::Progress>,
    pub stats: Arc<BTreeMap<String, BTreeMap<String, i32>>>,
    pub stats_ticking: Arc<Vec<(String, String)>>,
    pub seen_credits: bool,
    pub post_effects: Arc<Vec<String>>,
    pub attachments: Arc<horizon_mod_runtime::attachments::ResidentAttachments>,
    pub saved: Arc<Option<Tag>>,
    pub hook: Option<HookSnapshot>,
    pub motion: Option<Arc<horizon_client::motion::PlayerMotion>>,
    pub play_continuity: Option<Arc<GuestPlayContinuitySnapshot>>,
}

#[derive(Clone)]
pub struct CowGuestRecord {
    pub uuid: u128,
    pub position: [f64; 3],
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub on_ground: bool,
    pub ground: horizon_world::ground_support::GroundState,
    pub flying: bool,
    pub sprinting: bool,
    pub sneaking: bool,
    pub fall_flying: bool,
    pub sleeping: bool,
    pub living_flags: i8,
    pub sleep_timer: u32,
    pub health: f32,
    pub absorption: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    pub food_timer: i32,
    pub fire_ticks: i32,
    pub air: i32,
    pub ticks_frozen: i32,
    pub fall_distance: f64,
    pub selected: usize,
    pub effects_tick_count: i32,
    pub shield_cooldown: u32,
    pub stats_tick_delta: i32,
    pub play_attack_ticks_delta: i32,
    pub rare: Arc<CowGuestRare>,
}

impl CowGuestRecord {
    pub fn materialize_stats(&self) -> BTreeMap<String, BTreeMap<String, i32>> {
        let mut out = (*self.rare.stats).clone();
        if self.stats_tick_delta != 0 && !self.rare.stats_ticking.is_empty() {
            for (cat, key) in self.rare.stats_ticking.iter() {
                if let Some(val) = out.get_mut(cat).and_then(|m| m.get_mut(key)) {
                    *val = val.wrapping_add(self.stats_tick_delta);
                }
            }
        }
        out
    }

    pub fn materialize_play_continuity(&self) -> Option<Arc<GuestPlayContinuitySnapshot>> {
        let base = self.rare.play_continuity.as_ref()?;
        if self.play_attack_ticks_delta == 0 {
            return Some(Arc::clone(base));
        }
        let mut c = (**base).clone();
        c.attack_ticks = c.attack_ticks.wrapping_add(self.play_attack_ticks_delta);
        Some(Arc::new(c))
    }

    pub fn to_guest_snapshot(&self, game_time: i64) -> GuestSnapshot {
        let r = &self.rare;
        let motion = r.motion.as_ref().map(|m_arc| {
            let mut m = (**m_arc).clone();
            let pos = Vec3::new(self.position[0], self.position[1], self.position[2]);
            m.position = pos;
            m.old_position = pos;
            m.velocity = self.velocity;
            m.yaw = self.yaw;
            m.head_yaw = self.head_yaw;
            m.pitch = self.pitch;
            m.ground = self.ground;
            m.fall_distance = self.fall_distance;
            let _ = m.set_sprinting(self.sprinting);
            m.shift_key_down = self.sneaking;
            m.local_crouching = self.sneaking;
            m.fall_flying = self.fall_flying;
            m.sleeping = self.sleeping;
            m.fire_ticks = self.fire_ticks;
            m.air = self.air;
            m.ticks_frozen = self.ticks_frozen;
            let _ = m.set_health(self.health.max(1.0), false);
            let _ = m.internal_set_absorption(self.absorption);
            m.health.food.food = self.food;
            m.health.food.saturation = self.saturation;
            m.health.food.exhaustion = self.exhaustion;
            m.health.food.timer = self.food_timer;
            m.health.game_time = game_time;
            m.invulnerable = r.game_mode == 1 || r.game_mode == 3;
            m.may_fly = m.invulnerable || r.allow_flight;
            m.spectator = r.game_mode == 3;
            m.flying = self.flying;
            m.flying_speed = r.flying_speed;
            m
        });
        GuestSnapshot {
            uuid: self.uuid,
            dimension: r.dimension.to_string(),
            position: self.position,
            velocity: self.velocity,
            yaw: self.yaw,
            pitch: self.pitch,
            head_yaw: self.head_yaw,
            on_ground: self.on_ground,
            ground: self.ground,
            game_mode: r.game_mode,
            previous_game_mode: r.previous_game_mode,
            flying: self.flying,
            flying_speed: r.flying_speed,
            allow_flight: r.allow_flight,
            sprinting: self.sprinting,
            sneaking: self.sneaking,
            fall_flying: self.fall_flying,
            sleeping: self.sleeping,
            shoulders: r.shoulders,
            living_flags: self.living_flags,
            stuck: r.stuck,
            bed: r.bed,
            sleep_timer: self.sleep_timer,
            vehicle: r.vehicle,
            vehicle_order: r.vehicle_order,
            vehicle_good: r.vehicle_good,
            spawn: r.spawn,
            respawn_elsewhere: r.respawn_elsewhere.clone(),
            last_death: r.last_death.clone(),
            health: self.health,
            absorption: self.absorption,
            food: self.food,
            saturation: self.saturation,
            exhaustion: self.exhaustion,
            food_timer: self.food_timer,
            fire_ticks: self.fire_ticks,
            air: self.air,
            ticks_frozen: self.ticks_frozen,
            fall_distance: self.fall_distance,
            xp_level: r.xp_level,
            xp_progress: r.xp_progress,
            xp_total: r.xp_total,
            xp_seed: r.xp_seed,
            inventory: (*r.inventory).clone(),
            armor: (*r.armor).clone(),
            offhand: (*r.offhand).clone(),
            carried: (*r.carried).clone(),
            ender_items: (*r.ender_items).clone(),
            selected: self.selected,
            craft_grid: (*r.craft_grid).clone(),
            craft_result: (*r.craft_result).clone(),
            effects: (*r.effects).clone(),
            effects_tick_count: self.effects_tick_count,
            effects_changes: r.effects_changes,
            shield_cooldown: self.shield_cooldown,
            cooldowns: (*r.cooldowns).clone(),
            recipe_book: (*r.recipe_book).clone(),
            advancements: (*r.advancements).clone(),
            stats: self.materialize_stats(),
            seen_credits: r.seen_credits,
            post_effects: (*r.post_effects).clone(),
            attachments: (*r.attachments).clone(),
            saved: (*r.saved).clone(),
            hook: r.hook.clone(),
            motion,
            play_continuity: self.materialize_play_continuity(),
        }
    }
}

#[derive(Default)]
pub struct CowGuestPrev {
    pub dimension: Option<Arc<str>>,
    pub inventory: Option<Arc<Vec<Option<ItemStack>>>>,
    pub armor: Option<Arc<[Option<ItemStack>; 4]>>,
    pub offhand: Option<Arc<Option<ItemStack>>>,
    pub carried: Option<Arc<Option<ItemStack>>>,
    pub ender_items: Option<Arc<Vec<Option<ItemStack>>>>,
    pub craft_grid: Option<Arc<[Option<ItemStack>; 4]>>,
    pub craft_result: Option<Arc<Option<ItemStack>>>,
    pub advancements: Option<Arc<horizon_client::advancements::Progress>>,
    pub stats: Option<Arc<BTreeMap<String, BTreeMap<String, i32>>>>,
    pub stats_ticking: Option<Arc<Vec<(String, String)>>>,
    pub stats_last_delta: i32,
    pub post_effects: Option<Arc<Vec<String>>>,
    pub saved: Option<Arc<Option<Tag>>>,
    pub attachments: Option<Arc<horizon_mod_runtime::attachments::ResidentAttachments>>,
    pub recipe_book: Option<Arc<horizon_client::recipe_book::Settings>>,
    pub effects: Option<Arc<Vec<horizon_client::effects::EffectInstance>>>,
    pub cooldowns: Option<Arc<horizon_client::cooldowns::Cooldowns>>,
    pub motion: Option<Arc<horizon_client::motion::PlayerMotion>>,
    pub play_continuity: Option<Arc<GuestPlayContinuitySnapshot>>,
    pub rare: Option<Arc<CowGuestRare>>,
}

#[derive(Clone)]
pub struct CowLevelRare {
    pub be_ticker_order: Arc<Vec<(i32, i32, i32)>>,
    pub be_asleep: Arc<Vec<(i32, i32, i32)>>,
    pub block_names: Arc<FxHashMap<(i32, i32, i32), Tag>>,
    pub be_attachments: Arc<Vec<((i32, i32, i32), Attachments)>>,
    pub world_attachments: Arc<Attachments>,
    pub chest_openers: Arc<Vec<((i32, i32, i32), (i32, f64))>>,
    pub border: Arc<WorldBorder>,
    pub shulker_anims: Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>>,
    pub gateway_anims: Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>>,
    pub fangs: Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>>,
    pub ominous_spawners: Arc<Vec<(u32, Tag)>>,
    pub portals_entities: Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>,
    pub lectern_pulses: Arc<Vec<((i32, i32, i32), i32)>>,
    pub lid_openers: Arc<HashMap<(i32, i32, i32), i32>>,
    pub inhabited_ticking: Arc<Vec<(i32, i32)>>,
    pub beehive_ticking: Arc<Vec<(i32, i32, i32)>>,
    pub forced_chunks: Arc<HashSet<(i32, i32)>>,
    pub comparator_outputs: Arc<FxHashMap<BlockPos, i32>>,
    pub torch_toggles: Arc<Vec<(BlockPos, i64)>>,
    pub moving_pistons: Arc<Vec<(BlockPos, MovingPiston)>>,
    pub piston_pushes: Arc<Vec<(BlockPos, MovingPiston, f32)>>,
    pub block_events: Arc<VecDeque<BlockEventData>>,
    pub hoppers: Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>>,
    pub orbs: Arc<horizon_client::join_seq::JoinList<super::super::ExperienceOrb>>,
    pub projectiles:
        Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>>,
    pub boats: Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>>,
    pub tnts: Arc<horizon_client::join_seq::JoinList<horizon_gameplay::tnt::PrimedTnt>>,
    pub falling: Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>>,
    pub paintings: Arc<horizon_client::join_seq::JoinList<horizon_client::entities::Painting>>,
    pub item_frames: Arc<horizon_client::join_seq::JoinList<horizon_client::entities::ItemFrame>>,
    pub armor_stands: Arc<horizon_client::join_seq::JoinList<horizon_client::entities::ArmorStand>>,
    pub cushions: Arc<horizon_client::join_seq::JoinList<horizon_client::entities::Cushion>>,
    pub others: Arc<horizon_client::join_seq::ResidentList<super::super::commands::OtherEntity>>,
    pub crystals: Arc<horizon_client::join_seq::JoinList<super::super::dragon::Crystal>>,
    pub dragon: Option<Arc<DragonSnapshot>>,
    pub tridents: Arc<Vec<TridentSnapshot>>,
    pub rockets: Arc<Vec<RocketSnapshot>>,
    pub breath_clouds: Arc<Vec<BreathSnapshot>>,
    pub thrown_potions: Arc<ThrownPotionsSnapshot>,
    pub knot_ids: Arc<HashMap<[i32; 3], u32>>,
    pub persist_passenger_slots: Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>>,
    pub raids_mem: Option<Arc<Raids>>,
    pub raid_runtime: Arc<RaidRuntimeSnapshot>,
    pub last_hurt_by_player: Arc<HashMap<u32, super::super::combat::PlayerCredit>>,
    pub love_cause: Arc<HashMap<u32, Option<u32>>>,
    pub died: Arc<HashSet<u32>>,
    pub spawn_tracker_history: Arc<Vec<Vec<(u128, [i32; 3])>>>,
    pub sculk_runtime: Option<Arc<SculkRuntimeSnapshot>>,
}

#[derive(Clone)]
pub struct CowLevelDeltas {
    pub chunk_changes: Box<[((i32, i32), Option<Arc<Chunk>>)]>,
    pub be_changes: Box<[((i32, i32, i32), Option<Arc<BlockEntity>>)]>,
    pub inhabited_changes: Box<[((i32, i32), Option<i64>)]>,
    pub chunk_tick_changes: Box<[((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)]>,
    pub mob_changes: Vec<(u32, Option<Arc<super::super::Mob>>)>,
    pub mob_order_changed: Option<Arc<Vec<u32>>>,
    pub dropped_changes: Box<[(u32, Option<(Arc<super::super::ItemEntity>, i64, bool)>)]>,
    pub dropped_order_changed: Option<Arc<Vec<u32>>>,
    pub carts_changes:
        Box<[(u32, Option<(Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>)]>,
    pub carts_order_changed: Option<Arc<Vec<u32>>>,
    pub persist_uuid_changes: Box<[(u32, Option<[i32; 4]>)]>,
    pub persist_raw_changes: Box<[(u32, Option<Arc<Tag>>)]>,
}

impl CowLevelDeltas {
    pub fn is_empty(&self) -> bool {
        self.chunk_changes.is_empty()
            && self.be_changes.is_empty()
            && self.inhabited_changes.is_empty()
            && self.chunk_tick_changes.is_empty()
            && self.mob_changes.is_empty()
            && self.mob_order_changed.is_none()
            && self.dropped_changes.is_empty()
            && self.dropped_order_changed.is_none()
            && self.carts_changes.is_empty()
            && self.carts_order_changed.is_none()
            && self.persist_uuid_changes.is_empty()
            && self.persist_raw_changes.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_vecs(
        chunk_changes: Vec<((i32, i32), Option<Arc<Chunk>>)>,
        be_changes: Vec<((i32, i32, i32), Option<Arc<BlockEntity>>)>,
        inhabited_changes: Vec<((i32, i32), Option<i64>)>,
        chunk_tick_changes: Vec<((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)>,
        mut mob_changes: Vec<(u32, Option<Arc<super::super::Mob>>)>,
        mob_order_changed: Option<Arc<Vec<u32>>>,
        dropped_changes: Vec<(u32, Option<(Arc<super::super::ItemEntity>, i64, bool)>)>,
        dropped_order_changed: Option<Arc<Vec<u32>>>,
        carts_changes: Vec<(u32, Option<(Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>)>,
        carts_order_changed: Option<Arc<Vec<u32>>>,
        persist_uuid_changes: Vec<(u32, Option<[i32; 4]>)>,
        persist_raw_changes: Vec<(u32, Option<Arc<Tag>>)>,
    ) -> Option<Box<Self>> {
        if chunk_changes.is_empty()
            && be_changes.is_empty()
            && inhabited_changes.is_empty()
            && chunk_tick_changes.is_empty()
            && mob_changes.is_empty()
            && mob_order_changed.is_none()
            && dropped_changes.is_empty()
            && dropped_order_changed.is_none()
            && carts_changes.is_empty()
            && carts_order_changed.is_none()
            && persist_uuid_changes.is_empty()
            && persist_raw_changes.is_empty()
        {
            return None;
        }
        mob_changes.shrink_to_fit();
        Some(Box::new(Self {
            chunk_changes: chunk_changes.into_boxed_slice(),
            be_changes: be_changes.into_boxed_slice(),
            inhabited_changes: inhabited_changes.into_boxed_slice(),
            chunk_tick_changes: chunk_tick_changes.into_boxed_slice(),
            mob_changes,
            mob_order_changed,
            dropped_changes: dropped_changes.into_boxed_slice(),
            dropped_order_changed,
            carts_changes: carts_changes.into_boxed_slice(),
            carts_order_changed,
            persist_uuid_changes: persist_uuid_changes.into_boxed_slice(),
            persist_raw_changes: persist_raw_changes.into_boxed_slice(),
        }))
    }
}

#[derive(Clone)]
pub struct CowLevelRecord {
    pub end_clock: i64,
    pub random: LevelRandom,
    pub random_tick_value: i32,
    pub orbs_age_delta: u32,
    pub cushions_check_delta: u32,
    pub dropped_is_full: bool,
    pub carts_is_full: bool,
    pub light_edits: Vec<((i32, i32, i32), u32, u32)>,
    pub dirty_light: Vec<(i32, i32)>,
    pub seam_light: Vec<(i32, i32)>,
    pub rare: Arc<CowLevelRare>,
    pub deltas: Option<Box<CowLevelDeltas>>,
}

impl CowLevelRecord {
    #[inline]
    pub fn chunk_changes(&self) -> &[((i32, i32), Option<Arc<Chunk>>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.chunk_changes)
    }
    #[inline]
    pub fn be_changes(&self) -> &[((i32, i32, i32), Option<Arc<BlockEntity>>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.be_changes)
    }
    #[inline]
    pub fn inhabited_changes(&self) -> &[((i32, i32), Option<i64>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.inhabited_changes)
    }
    #[inline]
    pub fn chunk_tick_changes(&self) -> &[((i32, i32), Option<Arc<(ChunkTicks, ChunkTicks)>>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.chunk_tick_changes)
    }
    #[inline]
    pub fn mob_changes(&self) -> &[(u32, Option<Arc<super::super::Mob>>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.mob_changes)
    }
    #[inline]
    pub fn mob_order_changed(&self) -> Option<&Arc<Vec<u32>>> {
        self.deltas.as_deref().and_then(|d| d.mob_order_changed.as_ref())
    }
    #[inline]
    pub fn dropped_changes(&self) -> &[(u32, Option<(Arc<super::super::ItemEntity>, i64, bool)>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.dropped_changes)
    }
    #[inline]
    pub fn dropped_order_changed(&self) -> Option<&Arc<Vec<u32>>> {
        self.deltas
            .as_deref()
            .and_then(|d| d.dropped_order_changed.as_ref())
    }
    #[inline]
    pub fn carts_changes(
        &self,
    ) -> &[(u32, Option<(Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>)] {
        self.deltas.as_deref().map_or(&[], |d| &d.carts_changes)
    }
    #[inline]
    pub fn carts_order_changed(&self) -> Option<&Arc<Vec<u32>>> {
        self.deltas
            .as_deref()
            .and_then(|d| d.carts_order_changed.as_ref())
    }
    #[inline]
    pub fn persist_uuid_changes(&self) -> &[(u32, Option<[i32; 4]>)] {
        self.deltas
            .as_deref()
            .map_or(&[], |d| &d.persist_uuid_changes)
    }
    #[inline]
    pub fn persist_raw_changes(&self) -> &[(u32, Option<Arc<Tag>>)] {
        self.deltas
            .as_deref()
            .map_or(&[], |d| &d.persist_raw_changes)
    }
}

#[derive(Clone)]
pub enum TickLevels {
    Single((Dim, CowLevelRecord)),
    Multi(Box<[(Dim, CowLevelRecord)]>),
}

impl TickLevels {
    pub fn from_vec(mut v: Vec<(Dim, CowLevelRecord)>) -> Self {
        if v.len() == 1 {
            Self::Single(v.pop().unwrap())
        } else {
            Self::Multi(v.into_boxed_slice())
        }
    }

    #[inline]
    pub fn as_slice(&self) -> &[(Dim, CowLevelRecord)] {
        match self {
            Self::Single(pair) => std::slice::from_ref(pair),
            Self::Multi(b) => b,
        }
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [(Dim, CowLevelRecord)] {
        match self {
            Self::Single(pair) => std::slice::from_mut(pair),
            Self::Multi(b) => b,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, (Dim, CowLevelRecord)> {
        self.as_slice().iter()
    }

    #[inline]
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, (Dim, CowLevelRecord)> {
        self.as_mut_slice().iter_mut()
    }
}

#[derive(Clone)]
pub struct ServerTickGlobals {
    pub anchor_ids: Arc<HashSet<u128>>,
    pub policy: RollbackPolicy,
    pub health_rules: HealthRules,
    pub rules: Arc<GameRules>,
    pub border: Arc<WorldBorder>,
    pub bossbars: Arc<Tag>,
    pub sculk_darkness: (f32, f32),
    pub fight_tag: Arc<Option<Tag>>,
    pub trader_tag: Arc<Option<Tag>>,
    pub rand_sequences: Arc<horizon_client::random_sequences::RandomSequences>,
    pub difficulty: u8,
    pub difficulty_locked: bool,
    pub clock_rate: f32,
    pub clock_frozen: bool,
    pub time_rate: f32,
    pub time_partial: f32,
    pub time_paused: bool,
    pub command_clocks: Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>>,
    pub command_clocks_ticking: Arc<Vec<String>>,
    pub world_spawn: Option<[i32; 3]>,
    pub world_spawn_angle: [f32; 2],
    pub tnt_seq: Arc<Vec<(u64, [i32; 3], u32)>>,
    pub village_siege: VillageSiegeSnapshot,
    pub player_extra: Arc<Option<Tag>>,
    pub shoulder_time: Arc<HashMap<[i32; 4], i64>>,
    pub fangs: Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>>,
    pub ominous_spawners: Arc<Vec<(u32, Tag)>>,
    pub portals_entities: Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>,
    pub end_gateway_cooldowns: Arc<HashMap<u32, i32>>,
    pub lectern_pulses: Arc<Vec<((i32, i32, i32), i32)>>,
    pub player_beds: Arc<Vec<(Dim, [i32; 3])>>,
    pub sleep_seen: (i64, i64),
    pub lead_killers: Arc<HashMap<u32, (u128, Dim)>>,
    pub lid_openers: Arc<HashMap<(i32, i32, i32), i32>>,
    pub entity_attachments: Arc<FxHashMap<u32, Attachments>>,
    pub player_attachments: Arc<horizon_mod_runtime::attachments::ResidentAttachments>,
    pub guest_attachments: Arc<HashMap<u128, Attachments>>,
    pub scheduled_events: Arc<Vec<Scheduled>>,
    pub scoreboard: Arc<Scoreboard>,
    pub command_storage: Arc<CommandStorage>,
    pub stopwatches_elapsed: Arc<BTreeMap<String, i64>>,
    pub cmd_post_effects: Arc<Vec<String>>,
    pub mob_players: Arc<FxHashMap<u32, u32>>,
    pub client_using: Option<(usize, u32)>,
    pub client_use_duration: i32,
    pub client_crossbow_sounds: [bool; 2],
}

#[derive(Clone)]
pub struct ServerTickRecord {
    pub game_time: i64,
    pub day_time: i64,
    pub weather: Weather,
    pub sculk_tracker: WardenSpawnTracker,
    pub next_entity: u32,
    pub ticked_entities_through: u32,
    pub det_rng_uniquifier: i64,
    pub ordered_state: Arc<OrderedStateSnapshot>,
    pub cat_tick: i32,
    pub phantom_tick: i32,
    pub patrol_next_tick: i32,
    pub trader_tick_delay: i32,
    pub trader_dirty: bool,
    pub command_clocks_delta: i64,
    pub globals: Arc<ServerTickGlobals>,
    pub guests: Arc<[CowGuestRecord]>,
    pub levels: TickLevels,
}

impl ServerTickRecord {
    pub fn materialize_command_clocks(
        &self,
    ) -> BTreeMap<String, (i64, super::super::chat::WorldClock)> {
        let mut out = (*self.globals.command_clocks).clone();
        if self.command_clocks_delta != 0 && !self.globals.command_clocks_ticking.is_empty() {
            for k in self.globals.command_clocks_ticking.iter() {
                if let Some((ticks, _)) = out.get_mut(k) {
                    *ticks = ticks.wrapping_add(self.command_clocks_delta);
                }
            }
        }
        out
    }
}

#[derive(Clone, Default)]
pub struct ChunkRuntimeMeta {
    pub structure_refs: Vec<(Arc<str>, (i32, i32))>,
    pub structure_starts: Vec<Arc<horizon_world::worldgen::structure::start::StructureStart>>,
    pub saved: Option<Arc<horizon_client::save::ChunkExtras>>,
    pub container_stack_limits: HashMap<(i32, i32, i32), u32>,
    pub dynamic_emission: FxHashMap<u32, u8>,
    pub dynamic_pending: bool,
}

impl ChunkRuntimeMeta {
    pub fn capture_if_non_empty(c: &Chunk) -> Option<Self> {
        if c.structure_refs.is_empty()
            && c.structure_starts.is_empty()
            && c.saved.is_none()
            && c.container_stack_limits.is_empty()
            && c.dynamic_emission.is_empty()
            && !c.dynamic_pending
        {
            return None;
        }
        Some(Self {
            structure_refs: c.structure_refs.clone(),
            structure_starts: c.structure_starts.clone(),
            saved: c.saved.clone(),
            container_stack_limits: c.container_stack_limits.clone(),
            dynamic_emission: c.dynamic_emission.clone(),
            dynamic_pending: c.dynamic_pending,
        })
    }

    pub fn apply_to(&self, c: &mut Chunk) {
        if c.structure_refs.is_empty() && !self.structure_refs.is_empty() {
            c.structure_refs = self.structure_refs.clone();
        }
        if c.structure_starts.is_empty() && !self.structure_starts.is_empty() {
            c.structure_starts = self.structure_starts.clone();
        }
        if c.saved.is_none() && self.saved.is_some() {
            c.saved = self.saved.clone();
        }
        if c.container_stack_limits.is_empty() && !self.container_stack_limits.is_empty() {
            c.container_stack_limits = self.container_stack_limits.clone();
        }
        if c.dynamic_emission.is_empty() && !self.dynamic_emission.is_empty() {
            c.dynamic_emission = self.dynamic_emission.clone();
            c.dynamic_pending = self.dynamic_pending;
        }
    }
}

pub struct ServerSegment {
    pub seg_id: u64,
    pub branch_id: u32,
    pub parent_seg_id: u64,
    pub is_keyframe: bool,
    pub start_tick: i64,
    pub end_tick: i64,
    pub sealed_mob_patches: Option<RrtlBlob>,
    pub sealed_full_mobs: Option<RrtlBlob>,
    pub sealed_world_deltas: Option<RrtlBlob>,
    pub sealed_header: Option<SealedHeaderHandle>,
    pub sealed_world_counts: [u32; 5],
    pub dim_table: Vec<Dim>,
    pub header_chunks: HashMap<Dim, Arc<FxHashMap<(i32, i32), Arc<Chunk>>>>,
    pub header_chunk_meta: HashMap<Dim, FxHashMap<(i32, i32), ChunkRuntimeMeta>>,
    pub header_chunk_ticks: HashMap<Dim, Arc<HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>>>,
    pub header_block_entities: HashMap<Dim, Arc<HashMap<(i32, i32, i32), Arc<BlockEntity>>>>,
    pub header_mobs: HashMap<Dim, Vec<Arc<super::super::Mob>>>,
    pub header_persist_raw: HashMap<Dim, Arc<HashMap<u32, Arc<Tag>>>>,
    pub header_persist_uuids: HashMap<Dim, Arc<HashMap<u32, [i32; 4]>>>,
    pub header_inhabited: HashMap<Dim, Arc<FxHashMap<(i32, i32), i64>>>,
    pub ticks: Vec<ServerTickRecord>,
}

impl ServerSegment {
    pub fn seal_mobs_to_rrtl(&mut self, known_by_dim: &mut HashMap<Dim, HashSet<u32>>) {
        if self.sealed_mob_patches.is_some() {
            return;
        }
        if self.is_keyframe {
            known_by_dim.clear();
            for (&dim, list) in &self.header_mobs {
                let set = list.iter().map(|m| m.id).collect();
                known_by_dim.insert(dim, set);
            }
        }
        let mut dim_table: Vec<Dim> = Vec::new();
        let mut batches: Vec<(u16, u16, Vec<MobCompactPatch>)> = Vec::new();
        for (t_idx, rec) in self.ticks.iter_mut().enumerate() {
            for (dim, lrec) in rec.levels.iter_mut() {
                let d_idx = match dim_table.iter().position(|d| d == dim) {
                    Some(i) => i as u16,
                    None => {
                        let i = dim_table.len() as u16;
                        dim_table.push(*dim);
                        i
                    }
                };
                let known = known_by_dim.entry(*dim).or_default();
                let Some(d) = lrec.deltas.as_mut() else {
                    continue;
                };
                if d.mob_changes.is_empty() {
                    continue;
                }
                let mut kept_changes = Vec::new();
                let mut tick_patches = Vec::new();
                for (id, opt) in std::mem::take(&mut d.mob_changes) {
                    match opt {
                        None => {
                            known.remove(&id);
                            kept_changes.push((id, None));
                        }
                        Some(m) => {
                            if known.insert(id) {
                                kept_changes.push((id, Some(m)));
                            } else {
                                tick_patches.push(MobCompactPatch::from_mob(&m));
                            }
                        }
                    }
                }
                kept_changes.shrink_to_fit();
                d.mob_changes = kept_changes;
                if d.is_empty() {
                    lrec.deltas = None;
                }
                if !tick_patches.is_empty() {
                    batches.push((t_idx as u16, d_idx, tick_patches));
                }
            }
        }
        self.dim_table = dim_table;
        self.sealed_mob_patches = Some(encode_mob_patch_batches_rrtl(&batches));
    }

    pub fn compact_mobs_for_disk(
        &self,
        known_seed: &HashMap<Dim, HashSet<u32>>,
    ) -> (
        Vec<Dim>,
        Option<(Vec<u8>, usize)>,
        Vec<HashMap<Dim, HashSet<u32>>>,
    ) {
        let mut known_by_dim = known_seed.clone();
        if self.is_keyframe {
            known_by_dim.clear();
            for (&dim, list) in &self.header_mobs {
                known_by_dim.insert(dim, list.iter().map(|m| m.id).collect());
            }
        }
        let mut dim_table: Vec<Dim> = Vec::new();
        let mut batches: Vec<(u16, u16, Vec<MobCompactPatch>)> = Vec::new();
        let mut omitted_by_tick: Vec<HashMap<Dim, HashSet<u32>>> =
            vec![HashMap::new(); self.ticks.len()];
        for (t_idx, rec) in self.ticks.iter().enumerate() {
            for (dim, lrec) in rec.levels.iter() {
                let d_idx = match dim_table.iter().position(|d| d == dim) {
                    Some(i) => i as u16,
                    None => {
                        let i = dim_table.len() as u16;
                        dim_table.push(*dim);
                        i
                    }
                };
                let known = known_by_dim.entry(*dim).or_default();
                let mut tick_patches = Vec::new();
                for &(id, ref opt) in lrec.mob_changes() {
                    match opt {
                        None => {
                            known.remove(&id);
                        }
                        Some(m) => {
                            if !known.insert(id) {
                                tick_patches.push(MobCompactPatch::from_mob(m));
                                omitted_by_tick[t_idx]
                                    .entry(*dim)
                                    .or_default()
                                    .insert(id);
                            }
                        }
                    }
                }
                if !tick_patches.is_empty() {
                    batches.push((t_idx as u16, d_idx, tick_patches));
                }
            }
        }
        if batches.is_empty() {
            return (Vec::new(), None, omitted_by_tick);
        }
        let blob = encode_mob_patch_batches_rrtl(&batches);
        (dim_table, rrtl_blob_to_lz4_pair(&blob), omitted_by_tick)
    }
}

#[derive(Default)]
pub struct CowLevelPrev {
    pub chunk_touch_cursor: Option<(u64, u64)>,
    pub chunks: FxHashMap<(i32, i32), Arc<Chunk>>,
    pub chunks_dirty_since_hdr: bool,
    pub chunks_hdr_arc: Option<Arc<FxHashMap<(i32, i32), Arc<Chunk>>>>,
    pub chunk_ticks: HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>,
    pub ticks_dirty_since_hdr: bool,
    pub ticks_hdr_arc: Option<Arc<HashMap<(i32, i32), Arc<(ChunkTicks, ChunkTicks)>>>>,
    pub block_entities: HashMap<(i32, i32, i32), Arc<BlockEntity>>,
    pub beehive_ticks_delta: FxHashMap<(i32, i32, i32), i32>,
    pub beehive_ticking: Option<Arc<Vec<(i32, i32, i32)>>>,
    pub be_ticker_order: Option<Arc<Vec<(i32, i32, i32)>>>,
    pub be_asleep: Option<Arc<Vec<(i32, i32, i32)>>>,
    pub be_encoded_tags: FxHashMap<(i32, i32, i32), Tag>,
    pub be_dirty_since_hdr: bool,
    pub be_hdr_arc: Option<Arc<HashMap<(i32, i32, i32), Arc<BlockEntity>>>>,
    pub world_revision: u64,
    pub block_names: Option<Arc<FxHashMap<(i32, i32, i32), Tag>>>,
    pub be_attachments: Option<Arc<Vec<((i32, i32, i32), Attachments)>>>,
    pub world_attachments: Option<Arc<Attachments>>,
    pub border_tag: Option<Tag>,
    pub border: Option<Arc<WorldBorder>>,
    pub inhabited: FxHashMap<(i32, i32), i64>,
    pub inhabited_ticking: Option<Arc<Vec<(i32, i32)>>>,
    pub inhabited_dirty_since_hdr: bool,
    pub inhabited_hdr_arc: Option<Arc<FxHashMap<(i32, i32), i64>>>,
    pub forced_chunks: Option<Arc<HashSet<(i32, i32)>>>,
    pub mobs: FxHashMap<u32, Arc<super::super::Mob>>,
    pub mob_order: Vec<u32>,
    pub dropped_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub dropped_map: FxHashMap<u32, (Arc<super::super::ItemEntity>, i64, bool)>,
    pub dropped_order: Vec<u32>,
    pub orbs_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub orbs: Option<Arc<horizon_client::join_seq::JoinList<super::super::ExperienceOrb>>>,
    pub tnts_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub tnts: Option<Arc<horizon_client::join_seq::JoinList<horizon_gameplay::tnt::PrimedTnt>>>,
    pub proj_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub projectiles: Option<
        Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>>,
    >,
    pub boats_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub boats:
        Option<Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>>>,
    pub carts_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub carts_map: FxHashMap<u32, (Arc<horizon_gameplay::minecarts::Minecart>, i64, bool)>,
    pub carts_order: Vec<u32>,
    pub falling_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub falling: Option<
        Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>>,
    >,
    pub paintings_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub paintings:
        Option<Arc<horizon_client::join_seq::JoinList<horizon_client::entities::Painting>>>,
    pub frames_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub item_frames:
        Option<Arc<horizon_client::join_seq::JoinList<horizon_client::entities::ItemFrame>>>,
    pub stands_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub armor_stands:
        Option<Arc<horizon_client::join_seq::JoinList<horizon_client::entities::ArmorStand>>>,
    pub cushions_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub cushions:
        Option<Arc<horizon_client::join_seq::JoinList<horizon_client::entities::Cushion>>>,
    pub crystals_stamp: Option<horizon_client::join_seq::ListStamp>,
    pub crystals: Option<Arc<horizon_client::join_seq::JoinList<super::super::dragon::Crystal>>>,
    pub knot_ids: Option<Arc<HashMap<[i32; 3], u32>>>,
    pub persist_uuids: HashMap<u32, [i32; 4]>,
    pub persist_uuids_dirty: bool,
    pub persist_uuids_hdr_arc: Option<Arc<HashMap<u32, [i32; 4]>>>,
    pub persist_raw: HashMap<u32, Arc<Tag>>,
    pub persist_raw_dirty: bool,
    pub persist_raw_hdr_arc: Option<Arc<HashMap<u32, Arc<Tag>>>>,
    pub raids_mem: Option<Arc<Raids>>,
    pub raid_runtime: Option<Arc<RaidRuntimeSnapshot>>,
    pub died: Option<Arc<HashSet<u32>>>,
    pub last_hurt_by_player: Option<Arc<HashMap<u32, super::super::combat::PlayerCredit>>>,
    pub love_cause: Option<Arc<HashMap<u32, Option<u32>>>>,
    pub persist_passenger_slots:
        Option<Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>>>,
    pub lid_openers: Option<Arc<HashMap<(i32, i32, i32), i32>>>,
    pub lectern_pulses: Option<Arc<Vec<((i32, i32, i32), i32)>>>,
    pub portals_entities: Option<Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>>,
    pub chest_openers: Option<Arc<Vec<((i32, i32, i32), (i32, f64))>>>,
    pub shulker_anims: Option<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>>>,
    pub gateway_anims:
        Option<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>>>,
    pub hoppers: Option<Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>>>,
    pub comparator_outputs: Option<Arc<FxHashMap<BlockPos, i32>>>,
    pub torch_toggles: Option<Arc<Vec<(BlockPos, i64)>>>,
    pub moving_pistons: Option<Arc<Vec<(BlockPos, MovingPiston)>>>,
    pub piston_pushes: Option<Arc<Vec<(BlockPos, MovingPiston, f32)>>>,
    pub block_events: Option<Arc<VecDeque<BlockEventData>>>,
    pub rare: Option<Arc<CowLevelRare>>,
}

#[derive(Default)]
pub struct CowGlobalPrev {
    pub anchor_ids: Option<Arc<HashSet<u128>>>,
    pub rules: Option<Arc<GameRules>>,
    pub ordered_state: Option<Arc<OrderedStateSnapshot>>,
    pub command_clocks: Option<Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>>>,
    pub command_clocks_ticking: Option<Arc<Vec<String>>>,
    pub command_clocks_last_delta: i64,
    pub fangs: Option<Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>>>,
    pub ominous_spawners: Option<Arc<Vec<(u32, Tag)>>>,
    pub portals_entities: Option<Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>>,
    pub lectern_pulses: Option<Arc<Vec<((i32, i32, i32), i32)>>>,
    pub lid_openers: Option<Arc<HashMap<(i32, i32, i32), i32>>>,
    pub entity_attachments: Option<Arc<FxHashMap<u32, Attachments>>>,
    pub guest_attachments: Option<Arc<HashMap<u128, Attachments>>>,
    pub scheduled_events: Option<Arc<Vec<Scheduled>>>,
    pub border_tag: Option<Tag>,
    pub border: Option<Arc<WorldBorder>>,
    pub bossbars: Option<Arc<Tag>>,
    pub fight_tag: Option<Arc<Option<Tag>>>,
    pub trader_disk_loaded: bool,
    pub trader_tag: Option<Arc<Option<Tag>>>,
    pub scoreboard_tag: Option<Tag>,
    pub scoreboard: Option<Arc<Scoreboard>>,
    pub rand_seq_tag: Option<Tag>,
    pub rand_sequences: Option<Arc<horizon_client::random_sequences::RandomSequences>>,
    pub command_storage: Option<Arc<CommandStorage>>,
    pub stopwatches_elapsed: Option<Arc<BTreeMap<String, i64>>>,
    pub player_extra: Option<Arc<Option<Tag>>>,
    pub shoulder_time: Option<Arc<HashMap<[i32; 4], i64>>>,
    pub end_gateway_cooldowns: Option<Arc<HashMap<u32, i32>>>,
    pub player_beds: Option<Arc<Vec<(Dim, [i32; 3])>>>,
    pub lead_killers: Option<Arc<HashMap<u32, (u128, Dim)>>>,
    pub cmd_post_effects: Option<Arc<Vec<String>>>,
    pub mob_players: Option<Arc<FxHashMap<u32, u32>>>,
    pub player_attachments: Option<Arc<horizon_mod_runtime::attachments::ResidentAttachments>>,
    pub globals: Option<Arc<ServerTickGlobals>>,
    pub guests_slice: Option<Arc<[CowGuestRecord]>>,
    pub guests: HashMap<u128, CowGuestPrev>,
    pub levels: HashMap<Dim, CowLevelPrev>,
}
