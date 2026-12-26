#[derive(Clone, Copy, Default)]
pub struct PreviewRenderTimings {
    pub lookup_us: u64,
    pub clone_us: u64,
    pub be_anims_us: u64,
    pub mob_lerp_us: u64,
    pub particles_us: u64,
}

struct CachedPreviewWindow {
    prev_tick: i64,
    left_tick: i64,
    right_tick: i64,
    next_tick: i64,
    dim: Dim,
    sub_tick: bool,
    left_frame: TickHistoryFrame,
    right_frame: TickHistoryFrame,
    left_mobs: Vec<MobPoseRecord>,
    right_mobs: Vec<MobPoseRecord>,
    prev_nb: Option<NeighborSplineData>,
    next_nb: Option<NeighborSplineData>,
    left_particles: Vec<ParticleTickState>,
    right_particles: Vec<ParticleTickState>,
    particles_resolved: bool,
}

thread_local! {
    static LAST_PREVIEW_UI: RefCell<Option<Arc<ClientUiSnapshot>>> = const { RefCell::new(None) };
    static LAST_PREVIEW_BES: RefCell<Option<Arc<Vec<((i32, i32, i32), BlockEntity)>>>> = const { RefCell::new(None) };
    static PREVIEW_TEMP_CHUNKS: RefCell<HashSet<(i32, i32)>> = RefCell::new(HashSet::new());
    static LAST_APPLIED_PREVIEW_STATE: Cell<Option<(Dim, u64, f32)>> = const { Cell::new(None) };
    static PREVIEW_CACHE_HITS: Cell<u64> = const { Cell::new(0) };
    static CACHED_PREVIEW_WINDOW: RefCell<Option<Arc<CachedPreviewWindow>>> = const { RefCell::new(None) };
    static LAST_PREFETCHED_SEG: Cell<u64> = const { Cell::new(0) };
}

pub fn preview_temp_chunks_count() -> usize {
    PREVIEW_TEMP_CHUNKS.with(|c| c.borrow().len())
}

pub fn scrub_preview_cache_hits() -> u64 {
    PREVIEW_CACHE_HITS.with(|c| c.get())
}

pub fn reset_scrub_preview_cache_hits() {
    PREVIEW_CACHE_HITS.with(|c| c.set(0));
}

pub fn clear_preview_temp_chunks(game: &mut Game<'_>) {
    let extras: Vec<(i32, i32)> = PREVIEW_TEMP_CHUNKS.with(|c| c.borrow_mut().drain().collect());
    if !extras.is_empty() {
        game.rreturn_forget_extra_chunks(&extras);
    }
}

pub fn reset_scrub_ui_preview_cache() {
    LAST_PREVIEW_UI.with(|c| *c.borrow_mut() = None);
    LAST_PREVIEW_BES.with(|c| *c.borrow_mut() = None);
    PREVIEW_TEMP_CHUNKS.with(|c| c.borrow_mut().clear());
    LAST_APPLIED_PREVIEW_STATE.with(|c| c.set(None));
    CACHED_PREVIEW_WINDOW.with(|c| *c.borrow_mut() = None);
    LAST_PREFETCHED_SEG.with(|c| c.set(0));
    reset_lossless_particle_cache();
    invalidate_preview_particle_cache();
    reset_chat_restore_cache();
}

#[derive(Clone, Copy, Debug)]
pub struct InterpolatedMobPose {
    pub template_idx: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub body_yaw: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub limb_position: f32,
    pub limb_speed: f32,
    pub attack_anim: f32,
    pub prev_swell: i32,
    pub swell: f32,
    pub health: f32,
    pub alive: bool,
    pub hurt_time: i32,
    pub death_time: i32,
    pub sheared: bool,
    pub color: u8,
    pub size: i32,
    pub profession: u8,
    pub villager_level: i32,
    pub variant: u8,
    pub variant2: u8,
    pub variant3: u8,
    pub age: i32,
    pub sitting: bool,
    pub sitting_pose: bool,
    pub charged: bool,
    pub invisible: bool,
    pub glowing: bool,
    pub fire_ticks: i32,
}

