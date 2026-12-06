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

pub fn client_blocks_from_frame(frame: &TickHistoryFrame) -> DiskClientTickBlocks {
    let section_to_disk_delta = |cx: i32, cz: i32, s_idx: usize, old_s: &horizon_client::chunk::Section, new_s: &horizon_client::chunk::Section| {
        DiskSectionDelta {
            cx,
            cz,
            s_idx,
            old_section: section_to_disk(old_s),
            new_section: section_to_disk(new_s),
        }
    };
    DiskClientTickBlocks {
        game_time: frame.game_time,
        dim: frame.dim.id().to_owned(),
        block_deltas: frame
            .block_deltas
            .iter()
            .map(|d| DiskBlockDelta {
                x: d.x,
                y: d.y,
                z: d.z,
                old_state: d.old_state,
                new_state: d.new_state,
            })
            .collect(),
        section_swaps: frame
            .section_swaps
            .iter()
            .map(|s| section_to_disk_delta(s.cx, s.cz, s.s_idx, &s.old_section, &s.new_section))
            .collect(),
        biome_deltas: frame
            .biome_deltas
            .iter()
            .map(|b| section_to_disk_delta(b.cx, b.cz, b.s_idx, &b.old_section, &b.new_section))
            .collect(),
        light_deltas: frame
            .light_deltas
            .iter()
            .map(|l| section_to_disk_delta(l.cx, l.cz, l.s_idx, &l.old_section, &l.new_section))
            .collect(),
    }
}

pub fn disk_blocks_to_live(
    d: &DiskClientTickBlocks,
) -> (
    Vec<BlockDeltaRecord>,
    Vec<SectionSwapDelta>,
    Vec<BiomeDeltaRecord>,
    Vec<LightDeltaRecord>,
) {
    let blocks = d
        .block_deltas
        .iter()
        .map(|b| BlockDeltaRecord {
            x: b.x,
            y: b.y,
            z: b.z,
            old_state: b.old_state,
            new_state: b.new_state,
        })
        .collect();
    let swaps = d
        .section_swaps
        .iter()
        .filter_map(|s| {
            Some(SectionSwapDelta {
                cx: s.cx,
                cz: s.cz,
                s_idx: s.s_idx,
                old_section: Arc::new(disk_to_section(&s.old_section)?),
                new_section: Arc::new(disk_to_section(&s.new_section)?),
            })
        })
        .collect();
    let biomes = d
        .biome_deltas
        .iter()
        .filter_map(|s| {
            Some(BiomeDeltaRecord {
                cx: s.cx,
                cz: s.cz,
                s_idx: s.s_idx,
                old_section: Arc::new(disk_to_section(&s.old_section)?),
                new_section: Arc::new(disk_to_section(&s.new_section)?),
            })
        })
        .collect();
    let lights = d
        .light_deltas
        .iter()
        .filter_map(|s| {
            Some(LightDeltaRecord {
                cx: s.cx,
                cz: s.cz,
                s_idx: s.s_idx,
                old_section: Arc::new(disk_to_section(&s.old_section)?),
                new_section: Arc::new(disk_to_section(&s.new_section)?),
            })
        })
        .collect();
    (blocks, swaps, biomes, lights)
}

fn mob_pose_to_disk(m: &MobPoseRecord) -> DiskMobPose {
    DiskMobPose {
        id: m.id,
        template_idx: m.template_idx,
        pos: m.pos,
        yaw: m.yaw,
        body_yaw: m.body_yaw,
        head_yaw: m.head_yaw,
        head_pitch: m.head_pitch,
        limb_position: m.limb_position,
        limb_speed: m.limb_speed,
        attack_anim: m.attack_anim,
        swell: m.swell,
        health: m.health,
        alive: m.alive,
        hurt_time: m.hurt_time,
        death_time: m.death_time,
        sheared: m.sheared,
        color: m.color,
        size: m.size,
        profession: m.profession,
        villager_level: m.villager_level,
        variant: m.variant,
        variant2: m.variant2,
        variant3: m.variant3,
        age: m.age,
        sitting: m.sitting,
        sitting_pose: m.sitting_pose,
        charged: m.charged,
        invisible: m.invisible,
        glowing: m.glowing,
        fire_ticks: m.fire_ticks,
    }
}

