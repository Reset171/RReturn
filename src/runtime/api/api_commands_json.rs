use rreturn::api as rr_api;

fn parse_uuid_str(s: &str) -> Option<u128> {
    let hex: String = s.trim().chars().filter(|&c| c != '-').collect();
    u128::from_str_radix(&hex, 16).ok()
}

pub fn parse_id_matcher_json(val: &serde_json::Value) -> rr_api::IdMatcher {
    match val {
        serde_json::Value::String(s) => rr_api::IdMatcher::pattern(s),
        serde_json::Value::Array(arr) => {
            let list: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            rr_api::IdMatcher::OneOf(list)
        }
        serde_json::Value::Object(map) => {
            if let Some(inner) = map.get("not") {
                return rr_api::IdMatcher::Not(Box::new(parse_id_matcher_json(inner)));
            }
            if let Some(pat) = map.get("pattern").and_then(|v| v.as_str()) {
                return rr_api::IdMatcher::pattern(pat);
            }
            if let Some(exact) = map.get("exact").and_then(|v| v.as_str()) {
                return rr_api::IdMatcher::Exact(exact.to_owned());
            }
            if let Some(prefix) = map.get("prefix").and_then(|v| v.as_str()) {
                return rr_api::IdMatcher::Prefix(prefix.to_owned());
            }
            if let Some(ns) = map.get("namespace").and_then(|v| v.as_str()) {
                return rr_api::IdMatcher::Namespace(ns.to_owned());
            }
            if let Some(serde_json::Value::Array(arr)) = map.get("one_of") {
                let list: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                return rr_api::IdMatcher::OneOf(list);
            }
            rr_api::IdMatcher::Any
        }
        _ => rr_api::IdMatcher::Any,
    }
}

pub fn parse_dim_selector_json(val: &serde_json::Value) -> rr_api::DimSelector {
    match val {
        serde_json::Value::String(s) if s == "*" || s.is_empty() => rr_api::DimSelector::Any,
        serde_json::Value::String(s) => rr_api::DimSelector::Exact(s.clone()),
        serde_json::Value::Array(arr) => {
            let list = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            rr_api::DimSelector::OneOf(list)
        }
        _ => rr_api::DimSelector::Any,
    }
}

fn as_i32_3(val: &serde_json::Value) -> Option<[i32; 3]> {
    let arr = val.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([
        arr[0].as_i64()? as i32,
        arr[1].as_i64()? as i32,
        arr[2].as_i64()? as i32,
    ])
}

fn as_i32_2(val: &serde_json::Value) -> Option<[i32; 2]> {
    let arr = val.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    Some([arr[0].as_i64()? as i32, arr[1].as_i64()? as i32])
}

fn as_f64_3(val: &serde_json::Value) -> Option<[f64; 3]> {
    let arr = val.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
}

pub fn parse_region_selector_json(val: &serde_json::Value) -> Result<rr_api::RegionSelector, String> {
    if let Some(s) = val.as_str() {
        return if s == "*" || s.eq_ignore_ascii_case("all") {
            Ok(rr_api::RegionSelector::All)
        } else {
            Ok(rr_api::RegionSelector::Dim(s.to_owned()))
        };
    }
    let Some(obj) = val.as_object() else {
        return Ok(rr_api::RegionSelector::All);
    };
    let dim = obj.get("dim").and_then(|v| v.as_str()).map(str::to_owned);
    if let (Some(min_v), Some(max_v)) = (obj.get("min"), obj.get("max")) {
        if let (Some(a), Some(b)) = (as_i32_3(min_v), as_i32_3(max_v)) {
            return Ok(rr_api::RegionSelector::box_region(dim, a, b));
        }
        if let (Some(a), Some(b)) = (as_i32_2(min_v), as_i32_2(max_v)) {
            return Ok(rr_api::RegionSelector::chunk_rect(dim, a, b));
        }
    }
    if let (Some(c_v), Some(r)) = (
        obj.get("center"),
        obj.get("radius").and_then(|v| v.as_f64()),
    ) {
        if let Some(center) = as_f64_3(c_v) {
            return Ok(rr_api::RegionSelector::Sphere { dim, center, radius: r });
        }
    }
    if let Some(cpos) = obj.get("chunk").and_then(as_i32_2) {
        return Ok(rr_api::RegionSelector::Chunk { dim, pos: cpos });
    }
    if let Some(serde_json::Value::Array(items)) = obj.get("and") {
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            out.push(parse_region_selector_json(it)?);
        }
        return Ok(rr_api::RegionSelector::And(out));
    }
    if let Some(serde_json::Value::Array(items)) = obj.get("or") {
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            out.push(parse_region_selector_json(it)?);
        }
        return Ok(rr_api::RegionSelector::Or(out));
    }
    if let Some(inner) = obj.get("not") {
        return Ok(rr_api::RegionSelector::Not(Box::new(
            parse_region_selector_json(inner)?,
        )));
    }
    if let Some(d) = dim {
        return Ok(rr_api::RegionSelector::Dim(d));
    }
    Err("Invalid region selector JSON.".to_owned())
}