fn interpolated_pose_from_record(r: &MobPoseRecord) -> InterpolatedMobPose {
    InterpolatedMobPose {
        template_idx: r.template_idx,
        pos: r.pos,
        yaw: r.yaw,
        body_yaw: r.body_yaw,
        head_yaw: r.head_yaw,
        head_pitch: r.head_pitch,
        limb_position: r.limb_position,
        limb_speed: r.limb_speed,
        attack_anim: r.attack_anim,
        prev_swell: r.swell.round() as i32,
        swell: r.swell,
        health: r.health,
        alive: r.alive,
        hurt_time: r.hurt_time,
        death_time: r.death_time,
        sheared: r.sheared,
        color: r.color,
        size: r.size,
        profession: r.profession,
        villager_level: r.villager_level,
        variant: r.variant,
        variant2: r.variant2,
        variant3: r.variant3,
        age: r.age,
        sitting: r.sitting,
        sitting_pose: r.sitting_pose,
        charged: r.charged,
        invisible: r.invisible,
        glowing: r.glowing,
        fire_ticks: r.fire_ticks,
    }
}

#[inline]
pub fn lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn wrap_degrees(deg: f32) -> f32 {
    let mut d = deg % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

#[inline]
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    a + wrap_degrees(b - a) * t
}

pub fn interpolate_mob_pose_spline(
    prev: Option<&MobPoseRecord>,
    left: &MobPoseRecord,
    right: &MobPoseRecord,
    next: Option<&MobPoseRecord>,
    alpha: f32,
) -> InterpolatedMobPose {
    let a64 = f64::from(alpha);
    let pick_right = alpha > 0.5;
    let p0 = prev.map_or(left.pos, |p| p.pos);
    let p3 = next.map_or(right.pos, |n| n.pos);
    let yaw0 = prev.map_or(left.yaw, |p| p.yaw);
    let yaw3 = next.map_or(right.yaw, |n| n.yaw);
    let byaw0 = prev.map_or(left.body_yaw, |p| p.body_yaw);
    let byaw3 = next.map_or(right.body_yaw, |n| n.body_yaw);
    let hyaw0 = prev.map_or(left.head_yaw, |p| p.head_yaw);
    let hyaw3 = next.map_or(right.head_yaw, |n| n.head_yaw);
    let hp0 = prev.map_or(left.head_pitch, |p| p.head_pitch);
    let hp3 = next.map_or(right.head_pitch, |n| n.head_pitch);
    InterpolatedMobPose {
        template_idx: if pick_right {
            right.template_idx
        } else {
            left.template_idx
        },
        pos: spline_pos3(p0, left.pos, right.pos, p3, a64, 6.0),
        yaw: spline_angle_f32(yaw0, left.yaw, right.yaw, yaw3, alpha),
        body_yaw: spline_angle_f32(byaw0, left.body_yaw, right.body_yaw, byaw3, alpha),
        head_yaw: spline_angle_f32(hyaw0, left.head_yaw, right.head_yaw, hyaw3, alpha),
        head_pitch: spline_clamped_f32(hp0, left.head_pitch, right.head_pitch, hp3, alpha, 90.0),
        limb_position: lerp_f32(left.limb_position, right.limb_position, alpha),
        limb_speed: lerp_f32(left.limb_speed, right.limb_speed, alpha),
        attack_anim: lerp_f32(left.attack_anim, right.attack_anim, alpha),
        prev_swell: left.swell.round() as i32,
        swell: right.swell,
        health: lerp_f32(left.health, right.health, alpha),
        alive: if pick_right { right.alive } else { left.alive },
        hurt_time: lerp_f32(left.hurt_time as f32, right.hurt_time as f32, alpha).round() as i32,
        death_time: lerp_f32(left.death_time as f32, right.death_time as f32, alpha).round() as i32,
        sheared: if pick_right {
            right.sheared
        } else {
            left.sheared
        },
        color: if pick_right { right.color } else { left.color },
        size: if pick_right { right.size } else { left.size },
        profession: if pick_right { right.profession } else { left.profession },
        villager_level: if pick_right { right.villager_level } else { left.villager_level },
        variant: if pick_right { right.variant } else { left.variant },
        variant2: if pick_right { right.variant2 } else { left.variant2 },
        variant3: if pick_right { right.variant3 } else { left.variant3 },
        age: if pick_right { right.age } else { left.age },
        sitting: if pick_right { right.sitting } else { left.sitting },
        sitting_pose: if pick_right { right.sitting_pose } else { left.sitting_pose },
        charged: if pick_right { right.charged } else { left.charged },
        invisible: if pick_right {
            right.invisible
        } else {
            left.invisible
        },
        glowing: if pick_right { right.glowing } else { left.glowing },
        fire_ticks: lerp_f32(left.fire_ticks as f32, right.fire_ticks as f32, alpha).round() as i32,
    }
}

