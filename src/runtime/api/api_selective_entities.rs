use super::super::{
    ExperienceOrb, FallingBlock, Game, ItemEntity,
    commands::OtherEntity,
    dragon::Crystal,
    fangs::Fangs,
    persist::PassengerSlot,
    potions::potion_cloud_to_nbt,
    Mob,
};
use super::api_eval::ApiExecutionPlan;
use super::api_nbt_conv::uuid_i32x4_to_u128;
use super::api_selective_entities_mobs::api_apply_selective_mobs;
use super::api_selective_entities_world::api_apply_selective_world_entities;
use super::snapshots::{
    BreathSnapshot, DragonSnapshot, LevelSnapshot, RocketSnapshot, TridentSnapshot,
};
use horizon_client::{
    entities::{ArmorStand, Cushion, ItemFrame, Painting},
    fast_hash::FxHashMap,
    join_seq::{JoinList, ResidentList},
    projectiles::Projectile,
};
use horizon_core::{geometry::Vec3, nbt::Tag};
use horizon_gameplay::{boats::Boat, minecarts::Minecart, tnt::PrimedTnt};
use horizon_mod_runtime::attachments::Attachments;
use rreturn::api as rr_api;
use std::collections::{HashMap, HashSet};

pub struct LiveEntitiesBackup {
    pub mobs: JoinList<Mob>,
    pub dropped: JoinList<ItemEntity>,
    pub orbs: JoinList<ExperienceOrb>,
    pub projectiles: JoinList<Projectile, false>,
    pub boats: JoinList<Boat, false>,
    pub carts: JoinList<Minecart, false>,
    pub tnts: JoinList<PrimedTnt>,
    pub falling: JoinList<Box<FallingBlock>, false>,
    pub paintings: JoinList<Painting>,
    pub item_frames: JoinList<ItemFrame>,
    pub armor_stands: JoinList<ArmorStand>,
    pub cushions: JoinList<Cushion>,
    pub crystals: JoinList<Crystal>,
    pub others: ResidentList<OtherEntity>,
    pub fangs: ResidentList<Fangs>,
    pub tridents: Vec<TridentSnapshot>,
    pub rockets: Vec<RocketSnapshot>,
    pub breath_clouds: Vec<BreathSnapshot>,
    pub dragon: Option<DragonSnapshot>,
    pub persist_uuids: HashMap<u32, [i32; 4]>,
    pub persist_raw: HashMap<u32, Tag>,
    pub persist_passenger_slots: HashMap<u32, Vec<PassengerSlot>>,
    pub entity_attachments: FxHashMap<u32, Attachments>,
}

impl LiveEntitiesBackup {
    pub fn capture(game: &Game<'_>) -> Self {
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
                    nbt: potion_cloud_to_nbt(c, uuid, raw),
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
        Self {
            mobs: game.mobs.clone(),
            dropped: game.dropped.clone(),
            orbs: game.orbs.clone(),
            projectiles: game.creatures.projectiles.clone(),
            boats: game.boats.clone(),
            carts: game.carts.clone(),
            tnts: game.tnts.clone(),
            falling: game.falling.clone(),
            paintings: game.paintings.clone(),
            item_frames: game.item_frames.clone(),
            armor_stands: game.armor_stands.clone(),
            cushions: game.cushions.clone(),
            crystals: game.crystals.clone(),
            others: game.others.clone(),
            fangs: game.fangs.list.clone(),
            tridents,
            rockets,
            breath_clouds,
            dragon: game.dragon.as_ref().map(DragonSnapshot::from_live),
            persist_uuids: game.persist.uuids.clone(),
            persist_raw: game.persist.raw.clone(),
            persist_passenger_slots: game.persist.passenger_slots.clone(),
            entity_attachments: game.entity_attachments.clone(),
        }
    }
}

#[derive(Clone)]
pub(super) struct EntityMeta {
    pub id: u32,
    pub uuid: Option<u128>,
    pub family: rr_api::EntityFamily,
    pub entity_type: String,
    pub pos: [f64; 3],
    pub health: Option<f32>,
    pub custom_name: Option<String>,
    pub item_id: Option<String>,
    pub tags: Vec<String>,
}

pub(super) fn extract_raw_tags(raw: Option<&Tag>) -> Vec<String> {
    let Some(Tag::List(items)) = raw.and_then(|t| t.get("Tags")) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|t| match t {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        })
        .collect()
}