fn parse_entity_family_str(s: &str) -> rr_api::EntityFamily {
    match s.to_ascii_lowercase().replace('-', "_").as_str() {
        "mob" | "mobs" => rr_api::EntityFamily::Mob,
        "dropped_item" | "item" | "items" => rr_api::EntityFamily::DroppedItem,
        "experience_orb" | "xp" | "orb" => rr_api::EntityFamily::ExperienceOrb,
        "projectile" | "projectiles" => rr_api::EntityFamily::Projectile,
        "boat" | "boats" => rr_api::EntityFamily::Boat,
        "minecart" | "minecarts" | "cart" => rr_api::EntityFamily::Minecart,
        "primed_tnt" | "tnt" => rr_api::EntityFamily::PrimedTnt,
        "falling_block" | "falling" => rr_api::EntityFamily::FallingBlock,
        "painting" => rr_api::EntityFamily::Painting,
        "item_frame" => rr_api::EntityFamily::ItemFrame,
        "armor_stand" => rr_api::EntityFamily::ArmorStand,
        "cushion" => rr_api::EntityFamily::Cushion,
        "crystal" => rr_api::EntityFamily::Crystal,
        "dragon" => rr_api::EntityFamily::Dragon,
        "trident" => rr_api::EntityFamily::Trident,
        "rocket" => rr_api::EntityFamily::Rocket,
        "breath_cloud" => rr_api::EntityFamily::BreathCloud,
        "ominous_spawner" => rr_api::EntityFamily::OminousSpawner,
        "fangs" => rr_api::EntityFamily::Fangs,
        "other" => rr_api::EntityFamily::Other,
        _ => rr_api::EntityFamily::All,
    }
}

fn parse_entity_selector_json(val: &serde_json::Value) -> Result<rr_api::EntitySelector, String> {
    let mut sel = rr_api::EntitySelector::default();
    let Some(obj) = val.as_object() else {
        return Ok(sel);
    };
    if let Some(v) = obj.get("dim") {
        sel.dim = parse_dim_selector_json(v);
    }
    if let Some(v) = obj.get("region") {
        sel.region = Some(parse_region_selector_json(v)?);
    }
    if let Some(u) = obj.get("uuid").and_then(|v| v.as_str()).and_then(parse_uuid_str) {
        sel.uuid = Some(u);
    }
    if let Some(arr) = obj.get("uuids").and_then(|v| v.as_array()) {
        sel.uuids = arr
            .iter()
            .filter_map(|v| v.as_str().and_then(parse_uuid_str))
            .collect();
    }
    if let Some(v) = obj.get("entity_type").or_else(|| obj.get("type")) {
        sel.entity_type = parse_id_matcher_json(v);
    }
    if let Some(f) = obj.get("family").and_then(|v| v.as_str()) {
        sel.family = parse_entity_family_str(f);
    }
    if let Some(t) = obj.get("scoreboard_tag").or_else(|| obj.get("tag")).and_then(|v| v.as_str()) {
        sel.scoreboard_tag = Some(t.to_owned());
    }
    if let Some(n) = obj.get("custom_name").or_else(|| obj.get("name")).and_then(|v| v.as_str()) {
        sel.custom_name = Some(n.to_owned());
    }
    if let Some(v) = obj.get("item_id") {
        sel.item_id = parse_id_matcher_json(v);
    }
    Ok(sel)
}