pub fn interpolate_mob_pose(
    left: &MobPoseRecord,
    right: &MobPoseRecord,
    alpha: f32,
) -> InterpolatedMobPose {
    interpolate_mob_pose_spline(None, left, right, None, alpha)
}

fn interpolate_entity_poses_spline(
    prev: &[EntityPoseRecord],
    left: &[EntityPoseRecord],
    right: &[EntityPoseRecord],
    next: &[EntityPoseRecord],
    alpha: f32,
    rel_tick_offset: Option<(i64, i64)>,
) -> FxHashMap<u32, EntityPoseRecord> {
    let a64 = f64::from(alpha);
    let sub_tick = alpha > 1e-4 && alpha < 1.0 - 1e-4;
    let mut prev_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    let mut next_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    if sub_tick {
        for p in prev {
            prev_map.insert(p.id, p);
        }
        for n in next {
            next_map.insert(n.id, n);
        }
    }
    let mut right_map: FxHashMap<u32, &EntityPoseRecord> = FxHashMap::default();
    for r in right {
        right_map.insert(r.id, r);
    }
    let mut out = FxHashMap::default();
    for l in left {
        if let Some(r) = right_map.get(&l.id) {
            let p0 = prev_map.get(&l.id).map_or(l.pos, |p| p.pos);
            let p3 = next_map.get(&l.id).map_or(r.pos, |n| n.pos);
            let y0 = prev_map.get(&l.id).map_or(l.yaw, |p| p.yaw);
            let y3 = next_map.get(&l.id).map_or(r.yaw, |n| n.yaw);
            let pt0 = prev_map.get(&l.id).map_or(l.pitch, |p| p.pitch);
            let pt3 = next_map.get(&l.id).map_or(r.pitch, |n| n.pitch);
            let (l_extra, r_extra) = match rel_tick_offset {
                Some((lt, rt)) => (
                    l.extra_i32.wrapping_add(lt as i32),
                    r.extra_i32.wrapping_add(rt as i32),
                ),
                None => (l.extra_i32, r.extra_i32),
            };
            out.insert(
                l.id,
                EntityPoseRecord {
                    id: l.id,
                    pos: if sub_tick {
                        spline_pos3(p0, l.pos, r.pos, p3, a64, 8.0)
                    } else {
                        [
                            lerp_f64(l.pos[0], r.pos[0], a64),
                            lerp_f64(l.pos[1], r.pos[1], a64),
                            lerp_f64(l.pos[2], r.pos[2], a64),
                        ]
                    },
                    vel: [
                        lerp_f64(l.vel[0], r.vel[0], a64),
                        lerp_f64(l.vel[1], r.vel[1], a64),
                        lerp_f64(l.vel[2], r.vel[2], a64),
                    ],
                    yaw: if sub_tick {
                        spline_angle_f32(y0, l.yaw, r.yaw, y3, alpha)
                    } else {
                        lerp_angle(l.yaw, r.yaw, alpha)
                    },
                    pitch: if sub_tick {
                        spline_clamped_f32(pt0, l.pitch, r.pitch, pt3, alpha, 90.0)
                    } else {
                        lerp_f32(l.pitch, r.pitch, alpha)
                    },
                    extra_i32: lerp_f32(l_extra as f32, r_extra as f32, alpha).round() as i32,
                    extra_u16: if alpha > 0.5 { r.extra_u16 } else { l.extra_u16 },
                },
            );
        } else if alpha <= 0.5 {
            let mut rec = *l;
            if let Some((lt, _)) = rel_tick_offset {
                rec.extra_i32 = rec.extra_i32.wrapping_add(lt as i32);
            }
            out.insert(l.id, rec);
        }
    }
    if alpha > 0.5 {
        for r in right {
            let mut rec = *r;
            if let Some((_, rt)) = rel_tick_offset {
                rec.extra_i32 = rec.extra_i32.wrapping_add(rt as i32);
            }
            out.entry(r.id).or_insert(rec);
        }
    }
    out
}

