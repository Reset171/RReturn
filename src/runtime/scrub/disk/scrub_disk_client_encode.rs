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

fn cli_cow_if_changed<T, R>(
    prev: Option<&Arc<T>>,
    cur: &Arc<T>,
    encode: impl FnOnce(&T) -> R,
) -> Option<R> {
    if prev.is_some_and(|p| Arc::ptr_eq(p, cur)) {
        None
    } else {
        Some(encode(cur))
    }
}

fn cli_cow_opt_arc_eq<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

pub fn client_frame_to_disk(
    ring: &ScrubHistoryRing,
    game: &Game<'_>,
    f: &TickHistoryFrame,
    prev: Option<&TickHistoryFrame>,
) -> (DiskClientTickBlocks, DiskClientFrame) {
    let fr = &f.rare;
    let pr = prev.map(|p| &p.rare);
    let blocks = client_blocks_from_frame(ring, f);
    let mobs = ring
        .resolve_mobs(&f.mobs)
        .iter()
        .map(mob_pose_to_disk)
        .collect();
    let particles = ring
        .resolve_particles(&f.particles)
        .iter()
        .map(|p| DiskParticleTick {
            id: p.id,
            template_id: p.template_id,
            pos: p.pos,
            vel: p.vel,
            size: p.size,
            rgba: p.rgba,
            age: p.age,
        })
        .collect();
    let boss_overlay = if pr.is_some_and(|p| {
        Arc::ptr_eq(&p.boss_overlay, &fr.boss_overlay)
            || cli_boss_overlay_eq(&p.boss_overlay, &fr.boss_overlay)
    }) {
        None
    } else {
        Some(boss_overlay_to_disk(&fr.boss_overlay))
    };
    let open_container_bes = if pr
        .is_some_and(|p| cli_cow_opt_arc_eq(p.open_container_bes.as_ref(), fr.open_container_bes.as_ref()))
    {
        None
    } else {
        Some(fr.open_container_bes.as_ref().map(|bes| {
            bes.iter()
                .map(|(pos, be)| {
                    let bname = &game.res.facts().get(game.world.block(pos.0, pos.1, pos.2)).name;
                    let tag = block_entity_encode::encode(*pos, be, bname.as_ref());
                    ([pos.0, pos.1, pos.2], bname.as_ref().to_owned(), pack_tag_bytes(&tag))
                })
                .collect()
        }))
    };
    let frame = DiskClientFrame {
        game_time: f.game_time,
        dim: f.dim.id().to_owned(),
        day_time: f.day_time,
        weather: weather_to_disk(fr.weather),
        border_nbt: cli_cow_if_changed(pr.map(|p| &p.border), &fr.border, |b| pack_tag_bytes(&b.pack())),
        boss_overlay,
        sculk_darkness: fr.sculk_darkness,
        flash: fr.flash,
        be_anims: cli_cow_if_changed(pr.map(|p| &p.be_anims), &fr.be_anims, be_anims_to_disk),
        spawner_spins: f
            .spawner_spins()
            .iter()
            .map(|s| (s.pos, s.spin, s.o_spin, s.client_delay))
            .collect(),
        moving_pistons: f
            .moving_pistons()
            .iter()
            .map(|&(pos, mp)| DiskMovingPistonAnim {
                pos,
                moved_state: mp.moved_state.0,
                direction: dir_to_u8(mp.direction),
                extending: mp.extending,
                source: mp.source,
                progress: mp.progress,
                previous_progress: mp.previous_progress,
            })
            .collect(),
        player_pos: f.player_pos,
        player_yaw: f.player_yaw,
        player_pitch: f.player_pitch,
        player_selected: fr.player_selected,
        player_inventory: cli_cow_if_changed(
            pr.map(|p| &p.player_inventory),
            &fr.player_inventory,
            |inv| DiskOptItemVec(items_to_raw_nbt(inv)),
        ),
        player_armor: cli_cow_if_changed(pr.map(|p| &p.player_armor), &fr.player_armor, |ar| {
            DiskOptItemVec(items_to_raw_nbt(&ar[..]))
        }),
        player_offhand: cli_cow_if_changed(
            pr.map(|p| &p.player_offhand),
            &fr.player_offhand,
            |it| DiskOptBytes(pack_opt_item(it)),
        ),
        player_using: fr.player_using,
        player_use_duration: fr.player_use_duration,
        player_health: fr.player_health,
        player_absorption: fr.player_absorption,
        player_food: fr.player_food,
        player_fire_ticks: fr.player_fire_ticks,
        player_air: fr.player_air,
        player_ticks_frozen: fr.player_ticks_frozen,
        player_sneaking: fr.player_sneaking,
        player_fall_flying: fr.player_fall_flying,
        player_game_mode: fr.player_game_mode,
        player_previous_game_mode: fr.player_previous_game_mode,
        player_xp: (
            fr.player_experience.level,
            fr.player_experience.progress,
            fr.player_experience.total,
            fr.player_experience.score,
        ),
        player_acting_abilities: fr.player_acting_abilities.map(|a| {
            (
                a.invulnerable,
                a.flying,
                a.may_fly,
                a.instabuild,
                a.may_build,
                a.flying_speed,
                a.walking_speed,
            )
        }),
        player_abilities: fr.player_abilities,
        mobs,
        items: entity_poses_rel_to_disk(f.items(), f.game_time),
        orbs: entity_poses_rel_to_disk(f.orbs(), f.game_time),
        tnts: entity_poses_to_disk(f.tnts()),
        falling: entity_poses_to_disk(f.falling()),
        boats: entity_poses_to_disk(f.boats()),
        carts: entity_poses_to_disk(f.carts()),
        projectiles: entity_poses_to_disk(f.projectiles()),
        tridents: entity_poses_rel_to_disk(f.tridents(), f.game_time),
        rockets: entity_poses_to_disk(f.rockets()),
        crystals: entity_poses_to_disk(f.crystals()),
        paintings_nbt: cli_cow_if_changed(pr.map(|p| &p.paintings), &fr.paintings, |v| {
            v.iter()
                .map(|p| {
                    let tag = entity_nbt::painting_to_nbt(p, [0; 4], None);
                    (
                        p.id,
                        pack_tag_bytes(&tag),
                        p.pos,
                        p.facing,
                        p.variant.as_ref().to_owned(),
                        p.width,
                        p.height,
                        p.check_interval,
                    )
                })
                .collect()
        }),
        item_frames_nbt: cli_cow_if_changed(pr.map(|p| &p.item_frames), &fr.item_frames, |v| {
            v.iter()
                .map(|fr| {
                    (
                        fr.id,
                        fr.pos,
                        fr.facing,
                        fr.glow,
                        pack_opt_item(&fr.item),
                        fr.rotation,
                        fr.drop_chance,
                    )
                })
                .collect()
        }),
        armor_stands_nbt: cli_cow_if_changed(pr.map(|p| &p.armor_stands), &fr.armor_stands, |v| {
            v.iter()
                .map(|a| {
                    let tag = entity_nbt::armor_stand_to_nbt(a, [0; 4], None);
                    (
                        a.id,
                        pack_tag_bytes(&tag),
                        [a.position.x, a.position.y, a.position.z],
                        a.yaw,
                        a.pitch,
                    )
                })
                .collect()
        }),
        cushions_nbt: cli_cow_if_changed(pr.map(|p| &p.cushions), &fr.cushions, |v| {
            v.iter()
                .map(|c| {
                    (
                        c.id,
                        [c.position.x, c.position.y, c.position.z],
                        c.pos,
                        c.yaw,
                        c.color,
                    )
                })
                .collect()
        }),
        others: cli_cow_if_changed(pr.map(|p| &p.others), &fr.others, |v| {
            v.iter()
                .map(|o| DiskOtherEntityEntry {
                    id: o.id,
                    kind: o.kind.clone(),
                    pos: [o.position.x, o.position.y, o.position.z],
                    yaw: o.yaw,
                    pitch: o.pitch,
                    raw_nbt: Some(pack_tag_bytes(&game.other_to_nbt(o, [0; 4]))),
                })
                .collect()
        }),
        dragon: f
            .dragon()
            .map(|d| (d.id, pack_tag_bytes(&d.tag))),
        breath_clouds: cli_cow_if_changed(pr.map(|p| &p.breath_clouds), &fr.breath_clouds, |v| {
            v.iter()
                .map(|b| DiskBreathEntry {
                    id: b.id,
                    nbt: pack_tag_bytes(&b.nbt),
                    at: b.at,
                    motion: b.motion,
                    radius: b.radius,
                    age: b.age,
                    duration: b.duration,
                    from_dragon: b.from_dragon,
                    potion_none: b.potion_none,
                    victims: potion_victims_to_disk(&b.victims),
                })
                .collect()
        }),
        fangs: cli_cow_if_changed(pr.map(|p| &p.fangs), &fr.fangs, |v| {
            v.iter()
                .map(|fg| DiskFangsEntry {
                    id: fg.id,
                    pos: fg.pos,
                    yaw: fg.yaw,
                    warmup: fg.warmup,
                    life: fg.life,
                    owner: fg.owner,
                    owner_uuid: fg.owner_uuid,
                    started: fg.started,
                    velocity: fg.velocity.map(|vel| [vel.x, vel.y, vel.z]),
                })
                .collect()
        }),
        thrown_potions: f.thrown_potions().to_vec(),
        hook: f
            .hook()
            .map(|h| (h.id, h.pos, h.vel, h.nibble, h.bobbing)),
        break_progress: f
            .break_progress()
            .iter()
            .map(|b| (b.breaker, b.pos, b.stage))
            .collect(),
        arm_swing: (
            fr.arm_swing.swinging,
            fr.arm_swing.hand,
            fr.arm_swing.animation,
            fr.arm_swing.old_animation,
            fr.arm_swing.ticks,
            fr.arm_swing.duration,
            fr.arm_swing.height_main,
            fr.arm_swing.height_off,
        ),
        particles,
        elder_guardians: f.elder_guardians().to_vec(),
        sounds: f
            .sounds()
            .iter()
            .map(|s| DiskSoundRec {
                identifier: s.identifier.clone(),
                sound_key: s.sound_key.clone(),
                position: s.position,
                relative: s.relative,
                volume: s.volume,
                pitch: s.pitch,
                attenuation_distance: s.attenuation_distance,
                looping: s.looping,
            })
            .collect(),
        fov_modifier: fr.fov_modifier,
        avatar_walk_dist: f.avatar_walk_dist,
        avatar_bob: f.avatar_bob,
        player_sprinting: fr.player_sprinting,
        player_hurt_time: fr.player_hurt_time,
        player_hurt_dir: fr.player_hurt_dir,
        carried: cli_cow_if_changed(pr.map(|p| &p.carried), &fr.carried, |it| {
            DiskOptBytes(pack_opt_item(it))
        }),
        inv_drag: f.inv_drag().cloned(),
        craft_grid: cli_cow_if_changed(pr.map(|p| &p.craft_grid), &fr.craft_grid, |g| {
            DiskOptItemVec(items_to_raw_nbt(g))
        }),
        ender_items: cli_cow_if_changed(pr.map(|p| &p.ender_items), &fr.ender_items, |e| {
            DiskOptItemVec(items_to_raw_nbt(e))
        }),
        visible_hands: cli_cow_if_changed(
            pr.map(|p| &p.visible_hands),
            &fr.visible_hands,
            |vh| {
                vh.iter()
                    .map(|(i, s)| (*i, pack_opt_item(s)))
                    .collect()
            },
        ),
        hands_replaced: fr.hands_replaced,
        cursor_pos: fr.cursor_pos,
        pointer_captured: fr.pointer_captured,
        ui: cli_cow_if_changed(pr.map(|p| &p.ui), &fr.ui, DiskUiSnapshot::from_live),
        open_container_bes,
        visual_fx: if pr.is_some_and(|p| Arc::ptr_eq(&p.visual_fx, &fr.visual_fx))
            && prev.is_some_and(|p| p.vignette_brightness.to_bits() == f.vignette_brightness.to_bits())
        {
            None
        } else {
            let mut dv = visual_fx_to_disk(&fr.visual_fx);
            dv.vignette_brightness = f.vignette_brightness;
            Some(dv)
        },
    };
    (blocks, frame)
}


pub fn client_cont_to_disk(
    c: &ClientContinuityTick,
    prev: Option<&ClientContinuityTick>,
) -> DiskClientContinuityTick {
    let hand = if prev.is_some_and(|p| Arc::ptr_eq(&p.hand, &c.hand)) {
        None
    } else {
        Some(hand_cont_to_disk(&c.hand))
    };
    DiskClientContinuityTick {
        game_time: c.game_time,
        dim: c.dim.id().to_owned(),
        hand,
        remote_mining: c.remote_mining.as_ref().map(|rm| {
            (
                rm.destroying,
                pack_opt_item(&rm.destroying_item),
                rm.is_destroying,
                rm.destroy_delay,
            )
        }),
    }
}
