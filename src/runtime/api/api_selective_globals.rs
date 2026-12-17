use super::super::Game;
use super::snapshots::{Scheduled, capture_timer_queue, restore_timer_queue};
use super::api_eval::ApiExecutionPlan;
use super::api_nbt_conv::{api_tag_to_horizon_compound, horizon_compound_to_api};
use super::capture::restore_stopwatches_elapsed;
use horizon_client::{
    bossbar::BossBars,
    command_storage::CommandStorage,
    gamerules::GameRules,
    scoreboard::Scoreboard,
    stopwatches::Stopwatches,
};
use horizon_core::nbt::{Compound, JavaString, Tag};
use horizon_mod_runtime::attachments::Attachments;
use rreturn::api as rr_api;
use std::collections::BTreeMap;
use std::path::Path;

pub fn api_apply_selective_gamerules(
    live: &mut GameRules,
    snap: &GameRules,
    plan: &ApiExecutionPlan,
) {
    if !plan.ext_policy.core.server_game_rules && !plan.has_globals {
        return;
    }
    let prev = live.clone();
    if plan.ext_policy.core.server_game_rules {
        *live = snap.clone();
    }
    if !plan.has_globals {
        return;
    }
    let available: Vec<String> = prev.available_rules().map(|r| r.name.clone()).collect();
    for name in available {
        let short = name.strip_prefix("minecraft:").unwrap_or(&name);
        let action = plan.eval_global(|t| {
            matches!(t, rr_api::GlobalTarget::GameRule(m) if m.matches(&name) || m.matches(short))
        });
        match action {
            rr_api::GlobalAction::PreserveLive => {
                if let Some(v) = prev.get(&name) {
                    let _ = live.set(&name, v);
                }
            }
            rr_api::GlobalAction::RestoreSnapshot => {
                if let Some(v) = snap.get(&name) {
                    let _ = live.set(&name, v);
                }
            }
            rr_api::GlobalAction::Default | rr_api::GlobalAction::Remove => {}
        }
    }
}

pub fn api_apply_selective_bossbars(
    game: &mut Game<'_>,
    snap_bossbars: &Tag,
    need_disk_restore: bool,
    plan: &ApiExecutionPlan,
) {
    if !plan.ext_policy.core.server_bossbars && !plan.has_globals {
        return;
    }
    let prev_packed = game.bosses.bars.pack();
    if plan.ext_policy.core.server_bossbars {
        if need_disk_restore {
            game.load_bossbars();
        } else {
            game.bosses.loaded = true;
        }
        if !need_disk_restore
            && matches!(snap_bossbars, Tag::Compound(m) if m.is_empty())
            && game.ui.registries.bossbars.is_empty()
        {
            game.bosses.bars = Default::default();
        } else {
            game.bosses.bars = BossBars::unpack(snap_bossbars);
        }
    }
    if plan.has_globals {
        let mut out_map = match game.bosses.bars.pack() {
            Tag::Compound(m) => m,
            _ => Compound::new(),
        };
        let prev_map = match prev_packed {
            Tag::Compound(m) => m,
            _ => Compound::new(),
        };
        let snap_map = match snap_bossbars {
            Tag::Compound(m) => m.clone(),
            _ => Compound::new(),
        };
        let mut all_ids: Vec<String> = out_map
            .keys()
            .chain(prev_map.keys())
            .chain(snap_map.keys())
            .map(|k| k.to_string_lossy())
            .collect();
        all_ids.sort();
        all_ids.dedup();
        for id in all_ids {
            let act = plan.eval_global(|t| {
                matches!(t, rr_api::GlobalTarget::BossBar(m) if m.matches(&id))
            });
            let jid = JavaString::from(id.as_str());
            match act {
                rr_api::GlobalAction::PreserveLive => {
                    if let Some(v) = prev_map.get(&jid) {
                        out_map.insert(jid, v.clone());
                    } else {
                        out_map.remove(&jid);
                    }
                }
                rr_api::GlobalAction::RestoreSnapshot => {
                    if let Some(v) = snap_map.get(&jid) {
                        out_map.insert(jid, v.clone());
                    } else {
                        out_map.remove(&jid);
                    }
                }
                rr_api::GlobalAction::Remove => {
                    out_map.remove(&jid);
                }
                rr_api::GlobalAction::Default => {}
            }
        }
        game.bosses.bars = BossBars::unpack(&Tag::Compound(out_map));
    }
    game.ui.registries.bossbars = game.bosses.bars.ids();
}