fn interpolate_thrown_potions(
    left: &[(u32, [f64; 3], [f64; 3], u32)],
    right: &[(u32, [f64; 3], [f64; 3], u32)],
    alpha: f32,
) -> Vec<(u32, [f64; 3], u32)> {
    let a64 = f64::from(alpha);
    let mut right_map: FxHashMap<u32, ([f64; 3], u32)> = FxHashMap::default();
    for &(id, pos, _, age) in right {
        right_map.insert(id, (pos, age));
    }
    let mut out = Vec::with_capacity(left.len().max(right.len()));
    let mut seen = HashSet::new();
    for &(id, lpos, _, lage) in left {
        if let Some(&(rpos, rage)) = right_map.get(&id) {
            seen.insert(id);
            out.push((
                id,
                [
                    lerp_f64(lpos[0], rpos[0], a64),
                    lerp_f64(lpos[1], rpos[1], a64),
                    lerp_f64(lpos[2], rpos[2], a64),
                ],
                if alpha > 0.5 { rage } else { lage },
            ));
        } else if alpha <= 0.5 {
            seen.insert(id);
            out.push((id, lpos, lage));
        }
    }
    if alpha > 0.5 {
        for &(id, rpos, _, rage) in right {
            if !seen.contains(&id) {
                out.push((id, rpos, rage));
            }
        }
    }
    out
}

pub struct NeighborSplineData {
    pub player_pos: [f64; 3],
    pub player_yaw: f32,
    pub player_pitch: f32,
    pub mobs: Vec<MobPoseRecord>,
    pub dyn_entities: Option<Arc<TickDynEntities>>,
}

