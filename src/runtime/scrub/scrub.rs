use super::super::{
    Dim, ExperienceOrb, FallingBlock, Game, ItemEntity, Mob,
    commands::OtherEntity,
    dragon::Crystal,
    game_mode::mode_from_id,
};
use super::policy::RollbackPolicy;
use super::restore::apply_timeline_snapshot_on_server;
use super::restore_client::apply_client_level_rollback;
use super::scrub_audio::{reset_scrub_audio_tape, stream_scrub_audio_frame};
use super::scrub_disk_store::{scrub_disk_prefetch_client, scrub_disk_truncate_after};
use super::scrub_hud::*;
use super::scrub_interpolate::{
    apply_block_rewind_to_game, apply_interpolated_poses_to_game, clear_preview_temp_chunks,
    reset_scrub_preview_cache_hits, reset_scrub_ui_preview_cache,
};
use super::scrub_perf::*;
use super::scrub_server::{
    cancel_pre_materialize_target, materialize_server_scrub, pre_materialize_server_scrub,
    release_pre_materialize_in_flight, request_pre_materialize_target, server_scrub_time_range,
    truncate_server_scrub_after,
};
use super::scrub_timeline::{with_scrub_ring, with_scrub_ring_mut};
use super::scrub_visual_fx::{
    capture_client_visual_fx, restore_client_visual_fx_exact, ClientVisualFxSnapshot,
};
use super::snapshots::{BreathSnapshot, DragonSnapshot, RocketSnapshot, TridentSnapshot};
use super::types::*;
use super::ui_snapshot::*;
use horizon_client::{
    block_entity_anim::BlockEntityAnims,
    boss_overlay::BossOverlay,
    chunk::Chunk,
    containers::BlockEntity,
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    fast_hash::FxHashMap,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    world::Weather,
    worldborder::WorldBorder,
};
use horizon_gameplay::{
    boats::Boat,
    minecarts::Minecart,
    tnt::PrimedTnt,
};
use horizon_protocol::packets::play::{self, Clientbound as C};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

pub struct AnchorClientState {
    pub dim: Dim,
    pub chunks: FxHashMap<(i32, i32), Arc<Chunk>>,
    pub day_time: i64,
    pub weather: Weather,
    pub border: WorldBorder,
    pub boss_overlay: BossOverlay,
    pub sculk_darkness: (f32, f32),
    pub flash: u32,
    pub be_anims: BlockEntityAnims,
    pub moving_pistons: Vec<([i32; 3], horizon_world::piston_shape::MovingPistonState)>,
    pub mobs: horizon_client::join_seq::JoinList<Mob>,
    pub dropped: horizon_client::join_seq::JoinList<ItemEntity>,
    pub orbs: horizon_client::join_seq::JoinList<ExperienceOrb>,
    pub tnts: horizon_client::join_seq::JoinList<PrimedTnt>,
    pub falling: horizon_client::join_seq::JoinList<FallingBlock, false>,
    pub boats: horizon_client::join_seq::JoinList<Boat, false>,
    pub carts: horizon_client::join_seq::JoinList<Minecart, false>,
    pub projectiles:
        horizon_client::join_seq::JoinList<horizon_client::projectiles::Projectile, false>,
    pub crystals: horizon_client::join_seq::JoinList<Crystal>,
    pub paintings: horizon_client::join_seq::JoinList<Painting>,
    pub item_frames: horizon_client::join_seq::JoinList<ItemFrame>,
    pub armor_stands: horizon_client::join_seq::JoinList<ArmorStand>,
    pub cushions: horizon_client::join_seq::JoinList<Cushion>,
    pub others: horizon_client::join_seq::ResidentList<OtherEntity>,
    pub dragon: Option<DragonSnapshot>,
    pub tridents: Vec<TridentSnapshot>,
    pub rockets: Vec<RocketSnapshot>,
    pub breath_clouds: Vec<BreathSnapshot>,
    pub fangs: horizon_client::join_seq::ResidentList<super::super::fangs::Fangs>,
    pub thrown_potions: ThrownPotionsSnapshot,
    pub particles: Vec<horizon_client::particles::Particle>,
    pub elder_guardians: Vec<i32>,
    pub player: Option<horizon_client::motion::PlayerMotion>,
    pub yaw: f32,
    pub pitch: f32,
    pub selected: usize,
    pub inventory: Vec<Option<ItemStack>>,
    pub armor: [Option<ItemStack>; 4],
    pub offhand: Option<ItemStack>,
    pub visible_hands: [(usize, Option<ItemStack>); 2],
    pub hands_replaced: [bool; 2],
    pub using: Option<(usize, u32)>,
    pub use_duration: i32,
    pub fov_modifier: f32,
    pub walk_dist: f32,
    pub bob: f32,
    pub carried: Option<ItemStack>,
    pub craft_grid: Vec<Option<ItemStack>>,
    pub ender_items: Vec<Option<ItemStack>>,
    pub ui: ClientUiSnapshot,
    pub open_container_bes: Vec<((i32, i32, i32), BlockEntity)>,
    pub game_mode: i32,
    pub previous_game_mode: Option<i32>,
    pub experience: Experience,
    pub acting_abilities: Option<PlayerAbilities>,
    pub dim_visual: ClientDimVisualState,
    pub portal_overlay: (f32, f32),
    pub anchor_tick: i64,
    pub world_game_time: i64,
    pub texture_ticks: u64,
    pub visual_offset: i64,
    pub hand_continuity: ClientHandContinuitySnapshot,
    pub remote_mining: Option<RemoteMiningSnapshot>,
    pub visual_fx: ClientVisualFxSnapshot,
}

thread_local! {
    static ANCHOR_STATE: RefCell<Option<AnchorClientState>> = const { RefCell::new(None) };
    static LAST_PREMAT_SENT: RefCell<(i64, Option<Instant>)> = const { RefCell::new((i64::MIN, None)) };
    static LAST_LAN_ENV_SENT: RefCell<(i64, Option<Instant>)> = const { RefCell::new((i64::MIN, None)) };
}