pub fn api_apply_selective_command_storage(
    live: &mut CommandStorage,
    snap_storage: &CommandStorage,
    plan: &ApiExecutionPlan,
) {
    let prev = live.clone();
    if plan.ext_policy.command_storage {
        *live = snap_storage.clone();
    }
    if !plan.has_globals {
        return;
    }
    let mut keys: Vec<String> = prev.keys();
    keys.extend(snap_storage.keys());
    keys.sort();
    keys.dedup();
    for id in keys {
        let act = plan.eval_global(|t| {
            matches!(t, rr_api::GlobalTarget::CommandStorage(m) if m.matches(&id))
        });
        match act {
            rr_api::GlobalAction::PreserveLive => live.set(&id, prev.get(&id)),
            rr_api::GlobalAction::RestoreSnapshot => live.set(&id, snap_storage.get(&id)),
            rr_api::GlobalAction::Remove => live.set(&id, Tag::Compound(Compound::new())),
            rr_api::GlobalAction::Default => {}
        }
    }
}

pub fn api_apply_selective_stopwatches(
    world_root: &Path,
    live: &mut Stopwatches,
    snap_elapsed: Option<&BTreeMap<String, i64>>,
    cp_slot_dir: Option<&Path>,
    plan: &ApiExecutionPlan,
) {
    let prev = live.clone();
    let snap_sw = if let Some(elapsed) = snap_elapsed {
        if elapsed.is_empty() {
            Stopwatches::default()
        } else {
            restore_stopwatches_elapsed(world_root, elapsed)
        }
    } else if let Some(dir) = cp_slot_dir {
        Stopwatches::load(dir)
    } else {
        prev.clone()
    };

    if plan.ext_policy.stopwatches {
        *live = snap_sw.clone();
    }
    if !plan.has_globals {
        return;
    }
    let mut ids = prev.ids();
    ids.extend(snap_sw.ids());
    ids.sort();
    ids.dedup();

    let mut merged: BTreeMap<String, i64> = BTreeMap::new();
    for id in ids {
        let act = plan.eval_global(|t| {
            matches!(t, rr_api::GlobalTarget::Stopwatch(m) if m.matches(&id))
        });
        let source = match act {
            rr_api::GlobalAction::PreserveLive => Some(&prev),
            rr_api::GlobalAction::RestoreSnapshot => Some(&snap_sw),
            rr_api::GlobalAction::Remove => None,
            rr_api::GlobalAction::Default => {
                if plan.ext_policy.stopwatches {
                    Some(&snap_sw)
                } else {
                    Some(&prev)
                }
            }
        };
        if let Some(src) = source
            && let Some(secs) = src.elapsed_seconds(&id)
        {
            merged.insert(id, (secs * 1000.0).round() as i64);
        }
    }
    *live = restore_stopwatches_elapsed(world_root, &merged);
}