fn disk_to_mob_pose(d: &DiskMobPose) -> MobPoseRecord {
    MobPoseRecord {
        id: d.id,
        template_idx: d.template_idx,
        pos: d.pos,
        yaw: d.yaw,
        body_yaw: d.body_yaw,
        head_yaw: d.head_yaw,
        head_pitch: d.head_pitch,
        limb_position: d.limb_position,
        limb_speed: d.limb_speed,
        attack_anim: d.attack_anim,
        swell: d.swell,
        health: d.health,
        alive: d.alive,
        hurt_time: d.hurt_time,
        death_time: d.death_time,
        sheared: d.sheared,
        color: d.color,
        size: d.size,
        profession: d.profession,
        villager_level: d.villager_level,
        variant: d.variant,
        variant2: d.variant2,
        variant3: d.variant3,
        age: d.age,
        sitting: d.sitting,
        sitting_pose: d.sitting_pose,
        charged: d.charged,
        invisible: d.invisible,
        glowing: d.glowing,
        fire_ticks: d.fire_ticks,
    }
}

fn entity_poses_to_disk(v: &[EntityPoseRecord]) -> Vec<DiskEntityPose> {
    v.iter()
        .map(|e| DiskEntityPose {
            id: e.id,
            pos: e.pos,
            vel: e.vel,
            yaw: e.yaw,
            pitch: e.pitch,
            extra_i32: e.extra_i32,
            extra_u16: e.extra_u16,
        })
        .collect()
}

fn disk_to_entity_poses(v: &[DiskEntityPose]) -> Vec<EntityPoseRecord> {
    v.iter()
        .map(|e| EntityPoseRecord {
            id: e.id,
            pos: e.pos,
            vel: e.vel,
            yaw: e.yaw,
            pitch: e.pitch,
            extra_i32: e.extra_i32,
            extra_u16: e.extra_u16,
        })
        .collect()
}

pub fn visual_fx_to_disk(v: &ClientVisualFxSnapshot) -> DiskVisualFx {
    let activation_item = v
        .item_activation
        .active()
        .and_then(|st| pack_opt_item(&Some(st.clone())));
    let saved_effects: Vec<DiskSavedEffect> = v
        .effects
        .saved()
        .iter()
        .map(DiskSavedEffect::from_live)
        .collect();
    let bolts = v
        .bolts
        .iter()
        .map(|b| DiskBoltEntry {
            id: b.id,
            at: b.at,
            life: b.life,
            flashes: b.flashes,
            seed: b.seed,
            visual_only: b.visual_only,
            cause: b.cause,
        })
        .collect();
    let pickups = v
        .pickups
        .iter()
        .map(|p| {
            let taken = match &p.taken {
                TakenVisualSnapshot::Item(e) => {
                    let tag = entity_nbt::item_entity_to_nbt(e, [0; 4], None);
                    DiskTakenVisual::Item(
                        pack_tag_bytes(&tag),
                        DiskItemRtEntry {
                            id: e.id,
                            ticks: e.ticks,
                            bob_offset_bits: e.bob_offset.to_bits(),
                            rng_state: e.random.state(),
                            rng_gaussian_bits: e.random.cached_gaussian().map(f64::to_bits),
                            extra: Some(DiskItemExtra::from_item(e)),
                        },
                    )
                }
                TakenVisualSnapshot::Orb(o) => {
                    let tag = entity_nbt::orb_to_nbt(o, [0; 4]);
                    DiskTakenVisual::Orb(pack_tag_bytes(&tag), o.ticks)
                }
                TakenVisualSnapshot::Arrow(pr) => {
                    let tag = entity_nbt::arrow_to_nbt(pr, [0; 4], pr.owner_uuid, None, None)
                        .or_else(|| entity_nbt::fireball_to_nbt(pr, [0; 4], pr.owner_uuid, None))
                        .or_else(|| entity_nbt::throwable_to_nbt(pr, [0; 4], pr.owner_uuid, None))
                        .unwrap_or_else(|| Tag::Compound(Default::default()));
                    DiskTakenVisual::Arrow(
                        pr.kind.id().to_owned(),
                        pack_tag_bytes(&tag),
                        DiskProjectileEntry {
                            id: pr.id,
                            kind: pr.kind.id().to_owned(),
                            pos: [pr.position.x, pr.position.y, pr.position.z],
                            vel: [pr.velocity.x, pr.velocity.y, pr.velocity.z],
                            yaw: pr.yaw,
                            pitch: pr.pitch,
                            age: pr.age,
                            stuck: pr.stuck,
                        },
                    )
                }
                TakenVisualSnapshot::Trident {
                    id,
                    nbt,
                    position,
                    yaw,
                    pitch,
                } => DiskTakenVisual::Trident {
                    id: *id,
                    nbt: pack_tag_bytes(nbt),
                    position: [position.x, position.y, position.z],
                    yaw: *yaw,
                    pitch: *pitch,
                },
            };
            DiskPickupEntry {
                entity_id: p.entity_id,
                taken,
                collector_mob: p.collector_mob,
                life: p.life,
                target: p.target,
                target_old: p.target_old,
            }
        })
        .collect();
    DiskVisualFx {
        eye_height: v.eye_height,
        eye_height_old: v.eye_height_old,
        vignette_brightness: v.screen_fx.vignette_brightness,
        portal: v.screen_fx.portal,
        o_portal: v.screen_fx.o_portal,
        nausea: v.screen_fx.nausea,
        o_nausea: v.screen_fx.o_nausea,
        spinning_time: v.screen_fx.spinning_time,
        spinning_speed: v.screen_fx.spinning_speed,
        activation_item,
        title_text: v
            .titles
            .title
            .as_ref()
            .and_then(|t| serde_json::to_string(&t.component()).ok()),
        subtitle_text: v
            .titles
            .subtitle
            .as_ref()
            .and_then(|t| serde_json::to_string(&t.component()).ok()),
        title_time: v.titles.time,
        fade_in: v.titles.fade_in,
        stay: v.titles.stay,
        fade_out: v.titles.fade_out,
        overlay_text: v
            .titles
            .overlay
            .as_ref()
            .and_then(|t| serde_json::to_string(&t.component()).ok()),
        overlay_time: v.titles.overlay_time,
        overlay_animated: v.titles.overlay_animated,
        effects_tick_count: v.effects.tick_count,
        effects_changes: v.effects.changes,
        effects: saved_effects,
        bolts,
        pickups,
    }
}

