use super::super::{Dim, Game};
use super::capture::capture_guests_snapshot;
use super::scrub_perf::*;
use super::scrub_server_types::*;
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
    save::block_entity_encode,
    scoreboard::Scoreboard,
    sculk::WardenSpawnTracker,
    world::{HealthRules, Weather},
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::{BlockPos, ChunkPos},
    random::LevelRandom,
    ticks::ChunkTicks,
};
use horizon_mod_runtime::attachments::Attachments;
use horizon_world::level::{BlockEventData, MovingPiston, Ticks};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, OnceLock},
};


pub fn mob_unchanged(live: &super::super::Mob, prev: &super::super::Mob) -> bool {
    live.id == prev.id
        && live.removed == prev.removed
        && live.age == prev.age
        && live.position == prev.position
        && live.previous == prev.previous
        && live.velocity == prev.velocity
        && live.yaw.to_bits() == prev.yaw.to_bits()
        && live.body_yaw.to_bits() == prev.body_yaw.to_bits()
        && live.head_yaw.to_bits() == prev.head_yaw.to_bits()
        && live.head_pitch.to_bits() == prev.head_pitch.to_bits()
        && live.health.to_bits() == prev.health.to_bits()
        && live.hurt_time == prev.hurt_time
        && live.invulnerable == prev.invulnerable
        && live.death_time == prev.death_time
        && live.swell == prev.swell
        && live.ambient_timer == prev.ambient_timer
        && live.random.state() == prev.random.state()
        && live.random.cached_gaussian().map(f64::to_bits)
            == prev.random.cached_gaussian().map(f64::to_bits)
        && live.limb_position.to_bits() == prev.limb_position.to_bits()
        && live.limb_speed.to_bits() == prev.limb_speed.to_bits()
        && live.anim.attack_anim.to_bits() == prev.anim.attack_anim.to_bits()
        && live.extra.anger == prev.extra.anger
        && live.extra.anger_end == prev.extra.anger_end
        && live.extra.counter == prev.extra.counter
        && live.extra.counter2 == prev.extra.counter2
        && live.extra.anim_ticks == prev.extra.anim_ticks
        && live.extra.egg_time == prev.extra.egg_time
        && live.extra.flag == prev.extra.flag
        && live.extra.flag2 == prev.extra.flag2
        && live.extra.sheared == prev.extra.sheared
        && live.extra.color == prev.extra.color
        && live.extra.size == prev.extra.size
        && live.extra.mount == prev.extra.mount
        && live.extra.rider == prev.extra.rider
        && live.extra.leader == prev.extra.leader
        && live.ai.aggressive == prev.ai.aggressive
        && live.extra.profession == prev.extra.profession
        && live.extra.villager_level == prev.extra.villager_level
        && live.extra.variant == prev.extra.variant
        && live.extra.variant2 == prev.extra.variant2
}

pub fn chunk_ticks_eq(live: Option<&ChunkTicks>, cached: &ChunkTicks) -> bool {
    match live {
        None => cached.count() == 0,
        Some(t) => t.count() == cached.count() && t.queued() == cached.queued(),
    }
}