pub fn api_apply_selective_scoreboard(
    live: &mut Scoreboard,
    snap: &Scoreboard,
    plan: &ApiExecutionPlan,
) {
    let prev = live.clone();
    if plan.ext_policy.core.world_scoreboard {
        *live = snap.clone();
    }
    if !plan.has_globals {
        return;
    }
    let prev_tag = prev.pack();
    let snap_tag = snap.pack();
    let out_tag = live.pack();

    let extract_objs = |tag: &Tag| -> BTreeMap<String, Tag> {
        let mut m = BTreeMap::new();
        if let Some(Tag::List(list)) = tag.get("Objectives") {
            for item in list {
                if let Some(Tag::String(n)) = item.get("Name") {
                    m.insert(n.to_string_lossy(), item.clone());
                }
            }
        }
        m
    };
    let prev_objs = extract_objs(&prev_tag);
    let snap_objs = extract_objs(&snap_tag);
    let mut obj_names: Vec<String> = prev_objs
        .keys()
        .chain(snap_objs.keys())
        .cloned()
        .collect();
    obj_names.sort();
    obj_names.dedup();

    let mut has_obj_override = false;
    let mut obj_modes: BTreeMap<String, rr_api::GlobalAction> = BTreeMap::new();
    for name in &obj_names {
        let act = plan.eval_global(|t| {
            matches!(t, rr_api::GlobalTarget::ScoreboardObjective(m) if m.matches(name))
        });
        if act != rr_api::GlobalAction::Default {
            has_obj_override = true;
            obj_modes.insert(name.clone(), act);
        }
    }
    if !has_obj_override {
        return;
    }

    let pick_source = |obj_name: &str| -> Option<&Tag> {
        match obj_modes.get(obj_name).copied().unwrap_or(rr_api::GlobalAction::Default) {
            rr_api::GlobalAction::PreserveLive => Some(&prev_tag),
            rr_api::GlobalAction::RestoreSnapshot => Some(&snap_tag),
            rr_api::GlobalAction::Remove => None,
            rr_api::GlobalAction::Default => Some(&out_tag),
        }
    };

    let mut final_objs = Vec::new();
    for name in &obj_names {
        let map_opt = match obj_modes.get(name).copied().unwrap_or(rr_api::GlobalAction::Default) {
            rr_api::GlobalAction::PreserveLive => prev_objs.get(name),
            rr_api::GlobalAction::RestoreSnapshot => snap_objs.get(name),
            rr_api::GlobalAction::Remove => None,
            rr_api::GlobalAction::Default => {
                if plan.ext_policy.core.world_scoreboard {
                    snap_objs.get(name)
                } else {
                    prev_objs.get(name)
                }
            }
        };
        if let Some(o) = map_opt {
            final_objs.push(o.clone());
        }
    }

    let collect_scores_for = |source: &Tag, obj: &str, out: &mut Vec<Tag>| {
        if let Some(Tag::List(list)) = source.get("PlayerScores") {
            for s in list {
                if matches!(s.get("Objective"), Some(Tag::String(n)) if n.to_string_lossy() == obj)
                {
                    out.push(s.clone());
                }
            }
        }
    };
    let mut final_scores = Vec::new();
    for name in &obj_names {
        if let Some(src) = pick_source(name) {
            collect_scores_for(src, name, &mut final_scores);
        }
    }

    let mut packed = match out_tag {
        Tag::Compound(c) => c,
        _ => Compound::new(),
    };
    packed.insert(JavaString::from("Objectives"), Tag::List(final_objs));
    packed.insert(JavaString::from("PlayerScores"), Tag::List(final_scores));
    *live = Scoreboard::unpack(&Tag::Compound(packed));
}