fn parse_inv_mode_json(val: &serde_json::Value) -> rr_api::InventoryRestoreMode {
    if let Some(s) = val.as_str() {
        return match s.to_ascii_lowercase().as_str() {
            "overwrite" | "restore" => rr_api::InventoryRestoreMode::Overwrite,
            "preserve_live" | "keep" | "preserve" => rr_api::InventoryRestoreMode::PreserveLive,
            "keep_hotbar" => rr_api::InventoryRestoreMode::KeepHotbar,
            "keep_armor_and_offhand" => rr_api::InventoryRestoreMode::KeepArmorAndOffhand,
            _ => rr_api::InventoryRestoreMode::Default,
        };
    }
    if let Some(obj) = val.as_object() {
        if let Some(m) = obj.get("keep_matching_items") {
            return rr_api::InventoryRestoreMode::KeepMatchingItems(parse_id_matcher_json(m));
        }
        if let Some(arr) = obj.get("keep_slots").and_then(|v| v.as_array()) {
            let slots = arr
                .iter()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .collect();
            return rr_api::InventoryRestoreMode::KeepSlots(slots);
        }
        if let Some(arr) = obj.get("restore_only_slots").and_then(|v| v.as_array()) {
            let slots = arr
                .iter()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .collect();
            return rr_api::InventoryRestoreMode::RestoreOnlySlots(slots);
        }
    }
    rr_api::InventoryRestoreMode::Default
}

fn parse_effects_mode_json(val: &serde_json::Value) -> rr_api::EffectsRestoreMode {
    if let Some(s) = val.as_str() {
        return match s.to_ascii_lowercase().as_str() {
            "overwrite" | "restore" => rr_api::EffectsRestoreMode::Overwrite,
            "preserve_live" | "keep" | "preserve" => rr_api::EffectsRestoreMode::PreserveLive,
            _ => rr_api::EffectsRestoreMode::Default,
        };
    }
    if let Some(obj) = val.as_object() {
        if let Some(m) = obj.get("keep_matching") {
            return rr_api::EffectsRestoreMode::KeepMatching(parse_id_matcher_json(m));
        }
        if let Some(m) = obj.get("exclude_matching") {
            return rr_api::EffectsRestoreMode::ExcludeMatching(parse_id_matcher_json(m));
        }
    }
    rr_api::EffectsRestoreMode::Default
}

fn parse_player_field_action_json(val: Option<&serde_json::Value>) -> rr_api::PlayerFieldAction {
    let Some(s) = val.and_then(|v| v.as_str()) else {
        return rr_api::PlayerFieldAction::Default;
    };
    match s.to_ascii_lowercase().as_str() {
        "overwrite" | "restore" => rr_api::PlayerFieldAction::Overwrite,
        "preserve_live" | "keep" | "preserve" => rr_api::PlayerFieldAction::PreserveLive,
        "preserve_on_death" => rr_api::PlayerFieldAction::PreserveOnDeath,
        "keep_higher" => rr_api::PlayerFieldAction::KeepHigher,
        "keep_lower" => rr_api::PlayerFieldAction::KeepLower,
        _ => rr_api::PlayerFieldAction::Default,
    }
}

fn parse_global_action(s: &str) -> rr_api::GlobalAction {
    match s.to_ascii_lowercase().as_str() {
        "restore" | "restore_snapshot" => rr_api::GlobalAction::RestoreSnapshot,
        "preserve" | "preserve_live" | "keep" => rr_api::GlobalAction::PreserveLive,
        "remove" | "clear" => rr_api::GlobalAction::Remove,
        _ => rr_api::GlobalAction::Default,
    }
}

pub fn parse_rule_spec_json(raw: &str) -> Result<rr_api::RuleSpec, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("Invalid JSON: {e}"))?;
    parse_rule_spec_value(&val)
}

