use super::super::Game;
use super::scrub_spline::{spline_angle_f32, spline_lerp_f32, spline_lerp_f64};
use super::snapshots::{BreathSnapshot, DragonSnapshot};
use horizon_client::{
    block_entity_anim::{BlockEntityAnims, ChestLid},
    effects::PlayerEffects,
    entities::ArmorStand,
    fast_hash::FxHashMap,
    hud_overlays::Titles,
    item_activation::ItemActivation,
    screen_effects::ScreenEffects,
};
use horizon_core::geometry::Vec3;
use horizon_world::piston_shape::MovingPistonState;
use std::collections::HashSet;

#[derive(Clone)]
pub struct ClientVisualFxSnapshot {
    pub eye_height: f32,
    pub eye_height_old: f32,
    pub screen_fx: ScreenEffects,
    pub item_activation: ItemActivation,
    pub titles: Titles,
    pub effects: PlayerEffects,
    pub bolts: Vec<BoltVisualSnapshot>,
    pub pickups: Vec<PickupVisualSnapshot>,
}

impl Default for ClientVisualFxSnapshot {
    fn default() -> Self {
        Self {
            eye_height: 1.62,
            eye_height_old: 1.62,
            screen_fx: ScreenEffects::default(),
            item_activation: ItemActivation::default(),
            titles: Titles::default(),
            effects: PlayerEffects::default(),
            bolts: Vec::new(),
            pickups: Vec::new(),
        }
    }
}

fn effects_eq(a: &PlayerEffects, b: &PlayerEffects) -> bool {
    if a.list.is_empty() && b.list.is_empty() {
        return true;
    }
    a.tick_count == b.tick_count
        && a.changes == b.changes
        && a.list.len() == b.list.len()
        && a.list.iter().zip(b.list.iter()).all(|(x, y)| {
            x.id == y.id
                && x.duration == y.duration
                && x.amplifier == y.amplifier
                && x.ambient == y.ambient
                && x.visible == y.visible
        })
}

fn titles_eq(a: &Titles, b: &Titles) -> bool {
    if a.time == 0
        && b.time == 0
        && a.overlay_time == 0
        && b.overlay_time == 0
        && a.title.is_none()
        && b.title.is_none()
        && a.subtitle.is_none()
        && b.subtitle.is_none()
        && a.overlay.is_none()
        && b.overlay.is_none()
    {
        return true;
    }
    a.time == b.time
        && a.fade_in == b.fade_in
        && a.stay == b.stay
        && a.fade_out == b.fade_out
        && a.overlay_time == b.overlay_time
        && a.overlay_animated == b.overlay_animated
        && a.title.as_ref().map(|t| t.plain()) == b.title.as_ref().map(|t| t.plain())
        && a.subtitle.as_ref().map(|t| t.plain()) == b.subtitle.as_ref().map(|t| t.plain())
        && a.overlay.as_ref().map(|t| t.plain()) == b.overlay.as_ref().map(|t| t.plain())
}

pub fn visual_fx_eq(a: &ClientVisualFxSnapshot, b: &ClientVisualFxSnapshot) -> bool {
    a.eye_height.to_bits() == b.eye_height.to_bits()
        && a.eye_height_old.to_bits() == b.eye_height_old.to_bits()
        && a.screen_fx.vignette_brightness.to_bits() == b.screen_fx.vignette_brightness.to_bits()
        && a.screen_fx.portal.to_bits() == b.screen_fx.portal.to_bits()
        && a.screen_fx.o_portal.to_bits() == b.screen_fx.o_portal.to_bits()
        && a.screen_fx.nausea.to_bits() == b.screen_fx.nausea.to_bits()
        && a.screen_fx.o_nausea.to_bits() == b.screen_fx.o_nausea.to_bits()
        && a.screen_fx.spinning_time.to_bits() == b.screen_fx.spinning_time.to_bits()
        && a.screen_fx.spinning_speed.to_bits() == b.screen_fx.spinning_speed.to_bits()
        && a.item_activation.active().is_none()
        && b.item_activation.active().is_none()
        && titles_eq(&a.titles, &b.titles)
        && effects_eq(&a.effects, &b.effects)
        && a.bolts == b.bolts
        && a.pickups == b.pickups
}