pub fn disk_to_visual_fx(d: &DiskVisualFx) -> ClientVisualFxSnapshot {
    let mut item_activation = ItemActivation::default();
    if let Some(st) = unpack_opt_item(&d.activation_item) {
        let mut rng = LegacyRandom::from((1, None));
        item_activation.activate(st, &mut rng);
    }
    let saved: Vec<_> = d.effects.iter().map(|e| e.to_live()).collect();
    let mut effects = PlayerEffects::from_saved(&saved);
    effects.tick_count = d.effects_tick_count;
    effects.changes = d.effects_changes;
    let parse_text = |s: &Option<String>| -> Option<Text> {
        s.as_deref().map(|j| {
            serde_json::from_str::<serde_json::Value>(j)
                .map(Text::from)
                .unwrap_or_else(|_| Text::literal(j))
        })
    };
    let bolts = d
        .bolts
        .iter()
        .map(|b| BoltVisualSnapshot {
            id: b.id,
            at: b.at,
            life: b.life,
            flashes: b.flashes,
            seed: b.seed,
            visual_only: b.visual_only,
            cause: b.cause,
        })
        .collect();
    let pickups = d
        .pickups
        .iter()
        .filter_map(|p| {
            let taken = match &p.taken {
                DiskTakenVisual::Item(bytes, rt) => {
                    let tag = unpack_tag_bytes(bytes)?;
                    let mut e = entity_nbt::item_entity_from_nbt(
                        &tag,
                        rt.id,
                        f32::from_bits(rt.bob_offset_bits),
                    )?;
                    e.ticks = rt.ticks;
                    e.random = EntityRandom::own(LegacyRandom::from((
                        rt.rng_state,
                        rt.rng_gaussian_bits.map(f64::from_bits),
                    )));
                    if let Some(ext) = &rt.extra {
                        ext.apply_to_item(&mut e);
                    }
                    TakenVisualSnapshot::Item(e)
                }
                DiskTakenVisual::Orb(bytes, ticks) => {
                    let tag = unpack_tag_bytes(bytes)?;
                    let mut orb = entity_nbt::orbs_from_nbt(&tag).into_iter().next()?;
                    orb.ticks = *ticks;
                    TakenVisualSnapshot::Orb(orb)
                }
                DiskTakenVisual::Arrow(_, bytes, pr) => {
                    let tag = unpack_tag_bytes(bytes)?;
                    let mut proj = entity_nbt::arrow_from_nbt(&tag, None, |_| None)
                        .map(|(a, _)| a)
                        .or_else(|| entity_nbt::fireball_from_nbt(&tag, None))
                        .or_else(|| entity_nbt::throwable_from_nbt(&tag, None))?;
                    proj.id = pr.id;
                    proj.position = Vec3::new(pr.pos[0], pr.pos[1], pr.pos[2]);
                    proj.velocity = Vec3::new(pr.vel[0], pr.vel[1], pr.vel[2]);
                    proj.yaw = pr.yaw;
                    proj.pitch = pr.pitch;
                    TakenVisualSnapshot::Arrow(proj)
                }
                DiskTakenVisual::Trident {
                    id,
                    nbt,
                    position,
                    yaw,
                    pitch,
                } => TakenVisualSnapshot::Trident {
                    id: *id,
                    nbt: unpack_tag_bytes(nbt)?,
                    position: Vec3::new(position[0], position[1], position[2]),
                    yaw: *yaw,
                    pitch: *pitch,
                },
            };
            Some(PickupVisualSnapshot {
                entity_id: p.entity_id,
                taken,
                collector_mob: p.collector_mob,
                life: p.life,
                target: p.target,
                target_old: p.target_old,
            })
        })
        .collect();
    ClientVisualFxSnapshot {
        eye_height: d.eye_height,
        eye_height_old: d.eye_height_old,
        screen_fx: ScreenEffects {
            vignette_brightness: d.vignette_brightness,
            portal: d.portal,
            o_portal: d.o_portal,
            nausea: d.nausea,
            o_nausea: d.o_nausea,
            spinning_time: d.spinning_time,
            spinning_speed: d.spinning_speed,
        },
        item_activation,
        titles: Titles {
            title: parse_text(&d.title_text),
            subtitle: parse_text(&d.subtitle_text),
            time: d.title_time,
            fade_in: d.fade_in,
            stay: d.stay,
            fade_out: d.fade_out,
            overlay: parse_text(&d.overlay_text),
            overlay_time: d.overlay_time,
            overlay_animated: d.overlay_animated,
        },
        effects,
        bolts,
        pickups,
    }
}