pub(super) fn mk_entity_meta(
    id: u32,
    uuids: &HashMap<u32, [i32; 4]>,
    raws: &HashMap<u32, Tag>,
    family: rr_api::EntityFamily,
    entity_type: String,
    pos: [f64; 3],
    health: Option<f32>,
    custom_name: Option<String>,
    item_id: Option<String>,
) -> EntityMeta {
    EntityMeta {
        id,
        uuid: uuids.get(&id).copied().map(uuid_i32x4_to_u128),
        family,
        entity_type,
        pos,
        health,
        custom_name,
        item_id,
        tags: extract_raw_tags(raws.get(&id)),
    }
}

pub(super) fn entity_selector_matches(
    sel: &rr_api::EntitySelector,
    dim_id: &str,
    meta: &EntityMeta,
    atts: Option<&Attachments>,
) -> bool {
    if !sel.dim.matches(dim_id) {
        return false;
    }
    if sel.family != rr_api::EntityFamily::All && sel.family != meta.family {
        return false;
    }
    if let Some(ref reg) = sel.region
        && !reg.contains_point(dim_id, meta.pos)
    {
        return false;
    }
    if let Some(wanted) = sel.uuid
        && meta.uuid != Some(wanted)
    {
        return false;
    }
    if !sel.uuids.is_empty() && !meta.uuid.is_some_and(|u| sel.uuids.contains(&u)) {
        return false;
    }
    if !sel.entity_type.matches(&meta.entity_type) {
        return false;
    }
    if let Some(ref tag) = sel.scoreboard_tag
        && !meta.tags.iter().any(|t| t == tag)
    {
        return false;
    }
    if let Some(ref wanted_name) = sel.custom_name
        && meta.custom_name.as_deref() != Some(wanted_name.as_str())
    {
        return false;
    }
    if !matches!(sel.item_id, rr_api::IdMatcher::Any) {
        let Some(ref iid) = meta.item_id else {
            return false;
        };
        if !sel.item_id.matches(iid) {
            return false;
        }
    }
    if let Some((ref ns_m, ref name_m)) = sel.attachment {
        let Some(a) = atts else {
            return false;
        };
        let nbt = a.to_nbt();
        let matched = nbt.iter().any(|(ns, sub)| {
            let ns_s = ns.to_string_lossy();
            ns_m.matches(&ns_s)
                && matches!(sub, Tag::Compound(m) if m.keys().any(|k| name_m.matches(&k.to_string_lossy())))
        });
        if !matched {
            return false;
        }
    }
    true
}

pub(super) fn eval_entity_action<'a>(
    plan: &'a ApiExecutionPlan,
    dim_id: &str,
    meta: &EntityMeta,
    atts: Option<&Attachments>,
) -> Option<&'a rr_api::EntityAction> {
    for r in &plan.rules {
        for er in &r.entities {
            if entity_selector_matches(&er.selector, dim_id, meta, atts)
                && !matches!(er.action, rr_api::EntityAction::Default)
            {
                return Some(&er.action);
            }
        }
    }
    None
}

pub(super) enum MergeChoice<T> {
    Keep(T),
    Drop,
}

