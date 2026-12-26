use super::super::{Dim, Game};
use super::disk_schema::*;
use super::fangs_ext::rreturn_build_fangs;
use super::hand_ext::ClientHandContinuitySnapshot;
use super::lightning_ext::BoltVisualSnapshot;
use super::pickups_ext::{PickupVisualSnapshot, TakenVisualSnapshot};
use super::potions_ext::{potion_victims_from_disk, potion_victims_to_disk};
use super::remote_ext::RemoteMiningSnapshot;
use super::rrtl::{MobPoseRecord, ParticleTickState};
use super::scrub_continuity::ClientContinuityTick;
use super::scrub_disk_codec::*;
use super::scrub_disk_types::*;
use super::scrub_timeline::{
    ArmSwingRecord, BiomeDeltaRecord, BlockDeltaRecord, BreakProgressRecord, EntityPoseRecord,
    HookVisualRecord, LightDeltaRecord, MobPoseFrameRef, ParticleFrameRef, ScrubHistoryRing,
    SectionSwapDelta, SoundRecord, SpawnerSpinRecord, TickHistoryFrame,
};
use super::scrub_visual_fx::ClientVisualFxSnapshot;
use super::snapshots::*;
use horizon_client::{
    attack_strength::AttackStrength,
    boss_overlay::{self, BossOverlay},
    camera::AvatarBob,
    effects::PlayerEffects,
    entities::{Cushion, Experience, ItemFrame, Painting},
    entity_nbt,
    first_person::{
        Clicks, Destroying, Hand, HandHeights, HandSway, SwingAnimation, SwingDescription,
        SwingState,
    },
    hud_overlays::Titles,
    item_activation::ItemActivation,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    save::{block_entity_encode, decode_block_entity},
    screen_effects::ScreenEffects,
    text::Text,
    worldborder::WorldBorder,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::BlockPos,
    random::{EntityRandom, LegacyRandom},
};
use horizon_world::{ground_support::GroundState, level::MovingPistonState, registry::BlockStateId};
use std::sync::Arc;

use super::scrub_disk_client_codec::*;

