use super::*;
use horizon_client::merchant::{ItemCost, MerchantOffer, Session};
use horizon_client::mobs::{Species, render::VILLAGER_TYPES};
use horizon_client::text::Text;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct MerchantOfferSnapshot {
    pub base_cost_a: ItemStack,
    pub cost_b: Option<ItemStack>,
    pub result: ItemStack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MerchantUiSnapshot {
    pub mob: Option<u32>,
    pub mob_uuid: Option<[i32; 4]>,
    pub scroll: usize,
    pub focused: Option<usize>,
    pub level: i32,
    pub xp: i32,
    pub villager: bool,
    pub profession: String,
    pub variant: String,
    pub selection_hint: usize,
    pub active: Option<usize>,
    pub future_xp: i32,
    pub name_json: Option<String>,
    pub offers: Vec<MerchantOfferSnapshot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StationUiSnapshot {
    pub kind: String,
    pub pos: [i32; 3],
    pub inputs: Vec<Option<ItemStack>>,
    pub result: Option<ItemStack>,
    pub anvil_name: String,
    pub rename_cursor: usize,
    pub rename_highlight: usize,
    pub selected: Option<usize>,
    pub start: usize,
    pub scroll: f32,
    pub beacon: [Option<usize>; 2],
    pub beacon_levels: Option<i32>,
    pub loom_selected: Option<usize>,
    pub loom_scroll: f32,
    pub loom_start_row: usize,
    pub merchant: Option<MerchantUiSnapshot>,
    pub enchant_costs: [i32; 3],
    pub enchant_clues: [Option<(String, u32)>; 3],
}

fn kind_to_str(k: Kind) -> &'static str {
    match k {
        Kind::Enchanting => "enchanting",
        Kind::Anvil => "anvil",
        Kind::Grindstone => "grindstone",
        Kind::Smithing => "smithing",
        Kind::Stonecutter => "stonecutter",
        Kind::Merchant => "merchant",
        Kind::Beacon => "beacon",
        Kind::Cartography => "cartography",
        Kind::Loom => "loom",
    }
}

fn str_to_kind(s: &str) -> Option<Kind> {
    Some(match s {
        "enchanting" => Kind::Enchanting,
        "anvil" => Kind::Anvil,
        "grindstone" => Kind::Grindstone,
        "smithing" => Kind::Smithing,
        "stonecutter" => Kind::Stonecutter,
        "merchant" => Kind::Merchant,
        "beacon" => Kind::Beacon,
        "cartography" => Kind::Cartography,
        "loom" => Kind::Loom,
        _ => return None,
    })
}

fn parse_uuid_words_from_str(s: &str) -> Option<[i32; 4]> {
    let hex: String = s.bytes().filter(|&b| b != b'-').map(char::from).collect();
    if hex.len() != 32 || (s.len() != 32 && s.len() != 36) {
        return None;
    }
    let val = u128::from_str_radix(&hex, 16).ok()?;
    Some([
        (val >> 96) as i32,
        (val >> 64) as i32,
        (val >> 32) as i32,
        val as i32,
    ])
}

fn extract_merchant_uuid_from_json(val: &serde_json::Value) -> Option<[i32; 4]> {
    let obj = val.as_object()?;
    if let Some(arr) = obj
        .get("hover_event")
        .and_then(|he| he.get("uuid"))
        .and_then(|u| u.as_array())
        && arr.len() == 4
    {
        let w0 = arr[0].as_i64()? as i32;
        let w1 = arr[1].as_i64()? as i32;
        let w2 = arr[2].as_i64()? as i32;
        let w3 = arr[3].as_i64()? as i32;
        return Some([w0, w1, w2, w3]);
    }
    if let Some(ins) = obj.get("insertion").and_then(|v| v.as_str())
        && let Some(words) = parse_uuid_words_from_str(ins)
    {
        return Some(words);
    }
    None
}

fn build_merchant_state_from_snapshot(
    ms: &MerchantUiSnapshot,
) -> crate::game::trading::MerchantState {
    let offers: Vec<MerchantOffer> = ms
        .offers
        .iter()
        .map(|o| MerchantOffer {
            base_cost_a: ItemCost {
                stack: o.base_cost_a.clone(),
            },
            cost_b: o.cost_b.as_ref().map(|s| ItemCost { stack: s.clone() }),
            result: o.result.clone(),
            uses: o.uses,
            max_uses: o.max_uses,
            reward_exp: o.reward_exp,
            special_price_diff: o.special_price_diff,
            demand: o.demand,
            price_multiplier: o.price_multiplier,
            xp: o.xp,
        })
        .collect();
    let mut session = Session::new(offers, ms.villager);
    session.level = ms.level;
    session.xp = ms.xp;
    session.profession = ms.profession.clone();
    session.variant = ms.variant.clone();
    session.selection_hint = ms.selection_hint;
    session.active = ms.active;
    session.future_xp = ms.future_xp;
    let name = ms
        .name_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .map(Text::from);
    crate::game::trading::MerchantState {
        session: Box::new(session),
        scroll: ms.scroll,
        dragging: false,
        focused: ms.focused,
        mob: ms.mob,
        name,
    }
}

fn reopen_merchant_for_guest(
    game: &mut Game<'_>,
    conn: u32,
    snap: &StationUiSnapshot,
) -> bool {
    let ms = snap.merchant.as_ref();
    let mob_index = ms
        .and_then(|m| m.mob_uuid)
        .and_then(|uuid| {
            game.mobs.iter().position(|mob| {
                mob.alive()
                    && !mob.removed
                    && game.persist.uuids.get(&mob.id).copied() == Some(uuid)
            })
        })
        .or_else(|| {
            ms.and_then(|m| m.mob).and_then(|mob_id| {
                game.mobs
                    .iter()
                    .position(|mob| mob.id == mob_id && mob.alive() && !mob.removed)
            })
        });
    let Some(index) = mob_index else {
        return false;
    };
    let species = game.mobs[index].species();
    if !matches!(species, Species::Villager | Species::WanderingTrader) || game.mobs[index].is_baby() {
        return false;
    }
    let villager = species == Species::Villager;
    if villager
        && game
            .stations()
            .professions
            .state_index(&game.mobs[index].extra.profession)
            .is_none()
    {
        return false;
    }
    game.ensure_offers(index);
    let trade = game.mobs[index]
        .extra
        .trade
        .as_deref()
        .cloned()
        .unwrap_or_default();
    if trade.offers.is_empty() {
        return false;
    }
    let m = &game.mobs[index];
    let profession = if villager {
        m.extra.profession.id()
    } else {
        "minecraft:wandering_trader".into()
    };
    let level = if villager {
        m.extra.villager_level.max(1)
    } else {
        1
    };
    let mut session = Session::new(trade.offers, villager);
    session.xp = trade.xp;
    session.level = level;
    session.profession = profession;
    session.variant = format!(
        "minecraft:{}",
        VILLAGER_TYPES[m.extra.variant as usize % VILLAGER_TYPES.len()]
    );
    session.random.clone_from(&m.random);
    session.origin = [m.position.x, m.position.y, m.position.z];
    session.ambient_sound_time = m.ambient_timer;
    if let Some(m_snap) = ms {
        session.selection_hint = m_snap.selection_hint.min(session.offers.len().saturating_sub(1));
        session.active = m_snap.active;
        session.future_xp = m_snap.future_xp;
    }
    let (mob_id, name) = (
        m.id,
        m.custom_name.as_ref().map(|plain| {
            m.custom_name_text
                .clone()
                .unwrap_or_else(|| Text::literal(plain))
        }),
    );
    if villager {
        if let Some(player_uuid) = game
            .lan
            .as_ref()
            .and_then(|host| host.hub.guest(conn))
            .map(|g| g.uuid)
        {
            let words = [
                (player_uuid >> 96) as i32,
                (player_uuid >> 64) as i32,
                (player_uuid >> 32) as i32,
                player_uuid as i32,
            ];
            session.reputation = game.villager_reputation_of(mob_id, words);
        }
        session.hero = game.as_guest(conn, |g| g.hero_amplifier()).flatten();
        for seq in Session::sequences_needed(&game.stations().trades, &session.profession, level) {
            let r = game.rand_sequences.lend(&seq, game.level.seed);
            session.sequences.insert(seq, r);
        }
    }
    let state = crate::game::trading::MerchantState {
        session: Box::new(session),
        scroll: ms.map(|m_snap| m_snap.scroll).unwrap_or(0),
        dragging: false,
        focused: ms.and_then(|m_snap| m_snap.focused),
        mob: Some(mob_id),
        name,
    };
    game.lan_open_merchant(conn, state);
    if game.lan_trade_conn(mob_id) != Some(conn) {
        return false;
    }
    if let Some(mob) = game.mobs.iter_mut().find(|mob| mob.id == mob_id) {
        mob.extra.flag2 = true;
    }
    let has_inputs = snap.inputs.first().is_some_and(Option::is_some)
        || snap.inputs.get(1).is_some_and(Option::is_some);
    if has_inputs {
        if let Some(gm) = game
            .lan
            .as_mut()
            .and_then(|host| host.play.get_mut(&conn))
            .and_then(|p| p.merchant.as_mut())
        {
            gm.slots[0] = snap.inputs.first().cloned().flatten();
            gm.slots[1] = snap.inputs.get(1).cloned().flatten();
            gm.slots[2] = snap.result.clone();
        }
        let _ = game.lan_merchant_op(conn, None, false, |menu, env| {
            menu.merchant_update(env);
        });
    }
    true
}

pub trait StationsExt {
    fn rreturn_close_station_local_only(&mut self);
    fn rreturn_capture_station_ui(&self) -> Option<StationUiSnapshot>;
    fn rreturn_apply_station_client_ui(&mut self, snap: &StationUiSnapshot);
    fn rreturn_lan_reopen_station(&mut self, conn: u32, snap: &StationUiSnapshot) -> bool;
}

impl StationsExt for Game<'_> {
    fn rreturn_close_station_local_only(&mut self) {
        if self.remote.is_some() {
            self.station = None;
        } else {
            self.close_station();
        }
    }

    fn rreturn_capture_station_ui(&self) -> Option<StationUiSnapshot> {
        let s = self.station.as_ref()?;
        let merchant = s.merchant.as_ref().map(|m| {
            let mob_uuid = m
                .mob
                .and_then(|id| self.persist.uuids.get(&id).copied())
                .or_else(|| {
                    m.name
                        .as_ref()
                        .or_else(|| self.remote.as_ref().and_then(|r| r.menu_title.as_ref()))
                        .and_then(|t| extract_merchant_uuid_from_json(&t.component()))
                });
            let name_json = m
                .name
                .as_ref()
                .and_then(|t| serde_json::to_string(&t.component()).ok());
            MerchantUiSnapshot {
                mob: m.mob,
                mob_uuid,
                scroll: m.scroll,
                focused: m.focused,
                level: m.session.level,
                xp: m.session.xp,
                villager: m.session.villager,
                profession: m.session.profession.clone(),
                variant: m.session.variant.clone(),
                selection_hint: m.session.selection_hint,
                active: m.session.active,
                future_xp: m.session.future_xp,
                name_json,
                offers: m
                    .session
                    .offers
                    .iter()
                    .map(|o| MerchantOfferSnapshot {
                        base_cost_a: o.base_cost_a.stack.clone(),
                        cost_b: o.cost_b.as_ref().map(|c| c.stack.clone()),
                        result: o.result.clone(),
                        uses: o.uses,
                        max_uses: o.max_uses,
                        reward_exp: o.reward_exp,
                        special_price_diff: o.special_price_diff,
                        demand: o.demand,
                        price_multiplier: o.price_multiplier,
                        xp: o.xp,
                    })
                    .collect(),
            }
        });
        Some(StationUiSnapshot {
            kind: kind_to_str(s.kind).to_owned(),
            pos: s.pos,
            inputs: s.inputs.clone(),
            result: s.result.clone(),
            anvil_name: s.name.clone(),
            rename_cursor: s.rename.edit.cursor,
            rename_highlight: s.rename.edit.highlight,
            selected: s.selected,
            start: s.start,
            scroll: s.scroll,
            beacon: s.beacon,
            beacon_levels: s.beacon_levels,
            loom_selected: s.loom.selected,
            loom_scroll: s.loom.scroll,
            loom_start_row: s.loom.start_row,
            merchant,
            enchant_costs: s.offers.costs,
            enchant_clues: [
                s.offers.clues[0].as_ref().map(|(id, lvl)| (id.to_string(), *lvl)),
                s.offers.clues[1].as_ref().map(|(id, lvl)| (id.to_string(), *lvl)),
                s.offers.clues[2].as_ref().map(|(id, lvl)| (id.to_string(), *lvl)),
            ],
        })
    }

    fn rreturn_apply_station_client_ui(&mut self, snap: &StationUiSnapshot) {
        let Some(kind) = str_to_kind(&snap.kind) else {
            return;
        };
        let needs_new = self
            .station
            .as_ref()
            .is_none_or(|s| s.kind != kind || s.pos != snap.pos);
        if needs_new {
            self.station = Some(Station::new_kind(kind, snap.pos));
        }
        let live_remote_merchant = kind == Kind::Merchant
            && self.remote.as_ref().is_some_and(|r| {
                r.menu
                    .as_ref()
                    .is_some_and(|(_, menu)| menu == "minecraft:merchant")
            })
            && self
                .station
                .as_ref()
                .and_then(|s| s.merchant.as_ref())
                .is_some_and(|m| !m.session.offers.is_empty());
        if let Some(s) = self.station.as_mut() {
            let apply_slots = !live_remote_merchant
                || (snap.inputs.iter().all(Option::is_none) && snap.result.is_none())
                || (s.inputs.iter().all(Option::is_none) && s.result.is_none());
            if apply_slots {
                let len = s.inputs.len();
                for i in 0..len {
                    s.inputs[i] = snap.inputs.get(i).cloned().flatten();
                }
                s.result = snap.result.clone();
            }
            s.name = snap.anvil_name.clone();
            s.rename.set_value(&snap.anvil_name);
            let max_c = s.rename.edit.value.chars().count();
            s.rename.edit.cursor = snap.rename_cursor.min(max_c);
            s.rename.edit.highlight = snap.rename_highlight.min(max_c);
            s.anvil_last = s.inputs.first().cloned().flatten();
            if kind == Kind::Anvil && s.inputs.first().is_some_and(Option::is_some) {
                s.rename.focused = true;
            }
            s.offers.costs = snap.enchant_costs;
            s.offers.clues = [
                snap.enchant_clues[0].as_ref().map(|(id, lvl)| (Arc::from(id.as_str()), *lvl)),
                snap.enchant_clues[1].as_ref().map(|(id, lvl)| (Arc::from(id.as_str()), *lvl)),
                snap.enchant_clues[2].as_ref().map(|(id, lvl)| (Arc::from(id.as_str()), *lvl)),
            ];
            s.beacon = snap.beacon;
            if snap.beacon_levels.is_some() {
                s.beacon_levels = snap.beacon_levels;
            }
            if kind == Kind::Merchant
                && let Some(ms) = &snap.merchant
            {
                if live_remote_merchant && let Some(m) = s.merchant.as_mut() {
                    m.scroll = ms.scroll;
                    m.focused = ms.focused;
                    m.session.selection_hint =
                        ms.selection_hint.min(m.session.offers.len().saturating_sub(1));
                    m.session.active = ms.active;
                    m.session.future_xp = ms.future_xp;
                } else {
                    s.merchant = Some(Box::new(build_merchant_state_from_snapshot(ms)));
                }
            }
        }
        if kind != Kind::Enchanting && kind != Kind::Merchant {
            self.station_changed();
        }
        if let Some(s) = self.station.as_mut() {
            s.selected = snap.selected;
            s.start = snap.start;
            s.scroll = snap.scroll;
            s.loom.selected = snap.loom_selected;
            s.loom.scroll = snap.loom_scroll;
            s.loom.start_row = snap.loom_start_row;
            if !live_remote_merchant && snap.result.is_some() && kind != Kind::Anvil {
                s.result = snap.result.clone();
            }
        }
    }

    fn rreturn_lan_reopen_station(&mut self, conn: u32, snap: &StationUiSnapshot) -> bool {
        let Some(kind) = str_to_kind(&snap.kind) else {
            return false;
        };
        if kind == Kind::Merchant {
            return reopen_merchant_for_guest(self, conn, snap);
        }
        let Some(Some(window)) = self.lan_open_station_at(conn, kind, snap.pos, snap.inputs.clone()) else {
            return false;
        };
        if kind == Kind::Anvil && !snap.anvil_name.is_empty() {
            self.lan_station_rename(conn, &snap.anvil_name);
        }
        if kind == Kind::Stonecutter
            && let Some(sel) = snap.selected
        {
            self.lan_station_button(conn, window, sel as i32);
        }
        if kind == Kind::Loom
            && let Some(sel) = snap.loom_selected
        {
            self.lan_station_button(conn, window, sel as i32);
        }
        true
    }
}
