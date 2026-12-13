use super::super::{dragon::Breath, potions::potion_cloud_from_nbt, Game};
use super::api_eval::ApiExecutionPlan;
use super::api_selective_entities::{
    decide_generic, merge_entity_slices, merge_join_list, mk_entity_meta, patch_vec3_pair,
    LiveEntitiesBackup, MergeChoice,
};
use super::snapshots::{DragonSnapshot, LevelSnapshot};
use horizon_client::entity_nbt;
use horizon_core::geometry::Vec3;
use horizon_gameplay::{fireworks::Rocket, trident::ThrownTrident};
use rreturn::api as rr_api;
use std::collections::HashSet;

pub(super) fn api_apply_selective_world_entities(
    game: &mut Game<'_>,
    dim_id: &str,
    snap: &LevelSnapshot,
    backup: &LiveEntitiesBackup,
    plan: &ApiExecutionPlan,
    default_presence: bool,
    live_kept_ids: &mut HashSet<u32>,
) {
    let facts = game.res.facts();

    merge_join_list(
        &mut game.dropped,
        &backup.dropped,
        &snap.dropped,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence && plan.ext_policy.core.dropped_items,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::DroppedItem,
                "minecraft:item".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                Some(e.health as f32),
                None,
                Some(e.stack.item.to_string()),
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.rotation = src.rotation; }
            if mask.health { dst.health = src.health; }
            if mask.nbt_and_equipment { dst.stack = src.stack.clone(); }
        },
        |dst, patch| {
            patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch);
            if let Some(h) = patch.health { dst.health = h.round() as i32; }
        },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.orbs,
        &backup.orbs,
        &snap.orbs,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence && plan.ext_policy.core.experience_orbs,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::ExperienceOrb,
                "minecraft:experience_orb".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                Some(e.health as f32),
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.rotation = src.rotation; }
            if mask.health { dst.health = src.health; }
        },
        |dst, patch| {
            patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch);
            if let Some(h) = patch.health { dst.health = h.round() as i32; }
        },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.creatures.projectiles,
        &backup.projectiles,
        &snap.projectiles,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Projectile,
                e.kind.id().to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.yaw = src.yaw; dst.pitch = src.pitch; }
        },
        |dst, patch| patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch),
        live_kept_ids,
    );

    merge_join_list(
        &mut game.boats,
        &backup.boats,
        &snap.boats,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Boat,
                "minecraft:boat".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.yaw = src.yaw; dst.pitch = src.pitch; }
        },
        |dst, patch| patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch),
        live_kept_ids,
    );

    merge_join_list(
        &mut game.carts,
        &backup.carts,
        &snap.carts,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Minecart,
                e.kind.id().to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.yaw = src.yaw; dst.pitch = src.pitch; }
        },
        |dst, patch| patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch),
        live_kept_ids,
    );

    merge_join_list(
        &mut game.tnts,
        &backup.tnts,
        &snap.tnts,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::PrimedTnt,
                "minecraft:tnt".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.rotation = src.rotation; }
        },
        |dst, patch| {
            if let Some(p) = patch.position { dst.position = Vec3::new(p[0], p[1], p[2]); }
            if let Some(v) = patch.velocity { dst.velocity = Vec3::new(v[0], v[1], v[2]); }
        },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.falling,
        &backup.falling,
        &snap.falling,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::FallingBlock,
                "minecraft:falling_block".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                Some(facts.get(e.state).name.to_string()),
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.rotation = src.rotation; }
        },
        |dst, patch| {
            if let Some(p) = patch.position { dst.position = Vec3::new(p[0], p[1], p[2]); }
            if let Some(v) = patch.velocity { dst.velocity = Vec3::new(v[0], v[1], v[2]); }
        },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.paintings,
        &backup.paintings,
        &snap.paintings,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Painting,
                "minecraft:painting".to_owned(),
                [e.pos[0] as f64, e.pos[1] as f64, e.pos[2] as f64],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| { if mask.position { dst.pos = src.pos; } },
        |_, _| {},
        live_kept_ids,
    );

    merge_join_list(
        &mut game.item_frames,
        &backup.item_frames,
        &snap.item_frames,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::ItemFrame,
                e.kind().to_owned(),
                [e.pos[0] as f64, e.pos[1] as f64, e.pos[2] as f64],
                None,
                None,
                e.item.as_ref().map(|i| i.item.to_string()),
            )
        },
        |dst, src, mask| { if mask.nbt_and_equipment { dst.item = src.item.clone(); dst.rotation = src.rotation; } },
        |_, _| {},
        live_kept_ids,
    );

    merge_join_list(
        &mut game.armor_stands,
        &backup.armor_stands,
        &snap.armor_stands,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::ArmorStand,
                "minecraft:armor_stand".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                Some(e.health),
                e.custom_name.as_ref().map(|t| t.plain()),
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; dst.previous = src.previous; }
            if mask.velocity { dst.velocity = src.velocity; }
            if mask.rotation { dst.yaw = src.yaw; dst.pitch = src.pitch; }
            if mask.health { dst.health = src.health; }
            if mask.nbt_and_equipment { dst.equipment = src.equipment.clone(); dst.pose = src.pose; }
        },
        |dst, patch| {
            patch_vec3_pair(&mut dst.position, &mut dst.previous, &mut dst.velocity, patch);
            if let Some(h) = patch.health { dst.health = h; }
        },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.cushions,
        &backup.cushions,
        &snap.cushions,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Cushion,
                "horizon:cushion".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                Some(e.item()),
            )
        },
        |dst, src, mask| { if mask.position { dst.position = src.position; dst.pos = src.pos; } },
        |dst, patch| { if let Some(p) = patch.position { dst.position = Vec3::new(p[0], p[1], p[2]); } },
        live_kept_ids,
    );

    merge_join_list(
        &mut game.crystals,
        &backup.crystals,
        &snap.crystals,
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |e, uuids, raws| {
            mk_entity_meta(
                e.id,
                uuids,
                raws,
                rr_api::EntityFamily::Crystal,
                "minecraft:end_crystal".to_owned(),
                [e.position.x, e.position.y, e.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| { if mask.position { dst.position = src.position; } },
        |dst, patch| { if let Some(p) = patch.position { dst.position = Vec3::new(p[0], p[1], p[2]); } },
        live_kept_ids,
    );

    game.others.clear();
    merge_entity_slices(
        backup.others.iter(),
        snap.others.iter(),
        &mut |o| game.others.push(o),
        |e| e.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |o, uuids, raws| {
            mk_entity_meta(
                o.id,
                uuids,
                raws,
                rr_api::EntityFamily::Other,
                o.kind.clone(),
                [o.position.x, o.position.y, o.position.z],
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.position = src.position; }
            if mask.rotation { dst.yaw = src.yaw; dst.pitch = src.pitch; }
        },
        |dst, patch| { if let Some(p) = patch.position { dst.position = Vec3::new(p[0], p[1], p[2]); } },
        live_kept_ids,
    );

    if backup.dragon.is_some() || snap.dragon.is_some() {
        let mk_d = |ds: &DragonSnapshot, uuids, raws| {
            mk_entity_meta(
                ds.id,
                uuids,
                raws,
                rr_api::EntityFamily::Dragon,
                "minecraft:ender_dragon".to_owned(),
                [0.0, 64.0, 0.0],
                None,
                None,
                None,
            )
        };
        let did = backup.dragon.as_ref().or(snap.dragon.as_ref()).map_or(0, |d| d.id);
        let (choice, is_live_choice) = decide_generic(
            plan,
            dim_id,
            did,
            backup.dragon.as_ref(),
            snap.dragon.as_ref(),
            backup.dragon.as_ref().map(|d| mk_d(d, &backup.persist_uuids, &backup.persist_raw)),
            snap.dragon.as_ref().map(|d| mk_d(d, &snap.persist_uuids, &snap.persist_raw)),
            backup,
            default_presence,
            |_, _, _| {},
            |_, _| {},
        );
        match choice {
            MergeChoice::Keep(ds) => {
                if is_live_choice { live_kept_ids.insert(did); }
                if let Some(d) = ds.to_live(game.level.seed) {
                    game.dragon.replace(d);
                }
            }
            MergeChoice::Drop => { game.dragon.discard(); }
        }
    }

    game.fangs.list.clear();
    merge_entity_slices(
        backup.fangs.iter(),
        snap.fangs.iter(),
        &mut |f| game.fangs.list.push(f),
        |f| f.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |f, uuids, raws| {
            mk_entity_meta(
                f.id,
                uuids,
                raws,
                rr_api::EntityFamily::Fangs,
                "minecraft:evoker_fangs".to_owned(),
                f.pos,
                None,
                None,
                None,
            )
        },
        |dst, src, mask| { if mask.position { dst.pos = src.pos; } },
        |dst, patch| { if let Some(p) = patch.position { dst.pos = p; } },
        live_kept_ids,
    );

    let registry = game.pack.assets.registry;
    game.tridents.clear();
    merge_entity_slices(
        backup.tridents.iter(),
        snap.tridents.iter(),
        &mut |ts| {
            if let Some(n) = entity_nbt::trident_from_nbt(&ts.nbt) {
                let mut t = ThrownTrident::from_nbt(n, &ts.nbt, registry);
                t.id = ts.id;
                t.previous = ts.previous;
                t.in_ground_time = ts.in_ground_time;
                t.no_physics = ts.no_physics;
                t.owner = ts.owner;
                t.guest = ts.guest;
                game.tridents.push(t);
                if ts.join.is_joined()
                    && let Some(last) = game.tridents.last_mut()
                {
                    last.join = ts.join;
                }
            }
        },
        |t| t.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |t, uuids, raws| {
            mk_entity_meta(
                t.id,
                uuids,
                raws,
                rr_api::EntityFamily::Projectile,
                "minecraft:trident".to_owned(),
                [t.previous.x, t.previous.y, t.previous.z],
                None,
                None,
                None,
            )
        },
        |_, _, _| {},
        |dst, patch| {
            if let Some(p) = patch.position { dst.previous = Vec3::new(p[0], p[1], p[2]); }
        },
        live_kept_ids,
    );

    game.rockets.clear();
    merge_entity_slices(
        backup.rockets.iter(),
        snap.rockets.iter(),
        &mut |rs| {
            if let Some(rn) = entity_nbt::firework_rocket_from_nbt(&rs.nbt, None) {
                let mut r = Rocket::from_nbt(rn);
                r.id = rs.id;
                r.attached = rs.attached;
                r.guest = rs.guest;
                r.owner = rs.owner;
                r.attached_to = rs.attached_to;
                game.rockets.push(r);
            }
        },
        |r| r.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |r, uuids, raws| {
            mk_entity_meta(
                r.id,
                uuids,
                raws,
                rr_api::EntityFamily::Projectile,
                "minecraft:firework_rocket".to_owned(),
                [0.0, 0.0, 0.0],
                None,
                None,
                None,
            )
        },
        |_, _, _| {},
        |_, _| {},
        live_kept_ids,
    );

    game.breath_clouds.clear();
    merge_entity_slices(
        backup.breath_clouds.iter(),
        snap.breath_clouds.iter(),
        &mut |bs| {
            if let Some((_, mut cloud)) = potion_cloud_from_nbt(&bs.nbt) {
                cloud.id = bs.id;
                cloud.motion = bs.motion;
                cloud.from_dragon = bs.from_dragon;
                cloud.victims = bs.victims.clone();
                game.breath_clouds.push(cloud);
            } else if bs.from_dragon || bs.potion_none {
                game.breath_clouds.push(Breath {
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
        },
        |b| b.id,
        plan,
        dim_id,
        backup,
        snap,
        default_presence,
        |b, uuids, raws| {
            mk_entity_meta(
                b.id,
                uuids,
                raws,
                rr_api::EntityFamily::Other,
                "minecraft:area_effect_cloud".to_owned(),
                b.at,
                None,
                None,
                None,
            )
        },
        |dst, src, mask| {
            if mask.position { dst.at = src.at; }
            if mask.velocity { dst.motion = src.motion; }
        },
        |dst, patch| {
            if let Some(p) = patch.position { dst.at = p; }
            if let Some(v) = patch.velocity { dst.motion = v; }
        },
        live_kept_ids,
    );
}