pub fn disk_to_client_frame(
    b: &DiskClientTickBlocks,
    f: &DiskClientFrame,
    prev: Option<&TickHistoryFrame>,
) -> TickHistoryFrame {
    let pr = prev.map(|p| &p.rare);
    let (block_deltas, section_swaps, biome_deltas, light_deltas) = disk_blocks_to_live(b);
    let border = match &f.border_nbt {
        Some(bytes) => Arc::new(
            unpack_tag_bytes(bytes)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.border))
            .unwrap_or_else(|| Arc::new(WorldBorder::default())),
    };
    let boss_overlay = match &f.boss_overlay {
        Some(bo) => Arc::new(disk_to_boss_overlay(bo)),
        None => pr
            .map(|p| Arc::clone(&p.boss_overlay))
            .unwrap_or_else(empty_boss_overlay),
    };
    let be_anims = match &f.be_anims {
        Some(ba) => Arc::new(disk_to_be_anims(ba)),
        None => pr
            .map(|p| Arc::clone(&p.be_anims))
            .unwrap_or_else(empty_client_be_anims),
    };
    let player_inventory = match &f.player_inventory {
        Some(inv) => Arc::new(items_from_raw_nbt(&inv.0)),
        None => pr
            .map(|p| Arc::clone(&p.player_inventory))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let player_armor = match &f.player_armor {
        Some(ar) => {
            let armor_vec = items_from_raw_nbt(&ar.0);
            Arc::new([
                armor_vec.first().cloned().flatten(),
                armor_vec.get(1).cloned().flatten(),
                armor_vec.get(2).cloned().flatten(),
                armor_vec.get(3).cloned().flatten(),
            ])
        }
        None => pr
            .map(|p| Arc::clone(&p.player_armor))
            .unwrap_or_else(|| Arc::new([None, None, None, None])),
    };
    let player_offhand = match &f.player_offhand {
        Some(oh) => Arc::new(unpack_opt_item(&oh.0)),
        None => pr
            .map(|p| Arc::clone(&p.player_offhand))
            .unwrap_or_else(|| Arc::new(None)),
    };
    let paintings = match &f.paintings_nbt {
        Some(list) => Arc::new(
            list.iter()
                .map(|(id, _nbt, pos, facing, var, w, h, ci)| Painting {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id: *id,
                    pos: *pos,
                    facing: *facing,
                    variant: Arc::from(var.as_str()),
                    width: *w,
                    height: *h,
                    check_interval: *ci,
                    size_answer: None,
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.paintings))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let item_frames = match &f.item_frames_nbt {
        Some(list) => Arc::new(
            list.iter()
                .map(|(id, pos, facing, glow, it, rot, dc)| ItemFrame {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id: *id,
                    pos: *pos,
                    facing: *facing,
                    glow: *glow,
                    item: unpack_opt_item(it),
                    rotation: *rot,
                    drop_chance: *dc,
                    fixed: false,
                    invisible: false,
                    check_interval: 0,
                    custom_name: None,
                    random: EntityRandom::own(LegacyRandom::from((0, None))),
                    size_answer: None,
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.item_frames))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let armor_stands = match &f.armor_stands_nbt {
        Some(list) => Arc::new(
            list.iter()
                .filter_map(|(id, nbt, _p, _y, _pt)| {
                    let tag = unpack_tag_bytes(nbt)?;
                    entity_nbt::armor_stand_from_nbt(&tag, *id)
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.armor_stands))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let cushions = match &f.cushions_nbt {
        Some(list) => Arc::new(
            list.iter()
                .map(|&(id, pos_v, bp, yaw, color)| Cushion {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id,
                    position: Vec3::new(pos_v[0], pos_v[1], pos_v[2]),
                    pos: bp,
                    yaw,
                    color,
                    check_interval: 0,
                    custom_name: None,
                    size_answer: None,
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.cushions))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let others = match &f.others {
        Some(list) => Arc::new(
            list.iter()
                .filter_map(|o| {
                    let mut tag = o.raw_nbt.as_deref().and_then(unpack_tag_bytes)?;
                    Game::other_from_nbt(&mut tag, o.id, &o.kind)
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.others))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let breath_clouds = match &f.breath_clouds {
        Some(list) => Arc::new(
            list.iter()
                .filter_map(|b| {
                    Some(BreathSnapshot {
                        id: b.id,
                        nbt: unpack_tag_bytes(&b.nbt)?,
                        at: b.at,
                        motion: b.motion,
                        radius: b.radius,
                        age: b.age,
                        duration: b.duration,
                        from_dragon: b.from_dragon,
                        potion_none: b.potion_none,
                        victims: potion_victims_from_disk(&b.victims),
                    })
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.breath_clouds))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let fangs = match &f.fangs {
        Some(list) => Arc::new(
            list.iter()
                .map(|fg| {
                    rreturn_build_fangs(
                        fg.id,
                        fg.pos,
                        fg.yaw,
                        fg.warmup,
                        fg.life,
                        fg.owner,
                        fg.owner_uuid,
                        fg.started,
                        fg.velocity,
                    )
                })
                .collect(),
        ),
        None => pr
            .map(|p| Arc::clone(&p.fangs))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let carried = match &f.carried {
        Some(c) => Arc::new(unpack_opt_item(&c.0)),
        None => pr
            .map(|p| Arc::clone(&p.carried))
            .unwrap_or_else(|| Arc::new(None)),
    };
    let craft_grid = match &f.craft_grid {
        Some(g) => Arc::new(items_from_raw_nbt(&g.0)),
        None => pr
            .map(|p| Arc::clone(&p.craft_grid))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let ender_items = match &f.ender_items {
        Some(e) => Arc::new(items_from_raw_nbt(&e.0)),
        None => pr
            .map(|p| Arc::clone(&p.ender_items))
            .unwrap_or_else(|| Arc::new(Vec::new())),
    };
    let visible_hands = match &f.visible_hands {
        Some(vh) => {
            let vh0 = vh.first().map(|(i, s)| (*i, unpack_opt_item(s))).unwrap_or((0, None));
            let vh1 = vh.get(1).map(|(i, s)| (*i, unpack_opt_item(s))).unwrap_or((1, None));
            Arc::new([vh0, vh1])
        }
        None => pr
            .map(|p| Arc::clone(&p.visible_hands))
            .unwrap_or_else(|| Arc::new([(0, None), (1, None)])),
    };
    let ui = match &f.ui {
        Some(u) => Arc::new(u.clone().to_live()),
        None => pr
            .map(|p| Arc::clone(&p.ui))
            .unwrap_or_else(|| Arc::new(ClientUiSnapshot::default())),
    };
    let open_container_bes = match &f.open_container_bes {
        None => pr.and_then(|p| p.open_container_bes.as_ref().map(Arc::clone)),
        Some(None) => None,
        Some(Some(bes)) => Some(Arc::new(
            bes.iter()
                .filter_map(|(_p, _bn, bytes)| {
                    let tag = unpack_tag_bytes(bytes)?;
                    decode_block_entity(&tag)
                })
                .collect(),
        )),
    };
    let (visual_fx, vignette_brightness) = match &f.visual_fx {
        Some(vfx) => {
            let mut live = disk_to_visual_fx(vfx);
            let vig = live.screen_fx.vignette_brightness;
            live.screen_fx.vignette_brightness = 1.0;
            let arc = if let Some(p) = pr
                && visual_fx_eq(&p.visual_fx, &live)
            {
                Arc::clone(&p.visual_fx)
            } else {
                Arc::new(live)
            };
            (arc, vig)
        }
        None => (
            pr.map(|p| Arc::clone(&p.visual_fx))
                .unwrap_or_else(|| Arc::new(ClientVisualFxSnapshot::default())),
            prev.map(|p| p.vignette_brightness).unwrap_or(1.0),
        ),
    };
    let rare_cand = TickFrameRare {
        weather: disk_to_weather(&f.weather),
        border,
        boss_overlay,
        sculk_darkness: f.sculk_darkness,
        flash: f.flash,
        be_anims,
        player_selected: f.player_selected,
        player_inventory,
        player_armor,
        player_offhand,
        player_using: f.player_using,
        player_use_duration: f.player_use_duration,
        player_health: f.player_health,
        player_absorption: f.player_absorption,
        player_food: f.player_food,
        player_fire_ticks: f.player_fire_ticks,
        player_air: f.player_air,
        player_ticks_frozen: f.player_ticks_frozen,
        player_sneaking: f.player_sneaking,
        player_fall_flying: f.player_fall_flying,
        player_sprinting: f.player_sprinting,
        player_hurt_time: f.player_hurt_time,
        player_hurt_dir: f.player_hurt_dir,
        player_game_mode: f.player_game_mode,
        player_previous_game_mode: f.player_previous_game_mode,
        player_experience: Experience {
            level: f.player_xp.0,
            progress: f.player_xp.1,
            total: f.player_xp.2,
            score: f.player_xp.3,
        },
        player_acting_abilities: f.player_acting_abilities.map(|a| PlayerAbilities {
            invulnerable: a.0,
            flying: a.1,
            may_fly: a.2,
            instabuild: a.3,
            may_build: a.4,
            flying_speed: a.5,
            walking_speed: a.6,
        }),
        player_abilities: f.player_abilities,
        paintings,
        item_frames,
        armor_stands,
        cushions,
        others,
        breath_clouds,
        fangs,
        arm_swing: ArmSwingRecord {
            swinging: f.arm_swing.0,
            hand: f.arm_swing.1,
            animation: f.arm_swing.2,
            old_animation: f.arm_swing.3,
            ticks: f.arm_swing.4,
            duration: f.arm_swing.5,
            height_main: f.arm_swing.6,
            height_off: f.arm_swing.7,
        },
        fov_modifier: f.fov_modifier,
        carried,
        craft_grid,
        ender_items,
        visible_hands,
        hands_replaced: f.hands_replaced,
        cursor_pos: f.cursor_pos,
        pointer_captured: f.pointer_captured,
        ui,
        open_container_bes,
        visual_fx,
    };
    let rare = if let Some(p) = pr
        && tick_frame_rare_eq(p, &rare_cand)
    {
        Arc::clone(p)
    } else {
        Arc::new(rare_cand)
    };

    let items_v = disk_to_entity_poses_rel(&f.items, f.game_time);
    let orbs_v = disk_to_entity_poses_rel(&f.orbs, f.game_time);
    let tnts_v = disk_to_entity_poses(&f.tnts);
    let falling_v = disk_to_entity_poses(&f.falling);
    let boats_v = disk_to_entity_poses(&f.boats);
    let carts_v = disk_to_entity_poses(&f.carts);
    let projectiles_v = disk_to_entity_poses(&f.projectiles);
    let tridents_v = disk_to_entity_poses_rel(&f.tridents, f.game_time);
    let rockets_v = disk_to_entity_poses(&f.rockets);
    let crystals_v = disk_to_entity_poses(&f.crystals);
    let dyn_entities = if items_v.is_empty()
        && orbs_v.is_empty()
        && tnts_v.is_empty()
        && falling_v.is_empty()
        && boats_v.is_empty()
        && carts_v.is_empty()
        && projectiles_v.is_empty()
        && tridents_v.is_empty()
        && rockets_v.is_empty()
        && crystals_v.is_empty()
    {
        None
    } else {
        let cand = TickDynEntities {
            items: if items_v.is_empty() { empty_entity_poses() } else { Arc::from(items_v) },
            orbs: orbs_v.into_boxed_slice(),
            tnts: tnts_v.into_boxed_slice(),
            falling: falling_v.into_boxed_slice(),
            boats: if boats_v.is_empty() { empty_entity_poses() } else { Arc::from(boats_v) },
            carts: if carts_v.is_empty() { empty_entity_poses() } else { Arc::from(carts_v) },
            projectiles: projectiles_v.into_boxed_slice(),
            tridents: tridents_v.into_boxed_slice(),
            rockets: rockets_v.into_boxed_slice(),
            crystals: crystals_v.into_boxed_slice(),
        };
        if let Some(pd) = prev.and_then(|p| p.dyn_entities.as_ref())
            && tick_dyn_entities_eq(pd, &cand)
        {
            Some(Arc::clone(pd))
        } else {
            Some(Arc::new(cand))
        }
    };

    let world_deltas = if block_deltas.is_empty()
        && section_swaps.is_empty()
        && biome_deltas.is_empty()
        && light_deltas.is_empty()
    {
        WorldDeltasRef::None
    } else {
        WorldDeltasRef::Inline(Box::new(TickWorldDeltas {
            block_deltas,
            section_swaps,
            biome_deltas,
            light_deltas,
        }))
    };

    let dragon = f.dragon.as_ref().and_then(|(id, bytes)| {
        Some(Box::new(DragonSnapshot {
            id: *id,
            tag: unpack_tag_bytes(bytes)?,
            nearest_crystal: None,
        }))
    });
    let misc = if f.spawner_spins.is_empty()
        && f.moving_pistons.is_empty()
        && f.thrown_potions.is_empty()
        && f.hook.is_none()
        && f.break_progress.is_empty()
        && f.elder_guardians.is_empty()
        && f.sounds.is_empty()
        && f.inv_drag.is_none()
        && dragon.is_none()
    {
        None
    } else {
        Some(Box::new(TickFrameMisc {
            spawner_spins: f
                .spawner_spins
                .iter()
                .map(|&(pos, spin, o_spin, client_delay)| SpawnerSpinRecord {
                    pos,
                    spin,
                    o_spin,
                    client_delay,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            moving_pistons: f
                .moving_pistons
                .iter()
                .map(|p| {
                    (
                        p.pos,
                        MovingPistonState {
                            moved_state: BlockStateId(p.moved_state),
                            direction: u8_to_dir(p.direction),
                            extending: p.extending,
                            source: p.source,
                            progress: p.progress,
                            previous_progress: p.previous_progress,
                        },
                    )
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            thrown_potions: f.thrown_potions.clone().into_boxed_slice(),
            hook: f.hook.map(|(id, pos, vel, nibble, bobbing)| {
                Box::new(HookVisualRecord {
                    id,
                    pos,
                    vel,
                    nibble,
                    bobbing,
                })
            }),
            break_progress: f
                .break_progress
                .iter()
                .map(|&(breaker, pos, stage)| BreakProgressRecord { breaker, pos, stage })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            elder_guardians: f.elder_guardians.clone().into_boxed_slice(),
            sounds: f
                .sounds
                .iter()
                .map(|s| SoundRecord {
                    identifier: s.identifier.clone(),
                    sound_key: s.sound_key.clone(),
                    position: s.position,
                    relative: s.relative,
                    volume: s.volume,
                    pitch: s.pitch,
                    attenuation_distance: s.attenuation_distance,
                    looping: s.looping,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            inv_drag: f.inv_drag.clone().map(Box::new),
            dragon,
        }))
    };

    TickHistoryFrame {
        game_time: f.game_time,
        dim: Dim::from_id(&f.dim),
        day_time: f.day_time,
        player_pos: f.player_pos,
        player_yaw: f.player_yaw,
        player_pitch: f.player_pitch,
        avatar_walk_dist: f.avatar_walk_dist,
        avatar_bob: f.avatar_bob,
        vignette_brightness,
        mobs: MobPoseFrameRef::Inline(f.mobs.iter().map(disk_to_mob_pose).collect()),
        particles: ParticleFrameRef::Inline(
            f.particles
                .iter()
                .map(|p| ParticleTickState {
                    id: p.id,
                    template_id: p.template_id,
                    pos: p.pos,
                    vel: p.vel,
                    size: p.size,
                    rgba: p.rgba,
                    age: p.age,
                })
                .collect(),
        ),
        rare,
        dyn_entities,
        world_deltas,
        misc,
    }
}

pub fn disk_to_client_cont(
    d: &DiskClientContinuityTick,
    prev: Option<&ClientContinuityTick>,
) -> ClientContinuityTick {
    let hand = match &d.hand {
        Some(dh) => Arc::new(disk_to_hand_cont(dh)),
        None => prev
            .map(|p| Arc::clone(&p.hand))
            .unwrap_or_else(|| Arc::new(disk_to_hand_cont(&DiskHandContinuity::default()))),
    };
    ClientContinuityTick {
        game_time: d.game_time,
        dim: Dim::from_id(&d.dim),
        hand,
        remote_mining: d.remote_mining.as_ref().map(|(des, item, is_d, delay)| {
            RemoteMiningSnapshot {
                destroying: *des,
                destroying_item: unpack_opt_item(item),
                is_destroying: *is_d,
                destroy_delay: *delay,
            }
        }),
    }
}