pub fn hand_cont_to_disk(h: &ClientHandContinuitySnapshot) -> DiskHandContinuity {
    DiskHandContinuity {
        swing_current: h.swing.current.map(|c| {
            let hd = match c.hand {
                Hand::Main => 0,
                Hand::Off => 1,
            };
            (hd, c.animation.kind, c.animation.duration, c.duration_ticks)
        }),
        swing_ticks: h.swing.ticks,
        swing_old_anim: h.swing.old_animation,
        swing_anim: h.swing.animation,
        swings_started: h.swings_started,
        heights: [
            h.heights.main,
            h.heights.old_main,
            h.heights.off,
            h.heights.old_off,
        ],
        sway: [h.sway.x_bob, h.sway.y_bob, h.sway.x_bob_o, h.sway.y_bob_o],
        hand_strength_ticker: h.hand_strength.ticker,
        hand_strength_swap: h.hand_strength.swap_ticker,
        visible_hands: h
            .visible_hands
            .iter()
            .map(|(idx, st)| (*idx, pack_opt_item(st)))
            .collect(),
        hands_replaced: h.hands_replaced,
        clicks_miss_time: h.clicks.miss_time,
        clicks_right_delay: h.clicks.right_click_delay,
        clicks_destroying: (
            h.clicks.destroying.delay,
            h.clicks.destroying.active,
            h.clicks.destroying.pos,
            h.clicks.destroying.face,
        ),
        attack_ticks: h.attack_ticks,
        attack_item: h.attack_item.as_deref().map(str::to_owned),
        hotbar_pop: h.hotbar_pop,
        mining: h.mining,
        destroy_delay: h.destroy_delay,
        destroying: h
            .destroying
            .iter()
            .map(|(&id, &(p, f, t))| (id, p, f, t))
            .collect(),
        using: h.using,
        use_duration: h.use_duration,
        use_delay: h.use_delay,
        use_start_ticks_set: h.use_start_ticks_set,
        use_start_item: pack_opt_item(&h.use_start_item),
        avatar: (
            [
                h.avatar.walk_dist,
                h.avatar.walk_dist_o,
                h.avatar.bob,
                h.avatar.bob_o,
            ],
            h.avatar.cloak,
            h.avatar.cloak_o,
        ),
        player_ground: h.player_ground.map(|g| {
            (
                g.on_ground,
                g.horizontal_collision,
                g.on_ground_no_blocks,
                g.supporting_block.map(|b| [b.x, b.y, b.z]),
            )
        }),
        player_velocity: h.player_velocity.map(|v| [v.x, v.y, v.z]),
    }
}