fn broadcast_remote_guest_preview_env(
    srv: &Game<'_>,
    preview_gt: i64,
    preview_day: i64,
    rain_level: f32,
    thunder_level: f32,
    clock_rate: f32,
) {
    let Some(host) = srv.lan.as_ref() else {
        return;
    };
    let has_remote = host.hub.guests.as_slice().iter().any(|g| {
        g.address != horizon_client::lan::conn::MEMORY_ADDRESS
            && g.placed
            && g.participates_online()
    });
    if !has_remote {
        return;
    }
    let overworld_clock = host
        .hub
        .sync_data()
        .id("minecraft:world_clock", "minecraft:overworld")
        .unwrap_or(0);
    let time_pkt = C::SetTime(play::SetTime {
        game_time: preview_gt,
        clocks: vec![play::ClockState {
            clock: overworld_clock,
            total_ticks: preview_day,
            partial_tick: 0.0,
            rate: clock_rate,
        }],
    });
    let rain_pkt = C::GameEvent(play::GameEvent {
        event: 7,
        param: rain_level,
    });
    let thunder_pkt = C::GameEvent(play::GameEvent {
        event: 8,
        param: thunder_level,
    });
    for g in host.hub.guests.as_slice() {
        if g.address != horizon_client::lan::conn::MEMORY_ADDRESS
            && g.placed
            && g.participates_online()
        {
            g.send(&time_pkt);
            g.send(&rain_pkt);
            g.send(&thunder_pkt);
        }
    }
}

fn capture_anchor_client_state(game: &mut Game<'_>) -> AnchorClientState {
    let registry = game.pack.assets.registry;
    let tridents = game
        .tridents
        .iter()
        .map(|t| {
            let uuid = game.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&t.id);
            TridentSnapshot {
                join: t.join,
                id: t.id,
                nbt: t.to_nbt(uuid, registry, raw),
                previous: t.previous,
                in_ground_time: t.in_ground_time,
                no_physics: t.no_physics,
                owner: t.owner,
                guest: t.guest,
            }
        })
        .collect();
    let rockets = game
        .rockets
        .iter()
        .map(|r| {
            let uuid = game.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&r.id);
            RocketSnapshot {
                id: r.id,
                nbt: r.to_nbt(uuid, None, raw),
                attached: r.attached,
                guest: r.guest,
                owner: r.owner,
                attached_to: r.attached_to,
            }
        })
        .collect();
    let breath_clouds = game
        .breath_clouds
        .iter()
        .map(|c| {
            let uuid = game.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&c.id);
            BreathSnapshot {
                id: c.id,
                nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                at: c.at,
                motion: c.motion,
                radius: c.radius,
                age: c.age,
                duration: c.duration,
                from_dragon: c.from_dragon,
                potion_none: c.potion.is_none(),
                victims: c.victims.clone(),
            }
        })
        .collect();
    AnchorClientState {
        dim: game.dim,
        chunks: (&*game.world.chunks).clone(),
        day_time: game.world.day_time,
        weather: game.world.weather,
        border: game.border.clone(),
        boss_overlay: game.boss_overlay.clone(),
        sculk_darkness: game.sculk.darkness,
        flash: game.flash,
        be_anims: game.be_anims.clone(),
        moving_pistons: game.world.moving_pistons.clone(),
        mobs: game.mobs.clone(),
        dropped: game.dropped.clone(),
        orbs: game.orbs.clone(),
        tnts: game.tnts.clone(),
        falling: game.falling.clone(),
        boats: game.boats.clone(),
        carts: game.carts.clone(),
        projectiles: game.creatures.projectiles.clone(),
        crystals: game.crystals.clone(),
        paintings: game.paintings.clone(),
        item_frames: game.item_frames.clone(),
        armor_stands: game.armor_stands.clone(),
        cushions: game.cushions.clone(),
        others: game.others.clone(),
        dragon: game.dragon.as_ref().map(DragonSnapshot::from_live),
        tridents,
        rockets,
        breath_clouds,
        fangs: game.fangs.list.clone(),
        thrown_potions: game.potions.rreturn_capture_thrown(),
        particles: game.particles.live().cloned().collect(),
        elder_guardians: game.particles.elder_guardians().to_vec(),
        player: game.player.clone(),
        yaw: game.yaw,
        pitch: game.pitch,
        selected: game.selected,
        inventory: game.inventory.clone(),
        armor: game.armor.clone(),
        offhand: game.offhand.clone(),
        visible_hands: game.rreturn_hand_visual_state().0,
        hands_replaced: game.rreturn_hand_visual_state().1,
        using: game.using,
        use_duration: game.use_duration,
        fov_modifier: game.view.fov_modifier,
        walk_dist: game.avatar.walk_dist,
        bob: game.avatar.bob,
        carried: game.carried.clone(),
        craft_grid: game.craft_grid.clone(),
        ender_items: game.ender_items.clone(),
        ui: capture_client_ui_snapshot(game),
        open_container_bes: if game.container.is_some() {
            game.container_parts()
                .into_iter()
                .filter_map(|(pos, _)| game.world.block_entities.get(&pos).map(|be| (pos, be.clone())))
                .collect()
        } else {
            Vec::new()
        },
        game_mode: game.mode_id(),
        previous_game_mode: game.previous_mode.map(|m| m.id()),
        experience: game.experience,
        acting_abilities: game.acting_abilities,
        dim_visual: game.rreturn_capture_dim_visual(),
        portal_overlay: game.rreturn_portal_overlay_state(),
        anchor_tick: game.world.game_time,
        world_game_time: game.world.game_time,
        texture_ticks: game.texture_ticks,
        visual_offset: game.visual_offset,
        hand_continuity: game.rreturn_capture_hand_continuity(),
        remote_mining: game.rreturn_capture_remote_mining(),
        visual_fx: capture_client_visual_fx(game),
    }
}