pub fn capture_client_visual_fx(game: &Game<'_>) -> ClientVisualFxSnapshot {
    ClientVisualFxSnapshot {
        eye_height: game.view.eye_height,
        eye_height_old: game.view.eye_height_old,
        screen_fx: game.screen_fx.clone(),
        item_activation: game.item_activation.clone(),
        titles: game.titles.clone(),
        effects: game.potions.effects.clone(),
        bolts: game.rreturn_capture_bolts(),
        pickups: game.rreturn_capture_pickups(),
    }
}

pub fn restore_client_visual_fx_exact(
    game: &mut Game<'_>,
    fx: &ClientVisualFxSnapshot,
    restore_effects: bool,
) {
    game.view.eye_height = fx.eye_height;
    game.view.eye_height_old = fx.eye_height;
    game.screen_fx = fx.screen_fx.clone();
    game.item_activation = fx.item_activation.clone();
    game.titles = fx.titles.clone();
    if restore_effects {
        game.potions.effects = fx.effects.clone();
    }
    game.rreturn_restore_bolts_preview(&fx.bolts);
    game.rreturn_restore_pickups_exact(&fx.pickups);
}

pub fn apply_client_visual_fx_preview(
    game: &mut Game<'_>,
    left: &ClientVisualFxSnapshot,
    right: &ClientVisualFxSnapshot,
    alpha: f32,
    restore_motion: bool,
    restore_effects: bool,
) {
    let chosen = if alpha > 0.5 { right } else { left };
    if restore_motion {
        let eh = spline_lerp_f32(left.eye_height, right.eye_height, alpha);
        game.view.eye_height = eh;
        game.view.eye_height_old = eh;
        if let Some(p) = game.player.as_mut() {
            p.dimensions.eye_height = eh;
        }
    }
    let portal = spline_lerp_f32(left.screen_fx.portal, right.screen_fx.portal, alpha);
    let nausea = spline_lerp_f32(left.screen_fx.nausea, right.screen_fx.nausea, alpha);
    game.screen_fx = horizon_client::screen_effects::ScreenEffects {
        vignette_brightness: spline_lerp_f32(
            left.screen_fx.vignette_brightness,
            right.screen_fx.vignette_brightness,
            alpha,
        ),
        portal,
        o_portal: portal,
        nausea,
        o_nausea: nausea,
        spinning_time: spline_lerp_f32(
            left.screen_fx.spinning_time,
            right.screen_fx.spinning_time,
            alpha,
        ),
        spinning_speed: spline_lerp_f32(
            left.screen_fx.spinning_speed,
            right.screen_fx.spinning_speed,
            alpha,
        ),
    };
    game.item_activation = left.item_activation.clone();
    game.titles = left.titles.clone();
    if restore_effects {
        game.potions.effects = chosen.effects.clone();
    }
    game.rreturn_restore_bolts_preview(&chosen.bolts);
    game.rreturn_apply_pickups_preview(&left.pickups, &right.pickups, alpha);
}

pub fn apply_interpolated_moving_pistons(
    game: &mut Game<'_>,
    left: &[([i32; 3], MovingPistonState)],
    right: &[([i32; 3], MovingPistonState)],
    alpha: f32,
) {
    if left.is_empty() && right.is_empty() {
        game.world.moving_pistons.clear();
        return;
    }
    let mut right_map: FxHashMap<[i32; 3], MovingPistonState> = FxHashMap::default();
    for &(pos, st) in right {
        right_map.insert(pos, st);
    }
    let mut out = Vec::with_capacity(left.len().max(right.len()));
    let mut seen = HashSet::with_capacity(left.len());
    for &(pos, lst) in left {
        seen.insert(pos);
        if let Some(&rst) = right_map.get(&pos) {
            let mut blended = lst;
            blended.previous_progress = lst.progress;
            blended.progress = rst.progress;
            out.push((pos, blended));
        } else if alpha <= 0.5 {
            out.push((pos, lst));
        }
    }
    if alpha > 0.5 {
        for &(pos, rst) in right {
            if !seen.contains(&pos) {
                out.push((pos, rst));
            }
        }
    }
    game.world.moving_pistons = out;
}