pub fn cow_capture_guests(
    game: &Game<'_>,
    prev_map: &mut HashMap<u128, CowGuestPrev>,
    force_full: bool,
) -> (Vec<CowGuestRecord>, Vec<u128>) {
    let (raw_guests, online) = capture_guests_snapshot(game);
    let mut out = Vec::with_capacity(raw_guests.len());
    for (uuid, g) in raw_guests {
        let p = prev_map.entry(uuid).or_default();
        let dimension = if let Some(prev) = &p.dimension
            && &**prev == g.dimension.as_str()
        {
            Arc::clone(prev)
        } else {
            let arc: Arc<str> = Arc::from(g.dimension.as_str());
            p.dimension = Some(Arc::clone(&arc));
            arc
        };
        let inventory = if let Some(prev) = &p.inventory
            && **prev == g.inventory
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.inventory);
            p.inventory = Some(Arc::clone(&arc));
            arc
        };
        let armor = if let Some(prev) = &p.armor
            && **prev == g.armor
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.armor);
            p.armor = Some(Arc::clone(&arc));
            arc
        };
        let offhand = if let Some(prev) = &p.offhand
            && **prev == g.offhand
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.offhand);
            p.offhand = Some(Arc::clone(&arc));
            arc
        };
        let carried = if let Some(prev) = &p.carried
            && **prev == g.carried
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.carried);
            p.carried = Some(Arc::clone(&arc));
            arc
        };
        let ender_items = if let Some(prev) = &p.ender_items
            && **prev == g.ender_items
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.ender_items);
            p.ender_items = Some(Arc::clone(&arc));
            arc
        };
        let craft_grid = if let Some(prev) = &p.craft_grid
            && **prev == g.craft_grid
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.craft_grid);
            p.craft_grid = Some(Arc::clone(&arc));
            arc
        };
        let craft_result = if let Some(prev) = &p.craft_result
            && **prev == g.craft_result
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.craft_result);
            p.craft_result = Some(Arc::clone(&arc));
            arc
        };
        let advancements = if let Some(prev) = &p.advancements
            && prev.criteria == g.advancements.criteria
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.advancements);
            p.advancements = Some(Arc::clone(&arc));
            arc
        };
        let stats = if let Some(prev) = &p.stats
            && **prev == g.stats
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.stats);
            p.stats = Some(Arc::clone(&arc));
            arc
        };
        let post_effects = if let Some(prev) = &p.post_effects
            && **prev == g.post_effects
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.post_effects);
            p.post_effects = Some(Arc::clone(&arc));
            arc
        };
        let saved = if let Some(prev) = &p.saved
            && **prev == g.saved
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.saved);
            p.saved = Some(Arc::clone(&arc));
            arc
        };
        let effects = if g.effects.is_empty() {
            if let Some(prev) = &p.effects
                && prev.is_empty()
            {
                Arc::clone(prev)
            } else {
                static EMPTY_EFF: OnceLock<Arc<Vec<horizon_client::effects::EffectInstance>>> =
                    OnceLock::new();
                let arc = Arc::clone(EMPTY_EFF.get_or_init(|| Arc::new(Vec::new())));
                p.effects = Some(Arc::clone(&arc));
                arc
            }
        } else if let Some(prev) = &p.effects
            && **prev == g.effects
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.effects);
            p.effects = Some(Arc::clone(&arc));
            arc
        };
        let cooldowns = if g.cooldowns.is_empty() {
            if let Some(prev) = &p.cooldowns
                && prev.is_empty()
            {
                Arc::clone(prev)
            } else {
                static EMPTY_CD: OnceLock<Arc<horizon_client::cooldowns::Cooldowns>> =
                    OnceLock::new();
                let arc = Arc::clone(EMPTY_CD.get_or_init(|| Arc::new(Default::default())));
                p.cooldowns = Some(Arc::clone(&arc));
                arc
            }
        } else {
            let same = p.cooldowns.as_ref().is_some_and(|prev| {
                if prev.is_empty() {
                    return false;
                }
                let mut a: Vec<(&str, i32)> = prev.remaining().map(|(k, v)| (k.as_ref(), v)).collect();
                let mut b: Vec<(&str, i32)> = g.cooldowns.remaining().map(|(k, v)| (k.as_ref(), v)).collect();
                if a.len() != b.len() {
                    return false;
                }
                a.sort_unstable();
                b.sort_unstable();
                a == b
            });
            if same {
                Arc::clone(p.cooldowns.as_ref().unwrap())
            } else {
                let arc = Arc::new(g.cooldowns);
                p.cooldowns = Some(Arc::clone(&arc));
                arc
            }
        };
        let attachments = if !force_full
            && let Some(prev) = &p.attachments
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.attachments);
            p.attachments = Some(Arc::clone(&arc));
            arc
        };
        let recipe_book = if !force_full
            && let Some(prev) = &p.recipe_book
            && prev.open == g.recipe_book.open
            && prev.filtering == g.recipe_book.filtering
        {
            Arc::clone(prev)
        } else {
            let arc = Arc::new(g.recipe_book);
            p.recipe_book = Some(Arc::clone(&arc));
            arc
        };
        let motion = if force_full || p.motion.is_none() {
            let arc = g.motion.map(Arc::new);
            p.motion = arc.clone();
            arc
        } else {
            p.motion.clone()
        };
        let play_continuity = game.lan.as_ref().and_then(|host| {
            host.hub
                .guests
                .iter()
                .find(|hg| hg.uuid == g.uuid)
                .and_then(|hg| host.rreturn_capture_guest_play_continuity(hg.conn))
        });
        let play_continuity = if force_full {
            let arc = play_continuity.map(Arc::new);
            p.play_continuity = arc.clone();
            arc
        } else {
            match (play_continuity, &p.play_continuity) {
                (Some(cur), Some(prev)) if **prev == cur => Some(Arc::clone(prev)),
                (Some(cur), _) => {
                    let arc = Arc::new(cur);
                    p.play_continuity = Some(Arc::clone(&arc));
                    Some(arc)
                }
                (None, _) => {
                    p.play_continuity = None;
                    None
                }
            }
        };
        out.push(CowGuestRecord {
            uuid: g.uuid,
            dimension,
            position: g.position,
            velocity: g.velocity,
            yaw: g.yaw,
            pitch: g.pitch,
            head_yaw: g.head_yaw,
            on_ground: g.on_ground,
            ground: g.ground,
            game_mode: g.game_mode,
            previous_game_mode: g.previous_game_mode,
            flying: g.flying,
            flying_speed: g.flying_speed,
            allow_flight: g.allow_flight,
            sprinting: g.sprinting,
            sneaking: g.sneaking,
            fall_flying: g.fall_flying,
            sleeping: g.sleeping,
            shoulders: g.shoulders,
            living_flags: g.living_flags,
            stuck: g.stuck,
            bed: g.bed,
            sleep_timer: g.sleep_timer,
            vehicle: g.vehicle,
            vehicle_order: g.vehicle_order,
            vehicle_good: g.vehicle_good,
            spawn: g.spawn,
            respawn_elsewhere: g.respawn_elsewhere,
            last_death: g.last_death,
            health: g.health,
            absorption: g.absorption,
            food: g.food,
            saturation: g.saturation,
            exhaustion: g.exhaustion,
            food_timer: g.food_timer,
            fire_ticks: g.fire_ticks,
            air: g.air,
            ticks_frozen: g.ticks_frozen,
            fall_distance: g.fall_distance,
            xp_level: g.xp_level,
            xp_progress: g.xp_progress,
            xp_total: g.xp_total,
            xp_seed: g.xp_seed,
            inventory,
            armor,
            offhand,
            carried,
            ender_items,
            selected: g.selected,
            craft_grid,
            craft_result,
            effects,
            effects_tick_count: g.effects_tick_count,
            effects_changes: g.effects_changes,
            shield_cooldown: g.shield_cooldown,
            cooldowns,
            recipe_book,
            advancements,
            stats,
            seen_credits: g.seen_credits,
            post_effects,
            attachments,
            saved,
            hook: g.hook,
            motion,
            play_continuity,
        });
    }
    (out, online)
}