fn restore_anchor_client_state(game: &mut Game<'_>, anchor: AnchorClientState) {
    if game.dim != anchor.dim || game.rreturn_needs_dim_visual_sync(anchor.dim) {
        let center_pos = anchor
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z]);
        game.rreturn_switch_client_dim_and_chunks(
            anchor.dim,
            Some(&anchor.dim_visual),
            Some(anchor.chunks),
            center_pos,
            false,
        );
    }
    game.world.game_time = anchor.world_game_time;
    game.texture_ticks = anchor.texture_ticks;
    game.visual_offset = anchor.visual_offset;
    game.world.day_time = anchor.day_time;
    game.world.weather = anchor.weather;
    game.border = anchor.border;
    game.boss_overlay = anchor.boss_overlay;
    game.sculk.darkness = anchor.sculk_darkness;
    game.flash = anchor.flash;
    let kinds = std::mem::take(&mut game.be_anims.kinds);
    game.be_anims = anchor.be_anims;
    if game.be_anims.kinds.is_empty() {
        game.be_anims.kinds = kinds;
    }
    game.world.moving_pistons = anchor.moving_pistons;
    game.mobs = anchor.mobs;
    for m in game.mobs.iter_mut() {
        m.previous = m.position;
        m.previous_yaw = m.yaw;
        m.previous_body_yaw = m.body_yaw;
        m.previous_head_yaw = m.head_yaw;
        m.previous_head_pitch = m.head_pitch;
        m.previous_limb_speed = m.limb_speed;
        m.previous_swell = m.swell;
        m.anim.attack_anim_o = m.anim.attack_anim;
        m.anim.flap_o = m.anim.flap;
        m.anim.flap_speed_o = m.anim.flap_speed;
        m.anim.vo = m.anim.v;
    }
    game.mob_index = Default::default();
    game.dropped = anchor.dropped;
    game.orbs = anchor.orbs;
    game.tnts = anchor.tnts;
    game.falling = anchor.falling;
    game.boats = anchor.boats;
    game.carts = anchor.carts;
    game.creatures.projectiles = anchor.projectiles;
    game.crystals = anchor.crystals;
    game.paintings = anchor.paintings;
    game.item_frames = anchor.item_frames;
    game.armor_stands = anchor.armor_stands;
    game.cushions = anchor.cushions;
    game.others = anchor.others;
    if let Some(d) = anchor.dragon.and_then(|ds| ds.to_live(game.level.seed)) {
        game.dragon.replace(d);
    } else {
        game.dragon.discard();
    }
    let registry = game.pack.assets.registry;
    game.tridents.clear();
    for ts in &anchor.tridents {
        if let Some(n) = horizon_client::entity_nbt::trident_from_nbt(&ts.nbt) {
            let mut t = horizon_gameplay::trident::ThrownTrident::from_nbt(n, &ts.nbt, registry);
            t.id = ts.id;
            t.previous = ts.previous;
            t.in_ground_time = ts.in_ground_time;
            t.no_physics = ts.no_physics;
            t.owner = ts.owner;
            t.guest = ts.guest;
            game.tridents.push(t);
        }
    }
    game.rockets.clear();
    for rs in &anchor.rockets {
        if let Some(rn) = horizon_client::entity_nbt::firework_rocket_from_nbt(&rs.nbt, None) {
            let mut r = horizon_gameplay::fireworks::Rocket::from_nbt(rn);
            r.id = rs.id;
            r.attached = rs.attached;
            r.guest = rs.guest;
            r.owner = rs.owner;
            r.attached_to = rs.attached_to;
            game.rockets.push(r);
        }
    }
    game.breath_clouds.clear();
    for bs in &anchor.breath_clouds {
        if let Some((_, mut cloud)) = super::super::potions::potion_cloud_from_nbt(&bs.nbt) {
            cloud.id = bs.id;
            cloud.motion = bs.motion;
            cloud.from_dragon = bs.from_dragon;
            cloud.victims = bs.victims.clone();
            game.breath_clouds.push(cloud);
        } else if bs.from_dragon || bs.potion_none {
            game.breath_clouds.push(super::super::dragon::Breath {
                attachment_lifetime: Default::default(),
                join: Default::default(),
                id: bs.id,
                at: bs.at,
                motion: bs.motion,
                radius: bs.radius,
                age: bs.age,
                duration: bs.duration,
                from_dragon: bs.from_dragon,
                victims: bs.victims.clone(),
                potion: None,
            });
        }
    }
    game.fangs.list = anchor.fangs;
    game.potions.rreturn_restore_thrown(&anchor.thrown_potions);
    game.particles.clear();
    for mut p in anchor.particles {
        p.previous = p.position;
        game.particles.push(p);
    }
    for _ in 0..anchor.elder_guardians.len() {
        game.particles.elder_guardian();
    }
    let level = horizon_client::particles::ParticleLevel {
        world: &game.world,
        facts: game.res.facts(),
        collision: game.res.collision(),
        player: anchor
            .player
            .as_ref()
            .map(|p| ([p.position.x, p.position.y, p.position.z], p.velocity.y)),
        cached_chunk: std::cell::Cell::new(None),
    };
    game.particles.tick(&level);
    game.particles.sounds.clear();
    if anchor.game_mode != game.mode_id() {
        game.set_mode_id(anchor.game_mode);
    }
    game.previous_mode = anchor.previous_game_mode.map(mode_from_id);
    game.acting_abilities = anchor.acting_abilities;
    game.experience = anchor.experience;
    game.player = anchor.player;
    game.yaw = anchor.yaw;
    game.pitch = anchor.pitch;
    game.selected = anchor.selected;
    game.inventory = anchor.inventory;
    game.armor = anchor.armor;
    game.offhand = anchor.offhand;
    game.ender_items = anchor.ender_items;
    for (pos, be) in anchor.open_container_bes {
        game.world.block_entities.insert(pos, be);
    }
    game.using = anchor.using;
    game.use_duration = anchor.use_duration;
    game.view.fov_modifier = anchor.fov_modifier;
    game.view.old_fov_modifier = anchor.fov_modifier;
    game.avatar.walk_dist = anchor.walk_dist;
    game.avatar.walk_dist_o = anchor.walk_dist;
    game.avatar.bob = anchor.bob;
    game.avatar.bob_o = anchor.bob;
    restore_client_ui_on_scrub_commit(game, &anchor.ui, &RollbackPolicy::default());
    game.rreturn_set_hand_visual_state(anchor.visible_hands, anchor.hands_replaced);
    game.rreturn_set_portal_overlay_state(anchor.portal_overlay);
    game.rreturn_restore_hand_continuity(&anchor.hand_continuity, true);
    game.rreturn_restore_remote_mining(anchor.remote_mining.as_ref());
    restore_client_visual_fx_exact(game, &anchor.visual_fx, true);
    game.rreturn_sync_held_attack_use();
    arm_post_commit_mob_continuity(game, anchor.anchor_tick, anchor.dim);
    invalidate_preview_particle_cache();
}

const SCRUB_SPEED_STEPS: &[f64] = &[
    -4.0, -2.0, -1.0, -0.5, -0.25, 0.0, 0.25, 0.5, 1.0, 2.0, 4.0,
];

pub struct ScrubSession {
    pub active: bool,
    pub anchor_tick: i64,
    pub min_tick: i64,
    pub current_time: f64,
    pub target_time: f64,
    pub prev_applied_time: f64,
    pub playback_speed: f64,
    pub last_frame_time: Option<Instant>,
    pub last_scroll_time: Option<Instant>,
    pub scroll_velocity: f64,
    pub jog_accel: f64,
    pub start_time: Option<Instant>,
    pub applied_block_tick: i64,
    pub was_frozen_before_scrub: bool,
    pub server_was_frozen_before_scrub: bool,
}