pub fn apply_interpolated_be_anims(
    game: &mut Game<'_>,
    left: &BlockEntityAnims,
    right: &BlockEntityAnims,
    alpha: f32,
) {
    let mut be_anims = left.clone();
    for (&pos, right_lid) in &right.chests {
        let entry = be_anims.chests.entry(pos).or_insert(ChestLid::default());
        entry.o_openness = entry.openness;
        entry.openness = right_lid.openness;
        entry.should_be_open = right_lid.should_be_open;
    }
    for (&pos, right_shulker) in &right.shulkers {
        if let Some(left_shulker) = be_anims.shulkers.get_mut(&pos) {
            left_shulker.progress_old = left_shulker.progress;
            left_shulker.progress = right_shulker.progress;
            left_shulker.status = right_shulker.status;
        }
    }
    for (&pos, right_book) in &right.books {
        if let Some(left_book) = be_anims.books.get_mut(&pos) {
            left_book.o_open = left_book.open;
            left_book.open = right_book.open;
            left_book.o_flip = left_book.flip;
            left_book.flip = right_book.flip;
            left_book.o_rot = left_book.rot;
            left_book.rot = right_book.rot;
        }
    }
    for (&pos, right_bell) in &right.bells {
        if let Some(left_bell) = be_anims.bells.get_mut(&pos) {
            left_bell.ticks =
                spline_lerp_f32(left_bell.ticks as f32, right_bell.ticks as f32, alpha).round()
                    as i32;
            left_bell.shaking = if alpha > 0.5 {
                right_bell.shaking
            } else {
                left_bell.shaking
            };
        }
    }
    for (&pos, right_conduit) in &right.conduits {
        if let Some(left_conduit) = be_anims.conduits.get_mut(&pos) {
            left_conduit.active_rotation = spline_lerp_f32(
                left_conduit.active_rotation,
                right_conduit.active_rotation,
                alpha,
            );
            left_conduit.tick_count = spline_lerp_f32(
                left_conduit.tick_count as f32,
                right_conduit.tick_count as f32,
                alpha,
            )
            .round() as i32;
        }
    }
    for (&pos, right_skull) in &right.skulls {
        if let Some(left_skull) = be_anims.skulls.get_mut(&pos) {
            left_skull.tick_count = spline_lerp_f32(
                left_skull.tick_count as f32,
                right_skull.tick_count as f32,
                alpha,
            )
            .round() as i32;
        }
    }
    for (&pos, right_gw) in &right.gateways {
        if let Some(left_gw) = be_anims.gateways.get_mut(&pos) {
            left_gw.age =
                spline_lerp_f64(left_gw.age as f64, right_gw.age as f64, f64::from(alpha)).round()
                    as i64;
        }
    }
    let preserved_kinds = std::mem::take(&mut game.be_anims.kinds);
    let preserved_present = std::mem::take(&mut game.be_anims.present);
    let preserved_present_rev = game.be_anims.present_revision;
    let preserved_gw_srv = std::mem::take(&mut game.be_anims.gateway_servers);
    let preserved_cond_srv = std::mem::take(&mut game.be_anims.conduit_servers);
    game.be_anims = be_anims;
    game.be_anims.kinds = preserved_kinds;
    game.be_anims.present = preserved_present;
    game.be_anims.present_revision = preserved_present_rev;
    game.be_anims.gateway_servers = preserved_gw_srv;
    game.be_anims.conduit_servers = preserved_cond_srv;
}