pub fn empty_proj(
) -> Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_boats() -> Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_gameplay::boats::Boat, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_carts(
) -> Arc<horizon_client::join_seq::JoinList<horizon_gameplay::minecarts::Minecart, false>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::JoinList<horizon_gameplay::minecarts::Minecart, false>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_falling() -> Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>> {
    static E: OnceLock<Arc<horizon_client::join_seq::JoinList<Box<super::super::FallingBlock>, false>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_others(
) -> Arc<horizon_client::join_seq::ResidentList<super::super::commands::OtherEntity>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::ResidentList<super::super::commands::OtherEntity>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_fangs() -> Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>> {
    static E: OnceLock<
        Arc<horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>>,
    > = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Default::default())))
}

pub fn empty_tridents() -> Arc<Vec<TridentSnapshot>> {
    static E: OnceLock<Arc<Vec<TridentSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_rockets() -> Arc<Vec<RocketSnapshot>> {
    static E: OnceLock<Arc<Vec<RocketSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_breath() -> Arc<Vec<BreathSnapshot>> {
    static E: OnceLock<Arc<Vec<BreathSnapshot>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_thrown_potions() -> Arc<ThrownPotionsSnapshot> {
    static E: OnceLock<Arc<ThrownPotionsSnapshot>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(ThrownPotionsSnapshot::default())))
}

pub fn empty_ominous() -> Arc<Vec<(u32, Tag)>> {
    static E: OnceLock<Arc<Vec<(u32, Tag)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_block_events() -> Arc<VecDeque<BlockEventData>> {
    static E: OnceLock<Arc<VecDeque<BlockEventData>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(VecDeque::new())))
}