impl Default for ScrubSession {
    fn default() -> Self {
        Self {
            active: false,
            anchor_tick: 0,
            min_tick: 0,
            current_time: 0.0,
            target_time: 0.0,
            prev_applied_time: 0.0,
            playback_speed: 0.0,
            last_frame_time: None,
            last_scroll_time: None,
            scroll_velocity: 0.0,
            jog_accel: 1.0,
            start_time: None,
            applied_block_tick: 0,
            was_frozen_before_scrub: false,
            server_was_frozen_before_scrub: false,
        }
    }
}

static SESSION: OnceLock<Mutex<ScrubSession>> = OnceLock::new();
static SCRUB_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn session_lock() -> &'static Mutex<ScrubSession> {
    SESSION.get_or_init(|| Mutex::new(ScrubSession::default()))
}

pub fn is_scrubbing() -> bool {
    SCRUB_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

pub fn snap_scrub_time_to_target() {
    if let Ok(mut s) = session_lock().lock() {
        s.current_time = s.target_time;
    }
}

pub fn is_held_scrub(min_ms: u128) -> bool {
    let s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    s.start_time
        .map(|t| t.elapsed().as_millis() >= min_ms)
        .unwrap_or(false)
}

pub fn get_scrub_info() -> Option<(f64, i64, i64)> {
    let s = session_lock().lock().ok()?;
    if !s.active {
        return None;
    }
    Some((s.current_time, s.min_tick, s.anchor_tick))
}

pub fn get_scrub_playback_speed() -> f64 {
    session_lock()
        .lock()
        .ok()
        .filter(|s| s.active)
        .map_or(0.0, |s| s.playback_speed)
}

pub fn set_scrub_playback_speed(speed: f64) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    let clamped = if speed.is_finite() {
        speed.clamp(-8.0, 8.0)
    } else {
        0.0
    };
    s.playback_speed = if clamped.abs() < 1e-4 { 0.0 } else { clamped };
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn toggle_scrub_playback() {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    if s.playback_speed.abs() > 1e-4 {
        s.playback_speed = 0.0;
    } else if s.current_time <= s.min_tick as f64 + 0.05 {
        s.playback_speed = 1.0;
    } else {
        s.playback_speed = -1.0;
    }
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn scrub_jkl_action(dir: i32) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = match dir {
        d if d < 0 => {
            if s.playback_speed >= -0.05 {
                -1.0
            } else if s.playback_speed > -1.5 {
                -2.0
            } else {
                -4.0
            }
        }
        d if d > 0 => {
            if s.playback_speed <= 0.05 {
                1.0
            } else if s.playback_speed < 1.5 {
                2.0
            } else {
                4.0
            }
        }
        _ => 0.0,
    };
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn step_scrub_playback_speed(delta: i32) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    let cur = s.playback_speed;
    let idx = SCRUB_SPEED_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - cur).abs().total_cmp(&(*b - cur).abs()))
        .map_or(5, |(i, _)| i);
    let next_idx = (idx as isize + delta as isize).clamp(0, (SCRUB_SPEED_STEPS.len() - 1) as isize)
        as usize;
    s.playback_speed = SCRUB_SPEED_STEPS[next_idx];
    s.target_time = s.current_time;
    s.last_frame_time = Some(Instant::now());
}

pub fn step_scrub_ticks(ticks: f64) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = 0.0;
    s.target_time = (s.target_time + ticks).clamp(s.min_tick as f64, s.anchor_tick as f64);
}

pub fn set_scrub_target_fraction(frac: f64, snap_now: bool) {
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }
    s.playback_speed = 0.0;
    let span = (s.anchor_tick - s.min_tick).max(1) as f64;
    let target = (s.min_tick as f64 + span * frac.clamp(0.0, 1.0))
        .clamp(s.min_tick as f64, s.anchor_tick as f64);
    s.target_time = target;
    if snap_now {
        s.current_time = target;
    }
}

pub fn ensure_scrub_pointer_free(game: &mut Game<'_>) {
    game.rreturn_clear_regrab_on_refocus();
    if game.rreturn_pointer_captured() {
        game.capture(false);
    }
}

pub fn sync_pointer_capture_after_scrub(game: &mut Game<'_>) {
    let want_capture = game.screen == super::super::Screen::Playing
        && !game.screen_over_playing()
        && game.title.is_none();
    if want_capture != game.rreturn_pointer_captured() {
        game.capture(want_capture);
    }
}

