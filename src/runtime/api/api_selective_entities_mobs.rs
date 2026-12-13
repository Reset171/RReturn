use super::super::{Game, Mob};
use super::api_eval::ApiExecutionPlan;
use super::api_nbt_conv::{api_tag_to_horizon, horizon_tag_to_api};
use super::api_selective_entities::{
    decide_generic, eval_entity_action, mk_entity_meta, EntityMeta, LiveEntitiesBackup,
    MergeChoice,
};
use super::snapshots::LevelSnapshot;
use horizon_client::{
    entity_nbt::{self, mob_from_nbt_with_random},
    fast_hash::FxHashMap,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    random::{EntityRandom, LegacyRandom},
};
use rreturn::api as rr_api;
use std::collections::{HashMap, HashSet};

fn make_mob_meta(
    m: &Mob,
    uuids: &HashMap<u32, [i32; 4]>,
    raws: &HashMap<u32, Tag>,
) -> EntityMeta {
    mk_entity_meta(
        m.id,
        uuids,
        raws,
        rr_api::EntityFamily::Mob,
        m.kind.id.clone(),
        [m.position.x, m.position.y, m.position.z],
        Some(m.health),
        m.custom_name.clone(),
        None,
    )
}

fn apply_mob_patch(dst: &mut Mob, patch: &rr_api::EntityPatch) {
    if let Some(pos) = patch.position {
        dst.position = Vec3::new(pos[0], pos[1], pos[2]);
        dst.previous = dst.position;
        dst.sync_position = true;
    }
    if let Some(vel) = patch.velocity {
        dst.velocity = Vec3::new(vel[0], vel[1], vel[2]);
        dst.needs_sync = true;
    }
    if let Some(hp) = patch.health {
        dst.health = hp;
    }
}