pub(super) fn decide_generic<T: Clone>(
    plan: &ApiExecutionPlan,
    dim_id: &str,
    id: u32,
    live: Option<&T>,
    snap: Option<&T>,
    live_meta: Option<EntityMeta>,
    snap_meta: Option<EntityMeta>,
    backup: &LiveEntitiesBackup,
    default_keep_snap: bool,
    apply_partial: impl Fn(&mut T, &T, rr_api::EntityFieldMask),
    apply_patch: impl Fn(&mut T, &rr_api::EntityPatch),
) -> (MergeChoice<T>, bool) {
    let Some(meta) = live_meta.as_ref().or(snap_meta.as_ref()) else {
        return (MergeChoice::Drop, false);
    };
    let atts = backup.entity_attachments.get(&id);
    let act = eval_entity_action(plan, dim_id, meta, atts);
    match act {
        None | Some(rr_api::EntityAction::Default) => {
            if default_keep_snap {
                match snap {
                    Some(s) => (MergeChoice::Keep(s.clone()), false),
                    None => (MergeChoice::Drop, false),
                }
            } else {
                match live {
                    Some(l) => (MergeChoice::Keep(l.clone()), true),
                    None => (MergeChoice::Drop, false),
                }
            }
        }
        Some(rr_api::EntityAction::RestoreFull) => match snap {
            Some(s) => (MergeChoice::Keep(s.clone()), false),
            None => (MergeChoice::Drop, false),
        },
        Some(rr_api::EntityAction::PreserveLive) => match live {
            Some(l) => (MergeChoice::Keep(l.clone()), true),
            None => (MergeChoice::Drop, false),
        },
        Some(rr_api::EntityAction::SkipDespawn) => match (snap, live) {
            (Some(s), _) => (MergeChoice::Keep(s.clone()), false),
            (None, Some(l)) => (MergeChoice::Keep(l.clone()), true),
            (None, None) => (MergeChoice::Drop, false),
        },
        Some(rr_api::EntityAction::RestoreMissingOnly) => match (live, snap) {
            (Some(l), _) => (MergeChoice::Keep(l.clone()), true),
            (None, Some(s)) => (MergeChoice::Keep(s.clone()), false),
            (None, None) => (MergeChoice::Drop, false),
        },
        Some(rr_api::EntityAction::RemoveBoth) => (MergeChoice::Drop, false),
        Some(rr_api::EntityAction::Partial(mask)) => match (live, snap) {
            (Some(l), Some(s)) => {
                let mut merged = l.clone();
                apply_partial(&mut merged, s, *mask);
                (MergeChoice::Keep(merged), true)
            }
            (Some(l), None) => (MergeChoice::Keep(l.clone()), mask.presence),
            (None, Some(s)) => {
                if mask.presence {
                    (MergeChoice::Keep(s.clone()), false)
                } else {
                    (MergeChoice::Drop, false)
                }
            }
            (None, None) => (MergeChoice::Drop, false),
        },
        Some(rr_api::EntityAction::Callback(cb)) => {
            let ctx = rr_api::EntityEvalCtx {
                dim: dim_id,
                entity_id: id,
                uuid: meta.uuid,
                family: meta.family,
                entity_type: &meta.entity_type,
                exists_live: live.is_some(),
                exists_in_snapshot: snap.is_some(),
                live_pos: live_meta.as_ref().map(|m| m.pos),
                snapshot_pos: snap_meta.as_ref().map(|m| m.pos),
                live_health: live_meta.as_ref().and_then(|m| m.health),
                snapshot_health: snap_meta.as_ref().and_then(|m| m.health),
                custom_name: meta.custom_name.as_deref(),
                tags: &meta.tags,
                live_nbt: None,
                snapshot_nbt: None,
                is_scrub: plan.is_scrub,
            };
            match cb(&ctx) {
                rr_api::EntityResolution::Default | rr_api::EntityResolution::RestoreSnapshot => {
                    match snap {
                        Some(s) => (MergeChoice::Keep(s.clone()), false),
                        None => (MergeChoice::Drop, false),
                    }
                }
                rr_api::EntityResolution::PreserveLive => match live {
                    Some(l) => (MergeChoice::Keep(l.clone()), true),
                    None => (MergeChoice::Drop, false),
                },
                rr_api::EntityResolution::Remove => (MergeChoice::Drop, false),
                rr_api::EntityResolution::ApplyPatch(ref patch) => {
                    if let Some(mut base) = snap.cloned().or_else(|| live.cloned()) {
                        apply_patch(&mut base, patch);
                        (MergeChoice::Keep(base), live.is_some() && snap.is_none())
                    } else {
                        (MergeChoice::Drop, false)
                    }
                }
            }
        }
    }
}