fn next_remote_fence_nonce() -> u64 {
    static FENCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    FENCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn send_owner_remote_fence(srv: &Game<'_>, nonce: u64) -> bool {
    let Some(host) = srv.lan.as_ref() else {
        return false;
    };
    let owner_uuid = host.owner.as_ref().map(|o| o.uuid);
    let pkt = C::CustomPayload(horizon_protocol::packets::custom_payload::CustomPayload {
        channel: "rreturn:fence".to_owned(),
        data: nonce.to_le_bytes().to_vec(),
    });
    let Ok(body) = pkt.try_encode() else {
        return false;
    };
    for g in host.hub.guests.as_slice() {
        if g.address == horizon_client::lan::conn::MEMORY_ADDRESS
            && owner_uuid.is_none_or(|u| g.uuid == u)
            && g.participates_online()
        {
            g.sender.send(body.clone());
            g.sender.flush();
            return true;
        }
    }
    false
}

pub fn start_scrub(game: &mut Game<'_>) {
    if game.rreturn_is_world_loading()
        || is_client_post_load_settling(game)
        || is_scrub_initial_sync_pending(game)
    {
        return;
    }
    if !with_state(|st| st.scrub_enabled) {
        mod_chat(game, &tr("command.rreturn.scrub.disabled"));
        return;
    }
    if !has_level_4_permission(game, None) {
        mod_chat(game, &tr("command.rreturn.no_permission"));
        return;
    }
    if game.remote.is_some() && game.integrated.is_none() {
        mod_chat(game, &tr("command.rreturn.no_permission"));
        return;
    }
    if session_lock().lock().is_ok_and(|s| s.active) {
        return;
    }

    let start_fence = next_remote_fence_nonce();
    let (srv_frozen, srv_now_tick, server_range, players, fenced) =
        if let Some(server) = &game.integrated {
            server
                .call(move |srv| {
                    let prev = srv.clock.frozen();
                    srv.clock.set_frozen(true);
                    if let Some(host) = srv.lan.as_ref() {
                        let pkt = C::TickingState(play::TickingState {
                            rate: srv.clock.rate(),
                            frozen: true,
                        });
                        host.hub.broadcast_level(&pkt);
                    }
                    let fenced = send_owner_remote_fence(srv, start_fence);
                    (
                        prev,
                        Some(srv.world.game_time),
                        server_scrub_time_range(),
                        collect_online_players(srv),
                        fenced,
                    )
                })
                .unwrap_or((game.clock.frozen(), None, None, Vec::new(), false))
        } else {
            (
                game.clock.frozen(),
                None,
                server_scrub_time_range(),
                Vec::new(),
                false,
            )
        };
    if !players.is_empty() {
        with_state_mut(|st| st.online_players = players);
    }

    if game.remote.is_some() {
        game.rreturn_drain_remote_until_fence(fenced.then_some(start_fence), false);
    }

    with_scrub_ring_mut(|r| {
        r.sync_disk_client_world(game);
        r.hydrate_pending_particles_if_needed(game);
        r.flush_pending_deltas_for_scrub_start(game);
        if let Some(last) = r.disk_client_segs.last() {
            scrub_disk_prefetch_client(&[last.seg_id]);
        }
    });

    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if s.active {
        return;
    }

    let client_now_tick = game.world.game_time;
    let client_range = with_scrub_ring(|r| r.time_range());

    let (min_tick, max_tick, client_max_tick) = match (client_range, server_range) {
        (Some((cmin, cmax)), Some((smin, smax))) => (cmin.max(smin), smax, Some(cmax)),
        (Some((cmin, cmax)), None) => (cmin, cmax, Some(cmax)),
        (None, Some((_smin, smax))) => (smax, smax, None),
        (None, None) => {
            let t = srv_now_tick.unwrap_or(client_now_tick);
            (t, t, None)
        }
    };

    s.active = true;
    s.anchor_tick = match srv_now_tick {
        Some(srv_t) => srv_t.max(max_tick),
        None => client_now_tick.max(max_tick),
    };
    s.min_tick = min_tick.min(s.anchor_tick);
    s.current_time = s.anchor_tick as f64;
    s.target_time = s.current_time;
    s.prev_applied_time = s.current_time;
    s.playback_speed = 0.0;
    s.last_frame_time = Some(Instant::now());
    s.last_scroll_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.start_time = Some(Instant::now());
    s.applied_block_tick = client_max_tick.unwrap_or(s.anchor_tick).max(s.anchor_tick);
    s.was_frozen_before_scrub = game.clock.frozen();
    s.server_was_frozen_before_scrub = srv_frozen;
    let anchor_tick_for_ring = s.anchor_tick;
    let start_t = s.current_time;
    SCRUB_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
    drop(s);

    let anchor_snapshot = capture_anchor_client_state(game);
    with_scrub_ring_mut(|r| {
        r.dim_snapshots
            .insert(anchor_snapshot.dim, anchor_snapshot.chunks.clone());
        r.dim_visuals
            .insert(anchor_snapshot.dim, anchor_snapshot.dim_visual.clone());
        r.dim_snapshot_ticks
            .insert(anchor_snapshot.dim, anchor_tick_for_ring);
    });
    ANCHOR_STATE.with(|cell| {
        *cell.borrow_mut() = Some(anchor_snapshot);
    });
    reset_scrub_ui_preview_cache();
    reset_scrub_preview_cache_hits();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), true);
    cancel_pre_materialize_target();
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    LAST_LAN_ENV_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    game.reset_inventory_clicks();

    game.stop_mining();
    if let Some(c) = game.audio.capture.as_mut() {
        c.clear();
    }
    game.clock.set_frozen(true);

    if let Some(r) = game.remote.as_mut() {
        r.stepped.clear();
        r.lerps.clear();
        r.cart_lerps.clear();
        r.head_lerps.clear();
    }

    apply_interpolated_poses_to_game(game, start_t);
    ensure_scrub_pointer_free(game);
}