pub fn disk_to_hand_cont(d: &DiskHandContinuity) -> ClientHandContinuitySnapshot {
    let mut heights = HandHeights::default();
    heights.main = d.heights[0];
    heights.old_main = d.heights[1];
    heights.off = d.heights[2];
    heights.old_off = d.heights[3];
    let mut sway = HandSway::default();
    sway.x_bob = d.sway[0];
    sway.y_bob = d.sway[1];
    sway.x_bob_o = d.sway[2];
    sway.y_bob_o = d.sway[3];
    let mut hand_strength = AttackStrength::default();
    hand_strength.ticker = d.hand_strength_ticker;
    hand_strength.swap_ticker = d.hand_strength_swap;
    let mut clicks: Clicks<Option<ItemStack>> = Clicks::default();
    clicks.miss_time = d.clicks_miss_time;
    clicks.right_click_delay = d.clicks_right_delay;
    clicks.destroying = Destroying {
        delay: d.clicks_destroying.0,
        active: d.clicks_destroying.1,
        pos: d.clicks_destroying.2,
        face: d.clicks_destroying.3,
        item: None,
        progress: 0.0,
        ticks: 0.0,
    };
    let v0 = d
        .visible_hands
        .first()
        .map(|(i, s)| (*i, unpack_opt_item(s)))
        .unwrap_or((0, None));
    let v1 = d
        .visible_hands
        .get(1)
        .map(|(i, s)| (*i, unpack_opt_item(s)))
        .unwrap_or((1, None));
    ClientHandContinuitySnapshot {
        swing: SwingState {
            current: d.swing_current.map(|(hd, kind, dur, dt)| SwingDescription {
                hand: if hd == 0 { Hand::Main } else { Hand::Off },
                animation: SwingAnimation { kind, duration: dur },
                duration_ticks: dt,
            }),
            ticks: d.swing_ticks,
            old_animation: d.swing_old_anim,
            animation: d.swing_anim,
        },
        swings_started: d.swings_started,
        heights,
        sway,
        hand_strength,
        visible_hands: [v0, v1],
        hands_replaced: d.hands_replaced,
        clicks,
        attack_ticks: d.attack_ticks,
        attack_item: d.attack_item.as_deref().map(Arc::from),
        hotbar_pop: d.hotbar_pop,
        mining: d.mining,
        destroy_delay: d.destroy_delay,
        destroying: d
            .destroying
            .iter()
            .map(|&(id, p, f, t)| (id, (p, f, t)))
            .collect(),
        using: d.using,
        use_duration: d.use_duration,
        use_delay: d.use_delay,
        use_start_ticks_set: d.use_start_ticks_set,
        use_start_item: unpack_opt_item(&d.use_start_item),
        avatar: AvatarBob {
            walk_dist: d.avatar.0[0],
            walk_dist_o: d.avatar.0[1],
            bob: d.avatar.0[2],
            bob_o: d.avatar.0[3],
            cloak: d.avatar.1,
            cloak_o: d.avatar.2,
        },
        player_ground: d.player_ground.map(|(og, hc, nb, sb)| GroundState {
            on_ground: og,
            horizontal_collision: hc,
            on_ground_no_blocks: nb,
            supporting_block: sb.map(|b| BlockPos::new(b[0], b[1], b[2])),
        }),
        player_velocity: d.player_velocity.map(|v| Vec3::new(v[0], v[1], v[2])),
    }
}