pub(super) fn merge_entity_slices<'a, T: Clone + 'a>(
    live_items: impl Iterator<Item = &'a T>,
    snap_items: impl Iterator<Item = &'a T>,
    push_out: &mut impl FnMut(T),
    id_of: impl Fn(&T) -> u32,
    plan: &ApiExecutionPlan,
    dim_id: &str,
    backup: &LiveEntitiesBackup,
    snap_level: &LevelSnapshot,
    default_keep_snap: bool,
    meta_of: impl Fn(&T, &HashMap<u32, [i32; 4]>, &HashMap<u32, Tag>) -> EntityMeta,
    apply_partial: impl Fn(&mut T, &T, rr_api::EntityFieldMask),
    apply_patch: impl Fn(&mut T, &rr_api::EntityPatch),
    live_kept_ids: &mut HashSet<u32>,
) {
    let mut live_map: FxHashMap<u32, &T> = FxHashMap::default();
    for item in live_items {
        live_map.insert(id_of(item), item);
    }
    let mut snap_map: FxHashMap<u32, &T> = FxHashMap::default();
    for item in snap_items {
        snap_map.insert(id_of(item), item);
    }
    let mut all_ids: Vec<u32> = live_map.keys().chain(snap_map.keys()).copied().collect();
    all_ids.sort_unstable();
    all_ids.dedup();

    for id in all_ids {
        let l = live_map.get(&id).copied();
        let s = snap_map.get(&id).copied();
        let lm = l.map(|v| meta_of(v, &backup.persist_uuids, &backup.persist_raw));
        let sm = s.map(|v| meta_of(v, &snap_level.persist_uuids, &snap_level.persist_raw));
        let (choice, is_live_choice) = decide_generic(
            plan,
            dim_id,
            id,
            l,
            s,
            lm,
            sm,
            backup,
            default_keep_snap,
            &apply_partial,
            &apply_patch,
        );
        if let MergeChoice::Keep(v) = choice {
            if is_live_choice {
                live_kept_ids.insert(id);
            }
            push_out(v);
        }
    }
}

pub(super) fn merge_join_list<T: Clone + horizon_client::join_seq::Joined + 'static, const S: bool>(
    target: &mut JoinList<T, S>,
    live_list: &JoinList<T, S>,
    snap_list: &JoinList<T, S>,
    id_of: impl Fn(&T) -> u32,
    plan: &ApiExecutionPlan,
    dim_id: &str,
    backup: &LiveEntitiesBackup,
    snap_level: &LevelSnapshot,
    default_keep_snap: bool,
    meta_of: impl Fn(&T, &HashMap<u32, [i32; 4]>, &HashMap<u32, Tag>) -> EntityMeta,
    apply_partial: impl Fn(&mut T, &T, rr_api::EntityFieldMask),
    apply_patch: impl Fn(&mut T, &rr_api::EntityPatch),
    live_kept_ids: &mut HashSet<u32>,
) {
    target.clear();
    merge_entity_slices(
        live_list.iter(),
        snap_list.iter(),
        &mut |v| {
            target.push(v);
        },
        id_of,
        plan,
        dim_id,
        backup,
        snap_level,
        default_keep_snap,
        meta_of,
        apply_partial,
        apply_patch,
        live_kept_ids,
    );
}

pub(super) fn patch_vec3_pair(pos: &mut Vec3, prev: &mut Vec3, vel: &mut Vec3, patch: &rr_api::EntityPatch) {
    if let Some(p) = patch.position {
        *pos = Vec3::new(p[0], p[1], p[2]);
        *prev = *pos;
    }
    if let Some(v) = patch.velocity {
        *vel = Vec3::new(v[0], v[1], v[2]);
    }
}

fn retain_and_preserve_persist(
    game: &mut Game<'_>,
    live_kept_ids: &HashSet<u32>,
    backup: &LiveEntitiesBackup,
) {
    for &id in live_kept_ids {
        if let Some(&u) = backup.persist_uuids.get(&id) {
            game.persist.uuids.insert(id, u);
        }
        if let Some(r) = backup.persist_raw.get(&id) {
            game.persist.raw.insert(id, r.clone());
        }
        if let Some(ps) = backup.persist_passenger_slots.get(&id) {
            game.persist.passenger_slots.insert(id, ps.clone());
        }
        if let Some(a) = backup.entity_attachments.get(&id) {
            game.entity_attachments.insert(id, a.clone());
        }
    }
}

pub fn api_apply_selective_entities(
    game: &mut Game<'_>,
    dim_id: &str,
    snap: &LevelSnapshot,
    backup: &LiveEntitiesBackup,
    plan: &ApiExecutionPlan,
    is_scrub: bool,
) -> bool {
    if !plan.has_entities {
        return false;
    }
    let mut live_kept_ids = HashSet::new();
    let default_presence = plan.ext_policy.core.entities_presence;
    api_apply_selective_mobs(
        game,
        dim_id,
        snap,
        backup,
        plan,
        is_scrub,
        default_presence,
        &mut live_kept_ids,
    );
    api_apply_selective_world_entities(
        game,
        dim_id,
        snap,
        backup,
        plan,
        default_presence,
        &mut live_kept_ids,
    );
    retain_and_preserve_persist(game, &live_kept_ids, backup);
    true
}