pub fn apply_scrub_wheel_delta(wheel_y: f64) -> bool {
    if !with_state(|st| st.scrub_enabled) {
        return false;
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    if wheel_y.abs() <= 1e-6 {
        return true;
    }

    s.playback_speed = 0.0;
    let now = Instant::now();
    let dt_sec = s
        .last_scroll_time
        .map_or(0.25, |prev| now.duration_since(prev).as_secs_f64().clamp(0.001, 1.0));
    s.scroll_velocity = (s.scroll_velocity * (-6.5 * dt_sec).exp()
        + wheel_y.abs().min(3.0) * 0.65)
        .min(15.0);
    s.jog_accel = (1.0 + s.scroll_velocity).clamp(1.0, 16.0);
    s.last_scroll_time = Some(now);

    let step = wheel_y * s.jog_accel * scrub_wheel_sens_factor();
    s.target_time = (s.target_time + step).clamp(s.min_tick as f64, s.anchor_tick as f64);
    true
}

/// Apply a programmatic `/rreturn scrub step` delta without wall-clock scroll acceleration.
pub fn apply_scrub_step_command(delta: f64) -> bool {
    if !with_state(|st| st.scrub_enabled) {
        return false;
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if !s.active {
        return false;
    }
    s.playback_speed = 0.0;
    s.last_scroll_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    if delta.abs() <= 1e-6 {
        return true;
    }
    let step = delta * scrub_wheel_sens_factor();
    s.target_time = (s.target_time + step).clamp(s.min_tick as f64, s.anchor_tick as f64);
    true
}

pub fn on_mouse_scroll(_game: &mut Game<'_>, scroll: [f64; 2], accumulated: [i32; 2]) -> bool {
    if !with_state(|st| st.scrub_enabled) || !is_scrubbing() {
        return false;
    }
    let wheel_y = if scroll[1].abs() > 1e-4 {
        scroll[1]
    } else if accumulated[1] != 0 {
        f64::from(accumulated[1])
    } else {
        return true;
    };
    apply_scrub_wheel_delta(wheel_y)
}

pub fn on_frame_render_pre(game: &mut Game<'_>, _world_partial: f32, _partial: f32) {
    if !with_state(|st| st.scrub_enabled) {
        return;
    }
    if is_scrubbing() {
        ensure_scrub_pointer_free(game);
    }
    sync_scrub_hud_drag(game);
    if let Some(action) = take_pending_scrub_hud_action() {
        match action {
            ScrubHudAction::Apply => {
                commit_scrub(game);
                return;
            }
            ScrubHudAction::Cancel => {
                cancel_scrub(game);
                return;
            }
            ScrubHudAction::Reverse => scrub_jkl_action(-1),
            ScrubHudAction::TogglePlay => toggle_scrub_playback(),
            ScrubHudAction::Forward => scrub_jkl_action(1),
        }
    }
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let now = Instant::now();
    let dt_sec = s
        .last_frame_time
        .map_or(0.0, |prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 0.1));
    s.last_frame_time = Some(now);
    if dt_sec > 0.0 && s.scroll_velocity > 0.0 {
        s.scroll_velocity *= (-8.0 * dt_sec).exp();
        if s.scroll_velocity < 0.01 {
            s.scroll_velocity = 0.0;
        }
        s.jog_accel = (1.0 + s.scroll_velocity).clamp(1.0, 16.0);
    }

    let min_f = s.min_tick as f64;
    let max_f = s.anchor_tick as f64;
    if s.playback_speed.abs() > 1e-4 {
        let next = (s.target_time + s.playback_speed * 20.0 * dt_sec).clamp(min_f, max_f);
        s.target_time = next;
        s.current_time = next;
        if (s.playback_speed < 0.0 && next <= min_f + 1e-6)
            || (s.playback_speed > 0.0 && next >= max_f - 1e-6)
        {
            s.playback_speed = 0.0;
        }
    } else {
        let diff = s.target_time - s.current_time;
        if diff.abs() > 1e-3 {
            let blend = if dt_sec > 1e-6 {
                1.0 - (-22.0 * dt_sec).exp()
            } else {
                0.35
            };
            s.current_time += diff * blend;
        } else {
            s.current_time = s.target_time;
        }
    }

    let prev_t = s.prev_applied_time;
    let target_t = s.current_time;
    s.prev_applied_time = target_t;
    let anchor_tick = s.anchor_tick;
    let settled = s.playback_speed.abs() <= 1e-4 && (s.target_time - s.current_time).abs() < 0.05;
    let old_applied = s.applied_block_tick;
    let new_applied = target_t.round() as i64;
    s.applied_block_tick = new_applied;
    drop(s);

    let prev_dim = game.dim;
    let t_frame_start = std::time::Instant::now();
    apply_interpolated_poses_to_game(game, target_t);
    let new_dim = game.dim;
    let mut block_rewind_us = 0;
    if old_applied != new_applied || prev_dim != new_dim {
        let effective_from = if prev_dim != new_dim {
            with_scrub_ring(|ring| {
                ring.dim_snapshot_ticks
                    .get(&new_dim)
                    .copied()
                    .or_else(|| ring.find_last_dim_tick(new_dim))
            })
            .unwrap_or(new_applied)
        } else {
            old_applied
        };
        let t_br_0 = std::time::Instant::now();
        apply_block_rewind_to_game(game, effective_from, new_applied);
        block_rewind_us = t_br_0.elapsed().as_micros() as u64;
    }
    stream_scrub_audio_frame(game, prev_t, target_t, dt_sec);
    if new_applied < anchor_tick
        && let Some(server) = &game.integrated
    {
        let should_send = LAST_PREMAT_SENT.with(|cell| {
            let (last_tick, last_at) = *cell.borrow();
            (settled && new_applied != last_tick)
                || ((new_applied - last_tick).abs() >= 4
                    && last_at.is_none_or(|t| t.elapsed().as_millis() >= 90))
        });
        if should_send && request_pre_materialize_target(new_applied) {
            if server.post(move |srv| {
                pre_materialize_server_scrub(srv, new_applied);
            }) {
                LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (new_applied, Some(now)));
            } else {
                release_pre_materialize_in_flight();
            }
        }
        let should_lan_env = LAST_LAN_ENV_SENT.with(|cell| {
            let (last_t, last_at) = *cell.borrow();
            new_applied != last_t && last_at.is_none_or(|t| t.elapsed().as_millis() >= 100)
        });
        if should_lan_env && server.published().is_some() {
            let preview_gt = game.world.game_time;
            let preview_day = game.world.day_time;
            let preview_rain = game.world.weather.rain_level.1;
            let preview_thunder = game.world.weather.thunder_level.1;
            if server.post(move |srv| {
                broadcast_remote_guest_preview_env(
                    srv,
                    preview_gt,
                    preview_day,
                    preview_rain,
                    preview_thunder,
                    0.0,
                );
            }) {
                LAST_LAN_ENV_SENT.with(|cell| *cell.borrow_mut() = (new_applied, Some(now)));
            }
        }
    }
    let total_render_us = t_frame_start.elapsed().as_micros() as u64;
    record_frame_render_perf(
        total_render_us,
        0,
        0,
        0,
        0,
        block_rewind_us,
        0,
    );
}

fn clear_sprint_on_commit(game: &mut Game<'_>) {
    let keep_sprint = game.rreturn_sprint_held();
    if let Some(p) = game.player.as_mut() {
        if !keep_sprint {
            p.sprint_input = Default::default();
            let _ = p.set_sprinting(false);
        }
        if let Ok(spd) = p.attribute("minecraft:movement_speed") {
            p.speed = spd as f32;
        }
    }
    let target_fov = game.rreturn_compute_target_fov_modifier();
    game.view.fov_modifier = target_fov;
    game.view.old_fov_modifier = target_fov;
}