pub fn client_frame_to_disk(
    ring: &ScrubHistoryRing,
    game: &Game<'_>,
    f: &TickHistoryFrame,
) -> (DiskClientTickBlocks, DiskClientFrame) {
    let blocks = client_blocks_from_frame(f);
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
    let frame = DiskClientFrame {
        game_time: f.game_time,
        dim: f.dim.id().to_owned(),
        day_time: f.day_time,
        weather: weather_to_disk(f.weather),
        border_nbt: pack_tag_bytes(&f.border.pack()),
        boss_overlay: boss_overlay_to_disk(&f.boss_overlay),
        sculk_darkness: f.sculk_darkness,
        flash: f.flash,
        be_anims: be_anims_to_disk(&f.be_anims),
        spawner_spins: f
            .spawner_spins
            .iter()
            .map(|s| (s.pos, s.spin, s.o_spin, s.client_delay))
            .collect(),
        moving_pistons: f
            .moving_pistons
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
        player_selected: f.player_selected,
        player_inventory: items_to_raw_nbt(&f.player_inventory),
        player_armor: items_to_raw_nbt(&f.player_armor[..]),
        player_offhand: pack_opt_item(&f.player_offhand),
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
        player_game_mode: f.player_game_mode,
        player_previous_game_mode: f.player_previous_game_mode,
        player_xp: (
            f.player_experience.level,
            f.player_experience.progress,
            f.player_experience.total,
            f.player_experience.score,
        ),
        player_acting_abilities: f.player_acting_abilities.map(|a| {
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
        player_abilities: f.player_abilities,
        mobs,
        items: entity_poses_to_disk(&f.items),
        orbs: entity_poses_to_disk(&f.orbs),
        tnts: entity_poses_to_disk(&f.tnts),
        falling: entity_poses_to_disk(&f.falling),
        boats: entity_poses_to_disk(&f.boats),
        carts: entity_poses_to_disk(&f.carts),
        projectiles: entity_poses_to_disk(&f.projectiles),
        tridents: entity_poses_to_disk(&f.tridents),
        rockets: entity_poses_to_disk(&f.rockets),
        crystals: entity_poses_to_disk(&f.crystals),
        paintings_nbt: f
            .paintings
            .iter()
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
            .collect(),
        item_frames_nbt: f
            .item_frames
            .iter()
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
            .collect(),
        armor_stands_nbt: f
            .armor_stands
            .iter()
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
            .collect(),
        cushions_nbt: f
            .cushions
            .iter()
            .map(|c| {
                (
                    c.id,
                    [c.position.x, c.position.y, c.position.z],
                    c.pos,
                    c.yaw,
                    c.color,
                )
            })
            .collect(),
        others: f
            .others
            .iter()
            .map(|o| DiskOtherEntityEntry {
                id: o.id,
                kind: o.kind.clone(),
                pos: [o.position.x, o.position.y, o.position.z],
                yaw: o.yaw,
                pitch: o.pitch,
                raw_nbt: Some(pack_tag_bytes(&game.other_to_nbt(o, [0; 4]))),
            })
            .collect(),
        dragon: f
            .dragon
            .as_ref()
            .map(|d| (d.id, pack_tag_bytes(&d.tag))),
        breath_clouds: f
            .breath_clouds
            .iter()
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
            .collect(),
        fangs: f
            .fangs
            .iter()
            .map(|fg| DiskFangsEntry {
                id: fg.id,
                pos: fg.pos,
                yaw: fg.yaw,
                warmup: fg.warmup,
                life: fg.life,
                owner: fg.owner,
                started: fg.started,
                velocity: fg.velocity.map(|v| [v.x, v.y, v.z]),
            })
            .collect(),
        thrown_potions: f.thrown_potions.clone(),
        hook: f
            .hook
            .map(|h| (h.id, h.pos, h.vel, h.nibble, h.bobbing)),
        break_progress: f
            .break_progress
            .iter()
            .map(|b| (b.breaker, b.pos, b.stage))
            .collect(),
        arm_swing: (
            f.arm_swing.swinging,
            f.arm_swing.hand,
            f.arm_swing.animation,
            f.arm_swing.old_animation,
            f.arm_swing.ticks,
            f.arm_swing.duration,
            f.arm_swing.height_main,
            f.arm_swing.height_off,
        ),
        particles,
        elder_guardians: f.elder_guardians.clone(),
        sounds: f
            .sounds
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
        fov_modifier: f.fov_modifier,
        avatar_walk_dist: f.avatar_walk_dist,
        avatar_bob: f.avatar_bob,
        player_sprinting: f.player_sprinting,
        player_hurt_time: f.player_hurt_time,
        player_hurt_dir: f.player_hurt_dir,
        carried: pack_opt_item(&f.carried),
        inv_drag: f.inv_drag.clone(),
        craft_grid: items_to_raw_nbt(&f.craft_grid),
        ender_items: items_to_raw_nbt(&f.ender_items),
        visible_hands: f
            .visible_hands
            .iter()
            .map(|(i, s)| (*i, pack_opt_item(s)))
            .collect(),
        hands_replaced: f.hands_replaced,
        cursor_pos: f.cursor_pos,
        pointer_captured: f.pointer_captured,
        ui: DiskUiSnapshot::from_live(&f.ui),
        open_container_bes: f.open_container_bes.as_ref().map(|bes| {
            bes.iter()
                .map(|(pos, be)| {
                    let bname = &game.res.facts().get(game.world.block(pos.0, pos.1, pos.2)).name;
                    let tag = block_entity_encode::encode(*pos, be, bname.as_ref());
                    ([pos.0, pos.1, pos.2], bname.as_ref().to_owned(), pack_tag_bytes(&tag))
                })
                .collect()
        }),
        visual_fx: visual_fx_to_disk(&f.visual_fx),
    };
    (blocks, frame)
}

pub fn disk_to_client_frame(
    b: &DiskClientTickBlocks,
    f: &DiskClientFrame,
) -> TickHistoryFrame {
    let (block_deltas, section_swaps, biome_deltas, light_deltas) = disk_blocks_to_live(b);
    let armor_vec = items_from_raw_nbt(&f.player_armor);
    let armor: [Option<ItemStack>; 4] = [
        armor_vec.first().cloned().flatten(),
        armor_vec.get(1).cloned().flatten(),
        armor_vec.get(2).cloned().flatten(),
        armor_vec.get(3).cloned().flatten(),
    ];
    let vh0 = f
        .visible_hands
        .first()
        .map(|(i, s)| (*i, unpack_opt_item(s)))
        .unwrap_or((0, None));
    let vh1 = f
        .visible_hands
        .get(1)
        .map(|(i, s)| (*i, unpack_opt_item(s)))
        .unwrap_or((1, None));
    TickHistoryFrame {
        game_time: f.game_time,
        dim: Dim::from_id(&f.dim),
        day_time: f.day_time,
        weather: disk_to_weather(&f.weather),
        border: Arc::new(
            unpack_tag_bytes(&f.border_nbt)
                .map(|t| WorldBorder::unpack(&t))
                .unwrap_or_default(),
        ),
        boss_overlay: disk_to_boss_overlay(&f.boss_overlay),
        sculk_darkness: f.sculk_darkness,
        flash: f.flash,
        be_anims: Arc::new(disk_to_be_anims(&f.be_anims)),
        spawner_spins: f
            .spawner_spins
            .iter()
            .map(|&(pos, spin, o_spin, client_delay)| SpawnerSpinRecord {
                pos,
                spin,
                o_spin,
                client_delay,
            })
            .collect(),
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
            .collect(),
        player_pos: f.player_pos,
        player_yaw: f.player_yaw,
        player_pitch: f.player_pitch,
        player_selected: f.player_selected,
        player_inventory: Arc::new(items_from_raw_nbt(&f.player_inventory)),
        player_armor: Arc::new(armor),
        player_offhand: Arc::new(unpack_opt_item(&f.player_offhand)),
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
        mobs: MobPoseFrameRef::Inline(f.mobs.iter().map(disk_to_mob_pose).collect()),
        items: disk_to_entity_poses(&f.items),
        orbs: disk_to_entity_poses(&f.orbs),
        tnts: disk_to_entity_poses(&f.tnts),
        falling: disk_to_entity_poses(&f.falling),
        boats: disk_to_entity_poses(&f.boats),
        carts: disk_to_entity_poses(&f.carts),
        projectiles: disk_to_entity_poses(&f.projectiles),
        tridents: disk_to_entity_poses(&f.tridents),
        rockets: disk_to_entity_poses(&f.rockets),
        crystals: disk_to_entity_poses(&f.crystals),
        paintings: Arc::new(
            f.paintings_nbt
                .iter()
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
                })
                .collect(),
        ),
        item_frames: Arc::new(
            f.item_frames_nbt
                .iter()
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
                })
                .collect(),
        ),
        armor_stands: Arc::new(
            f.armor_stands_nbt
                .iter()
                .filter_map(|(id, nbt, _p, _y, _pt)| {
                    let tag = unpack_tag_bytes(nbt)?;
                    entity_nbt::armor_stand_from_nbt(&tag, *id)
                })
                .collect(),
        ),
        cushions: Arc::new(
            f.cushions_nbt
                .iter()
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
                })
                .collect(),
        ),
        others: Arc::new(
            f.others
                .iter()
                .filter_map(|o| {
                    let mut tag = o.raw_nbt.as_deref().and_then(unpack_tag_bytes)?;
                    Game::other_from_nbt(&mut tag, o.id, &o.kind)
                })
                .collect(),
        ),
        dragon: f.dragon.as_ref().and_then(|(id, bytes)| {
            Some(DragonSnapshot {
                id: *id,
                tag: unpack_tag_bytes(bytes)?,
            })
        }),
        breath_clouds: Arc::new(
            f.breath_clouds
                .iter()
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
        fangs: Arc::new(
            f.fangs
                .iter()
                .map(|fg| {
                    rreturn_build_fangs(
                        fg.id,
                        fg.pos,
                        fg.yaw,
                        fg.warmup,
                        fg.life,
                        fg.owner,
                        fg.started,
                        fg.velocity,
                    )
                })
                .collect(),
        ),
        thrown_potions: f.thrown_potions.clone(),
        hook: f
            .hook
            .map(|(id, pos, vel, nibble, bobbing)| HookVisualRecord {
                id,
                pos,
                vel,
                nibble,
                bobbing,
            }),
        block_deltas,
        section_swaps,
        biome_deltas,
        light_deltas,
        break_progress: f
            .break_progress
            .iter()
            .map(|&(breaker, pos, stage)| BreakProgressRecord { breaker, pos, stage })
            .collect(),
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
        elder_guardians: f.elder_guardians.clone(),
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
            .collect(),
        fov_modifier: f.fov_modifier,
        avatar_walk_dist: f.avatar_walk_dist,
        avatar_bob: f.avatar_bob,
        player_sprinting: f.player_sprinting,
        player_hurt_time: f.player_hurt_time,
        player_hurt_dir: f.player_hurt_dir,
        carried: Arc::new(unpack_opt_item(&f.carried)),
        inv_drag: f.inv_drag.clone(),
        craft_grid: Arc::new(items_from_raw_nbt(&f.craft_grid)),
        ender_items: Arc::new(items_from_raw_nbt(&f.ender_items)),
        visible_hands: Arc::new([vh0, vh1]),
        hands_replaced: f.hands_replaced,
        cursor_pos: f.cursor_pos,
        pointer_captured: f.pointer_captured,
        ui: Arc::new(f.ui.clone().to_live()),
        open_container_bes: f.open_container_bes.as_ref().map(|bes| {
            Arc::new(
                bes.iter()
                    .filter_map(|(_p, _bn, bytes)| {
                        let tag = unpack_tag_bytes(bytes)?;
                        decode_block_entity(&tag)
                    })
                    .collect(),
            )
        }),
        visual_fx: Arc::new(disk_to_visual_fx(&f.visual_fx)),
    }
}

pub fn client_cont_to_disk(c: &ClientContinuityTick) -> DiskClientContinuityTick {
    DiskClientContinuityTick {
        game_time: c.game_time,
        dim: c.dim.id().to_owned(),
        hand: hand_cont_to_disk(&c.hand),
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

pub fn disk_to_client_cont(d: &DiskClientContinuityTick) -> ClientContinuityTick {
    ClientContinuityTick {
        game_time: d.game_time,
        dim: Dim::from_id(&d.dim),
        hand: Arc::new(disk_to_hand_cont(&d.hand)),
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