pub fn empty_moving_pistons() -> Arc<Vec<(BlockPos, MovingPiston)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, MovingPiston)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_piston_pushes() -> Arc<Vec<(BlockPos, MovingPiston, f32)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, MovingPiston, f32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_torch_toggles() -> Arc<Vec<(BlockPos, i64)>> {
    static E: OnceLock<Arc<Vec<(BlockPos, i64)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_comparators() -> Arc<FxHashMap<BlockPos, i32>> {
    static E: OnceLock<Arc<FxHashMap<BlockPos, i32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_hoppers() -> Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>> {
    static E: OnceLock<Arc<FxHashMap<(i32, i32, i32), super::super::machines::HopperState>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_raids() -> Arc<Raids> {
    static E: OnceLock<Arc<Raids>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Raids::default())))
}

pub fn empty_chest_openers() -> Arc<Vec<((i32, i32, i32), (i32, f64))>> {
    static E: OnceLock<Arc<Vec<((i32, i32, i32), (i32, f64))>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_shulker_anims() -> Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>> {
    static E: OnceLock<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::Shulker)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_gateway_anims() -> Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>> {
    static E: OnceLock<Arc<Vec<([i32; 3], horizon_client::block_entity_anim::EndGateway)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_portals_entities() -> Arc<HashMap<u32, horizon_client::nether_portal::PortalState>> {
    static E: OnceLock<Arc<HashMap<u32, horizon_client::nether_portal::PortalState>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_lectern_pulses() -> Arc<Vec<((i32, i32, i32), i32)>> {
    static E: OnceLock<Arc<Vec<((i32, i32, i32), i32)>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_lid_openers() -> Arc<HashMap<(i32, i32, i32), i32>> {
    static E: OnceLock<Arc<HashMap<(i32, i32, i32), i32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_passenger_slots() -> Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>> {
    static E: OnceLock<Arc<HashMap<u32, Vec<super::super::persist::PassengerSlot>>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_hurt_by_player() -> Arc<HashMap<u32, super::super::combat::PlayerCredit>> {
    static E: OnceLock<Arc<HashMap<u32, super::super::combat::PlayerCredit>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_love_cause() -> Arc<HashMap<u32, Option<u32>>> {
    static E: OnceLock<Arc<HashMap<u32, Option<u32>>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

pub fn empty_died() -> Arc<HashSet<u32>> {
    static E: OnceLock<Arc<HashSet<u32>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashSet::new())))
}

pub fn empty_command_clocks() -> Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>> {
    static E: OnceLock<Arc<BTreeMap<String, (i64, super::super::chat::WorldClock)>>> =
        OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(BTreeMap::new())))
}

pub fn empty_scheduled() -> Arc<Vec<Scheduled>> {
    static E: OnceLock<Arc<Vec<Scheduled>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(Vec::new())))
}

pub fn empty_entity_attachments() -> Arc<FxHashMap<u32, Attachments>> {
    static E: OnceLock<Arc<FxHashMap<u32, Attachments>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(FxHashMap::default())))
}

pub fn empty_guest_attachments() -> Arc<HashMap<u128, Attachments>> {
    static E: OnceLock<Arc<HashMap<u128, Attachments>>> = OnceLock::new();
    Arc::clone(E.get_or_init(|| Arc::new(HashMap::new())))
}