pub(super) fn api_apply_selective_mobs(
    game: &mut Game<'_>,
    dim_id: &str,
    snap: &LevelSnapshot,
    backup: &LiveEntitiesBackup,
    plan: &ApiExecutionPlan,
    is_scrub: bool,
    default_presence: bool,
    live_kept_ids: &mut HashSet<u32>,
) {
    let mut live_map: FxHashMap<u32, &Mob> = FxHashMap::default();
    for m in backup.mobs.iter() {
        live_map.insert(m.id, m);
    }
    let mut snap_map: FxHashMap<u32, &Mob> = FxHashMap::default();
    for m in snap.mobs.iter() {
        snap_map.insert(m.id, m);
    }
    let mut all_ids: Vec<u32> = live_map.keys().chain(snap_map.keys()).copied().collect();
    all_ids.sort_unstable();
    all_ids.dedup();
    let registry = Some(game.pack.assets.registry);
    let mob_types = game.res.mob_types();

    game.mobs.clear();
    for id in all_ids {
        let l = live_map.get(&id).copied();
        let s = snap_map.get(&id).copied();
        let lm = l.map(|m| make_mob_meta(m, &backup.persist_uuids, &backup.persist_raw));
        let sm = s.map(|m| make_mob_meta(m, &snap.persist_uuids, &snap.persist_raw));
        let ref_meta = lm.as_ref().or(sm.as_ref()).unwrap();
        let atts = backup.entity_attachments.get(&id);
        let act = eval_entity_action(plan, dim_id, ref_meta, atts);
        if let Some(rr_api::EntityAction::Callback(cb)) = act {
            let live_nbt = l.map(|m| {
                let u = backup.persist_uuids.get(&m.id).copied().unwrap_or([0; 4]);
                let t = entity_nbt::mob_to_nbt(m, u, backup.persist_raw.get(&m.id), registry, |_| None);
                horizon_tag_to_api(&t)
            });
            let snap_nbt = s.map(|m| {
                let u = snap.persist_uuids.get(&m.id).copied().unwrap_or([0; 4]);
                let t = entity_nbt::mob_to_nbt(m, u, snap.persist_raw.get(&m.id), registry, |_| None);
                horizon_tag_to_api(&t)
            });
            let res = cb(&rr_api::EntityEvalCtx {
                dim: dim_id,
                entity_id: id,
                uuid: ref_meta.uuid,
                family: rr_api::EntityFamily::Mob,
                entity_type: &ref_meta.entity_type,
                exists_live: l.is_some(),
                exists_in_snapshot: s.is_some(),
                live_pos: l.map(|m| [m.position.x, m.position.y, m.position.z]),
                snapshot_pos: s.map(|m| [m.position.x, m.position.y, m.position.z]),
                live_health: l.map(|m| m.health),
                snapshot_health: s.map(|m| m.health),
                custom_name: ref_meta.custom_name.as_deref(),
                tags: &ref_meta.tags,
                live_nbt: live_nbt.as_ref(),
                snapshot_nbt: snap_nbt.as_ref(),
                is_scrub,
            });
            match res {
                rr_api::EntityResolution::Default | rr_api::EntityResolution::RestoreSnapshot => {
                    if let Some(m) = s {
                        game.mobs.push(m.clone());
                    }
                }
                rr_api::EntityResolution::PreserveLive => {
                    if let Some(m) = l {
                        live_kept_ids.insert(id);
                        game.mobs.push(m.clone());
                    }
                }
                rr_api::EntityResolution::Remove => {}
                rr_api::EntityResolution::ApplyPatch(ref patch) => {
                    if let Some(ref api_nbt) = patch.replace_nbt {
                        let htag = api_tag_to_horizon(api_nbt);
                        let rand = l.or(s).map_or_else(
                            || EntityRandom::own(LegacyRandom::from_state(id as u64)),
                            |m| m.random.clone(),
                        );
                        if let Some(mut rebuilt) =
                            mob_from_nbt_with_random(&htag, mob_types, id, registry, rand)
                        {
                            rebuilt.id = id;
                            apply_mob_patch(&mut rebuilt, patch);
                            game.mobs.push(rebuilt);
                        }
                    } else if let Some(base) = s.or(l) {
                        let mut m = base.clone();
                        apply_mob_patch(&mut m, patch);
                        game.mobs.push(m);
                    }
                }
            }
            continue;
        }
        let l_eff = if matches!(act, Some(rr_api::EntityAction::RestoreMissingOnly)) {
            l.filter(|m| m.alive() && m.death_time == 0)
        } else {
            l
        };
        let (choice, is_live_choice) = decide_generic(
            plan,
            dim_id,
            id,
            l_eff,
            s,
            lm,
            sm,
            backup,
            default_presence,
            |dst, src, mask| {
                if mask.position {
                    dst.position = src.position;
                    dst.previous = src.previous;
                    dst.sync_position = !is_scrub;
                }
                if mask.velocity {
                    dst.velocity = src.velocity;
                    dst.needs_sync = true;
                }
                if mask.rotation {
                    dst.yaw = src.yaw;
                    dst.previous_yaw = src.previous_yaw;
                    dst.body_yaw = src.body_yaw;
                    dst.previous_body_yaw = src.previous_body_yaw;
                    dst.head_yaw = src.head_yaw;
                    dst.previous_head_yaw = src.previous_head_yaw;
                    dst.head_pitch = src.head_pitch;
                    dst.previous_head_pitch = src.previous_head_pitch;
                }
                if mask.health {
                    dst.health = src.health;
                    dst.hurt_time = src.hurt_time;
                    dst.death_time = src.death_time;
                }
                if mask.ai_and_brain {
                    dst.ai = src.ai.clone();
                    dst.no_ai = src.no_ai;
                }
                if mask.nbt_and_equipment {
                    dst.extra = src.extra.clone();
                    dst.custom_name = src.custom_name.clone();
                    dst.custom_name_text = src.custom_name_text.clone();
                    dst.persistent = src.persistent;
                }
            },
            apply_mob_patch,
        );
        if let MergeChoice::Keep(m) = choice {
            if is_live_choice {
                live_kept_ids.insert(id);
            }
            game.mobs.push(m);
        }
    }
}