pub fn commit_scrub(game: &mut Game<'_>) {
    restore_scrub_real_cursor(game);
    let saved_real_cursor = game.cursor();
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let final_tick = s.current_time.round() as i64;
    let anchor = s.anchor_tick;
    let final_time = s.current_time;
    let was_frozen = s.was_frozen_before_scrub;
    let srv_was_frozen = s.server_was_frozen_before_scrub;
    s.active = false;
    s.start_time = None;
    s.playback_speed = 0.0;
    s.last_frame_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.applied_block_tick = final_tick;
    drop(s);

    game.extras.frame_partial_ticks = None;
    let saved_anchor = ANCHOR_STATE.with(|cell| cell.borrow_mut().take());
    let anchor_dim = saved_anchor.as_ref().map(|a| a.dim);
    let anchor_clocks = saved_anchor
        .as_ref()
        .map(|a| (a.texture_ticks, a.visual_offset));
    clear_preview_temp_chunks(game);
    reset_scrub_ui_preview_cache();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), false);
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));

    if final_tick < anchor {
        let (target_ui, target_visual_fx, target_flash): (
            Option<ClientUiSnapshot>,
            Option<ClientVisualFxSnapshot>,
            Option<u32>,
        ) = with_scrub_ring(|r| {
            r.find_frame_clone(final_tick)
                .map(|f| (Some((*f.ui).clone()), Some((*f.visual_fx).clone()), Some(f.flash)))
                .unwrap_or((None, None, None))
        });
        let t_commit_start = std::time::Instant::now();
        apply_interpolated_poses_to_game(game, final_time);
        set_scrub_virtual_cursor(None);
        game.extras.frame_partial_ticks = None;
        let preview_pose_us = t_commit_start.elapsed().as_micros() as u64;

        let pre_fence = next_remote_fence_nonce();
        let post_fence = next_remote_fence_nonce();
        let t_srv_call = std::time::Instant::now();
        let (did_rollback, restored_frozen, pre_fenced, post_fenced, mat_us, srb_us) = if let Some(server) = &game.integrated {
            server
                .call(move |srv| {
                    let t_mat_0 = std::time::Instant::now();
                    if let Some((snap, touched_unloaded, future_region_files)) =
                        materialize_server_scrub(srv, final_tick)
                    {
                        let mat_us = t_mat_0.elapsed().as_micros() as u64;
                        let pre_fenced = send_owner_remote_fence(srv, pre_fence);
                        let t_srb_0 = std::time::Instant::now();
                        let ok = apply_timeline_snapshot_on_server(
                            srv,
                            &snap,
                            RollbackOrigin::ScrubSnapshot {
                                target_tick: final_tick,
                                touched_unloaded,
                                future_region_files,
                            },
                        );
                        let srb_us = t_srb_0.elapsed().as_micros() as u64;
                        if ok {
                            truncate_server_scrub_after(snap.game_time);
                        }
                        let frozen = srv.clock.frozen();
                        if !frozen {
                            srv.clock.set_frozen(true);
                        }
                        if let Some(host) = srv.lan.as_ref() {
                            let pkt = C::TickingState(play::TickingState {
                                rate: srv.clock.rate(),
                                frozen,
                            });
                            host.hub.broadcast_level(&pkt);
                        }
                        let post_fenced = send_owner_remote_fence(srv, post_fence);
                        (ok, frozen, pre_fenced, post_fenced, mat_us, srb_us)
                    } else {
                        srv.clock.set_frozen(srv_was_frozen);
                        (false, srv_was_frozen, false, false, 0, 0)
                    }
                })
                .unwrap_or((false, was_frozen, false, false, 0, 0))
        } else {
            let t_mat_0 = std::time::Instant::now();
            if let Some((snap, touched_unloaded, future_region_files)) =
                materialize_server_scrub(game, final_tick)
            {
                let mat_us = t_mat_0.elapsed().as_micros() as u64;
                let t_srb_0 = std::time::Instant::now();
                let ok = apply_timeline_snapshot_on_server(
                    game,
                    &snap,
                    RollbackOrigin::ScrubSnapshot {
                        target_tick: final_tick,
                        touched_unloaded,
                        future_region_files,
                    },
                );
                let srb_us = t_srb_0.elapsed().as_micros() as u64;
                if ok {
                    truncate_server_scrub_after(snap.game_time);
                }
                (ok, game.clock.frozen(), false, false, mat_us, srb_us)
            } else {
                (false, was_frozen, false, false, 0, 0)
            }
        };
        let srv_call_total_us = t_srv_call.elapsed().as_micros() as u64;
        let server_call_overhead_us = srv_call_total_us.saturating_sub(mat_us.saturating_add(srb_us));

        let mut fence_drain_us = 0;
        let mut crb_us = 0;
        let client_ui_us;
        let t_clean_start;
        if did_rollback {
            let t_fd = std::time::Instant::now();
            if game.remote.is_some() && pre_fenced {
                game.rreturn_drain_remote_until_fence(Some(pre_fence), true);
            }
            close_client_container_local(game);
            game.screen = super::super::Screen::Playing;
            if game.remote.is_some() {
                game.rreturn_drain_remote_until_fence(post_fenced.then_some(post_fence), false);
            }
            fence_drain_us = t_fd.elapsed().as_micros() as u64;
            let t_crb_0 = std::time::Instant::now();
            apply_client_level_rollback_with_origin(game, "scrub", anchor_dim);
            if let Some((tt, vo)) = anchor_clocks {
                game.texture_ticks = tt;
                game.visual_offset = vo;
            }
            crb_us = t_crb_0.elapsed().as_micros() as u64;
            SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
            let t_ui_0 = std::time::Instant::now();
            let pol = resolve_local_client_policy(game, true);
            if let Some(ui) = target_ui {
                restore_client_ui_on_scrub_commit(game, &ui, &pol);
            }
            if let Some(vfx) = target_visual_fx {
                restore_client_visual_fx_exact(game, &vfx, pol.player_potion_effects);
            }
            if let Some(fl) = target_flash {
                game.flash = fl;
            }
            client_ui_us = t_ui_0.elapsed().as_micros() as u64;

            t_clean_start = std::time::Instant::now();
            if !apply_scrub_commit_continuity(game, final_tick, final_time, &pol, game.dim) {
                let player_breaker = game.remote.as_ref().map(|r| r.entity_id);
                with_scrub_ring(|ring| {
                    if let Some(frame) = ring
                        .find_frame_clone(final_tick)
                        .filter(|f| f.game_time == final_tick)
                    {
                        if let Some(bp) = frame
                            .break_progress
                            .iter()
                            .find(|bp| Some(bp.breaker) == player_breaker || bp.breaker == -1)
                        {
                            let progress = (bp.stage as f32 + 0.5) / 10.0;
                            if let Some(r) = game.remote.as_mut() {
                                r.destroying = Some((bp.pos, 0, progress));
                                r.is_destroying = true;
                            }
                        }
                    }
                });
            }
            if !restored_frozen && let Some(server) = &game.integrated {
                let _ = server.call(|srv| {
                    srv.clock.set_frozen(false);
                });
            }
        } else {
            SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
            let t_ui_0 = std::time::Instant::now();
            if let Some(anchor_state) = saved_anchor {
                restore_anchor_client_state(game, anchor_state);
            }
            client_ui_us = t_ui_0.elapsed().as_micros() as u64;
            t_clean_start = std::time::Instant::now();
            if !restored_frozen && let Some(server) = &game.integrated {
                let _ = server.call(|srv| {
                    srv.clock.set_frozen(false);
                });
            }
        }

        game.clock.set_frozen(restored_frozen);

        scrub_disk_truncate_after(final_tick);
        with_scrub_ring_mut(|r| {
            r.frames.retain(|f| f.game_time <= final_tick);
            r.spilled_until_tick = r.spilled_until_tick.min(final_tick);
            r.sync_disk_segs_if_changed();
            r.unsealed_inline_frames = r
                .frames
                .iter()
                .filter(|f| matches!(f.particles, ParticleFrameRef::Inline(_)))
                .count();
            r.checkpoint_markers.retain(|&t| t <= final_tick);
            r.dim_markers.retain(|&(t, _)| t <= final_tick);
            r.damage_markers.retain(|&t| t <= final_tick);
            r.carried_sounds.clear();
            r.reference_chunks = (&*game.world.chunks).clone();
            r.last_world_revision = game.world.revision;
            r.last_chunks_membership_rev = game.world.chunks.membership_revision();
            r.last_dim = Some(game.dim);
            r.last_rollback_epoch = get_rollback_epoch();
            r.prune_dim_snapshots_to_frames(game.dim);
            r.gc_entity_pool();
        });
        truncate_client_continuity_after(final_tick);
        invalidate_preview_particle_cache();
        rrtl_truncate_client_after(final_tick);
        horizon_threads::release_free_memory();
        let cleanup_us = t_clean_start.elapsed().as_micros() as u64;
        let total_commit_us = t_commit_start.elapsed().as_micros() as u64;
        record_commit_perf(
            total_commit_us,
            preview_pose_us,
            mat_us,
            srb_us,
            server_call_overhead_us,
            fence_drain_us,
            crb_us,
            client_ui_us,
            cleanup_us,
        );

        let dt = (anchor - final_tick) as f64 / 20.0;
        let dt_str = format!("{:.1}", dt);
        mod_chat(game, &tr_args("message.rreturn.scrub.commit", &[&dt_str]));
    } else {
        SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
        if let Some(anchor_state) = saved_anchor {
            restore_anchor_client_state(game, anchor_state);
        }
        game.clock.set_frozen(was_frozen);
        if let Some(server) = &game.integrated {
            server.call(move |srv| {
                srv.clock.set_frozen(srv_was_frozen);
                if let Some(host) = srv.lan.as_ref() {
                    let pkt = C::TickingState(play::TickingState {
                        rate: srv.clock.rate(),
                        frozen: srv_was_frozen,
                    });
                    host.hub.broadcast_level(&pkt);
                    let rate = if srv_was_frozen { 0.0 } else { 1.0 };
                    broadcast_remote_guest_preview_env(
                        srv,
                        srv.world.game_time,
                        srv.world.day_time,
                        srv.world.weather.rain_level.1,
                        srv.world.weather.thunder_level.1,
                        rate,
                    );
                }
            });
        }
        with_scrub_ring_mut(|r| {
            r.reference_chunks = (&*game.world.chunks).clone();
            r.last_world_revision = game.world.revision;
            r.last_chunks_membership_rev = game.world.chunks.membership_revision();
            r.last_rollback_epoch = get_rollback_epoch();
        });
    }
    game.reset_inventory_clicks();
    clear_sprint_on_commit(game);
    sync_pointer_capture_after_scrub(game);
    game.rreturn_sync_held_attack_use();
    game.rreturn_clear_mouse_deltas();
    if !game.rreturn_pointer_captured() {
        game.rreturn_set_cursor_pos(saved_real_cursor[0], saved_real_cursor[1]);
    }
    capture_last_commit_continuity(game);
}