pub fn parse_rule_spec_value(val: &serde_json::Value) -> Result<rr_api::RuleSpec, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "Rule JSON must be an object.".to_owned())?;
    let id = obj
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing required 'id' field in rule JSON.".to_owned())?
        .to_owned();
    let mod_id = obj
        .get("mod_id")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| id.split_once(':').map(|(m, _)| m).unwrap_or("cmd"))
        .to_owned();
    let priority = obj.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let mode = match obj
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("both")
        .to_ascii_lowercase()
        .as_str()
    {
        "checkpoint" => rr_api::TimelineMode::Checkpoint,
        "scrub" => rr_api::TimelineMode::Scrub,
        _ => rr_api::TimelineMode::Both,
    };
    let scope = match obj
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("process")
        .to_ascii_lowercase()
        .as_str()
    {
        "world" | "current_world" => rr_api::Scope::CurrentWorld,
        _ => rr_api::Scope::Process,
    };

    let mut builder = rr_api::RuleBuilder::new(mod_id, id)
        .priority(priority)
        .enabled(enabled)
        .mode(mode)
        .scope(scope);

    if let Some(pol) = obj.get("policy").and_then(|v| v.as_object()) {
        for (k, v) in pol {
            if let Some(b) = v.as_bool() {
                builder = builder.policy(k.clone(), b);
            }
        }
    }

    if let Some(arr) = obj.get("blocks").and_then(|v| v.as_array()) {
        for b in arr {
            let Some(bo) = b.as_object() else { continue };
            let region = bo
                .get("region")
                .map(parse_region_selector_json)
                .transpose()?
                .unwrap_or(rr_api::RegionSelector::All);
            let live_block = bo
                .get("live_block")
                .map(parse_id_matcher_json)
                .unwrap_or(rr_api::IdMatcher::Any);
            let snapshot_block = bo
                .get("snapshot_block")
                .map(parse_id_matcher_json)
                .unwrap_or(rr_api::IdMatcher::Any);
            let act_str = bo
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("preserve_live");
            let action = if let Some(target_id) = act_str.strip_prefix("set:") {
                rr_api::BlockAction::SetBlockId(target_id.to_owned())
            } else {
                match act_str.to_ascii_lowercase().as_str() {
                    "restore" | "restore_snapshot" => rr_api::BlockAction::RestoreSnapshot,
                    "default" => rr_api::BlockAction::Default,
                    _ => rr_api::BlockAction::PreserveLive,
                }
            };
            builder = builder.block_rule(rr_api::BlockRule {
                region,
                live_block,
                snapshot_block,
                action,
                affect_block_entities: bo.get("affect_block_entities").and_then(|v| v.as_bool()),
                affect_ticks: bo.get("affect_ticks").and_then(|v| v.as_bool()),
            });
        }
    }

    if let Some(arr) = obj.get("block_entities").and_then(|v| v.as_array()) {
        for be in arr {
            let Some(beo) = be.as_object() else { continue };
            let region = beo
                .get("region")
                .map(parse_region_selector_json)
                .transpose()?
                .unwrap_or(rr_api::RegionSelector::All);
            let block_id = beo
                .get("block_id")
                .map(parse_id_matcher_json)
                .unwrap_or(rr_api::IdMatcher::Any);
            let action = match beo.get("action") {
                Some(serde_json::Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                    "restore" | "restore_snapshot" => rr_api::BlockEntityAction::RestoreSnapshot,
                    "preserve" | "preserve_live" | "keep" => {
                        rr_api::BlockEntityAction::PreserveLive
                    }
                    "keep_items" => rr_api::BlockEntityAction::KeepItems,
                    "restore_items_keep_other" => {
                        rr_api::BlockEntityAction::RestoreItemsKeepOther
                    }
                    _ => rr_api::BlockEntityAction::Default,
                },
                Some(serde_json::Value::Object(ao)) => {
                    if let Some(keys) = ao.get("keep_nbt_keys").and_then(|v| v.as_array()) {
                        rr_api::BlockEntityAction::KeepNbtKeys(
                            keys.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect(),
                        )
                    } else if let Some(keys) =
                        ao.get("restore_only_nbt_keys").and_then(|v| v.as_array())
                    {
                        rr_api::BlockEntityAction::RestoreOnlyNbtKeys(
                            keys.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect(),
                        )
                    } else {
                        rr_api::BlockEntityAction::Default
                    }
                }
                _ => rr_api::BlockEntityAction::Default,
            };
            builder = builder.block_entity_rule(rr_api::BlockEntityRule {
                region,
                block_id,
                action,
            });
        }
    }

    if let Some(arr) = obj.get("entities").and_then(|v| v.as_array()) {
        for e in arr {
            let Some(eo) = e.as_object() else { continue };
            let selector = eo
                .get("selector")
                .map(parse_entity_selector_json)
                .transpose()?
                .unwrap_or_default();
            let action = match eo.get("action") {
                Some(serde_json::Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                    "restore_full" | "restore" => rr_api::EntityAction::RestoreFull,
                    "preserve_live" | "preserve" | "keep" => rr_api::EntityAction::PreserveLive,
                    "skip_despawn" => rr_api::EntityAction::SkipDespawn,
                    "restore_missing_only" => rr_api::EntityAction::RestoreMissingOnly,
                    "remove_both" | "remove" => rr_api::EntityAction::RemoveBoth,
                    _ => rr_api::EntityAction::Default,
                },
                Some(serde_json::Value::Object(ao)) => {
                    if let Some(pm) = ao.get("partial").and_then(|v| v.as_object()) {
                        let d = rr_api::EntityFieldMask::default();
                        rr_api::EntityAction::Partial(rr_api::EntityFieldMask {
                            presence: pm.get("presence").and_then(|v| v.as_bool()).unwrap_or(d.presence),
                            position: pm.get("position").and_then(|v| v.as_bool()).unwrap_or(d.position),
                            velocity: pm.get("velocity").and_then(|v| v.as_bool()).unwrap_or(d.velocity),
                            rotation: pm.get("rotation").and_then(|v| v.as_bool()).unwrap_or(d.rotation),
                            health: pm.get("health").and_then(|v| v.as_bool()).unwrap_or(d.health),
                            ai_and_brain: pm.get("ai_and_brain").and_then(|v| v.as_bool()).unwrap_or(d.ai_and_brain),
                            nbt_and_equipment: pm.get("nbt_and_equipment").and_then(|v| v.as_bool()).unwrap_or(d.nbt_and_equipment),
                        })
                    } else {
                        rr_api::EntityAction::Default
                    }
                }
                _ => rr_api::EntityAction::Default,
            };
            builder = builder.entity_rule(rr_api::EntityRule { selector, action });
        }
    }

    if let Some(arr) = obj.get("players").and_then(|v| v.as_array()) {
        for p in arr {
            let Some(po) = p.as_object() else { continue };
            let selector = match po.get("selector") {
                Some(serde_json::Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                    "anchors" | "anchors_only" => rr_api::PlayerSelector::AnchorsOnly,
                    "non_anchors" | "non_anchors_only" => rr_api::PlayerSelector::NonAnchorsOnly,
                    "all" | "*" => rr_api::PlayerSelector::All,
                    other => rr_api::PlayerSelector::Name(other.to_owned()),
                },
                Some(serde_json::Value::Object(so)) => {
                    if let Some(u) = so.get("uuid").and_then(|v| v.as_str()).and_then(parse_uuid_str) {
                        rr_api::PlayerSelector::Uuid(u)
                    } else if let Some(n) = so.get("name").and_then(|v| v.as_str()) {
                        rr_api::PlayerSelector::Name(n.to_owned())
                    } else {
                        rr_api::PlayerSelector::All
                    }
                }
                _ => rr_api::PlayerSelector::All,
            };
            let mut pr = rr_api::PlayerRule {
                selector,
                fields: rr_api::PolicyOverrideMap::default(),
                dimension: po.get("dimension").and_then(|v| v.as_bool()),
                position: po.get("position").and_then(|v| v.as_bool()),
                motion: po.get("motion").and_then(|v| v.as_bool()),
                health: parse_player_field_action_json(po.get("health")),
                hunger: parse_player_field_action_json(po.get("hunger")),
                experience: parse_player_field_action_json(po.get("experience")),
                inventory: po.get("inventory").map(parse_inv_mode_json).unwrap_or_default(),
                ender_chest: po
                    .get("ender_chest")
                    .map(parse_inv_mode_json)
                    .unwrap_or_default(),
                effects: po.get("effects").map(parse_effects_mode_json).unwrap_or_default(),
                cooldowns: po.get("cooldowns").and_then(|v| v.as_bool()),
                abilities: po.get("abilities").and_then(|v| v.as_bool()),
                recipe_book: po.get("recipe_book").and_then(|v| v.as_bool()),
                spawn_point: po.get("spawn_point").and_then(|v| v.as_bool()),
                advancements: po.get("advancements").and_then(|v| v.as_bool()),
                stats: po.get("stats").and_then(|v| v.as_bool()),
                custom: None,
            };
            if let Some(fmap) = po.get("fields").and_then(|v| v.as_object()) {
                for (fk, fv) in fmap {
                    if let Some(b) = fv.as_bool() {
                        pr.fields.insert(fk.clone(), b);
                    }
                }
            }
            builder = builder.player_rule(pr);
        }
    }

    if let Some(arr) = obj.get("attachments").and_then(|v| v.as_array()) {
        for a in arr {
            let Some(ao) = a.as_object() else { continue };
            let holder_kind = match ao
                .get("holder_kind")
                .and_then(|v| v.as_str())
                .unwrap_or("any")
                .to_ascii_lowercase()
                .as_str()
            {
                "level" | "world" => rr_api::AttachmentHolderKind::Level,
                "chunk" => rr_api::AttachmentHolderKind::Chunk,
                "block_entity" | "be" => rr_api::AttachmentHolderKind::BlockEntity,
                "entity" => rr_api::AttachmentHolderKind::Entity,
                "player" => rr_api::AttachmentHolderKind::Player,
                "guest" => rr_api::AttachmentHolderKind::Guest,
                _ => rr_api::AttachmentHolderKind::Any,
            };
            let action = match ao
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("preserve_live")
                .to_ascii_lowercase()
                .as_str()
            {
                "restore" | "restore_snapshot" => rr_api::AttachmentAction::RestoreSnapshot,
                "clear" | "remove" => rr_api::AttachmentAction::Clear,
                "default" => rr_api::AttachmentAction::Default,
                _ => rr_api::AttachmentAction::PreserveLive,
            };
            builder = builder.attachment_rule(rr_api::AttachmentRule {
                selector: rr_api::AttachmentSelector {
                    holder_kind,
                    dim: ao
                        .get("dim")
                        .map(parse_dim_selector_json)
                        .unwrap_or_default(),
                    namespace: ao
                        .get("namespace")
                        .map(parse_id_matcher_json)
                        .unwrap_or(rr_api::IdMatcher::Any),
                    name: ao
                        .get("name")
                        .map(parse_id_matcher_json)
                        .unwrap_or(rr_api::IdMatcher::Any),
                    block_pos: ao.get("block_pos").and_then(as_i32_3),
                    chunk: ao.get("chunk").and_then(as_i32_2),
                    entity_uuid: ao
                        .get("entity_uuid")
                        .and_then(|v| v.as_str())
                        .and_then(parse_uuid_str),
                },
                action,
            });
        }
    }

    if let Some(arr) = obj.get("globals").and_then(|v| v.as_array()) {
        for g in arr {
            let Some(go) = g.as_object() else { continue };
            let pat = go
                .get("pattern")
                .map(parse_id_matcher_json)
                .unwrap_or(rr_api::IdMatcher::Any);
            let target = match go
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "gamerule" | "game_rule" => rr_api::GlobalTarget::GameRule(pat),
                "scoreboard" | "scoreboard_objective" | "objective" => {
                    rr_api::GlobalTarget::ScoreboardObjective(pat)
                }
                "command_storage" | "storage" => rr_api::GlobalTarget::CommandStorage(pat),
                "stopwatch" => rr_api::GlobalTarget::Stopwatch(pat),
                "bossbar" => rr_api::GlobalTarget::BossBar(pat),
                "scheduled_function" | "schedule" => rr_api::GlobalTarget::ScheduledFunction(pat),
                other => return Err(format!("Unknown global target kind '{other}'.")),
            };
            let action = parse_global_action(
                go.get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("preserve_live"),
            );
            builder = builder.global_rule(target, action);
        }
    }

    Ok(builder.build())
}

pub fn parse_rollback_overrides_json(raw: &str) -> Result<rr_api::RollbackOverrides, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("Invalid JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Rollback overrides JSON must be an object.".to_owned())?;
    let mut ov = rr_api::RollbackOverrides::default();
    ov.slot_override = obj
        .get("slot_override")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    ov.target_dim_override = obj
        .get("target_dim_override")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    ov.skip_client_ui = obj.get("skip_client_ui").and_then(|v| v.as_bool());
    ov.silent_chat = obj
        .get("silent_chat")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    ov.suppress_unloaded_chunks = obj
        .get("suppress_unloaded_chunks")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if let Some(pol) = obj.get("policy").and_then(|v| v.as_object()) {
        for (k, v) in pol {
            if let Some(b) = v.as_bool() {
                ov.policy.insert(k.clone(), b);
            }
        }
    }
    if let Some(arr) = obj.get("extra_rules").and_then(|v| v.as_array()) {
        for r in arr {
            ov.extra_rules.push(parse_rule_spec_value(r)?);
        }
    }
    Ok(ov)
}