pub fn apply_interpolated_armor_stands(
    game: &mut Game<'_>,
    left: &[ArmorStand],
    right: &[ArmorStand],
    alpha: f32,
) {
    let a64 = f64::from(alpha);
    game.armor_stands.clear();
    let mut right_stands: FxHashMap<u32, &ArmorStand> = FxHashMap::default();
    for rs in right {
        right_stands.insert(rs.id, rs);
    }
    let mut seen = HashSet::with_capacity(left.len());
    for ls in left {
        seen.insert(ls.id);
        if let Some(rs) = right_stands.get(&ls.id) {
            let mut s = if alpha > 0.5 { (*rs).clone() } else { ls.clone() };
            s.position = Vec3::new(
                spline_lerp_f64(ls.position.x, rs.position.x, a64),
                spline_lerp_f64(ls.position.y, rs.position.y, a64),
                spline_lerp_f64(ls.position.z, rs.position.z, a64),
            );
            s.previous = s.position;
            s.yaw = spline_angle_f32(ls.yaw, ls.yaw, rs.yaw, rs.yaw, alpha);
            s.previous_yaw = s.yaw;
            for part in 0..6 {
                for axis in 0..3 {
                    s.pose[part][axis] = spline_angle_f32(
                        ls.pose[part][axis],
                        ls.pose[part][axis],
                        rs.pose[part][axis],
                        rs.pose[part][axis],
                        alpha,
                    );
                }
            }
            game.armor_stands.push(s);
        } else if alpha <= 0.5 {
            let mut s = ls.clone();
            s.previous = s.position;
            s.previous_yaw = s.yaw;
            game.armor_stands.push(s);
        }
    }
    if alpha > 0.5 {
        for rs in right {
            if !seen.contains(&rs.id) {
                let mut s = rs.clone();
                s.previous = s.position;
                s.previous_yaw = s.yaw;
                game.armor_stands.push(s);
            }
        }
    }
}

pub fn apply_interpolated_dragon_preview(
    game: &mut Game<'_>,
    left: Option<&DragonSnapshot>,
    right: Option<&DragonSnapshot>,
    alpha: f32,
) {
    let a64 = f64::from(alpha);
    match (left, right) {
        (Some(ls), Some(rs)) if ls.id == rs.id => {
            if let (Some(ld), Some(rd)) =
                (ls.to_live(game.level.seed), rs.to_live(game.level.seed))
            {
                let (ld_pos, ld_yaw, ld_flap) = (ld.position, ld.yaw, ld.flap);
                let (rd_pos, rd_yaw, rd_flap) = (rd.position, rd.yaw, rd.flap);
                let mut d = if alpha > 0.5 { rd } else { ld };
                d.position = Vec3::new(
                    spline_lerp_f64(ld_pos.x, rd_pos.x, a64),
                    spline_lerp_f64(ld_pos.y, rd_pos.y, a64),
                    spline_lerp_f64(ld_pos.z, rd_pos.z, a64),
                );
                d.previous = d.position;
                d.yaw = spline_angle_f32(ld_yaw, ld_yaw, rd_yaw, rd_yaw, alpha);
                d.previous_yaw = d.yaw;
                let flap = spline_lerp_f32(ld_flap, rd_flap, alpha);
                d.flap = flap;
                d.old_flap = flap;
                game.dragon.replace(d);
            }
        }
        (Some(ls), _) if alpha <= 0.5 => {
            if let Some(d) = ls.to_live(game.level.seed) {
                game.dragon.replace(d);
            }
        }
        (_, Some(rs)) if alpha > 0.5 => {
            if let Some(d) = rs.to_live(game.level.seed) {
                game.dragon.replace(d);
            }
        }
        _ => {
            game.dragon.discard();
        }
    }
}

