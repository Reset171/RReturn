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
    pub falling: horizon_client::join_seq::JoinList<Box<FallingBlock>, false>,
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
    game.dropped_index = Default::default();
    game.falling_index = Default::default();
    game.orb_index = Default::default();
    game.tnt_index = Default::default();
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