pub fn cancel_scrub(game: &mut Game<'_>) {
    restore_scrub_real_cursor(game);
    let saved_real_cursor = game.cursor();
    let mut s = match session_lock().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if !s.active {
        return;
    }

    let anchor = s.anchor_tick;
    let applied = s.applied_block_tick;
    let was_frozen = s.was_frozen_before_scrub;
    let srv_was_frozen = s.server_was_frozen_before_scrub;
    s.active = false;
    SCRUB_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    s.start_time = None;
    s.playback_speed = 0.0;
    s.last_frame_time = None;
    s.scroll_velocity = 0.0;
    s.jog_accel = 1.0;
    s.current_time = anchor as f64;
    s.target_time = anchor as f64;
    s.applied_block_tick = anchor;
    drop(s);

    game.extras.frame_partial_ticks = None;

    let same_dim_as_anchor = ANCHOR_STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|anchor_state| anchor_state.dim == game.dim)
    });
    if applied != anchor && same_dim_as_anchor {
        apply_block_rewind_to_game(game, applied, anchor);
    }

    let saved_anchor = ANCHOR_STATE.with(|cell| cell.borrow_mut().take());
    clear_preview_temp_chunks(game);
    reset_scrub_ui_preview_cache();
    reset_scrub_hud_state();
    reset_scrub_audio_tape(Some(game), false);
    cancel_pre_materialize_target();
    LAST_PREMAT_SENT.with(|cell| *cell.borrow_mut() = (i64::MIN, None));
    if let Some(anchor_state) = saved_anchor {
        restore_anchor_client_state(game, anchor_state);
    } else {
        apply_interpolated_poses_to_game(game, anchor as f64);
        game.extras.frame_partial_ticks = None;
    }
    game.reset_inventory_clicks();

    with_scrub_ring_mut(|r| {
        r.reference_chunks = (&*game.world.chunks).clone();
        r.last_world_revision = game.world.revision;
        r.last_chunks_membership_rev = game.world.chunks.membership_revision();
        r.last_rollback_epoch = get_rollback_epoch();
    });

    game.clock.set_frozen(was_frozen);
    if let Some(server) = &game.integrated {
        server.call(move |srv| {
            srv.clock.set_frozen(srv_was_frozen);
            if let Some(host) = srv.lan.as_ref() {
                let pkt = C::TickingState(play::TickingState {
                    rate: srv.clock.rate(),
                    frozen: srv_was_frozen,
                });
                host.hub.broadcast_level(&pkt);
                let rate = if srv_was_frozen { 0.0 } else { 1.0 };
                broadcast_remote_guest_preview_env(
                    srv,
                    srv.world.game_time,
                    srv.world.day_time,
                    srv.world.weather.rain_level.1,
                    srv.world.weather.thunder_level.1,
                    rate,
                );
            }
        });
    }
    sync_pointer_capture_after_scrub(game);
    game.rreturn_sync_held_attack_use();
    game.rreturn_clear_mouse_deltas();
    if !game.rreturn_pointer_captured() {
        game.rreturn_set_cursor_pos(saved_real_cursor[0], saved_real_cursor[1]);
    }
    mod_chat(game, &tr("message.rreturn.scrub.cancel"));
}

pub fn render_hud(game: &Game<'_>, draw: &mut horizon_client::hud::HudBatch) {
    if game.screen == super::super::Screen::Playing
        && game.sign_edit.is_none()
        && game.book.is_none()
    {
        draw_scrub_hud(game, draw);
    }
}