pub fn apply_interpolated_poses_to_game(game: &mut Game<'_>, target_time: f64) -> PreviewRenderTimings {
    let mut timings = PreviewRenderTimings::default();
    let target_bits = target_time.to_bits();
    if let Some((cached_dim, cached_bits, cached_alpha)) = LAST_APPLIED_PREVIEW_STATE.with(|c| c.get())
        && cached_dim == game.dim
        && cached_bits == target_bits
    {
        game.extras.frame_partial_ticks = Some((cached_alpha, cached_alpha));
        PREVIEW_CACHE_HITS.with(|c| c.set(c.get().saturating_add(1)));
        return timings;
    }

    let t_lookup_0 = std::time::Instant::now();
    let Some((win, alpha, clone_us)) = with_scrub_ring(|ring| {
        ring.with_frame_window_resolved(target_time, |p, l, r, n, a| {
            let sub_tick = a > 1e-4 && a < 1.0 - 1e-4 && l.game_time != r.game_time;
            let chosen_dim = if a > 0.5 { r.dim } else { l.dim };
            let need_particles = !has_particle_continuity_for(l.game_time, r.game_time, a, chosen_dim);
            let cached_hit = CACHED_PREVIEW_WINDOW.with(|cell| {
                let guard = cell.borrow();
                let w = guard.as_ref()?;
                if w.prev_tick == p.game_time
                    && w.left_tick == l.game_time
                    && w.right_tick == r.game_time
                    && w.next_tick == n.game_time
                    && w.dim == chosen_dim
                    && w.sub_tick == sub_tick
                    && (!need_particles || w.particles_resolved)
                {
                    Some(Arc::clone(w))
                } else {
                    None
                }
            });
            if let Some(w) = cached_hit {
                return Some((w, a, 0u64));
            }
            for seg_opt in [
                match l.particles { ParticleFrameRef::RrtlSealed { segment_id, .. } => Some(segment_id), _ => None },
                match r.particles { ParticleFrameRef::RrtlSealed { segment_id, .. } => Some(segment_id), _ => None },
            ] {
                if let Some(seg_id) = seg_opt
                    && LAST_PREFETCHED_SEG.with(|c| c.get() != seg_id)
                {
                    LAST_PREFETCHED_SEG.with(|c| c.set(seg_id));
                    rrtl_prefetch_client_neighbors(seg_id);
                }
            }
            let (lp, rp) = if need_particles {
                (ring.resolve_particles(&l.particles), ring.resolve_particles(&r.particles))
            } else {
                (Vec::new(), Vec::new())
            };
            let lm = ring.resolve_mobs(&l.mobs);
            let rm = ring.resolve_mobs(&r.mobs);
            let (pnb, nnb) = if sub_tick {
                (
                    Some(NeighborSplineData {
                        player_pos: p.player_pos,
                        player_yaw: p.player_yaw,
                        player_pitch: p.player_pitch,
                        mobs: if p.game_time == l.game_time {
                            Vec::new()
                        } else {
                            ring.resolve_mobs(&p.mobs)
                        },
                        dyn_entities: p.dyn_entities.clone(),
                    }),
                    Some(NeighborSplineData {
                        player_pos: n.player_pos,
                        player_yaw: n.player_yaw,
                        player_pitch: n.player_pitch,
                        mobs: if n.game_time == r.game_time {
                            Vec::new()
                        } else {
                            ring.resolve_mobs(&n.mobs)
                        },
                        dyn_entities: n.dyn_entities.clone(),
                    }),
                )
            } else {
                (None, None)
            };
            let t_clone_0 = std::time::Instant::now();
            let arc = Arc::new(CachedPreviewWindow {
                prev_tick: p.game_time,
                left_tick: l.game_time,
                right_tick: r.game_time,
                next_tick: n.game_time,
                dim: chosen_dim,
                sub_tick,
                left_frame: l.clone(),
                right_frame: r.clone(),
                left_mobs: lm,
                right_mobs: rm,
                prev_nb: pnb,
                next_nb: nnb,
                left_particles: lp,
                right_particles: rp,
                particles_resolved: need_particles,
            });
            let c_us = t_clone_0.elapsed().as_micros() as u64;
            CACHED_PREVIEW_WINDOW.with(|cell| *cell.borrow_mut() = Some(Arc::clone(&arc)));
            Some((arc, a, c_us))
        })
    }) else {
        return timings;
    };
    timings.clone_us = clone_us;
    timings.lookup_us = t_lookup_0.elapsed().as_micros() as u64;
    let left_frame = &win.left_frame;
    let right_frame = &win.right_frame;
    let left_particles = &win.left_particles;
    let right_particles = &win.right_particles;
    let left_mobs = &win.left_mobs;
    let right_mobs = &win.right_mobs;
    let prev_nb = &win.prev_nb;
    let next_nb = &win.next_nb;

    let a64 = f64::from(alpha);
    let chosen_frame = if alpha > 0.5 {
        right_frame
    } else {
        left_frame
    };

    if chosen_frame.dim != game.dim {
        let (target_chunks, target_visual) = with_scrub_ring_mut(|ring| {
            ring.hydrate_disk_dim_snapshot(chosen_frame.dim);
            (
                ring.dim_snapshots.get(&chosen_frame.dim).cloned(),
                ring.dim_visuals.get(&chosen_frame.dim).cloned(),
            )
        });
        if let Some(chunks) = target_chunks {
            game.rreturn_switch_client_dim_and_chunks(
                chosen_frame.dim,
                target_visual.as_ref(),
                Some(chunks),
                Some(chosen_frame.player_pos),
                true,
            );
        }
    }

    game.extras.frame_partial_ticks = Some((alpha, alpha));

    let render_tick = left_frame.game_time;
    game.world.game_time = render_tick;
    game.texture_ticks = render_tick.max(0) as u64;
    let target_ms = (target_time * 50.0).round() as i64;
    game.visual_offset = target_ms.saturating_sub(game.base_visual_millis());

    game.world.day_time = if (right_frame.day_time - left_frame.day_time).abs() <= 24_000 {
        lerp_f64(left_frame.day_time as f64, right_frame.day_time as f64, a64).round() as i64
    } else {
        chosen_frame.day_time
    };

    let lr = &left_frame.rare;
    let rr = &right_frame.rare;
    let cr = &chosen_frame.rare;

    let l_rain = lr.weather.rain_level.1;
    let r_rain = rr.weather.rain_level.1;
    let l_thunder = lr.weather.thunder_level.1;
    let r_thunder = rr.weather.thunder_level.1;
    game.world.weather = lr.weather;
    game.world.weather.rain_level = (l_rain, r_rain);
    game.world.weather.thunder_level = (l_thunder, r_thunder);

    game.border = (*cr.border).clone();
    game.boss_overlay = (*cr.boss_overlay).clone();
    game.sculk.darkness = (
        lerp_f32(lr.sculk_darkness.0, rr.sculk_darkness.0, alpha),
        lerp_f32(lr.sculk_darkness.1, rr.sculk_darkness.1, alpha),
    );
    game.flash = cr.flash;

    let t_be_0 = std::time::Instant::now();
    apply_interpolated_be_anims(game, &lr.be_anims, &rr.be_anims, alpha);

    let mut right_spawners = FxHashMap::default();
    for sp in right_frame.spawner_spins() {
        right_spawners.insert(sp.pos, *sp);
    }
    for lsp in left_frame.spawner_spins() {
        if let Some(BlockEntity::Spawner(sp)) =
            game.world
                .block_entities
                .get_mut(&(lsp.pos[0], lsp.pos[1], lsp.pos[2]))
        {
            sp.o_spin = lsp.spin;
            sp.spin = right_spawners
                .get(&lsp.pos)
                .map_or(lsp.spin, |rsp| rsp.spin);
            sp.client_delay = lsp.client_delay;
        }
    }

    apply_interpolated_moving_pistons(
        game,
        left_frame.moving_pistons(),
        right_frame.moving_pistons(),
        alpha,
    );
    timings.be_anims_us = t_be_0.elapsed().as_micros() as u64;

    let scrub_policy = resolve_local_client_policy(game, true);
    apply_client_visual_fx_preview(
        game,
        &lr.visual_fx,
        &rr.visual_fx,
        alpha,
        scrub_policy.player_motion,
        scrub_policy.player_potion_effects,
    );
    game.screen_fx.vignette_brightness =
        lerp_f32(left_frame.vignette_brightness, right_frame.vignette_brightness, alpha);

    let (interp_p_pos, interp_p_yaw, interp_p_pitch) = if let (Some(pnb), Some(nnb)) =
        (&prev_nb, &next_nb)
    {
        (
            spline_pos3(
                pnb.player_pos,
                left_frame.player_pos,
                right_frame.player_pos,
                nnb.player_pos,
                a64,
                6.0,
            ),
            spline_angle_f32(
                pnb.player_yaw,
                left_frame.player_yaw,
                right_frame.player_yaw,
                nnb.player_yaw,
                alpha,
            ),
            spline_clamped_f32(
                pnb.player_pitch,
                left_frame.player_pitch,
                right_frame.player_pitch,
                nnb.player_pitch,
                alpha,
                90.0,
            ),
        )
    } else {
        (
            [
                lerp_f64(left_frame.player_pos[0], right_frame.player_pos[0], a64),
                lerp_f64(left_frame.player_pos[1], right_frame.player_pos[1], a64),
                lerp_f64(left_frame.player_pos[2], right_frame.player_pos[2], a64),
            ],
            lerp_angle(left_frame.player_yaw, right_frame.player_yaw, alpha),
            lerp_f32(left_frame.player_pitch, right_frame.player_pitch, alpha),
        )
    };

    let interp_fov = lerp_f32(lr.fov_modifier, rr.fov_modifier, alpha);
    if scrub_policy.player_motion && interp_fov > 0.05 {
        game.view.fov_modifier = interp_fov;
        game.view.old_fov_modifier = interp_fov;
    }

    let interp_walk = lerp_f32(
        left_frame.avatar_walk_dist,
        right_frame.avatar_walk_dist,
        alpha,
    );
    let interp_bob = lerp_f32(left_frame.avatar_bob, right_frame.avatar_bob, alpha);
    if scrub_policy.player_motion {
        game.avatar.walk_dist = interp_walk;
        game.avatar.walk_dist_o = interp_walk;
        game.avatar.bob = interp_bob;
        game.avatar.bob_o = interp_bob;
    }
    if scrub_policy.player_inventory {
        game.selected = cr.player_selected;
        game.inventory = (*cr.player_inventory).clone();
        game.armor = (*cr.player_armor).clone();
        game.offhand = (*cr.player_offhand).clone();
        game.rreturn_set_hand_visual_state(
            (*cr.visible_hands).clone(),
            cr.hands_replaced,
        );
    }
    if scrub_policy.player_ender_chest {
        game.ender_items = (*cr.ender_items).clone();
    }
    if scrub_policy.player_abilities {
        if cr.player_game_mode != game.mode_id() {
            game.set_mode_id(cr.player_game_mode);
        }
        game.previous_mode = cr
            .player_previous_game_mode
            .map(mode_from_id);
        game.acting_abilities = cr.player_acting_abilities;
    }
    if scrub_policy.player_experience {
        game.experience = cr.player_experience;
    }
    let ui_changed = LAST_PREVIEW_UI.with(|c| {
        let mut cur = c.borrow_mut();
        if let Some(prev) = cur.as_ref()
            && (Arc::ptr_eq(prev, &cr.ui) || **prev == *cr.ui)
        {
            false
        } else {
            *cur = Some(Arc::clone(&cr.ui));
            true
        }
    });
    if !cr.pointer_captured {
        let vc = if !lr.pointer_captured && !rr.pointer_captured {
            [
                lerp_f32(lr.cursor_pos[0], rr.cursor_pos[0], alpha),
                lerp_f32(lr.cursor_pos[1], rr.cursor_pos[1], alpha),
            ]
        } else {
            cr.cursor_pos
        };
        set_scrub_virtual_cursor(Some(vc));
    } else {
        set_scrub_virtual_cursor(None);
    }
    if ui_changed {
        if scrub_policy.player_inventory || scrub_policy.player_recipe_book || scrub_policy.player_abilities {
            apply_client_ui_exact(
                game,
                &cr.ui,
                scrub_policy.player_inventory,
                scrub_policy.player_recipe_book,
                true,
            );
        } else {
            apply_chat_history_from_snapshot(game, &cr.ui, false);
        }
    } else if scrub_policy.player_inventory {
        game.carried = (*cr.carried).clone();
        if cr.ui.craft_table.is_none()
            && cr.ui.craft_size < 3
            && cr.ui.station.is_none()
        {
            let need = cr.craft_grid.len();
            if game.craft_grid.len() < need {
                game.craft_grid.resize(need, None);
            }
            for (dst, src) in game.craft_grid.iter_mut().zip(cr.craft_grid.iter()) {
                *dst = src.clone();
            }
        }
    }
    if scrub_policy.player_inventory {
        game.inv_drag = chosen_frame.inv_drag().cloned();
    } else {
        game.inv_drag = None;
    }
    if game.rreturn_camera_type() != cr.ui.perspective {
        game.rreturn_set_camera_type(cr.ui.perspective);
    }
    ensure_scrub_pointer_free(game);
    if scrub_policy.block_entities {
        if let Some(bes) = &cr.open_container_bes {
            let changed = LAST_PREVIEW_BES.with(|c| {
                let mut cur = c.borrow_mut();
                if cur.as_ref().is_some_and(|p| Arc::ptr_eq(p, bes)) {
                    false
                } else {
                    *cur = Some(Arc::clone(bes));
                    true
                }
            });
            if changed {
                for (pos, be) in bes.iter() {
                    game.world.block_entities.insert(*pos, be.clone());
                }
            }
        } else {
            LAST_PREVIEW_BES.with(|c| *c.borrow_mut() = None);
        }
    }
    if scrub_policy.player_motion {
        game.using = cr.player_using;
        game.use_duration = cr.player_use_duration;
    }

    ensure_preview_unloaded_chunks(game, chosen_frame.dim, interp_p_pos, left_frame.game_time);

    if let Some(p) = game.player.as_mut() {
        if scrub_policy.player_position {
            p.position.x = interp_p_pos[0];
            p.position.y = interp_p_pos[1];
            p.position.z = interp_p_pos[2];
            p.old_position = p.position;
            p.yaw = interp_p_yaw;
            p.head_yaw = interp_p_yaw;
            p.pitch = interp_p_pitch;
            p.teleported = true;
            p.teleported_delta = [false; 3];
            game.previous_position = p.position;
        }
        if scrub_policy.player_abilities {
            let (invuln, may_fly, spec, flying, fly_speed) = cr.player_abilities;
            p.invulnerable = invuln;
            p.may_fly = may_fly;
            p.spectator = spec;
            p.flying = flying;
            p.flying_speed = fly_speed;
        }
        if scrub_policy.player_motion {
            p.velocity = Default::default();
            p.sprinting = cr.player_sprinting;
            p.local_crouching = cr.player_sneaking;
            p.fall_flying = cr.player_fall_flying;
            p.fire_ticks = cr.player_fire_ticks;
        }
        if scrub_policy.player_health {
            p.air = cr.player_air;
            p.ticks_frozen = cr.player_ticks_frozen;
            let _ = p.set_health(cr.player_health.max(0.0), false);
            let _ = p.internal_set_absorption(cr.player_absorption);
            p.health.hurt_animation_time = cr.player_hurt_time;
            p.health.hurt_dir = cr.player_hurt_dir;
        }
        if scrub_policy.player_hunger {
            p.health.food.food = cr.player_food;
        }
    }
    if scrub_policy.player_position {
        game.yaw = interp_p_yaw;
        game.pitch = interp_p_pitch;
        game.snap_player_model_rotation();
    }

    let t_mob_0 = std::time::Instant::now();
    apply_interpolated_mobile_entities(
        game,
        left_frame,
        right_frame,
        chosen_frame,
        left_mobs,
        right_mobs,
        prev_nb.as_ref(),
        next_nb.as_ref(),
        alpha,
        target_time,
        scrub_policy.entities_presence,
    );
    timings.mob_lerp_us = t_mob_0.elapsed().as_micros() as u64;
    timings.particles_us = apply_interpolated_static_and_fx(
        game,
        left_frame,
        right_frame,
        chosen_frame,
        left_particles,
        right_particles,
        alpha,
        target_time,
        scrub_policy.player_inventory,
        scrub_policy.player_motion,
    );
    LAST_APPLIED_PREVIEW_STATE.with(|c| c.set(Some((game.dim, target_bits, alpha))));
    timings
}