pub fn api_merge_attachments(
    live: &Attachments,
    snap: &Attachments,
    holder_kind: rr_api::AttachmentHolderKind,
    dim_id: &str,
    block_pos: Option<[i32; 3]>,
    chunk: Option<[i32; 2]>,
    entity_uuid: Option<u128>,
    allow_default_restore: bool,
    plan: &ApiExecutionPlan,
) -> Attachments {
    if !plan.has_attachments {
        return if allow_default_restore {
            snap.clone()
        } else {
            live.clone()
        };
    }

    let live_nbt = live.to_nbt();
    let snap_nbt = snap.to_nbt();
    let mut base = if allow_default_restore {
        snap.clone()
    } else {
        live.clone()
    };

    let mut namespaces: Vec<String> = live_nbt
        .keys()
        .chain(snap_nbt.keys())
        .map(|k| k.to_string_lossy())
        .collect();
    namespaces.sort();
    namespaces.dedup();

    let mut patch_map = Compound::new();
    let mut remove_keys: Vec<(JavaString, JavaString)> = Vec::new();
    let mut any_custom = false;

    for ns in namespaces {
        let jns = JavaString::from(ns.as_str());
        let live_names = match live_nbt.get(&jns) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        let snap_names = match snap_nbt.get(&jns) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        let mut names: Vec<String> = Vec::new();
        if let Some(ln) = live_names {
            names.extend(ln.keys().map(|k| k.to_string_lossy()));
        }
        if let Some(sn) = snap_names {
            names.extend(sn.keys().map(|k| k.to_string_lossy()));
        }
        names.sort();
        names.dedup();
        for name in names {
            let jname = JavaString::from(name.as_str());
            let live_entry = live_names.and_then(|m| m.get(&jname));
            let snap_entry = snap_names.and_then(|m| m.get(&jname));
            let live_api = live_entry.and_then(|t| match t {
                Tag::Compound(c) => Some(horizon_compound_to_api(c)),
                _ => None,
            });
            let snap_api = snap_entry.and_then(|t| match t {
                Tag::Compound(c) => Some(horizon_compound_to_api(c)),
                _ => None,
            });
            let res = plan.eval_attachment(
                holder_kind,
                dim_id,
                &ns,
                &name,
                block_pos,
                chunk,
                entity_uuid,
                live_api.as_ref(),
                snap_api.as_ref(),
            );
            match res {
                rr_api::AttachmentResolution::Default => {}
                rr_api::AttachmentResolution::RestoreSnapshot => {
                    any_custom = true;
                    if let Some(v) = snap_entry {
                        patch_map
                            .entry(jns.clone())
                            .or_insert_with(|| Tag::Compound(Compound::new()));
                        if let Some(Tag::Compound(c)) = patch_map.get_mut(&jns) {
                            c.insert(jname, v.clone());
                        }
                    } else {
                        remove_keys.push((jns.clone(), jname));
                    }
                }
                rr_api::AttachmentResolution::PreserveLive => {
                    any_custom = true;
                    if let Some(v) = live_entry {
                        patch_map
                            .entry(jns.clone())
                            .or_insert_with(|| Tag::Compound(Compound::new()));
                        if let Some(Tag::Compound(c)) = patch_map.get_mut(&jns) {
                            c.insert(jname, v.clone());
                        }
                    } else {
                        remove_keys.push((jns.clone(), jname));
                    }
                }
                rr_api::AttachmentResolution::Clear => {
                    any_custom = true;
                    remove_keys.push((jns.clone(), jname));
                }
                rr_api::AttachmentResolution::Replace(api_tag) => {
                    any_custom = true;
                    if let Some(c) = api_tag_to_horizon_compound(&api_tag) {
                        patch_map
                            .entry(jns.clone())
                            .or_insert_with(|| Tag::Compound(Compound::new()));
                        if let Some(Tag::Compound(dst)) = patch_map.get_mut(&jns) {
                            dst.insert(jname, Tag::Compound(c));
                        }
                    }
                }
            }
        }
    }

    if !any_custom {
        return base;
    }
    if !remove_keys.is_empty() {
        let mut raw = base.to_nbt();
        for (jns, jname) in &remove_keys {
            if let Some(Tag::Compound(c)) = raw.get_mut(jns) {
                c.remove(jname);
            }
        }
        base = Attachments::from_nbt(raw);
    }
    if !patch_map.is_empty() {
        base.read_saved_over(patch_map);
    }
    base
}

pub fn api_apply_selective_scheduled(
    live: &mut super::super::functions::TimerQueue,
    snap_sched: &[Scheduled],
    plan: &ApiExecutionPlan,
) -> bool {
    if !plan.ext_policy.scheduled_functions && !plan.has_globals {
        return false;
    }
    if !plan.has_globals {
        if !live.is_empty() || !snap_sched.is_empty() {
            restore_timer_queue(live, snap_sched);
            return true;
        }
        return false;
    }
    let prev = capture_timer_queue(live);
    let mut ids: Vec<String> = prev
        .iter()
        .chain(snap_sched.iter())
        .map(|s| s.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    let mut keep_snap = std::collections::BTreeSet::new();
    let mut keep_live = std::collections::BTreeSet::new();
    for id in ids {
        let act = plan.eval_global(|t| {
            matches!(t, rr_api::GlobalTarget::ScheduledFunction(m) if m.matches(&id))
        });
        match act {
            rr_api::GlobalAction::PreserveLive => {
                keep_live.insert(id);
            }
            rr_api::GlobalAction::RestoreSnapshot => {
                keep_snap.insert(id);
            }
            rr_api::GlobalAction::Remove => {}
            rr_api::GlobalAction::Default => {
                if plan.ext_policy.scheduled_functions {
                    keep_snap.insert(id);
                } else {
                    keep_live.insert(id);
                }
            }
        }
    }
    let mut out = Vec::new();
    for item in snap_sched {
        if keep_snap.contains(&item.id) {
            out.push(item.clone());
        }
    }
    for item in &prev {
        if keep_live.contains(&item.id) {
            out.push(item.clone());
        }
    }
    restore_timer_queue(live, &out);
    true
}