pub fn apply_interpolated_breath_and_fangs(
    game: &mut Game<'_>,
    left_breath: &[BreathSnapshot],
    right_breath: &[BreathSnapshot],
    left_fangs: &[super::super::fangs::Fangs],
    right_fangs: &[super::super::fangs::Fangs],
    alpha: f32,
) {
    let a64 = f64::from(alpha);
    let mut right_clouds: FxHashMap<u32, &BreathSnapshot> = FxHashMap::default();
    for rb in right_breath {
        right_clouds.insert(rb.id, rb);
    }
    game.breath_clouds.clear();
    let mut seen_clouds = HashSet::with_capacity(left_breath.len());
    for lb in left_breath {
        seen_clouds.insert(lb.id);
        let chosen = if alpha > 0.5 {
            right_clouds.get(&lb.id).copied().unwrap_or(lb)
        } else {
            lb
        };
        let (at, radius) = if let Some(rb) = right_clouds.get(&lb.id) {
            (
                [
                    spline_lerp_f64(lb.at[0], rb.at[0], a64),
                    spline_lerp_f64(lb.at[1], rb.at[1], a64),
                    spline_lerp_f64(lb.at[2], rb.at[2], a64),
                ],
                spline_lerp_f32(lb.radius, rb.radius, alpha),
            )
        } else if alpha <= 0.5 {
            (lb.at, lb.radius)
        } else {
            continue;
        };
        if let Some((_, mut cloud)) = super::super::potions::potion_cloud_from_nbt(&chosen.nbt) {
            cloud.id = chosen.id;
            cloud.at = at;
            cloud.radius = radius;
            cloud.motion = chosen.motion;
            cloud.from_dragon = chosen.from_dragon;
            cloud.victims = chosen.victims.clone();
            game.breath_clouds.push(cloud);
        } else if chosen.from_dragon || chosen.potion_none {
            game.breath_clouds.push(super::super::dragon::Breath {
                attachment_lifetime: Default::default(),
                join: Default::default(),
                id: chosen.id,
                at,
                motion: chosen.motion,
                radius,
                age: chosen.age,
                duration: chosen.duration,
                from_dragon: chosen.from_dragon,
                victims: chosen.victims.clone(),
                potion: None,
            });
        }
    }
    if alpha > 0.5 {
        for rb in right_breath {
            if seen_clouds.contains(&rb.id) {
                continue;
            }
            if let Some((_, mut cloud)) = super::super::potions::potion_cloud_from_nbt(&rb.nbt) {
                cloud.id = rb.id;
                cloud.motion = rb.motion;
                cloud.from_dragon = rb.from_dragon;
                cloud.victims = rb.victims.clone();
                game.breath_clouds.push(cloud);
            } else if rb.from_dragon || rb.potion_none {
                game.breath_clouds.push(super::super::dragon::Breath {
                    attachment_lifetime: Default::default(),
                    join: Default::default(),
                    id: rb.id,
                    at: rb.at,
                    motion: rb.motion,
                    radius: rb.radius,
                    age: rb.age,
                    duration: rb.duration,
                    from_dragon: rb.from_dragon,
                    victims: rb.victims.clone(),
                    potion: None,
                });
            }
        }
    }

    let mut right_f: FxHashMap<u32, &super::super::fangs::Fangs> = FxHashMap::default();
    for rf in right_fangs {
        right_f.insert(rf.id, rf);
    }
    game.fangs.list.clear();
    let mut seen_f = HashSet::with_capacity(left_fangs.len());
    for lf in left_fangs {
        seen_f.insert(lf.id);
        if let Some(rf) = right_f.get(&lf.id) {
            let mut f = if alpha > 0.5 { (*rf).clone() } else { lf.clone() };
            f.life = spline_lerp_f32(lf.life as f32, rf.life as f32, alpha).round() as i32;
            f.warmup = spline_lerp_f32(lf.warmup as f32, rf.warmup as f32, alpha).round() as i32;
            game.fangs.list.push(f);
        } else if alpha <= 0.5 {
            game.fangs.list.push(lf.clone());
        }
    }
    if alpha > 0.5 {
        for rf in right_fangs {
            if !seen_f.contains(&rf.id) {
                game.fangs.list.push(rf.clone());
            }
        }
    }
}