pub fn apply_mob_pose(live_mob: &mut super::super::Mob, pose: &InterpolatedMobPose) {
    live_mob.position.x = pose.pos[0];
    live_mob.position.y = pose.pos[1];
    live_mob.position.z = pose.pos[2];
    live_mob.previous.x = pose.pos[0];
    live_mob.previous.y = pose.pos[1];
    live_mob.previous.z = pose.pos[2];
    live_mob.velocity = Default::default();
    live_mob.extra.previous_velocity = Default::default();

    live_mob.yaw = pose.yaw;
    live_mob.previous_yaw = pose.yaw;

    live_mob.body_yaw = pose.body_yaw;
    live_mob.previous_body_yaw = pose.body_yaw;

    live_mob.head_yaw = pose.head_yaw;
    live_mob.previous_head_yaw = pose.head_yaw;

    live_mob.head_pitch = pose.head_pitch;
    live_mob.previous_head_pitch = pose.head_pitch;

    live_mob.limb_position = pose.limb_position;
    live_mob.limb_speed = pose.limb_speed;
    live_mob.previous_limb_speed = pose.limb_speed;

    live_mob.previous_swell = pose.prev_swell;
    live_mob.swell = pose.swell.round() as i32;

    live_mob.anim.attack_anim = pose.attack_anim;
    live_mob.anim.attack_anim_o = pose.attack_anim;

    live_mob.removed = false;
    live_mob.health = if pose.alive {
        pose.health.max(0.01)
    } else {
        0.0
    };
    live_mob.hurt_time = pose.hurt_time;
    live_mob.death_time = if pose.alive { 0 } else { pose.death_time };
    live_mob.invisible = pose.invisible;
    live_mob.glowing = pose.glowing;
    live_mob.fire_ticks = pose.fire_ticks;
    live_mob.extra.sheared = pose.sheared;
    live_mob.extra.color = pose.color;
    live_mob.extra.size = pose.size;
    if !matches!(
        live_mob.extra.profession,
        horizon_client::mobs::villager::ProfessionState::Registered { .. }
            | horizon_client::mobs::villager::ProfessionState::Unresolved(_)
    ) {
        live_mob.extra.profession =
            horizon_client::mobs::villager::ProfessionState::from_index(pose.profession);
    }
    live_mob.extra.villager_level = pose.villager_level;
    live_mob.extra.variant = pose.variant;
    live_mob.extra.variant2 = pose.variant2;
    live_mob.extra.variant3 = pose.variant3;
    live_mob.extra.age = pose.age;
    live_mob.extra.sitting = pose.sitting;
    live_mob.extra.sitting_pose = pose.sitting_pose;
    live_mob.extra.charged = pose.charged;
}

