use super::*;
use crate::game::potions::rreturn_potions::{PotionStateExt, ThrownPotionsSnapshot};
use horizon_client::items::ItemStack;
use horizon_protocol::packets::play::OpenScreen;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct RemoteDimVisualState {
    pub level: String,
    pub level_key: mod_api::DimensionKey,
    pub dimension: horizon_protocol::registry::DimensionType,
    pub level_facts: Option<Arc<horizon_world::dimension_type::DimensionFacts>>,
    pub dimension_json: Option<serde_json::Value>,
    pub chunk_format: Arc<super::ChunkFormat>,
    pub hashed_seed: i64,
    pub flat: bool,
    pub heard_level: Option<String>,
}

#[derive(Clone)]
pub struct ClientDimVisualState {
    pub dim: Dim,
    pub shape: horizon_client::chunk::LevelShape,
    pub sky_light: bool,
    pub nether_shading: bool,
    pub biome_zoom: horizon_core::biome::BiomeZoom,
    pub remote: Option<RemoteDimVisualState>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteMiningSnapshot {
    pub destroying: Option<([i32; 3], u8, f32)>,
    pub destroying_item: Option<ItemStack>,
    pub is_destroying: bool,
    pub destroy_delay: u32,
}

const SCRUB_FENCE_CHANNEL: &str = "rreturn:fence";
const SCRUB_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

fn is_fence_packet(pkt: &C, expected: &[u8; 8]) -> bool {
    matches!(
        pkt,
        C::CustomPayload(p) if p.channel == SCRUB_FENCE_CHANNEL && p.data.as_slice() == expected
    )
}

fn should_keep_discarded_event(ev: &Event) -> bool {
    matches!(
        ev,
        Event::Disconnected { .. }
            | Event::Reconfiguring
            | Event::Reconfigured(_, _)
            | Event::Transfer { .. }
            | Event::PackPush(_)
            | Event::PackPop(_)
    ) || matches!(
        ev,
        Event::Packet(pkt)
            if matches!(&**pkt, C::Ping(_) | C::Disconnect(_) | C::ChunkBatchFinished(_))
    )
}

thread_local! {
    static REMOTE_CRAFT_TABLE_POS: RefCell<Option<(i32, [i32; 3])>> = const { RefCell::new(None) };
    static REMOTE_MERCHANT_MOB_UUID: RefCell<Option<(i32, [i32; 4])>> = const { RefCell::new(None) };
}

fn clear_remote_craft_table_pos() {
    REMOTE_CRAFT_TABLE_POS.with(|c| {
        *c.borrow_mut() = None;
    });
}

fn clear_remote_merchant_mob_uuid() {
    REMOTE_MERCHANT_MOB_UUID.with(|c| {
        *c.borrow_mut() = None;
    });
}

fn parse_uuid_str_words(s: &str) -> Option<[i32; 4]> {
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

fn extract_merchant_uuid_from_tag(tag: &horizon_core::nbt::Tag) -> Option<[i32; 4]> {
    use horizon_core::nbt::{JavaString, Tag};
    let Tag::Compound(c) = tag else {
        return None;
    };
    if let Some(Tag::Compound(he)) = c.get(&JavaString::from("hover_event"))
        && let Some(Tag::IntArray(arr)) = he.get(&JavaString::from("uuid"))
        && arr.len() == 4
    {
        return Some([arr[0], arr[1], arr[2], arr[3]]);
    }
    if let Some(Tag::String(s)) = c.get(&JavaString::from("insertion")) {
        let lossy = s.to_string_lossy();
        if let Some(words) = parse_uuid_str_words(&lossy) {
            return Some(words);
        }
    }
    None
}

pub trait RemoteExt {
    fn rreturn_reset_client_state(&mut self);
    fn rreturn_clear_remote_menu(&mut self);
    fn rreturn_clear_transient_menu_state(&mut self);
    fn rreturn_set_use_target(&mut self, target: Option<[i32; 3]>);
}

pub trait GameRemoteContainerExt {
    fn rreturn_remote_close_local_only(&mut self);
    fn rreturn_on_remote_open_screen_pre(&self, p: &OpenScreen);
    fn rreturn_craft_table_pos(&self) -> Option<[i32; 3]>;
    fn rreturn_merchant_mob_uuid(&self) -> Option<[i32; 4]>;
    fn rreturn_craft_result(&self) -> Option<ItemStack>;
    fn rreturn_set_craft_result(&mut self, item: Option<ItemStack>);
    fn rreturn_sync_player_heads(&mut self, uuids: &[u128]) -> HashMap<u128, String>;
    fn rreturn_set_remote_chat_lines(&mut self, lines: &[String]);
    fn rreturn_sync_creative_cache(&mut self);
    fn rreturn_drain_remote_until_fence(&mut self, fence_nonce: Option<u64>, discard_world_updates: bool);
    fn rreturn_is_world_loading(&self) -> bool;
    fn rreturn_remote_backlog_empty(&self) -> bool;
    fn rreturn_nether_lighting(&self) -> bool;
    fn rreturn_overworld_skybox(&self) -> bool;
    fn rreturn_ambient_light(&self) -> f32;
    fn rreturn_remote_level(&self) -> Option<String>;
    fn rreturn_lightmap_sky15_rgb(&self) -> Option<[u8; 3]>;
    fn rreturn_capture_dim_visual(&self) -> ClientDimVisualState;
    fn rreturn_needs_dim_visual_sync(&self, target_dim: Dim) -> bool;
    fn rreturn_switch_client_dim_and_chunks(
        &mut self,
        target_dim: Dim,
        visual: Option<&ClientDimVisualState>,
        new_chunks: Option<horizon_client::fast_hash::FxHashMap<(i32, i32), Arc<Chunk>>>,
        center_pos: Option<[f64; 3]>,
        clear_portal_fx: bool,
    );
    fn rreturn_clear_remote_entities_for_dim_switch(&mut self);
    fn rreturn_finish_seamless_level_load(&mut self);
    fn rreturn_portal_overlay_state(&self) -> (f32, f32);
    fn rreturn_set_portal_overlay_state(&mut self, state: (f32, f32));
    fn rreturn_forget_extra_chunks(&mut self, gone_keys: &[(i32, i32)]);
    fn rreturn_capture_remote_mining(&self) -> Option<RemoteMiningSnapshot>;
    fn rreturn_restore_remote_mining(&mut self, snap: Option<&RemoteMiningSnapshot>);
}

impl GameRemoteContainerExt for super::Game<'_> {
    fn rreturn_remote_close_local_only(&mut self) {
        clear_remote_craft_table_pos();
        clear_remote_merchant_mob_uuid();
        self.remote_close_local();
    }

    fn rreturn_is_world_loading(&self) -> bool {
        self.player.is_none()
            || self.remote_screen_up()
            || self.remote.as_ref().is_some_and(|r| {
                r.reconfiguring.is_some() || !r.loaded_sent || r.level_load.is_active()
            })
    }

    fn rreturn_remote_backlog_empty(&self) -> bool {
        self.remote.as_ref().is_none_or(|r| r.backlog.is_empty())
    }

    fn rreturn_nether_lighting(&self) -> bool {
        self.nether_lighting()
    }

    fn rreturn_overworld_skybox(&self) -> bool {
        self.overworld_skybox()
    }

    fn rreturn_ambient_light(&self) -> f32 {
        self.dimension_type().ambient_light
    }

    fn rreturn_remote_level(&self) -> Option<String> {
        self.remote.as_ref().map(|r| r.level.clone())
    }

    fn rreturn_lightmap_sky15_rgb(&self) -> Option<[u8; 3]> {
        let i = 15 * 16 * 4;
        self.renderer
            .as_ref()
            .filter(|r| r.lightmap_pixels[i + 3] == 255)
            .map(|r| [r.lightmap_pixels[i], r.lightmap_pixels[i + 1], r.lightmap_pixels[i + 2]])
    }

    fn rreturn_capture_dim_visual(&self) -> ClientDimVisualState {
        let remote = self.remote.as_ref().map(|r| {
            let dimension_json = if r.level_environment.is_some() {
                r.registries
                    .id("minecraft:dimension_type", &r.dimension.name)
                    .and_then(|idx| r.registries.dimension_json(idx))
                    .map(|(_, json)| json)
            } else {
                None
            };
            RemoteDimVisualState {
                level: r.level.clone(),
                level_key: r.level_key,
                dimension: r.dimension.clone(),
                level_facts: r.level_facts.clone(),
                dimension_json,
                chunk_format: r.chunk_format.clone(),
                hashed_seed: r.hashed_seed,
                flat: r.flat,
                heard_level: r.heard_level.clone(),
            }
        });
        ClientDimVisualState {
            dim: self.dim,
            shape: self.world.shape,
            sky_light: self.streaming.sky_light,
            nether_shading: self.streaming.nether_shading,
            biome_zoom: self.streaming.biome_zoom,
            remote,
        }
    }

    fn rreturn_needs_dim_visual_sync(&self, target_dim: Dim) -> bool {
        self.dim != target_dim
            || self.world.shape != target_dim.shape()
            || self.streaming.nether_shading != self.nether_lighting()
            || self.remote.as_ref().is_some_and(|r| {
                r.level != target_dim.id() || r.heard_level.as_deref() != Some(target_dim.id())
            })
    }

    fn rreturn_switch_client_dim_and_chunks(
        &mut self,
        target_dim: Dim,
        visual: Option<&ClientDimVisualState>,
        new_chunks: Option<horizon_client::fast_hash::FxHashMap<(i32, i32), Arc<Chunk>>>,
        center_pos: Option<[f64; 3]>,
        clear_portal_fx: bool,
    ) {
        if new_chunks.is_some() {
            let old_keys: horizon_client::fast_hash::FxHashSet<(i32, i32)> =
                self.world.chunks.keys().copied().collect();
            self.world.chunks.clear();
            self.streaming.forget_columns(&mut self.world, &old_keys);
            self.streaming.free(self.pending_uploads.take_all());
        }
        self.clear_lod();

        let (
            level_id,
            target_shape,
            target_sky_light,
            target_nether_shading,
            target_biome_zoom,
        ) = if let Some(v) = visual.filter(|v| v.dim == target_dim) {
            let lid = if let (Some(r), Some(rv)) = (self.remote.as_mut(), v.remote.as_ref()) {
                r.level = rv.level.clone();
                r.level_key = rv.level_key;
                r.dimension = rv.dimension.clone();
                r.level_facts = rv.level_facts.clone();
                let base_env = self.res.environment_of(&rv.dimension.name);
                let packed_env = self.pack.environment_of(&rv.level);
                r.level_environment = rv.dimension_json.as_ref().and_then(|json| {
                    let env =
                        horizon_client::environment::Environment::with_type(base_env, json)?;
                    Some(level_format::LevelEnvironment::with_timelines(
                        env,
                        json.clone(),
                        None,
                        &rv.level,
                        packed_env,
                    ))
                });
                r.chunk_format = rv.chunk_format.clone();
                r.hashed_seed = rv.hashed_seed;
                r.flat = rv.flat;
                r.heard_level = rv.heard_level.clone().or_else(|| Some(rv.level.clone()));
                r.resolve_clocks();
                rv.level.clone()
            } else {
                target_dim.id().to_owned()
            };
            (lid, v.shape, v.sky_light, v.nether_shading, v.biome_zoom)
        } else {
            let lid = target_dim.id().to_owned();
            let key_parsed = horizon_core::LevelKey::parse(&lid)
                .unwrap_or(horizon_core::LevelKey::OVERWORLD);
            let facts = horizon_world::dimension_type::DimensionFacts::of_level(key_parsed);
            let shape = target_dim.shape();
            let sky_light = shape.sky_light;
            let nether_shading = facts.cardinal_light
                == horizon_world::dimension_type::CardinalLight::Nether;
            let biome_zoom = self.streaming.biome_zoom;
            let packed_env = self.pack.environment_of(&lid);
            if let Some(r) = self.remote.as_mut() {
                let dim_type = r
                    .registries
                    .id("minecraft:dimension_type", &lid)
                    .map(|idx| r.registries.dimension(idx))
                    .unwrap_or_else(|| horizon_protocol::registry::DimensionType::vanilla(&lid));
                let chunk_format =
                    Arc::new(r.chunk_format.with_dimension(&dim_type).in_column(shape.column()));
                r.dimension = dim_type;
                r.level_facts = Some(Arc::new(facts.clone()));
                r.level_environment = if matches!(
                    lid.as_str(),
                    "minecraft:overworld" | "minecraft:the_nether" | "minecraft:the_end"
                ) {
                    None
                } else {
                    let base_env = self.res.environment_of(&r.dimension.name);
                    r.registries
                        .id("minecraft:dimension_type", &r.dimension.name)
                        .and_then(|idx| r.registries.dimension_json(idx))
                        .and_then(|(_, json)| {
                            let env = horizon_client::environment::Environment::with_type(
                                base_env, &json,
                            )?;
                            Some(level_format::LevelEnvironment::with_timelines(
                                env,
                                json,
                                None,
                                &lid,
                                packed_env,
                            ))
                        })
                };
                r.chunk_format = chunk_format;
                r.level = lid.clone();
                r.level_key = mod_api::__private::dimension_key(&lid);
                r.heard_level = Some(lid.clone());
                r.resolve_clocks();
            }
            (lid, shape, sky_light, nether_shading, biome_zoom)
        };

        let dim_changed = self.dim != target_dim;
        self.dim = target_dim;
        self.world.shape = target_shape;
        self.streaming.sky_light = target_sky_light;
        self.streaming.nether_shading = target_nether_shading;
        self.streaming.biome_zoom = target_biome_zoom;
        self.streaming.relight_resent = self.remote.as_ref().is_some_and(|r| r.quiet_commands);
        self.audio.set_world(&level_id);
        if dim_changed {
            self.ambience.moodiness = 0.0;
            let (music, _) = self.situational_music();
            self.music.stop_playing(music.as_ref(), &mut self.audio);
            if clear_portal_fx {
                self.screen_fx.o_portal = 0.0;
                self.screen_fx.portal = 0.0;
                self.portals.player = Default::default();
            }
        }

        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_sections(self.world.layout());
        }

        let center = center_pos
            .map(|p| ((p[0].floor() as i32) >> 4, (p[2].floor() as i32) >> 4))
            .or_else(|| {
                self.player
                    .as_ref()
                    .map(|p| ((p.position.x.floor() as i32) >> 4, (p.position.z.floor() as i32) >> 4))
            })
            .unwrap_or((0, 0));
        self.streaming.center = center;
        if let Some(r) = self.remote.as_mut() {
            r.chunk_center = center;
        }

        if let Some(chunks) = new_chunks {
            let prev_generated = self.streaming.generated_total;
            for (_, chunk_arc) in chunks {
                self.streaming
                    .insert_remote(&mut self.world, Arc::unwrap_or_clone(chunk_arc));
            }
            self.streaming.generated_total = prev_generated;
        }
        self.streaming.reload_sections(&mut self.world);
        self.world.revision = self.world.revision.wrapping_add(1);
    }

    fn rreturn_clear_remote_entities_for_dim_switch(&mut self) {
        self.mobs.clear();
        self.mob_index = Default::default();
        self.dropped_index = Default::default();
        self.falling_index = Default::default();
        self.orb_index = Default::default();
        self.tnt_index = Default::default();
        self.dropped.clear();
        self.orbs.clear();
        self.tnts.clear();
        self.falling.clear();
        self.boats.clear();
        self.carts.clear();
        self.creatures.projectiles.clear();
        self.crystals.clear();
        self.paintings.clear();
        self.item_frames.clear();
        self.armor_stands.clear();
        self.cushions.clear();
        self.others.clear();
        self.dragon.discard();
        self.tridents.clear();
        self.rockets.clear();
        self.breath_clouds.clear();
        self.fangs.list.clear();
        self.potions
            .rreturn_restore_thrown(&ThrownPotionsSnapshot::default());
        self.clear_remote_objects();
        self.clear_remote_projectiles();
        self.clear_client_particles();
        if let Some(r) = self.remote.as_mut() {
            r.entities.clear();
            r.passenger_vehicles.clear();
            r.lerps.clear();
            r.cart_lerps.clear();
            r.stepped.clear();
            r.head_lerps.clear();
            r.pending_items.clear();
            r.predictions.clear();
        }
    }

    fn rreturn_finish_seamless_level_load(&mut self) {
        if let Some(r) = self.remote.as_mut() {
            r.level_load.finish();
            if !r.loaded_sent {
                r.loaded_sent = true;
                self.send(S::PlayerLoaded(Empty));
            }
        }
    }

    fn rreturn_portal_overlay_state(&self) -> (f32, f32) {
        (self.screen_fx.o_portal, self.screen_fx.portal)
    }

    fn rreturn_set_portal_overlay_state(&mut self, state: (f32, f32)) {
        self.screen_fx.o_portal = state.0;
        self.screen_fx.portal = state.1;
    }

    fn rreturn_forget_extra_chunks(&mut self, gone_keys: &[(i32, i32)]) {
        if gone_keys.is_empty() {
            return;
        }
        let mut gone: horizon_client::fast_hash::FxHashSet<(i32, i32)> =
            gone_keys.iter().copied().collect();
        self.forget_remote_columns(&mut gone, false);
    }

    fn rreturn_on_remote_open_screen_pre(&self, p: &OpenScreen) {
        let menu_name = self.remote.as_ref().and_then(|r| {
            r.builtin
                .get("minecraft:menu")?
                .name(p.menu)
                .map(str::to_owned)
        });
        if menu_name.as_deref() == Some("minecraft:crafting") {
            let pos = self.remote.as_ref().and_then(|r| {
                r.menu_extra
                    .as_ref()
                    .filter(|e| e.window == p.container)
                    .and_then(|e| e.pos)
                    .or(r.use_target)
            });
            REMOTE_CRAFT_TABLE_POS.with(|c| {
                *c.borrow_mut() = pos.map(|coords| (p.container, coords));
            });
            clear_remote_merchant_mob_uuid();
        } else if menu_name.as_deref() == Some("minecraft:merchant") {
            clear_remote_craft_table_pos();
            let uuid = extract_merchant_uuid_from_tag(&p.title);
            REMOTE_MERCHANT_MOB_UUID.with(|c| {
                *c.borrow_mut() = uuid.map(|words| (p.container, words));
            });
        } else {
            clear_remote_craft_table_pos();
            clear_remote_merchant_mob_uuid();
        }
    }

    fn rreturn_merchant_mob_uuid(&self) -> Option<[i32; 4]> {
        let win = self
            .remote
            .as_ref()
            .and_then(|r| r.menu.as_ref())
            .filter(|(_, name)| name == "minecraft:merchant")
            .map(|(id, _)| *id)?;
        REMOTE_MERCHANT_MOB_UUID.with(|c| {
            c.borrow()
                .filter(|(saved_win, _)| *saved_win == win)
                .map(|(_, uuid)| uuid)
        })
    }

    fn rreturn_craft_table_pos(&self) -> Option<[i32; 3]> {
        if self.craft_table.is_some() {
            return self.craft_table;
        }
        if self.craft_size < 3 {
            return None;
        }
        let win = self
            .remote
            .as_ref()
            .and_then(|r| r.menu.as_ref())
            .filter(|(_, name)| name == "minecraft:crafting")
            .map(|(w, _)| *w)?;
        REMOTE_CRAFT_TABLE_POS.with(|c| {
            c.borrow()
                .filter(|(stored_w, _)| *stored_w == win)
                .map(|(_, pos)| pos)
        })
    }

    fn rreturn_craft_result(&self) -> Option<ItemStack> {
        self.remote.as_ref().and_then(|r| r.craft_result.clone())
    }

    fn rreturn_set_craft_result(&mut self, item: Option<ItemStack>) {
        if let Some(r) = self.remote.as_mut() {
            r.craft_result = item;
        }
    }

    fn rreturn_sync_player_heads(&mut self, uuids: &[u128]) -> HashMap<u128, String> {
        self.flush_skin_slots();
        let tab_skins: HashMap<u128, String> = self
            .remote_tab_players()
            .map(|(players, _, _)| players.into_iter().map(|p| (p.uuid, p.skin)).collect())
            .unwrap_or_default();
        let local_uuid = self.level.player_uuid.map_or(0, |u| {
            u.iter()
                .fold(0u128, |a, &w| (a << 32) | u128::from(w as u32))
        });

        let mut out = HashMap::with_capacity(uuids.len());
        for &uuid in uuids {
            let mut skin = if let Some(raw) = tab_skins.get(&uuid) {
                self.face_skin(uuid, raw)
            } else if uuid == local_uuid {
                if let Some((rgba, _)) = horizon_client::skins::offline_skin() {
                    const OFFLINE: &str = "horizon/offline_skin";
                    if !self.skin_slots.contains(OFFLINE)
                        || !self.gui.atlas.sprites.contains_key(OFFLINE)
                    {
                        self.store_skin(OFFLINE.into(), rgba.clone());
                    }
                    if self.gui.atlas.sprites.contains_key(OFFLINE) {
                        OFFLINE.to_owned()
                    } else {
                        horizon_client::tab_list::default_skin(uuid).to_owned()
                    }
                } else {
                    horizon_client::tab_list::default_skin(uuid).to_owned()
                }
            } else {
                horizon_client::tab_list::default_skin(uuid).to_owned()
            };
            if !self.gui.atlas.sprites.contains_key(&skin) {
                skin = horizon_client::tab_list::default_skin(uuid).to_owned();
            }
            out.insert(uuid, skin);
        }
        out
    }

    fn rreturn_set_remote_chat_lines(&mut self, lines: &[String]) {
        if let Some(r) = self.remote.as_mut() {
            let now = Instant::now();
            r.chat = lines.iter().map(|s| (s.clone(), now)).collect();
        }
    }

    fn rreturn_sync_creative_cache(&mut self) {
        self.remote_synced();
    }

    fn rreturn_drain_remote_until_fence(
        &mut self,
        fence_nonce: Option<u64>,
        discard_world_updates: bool,
    ) {
        let Some(_) = self.remote.as_ref() else {
            return;
        };
        let fence_bytes = fence_nonce.map(u64::to_le_bytes);
        let deadline = Instant::now() + SCRUB_DRAIN_TIMEOUT;
        let mut seen_fence = false;
        let mut post_fence: VecDeque<(Received, Instant)> = VecDeque::new();

        if discard_world_updates {
            let mut deferred_keep: VecDeque<(Event, Option<horizon_client::net::ingress::ReceiveLease<Event>>)> = VecDeque::new();
            let pre_backlog = self.remote.as_mut().map(|r| {
                r.backlog_since = None;
                std::mem::take(&mut r.backlog)
            });
            if let Some(mut pre) = pre_backlog {
                while let Some((item, _)) = pre.pop_front() {
                    match item {
                        Received::Chunk(_, _) => {
                            while Instant::now() < deadline {
                                match self.remote.as_ref().map(|r| r.decoder.next(Ingress::Tick)) {
                                    Some(Next::Decoding) => {
                                        std::thread::sleep(Duration::from_millis(1));
                                    }
                                    Some(Next::Ready(_) | Next::Lost) | None => break,
                                }
                            }
                        }
                        Received::Event(ev, credit) => {
                            if !seen_fence
                                && let Some(expected) = fence_bytes.as_ref()
                                && matches!(&ev, Event::Packet(pkt) if is_fence_packet(pkt, expected))
                            {
                                seen_fence = true;
                                while let Some(tail) = pre.pop_front() {
                                    post_fence.push_back(tail);
                                }
                                break;
                            }
                            if should_keep_discarded_event(&ev) {
                                deferred_keep.push_back((ev, credit));
                            }
                        }
                        Received::Bundle(parts, credit) => {
                            let mut lease = Some(credit);
                            let mut tail_parts = Vec::new();
                            for part in parts {
                                match part {
                                    super::super::raw_backlog::BundlePart::Chunk(fmt) => {
                                        if seen_fence {
                                            tail_parts.push(
                                                super::super::raw_backlog::BundlePart::Chunk(fmt),
                                            );
                                        } else {
                                            while Instant::now() < deadline {
                                                match self
                                                    .remote
                                                    .as_ref()
                                                    .map(|r| r.decoder.next(Ingress::Tick))
                                                {
                                                    Some(Next::Decoding) => {
                                                        std::thread::sleep(Duration::from_millis(1));
                                                    }
                                                    Some(Next::Ready(_) | Next::Lost) | None => {
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    super::super::raw_backlog::BundlePart::Event(ev) => {
                                        if seen_fence {
                                            tail_parts.push(
                                                super::super::raw_backlog::BundlePart::Event(ev),
                                            );
                                        } else if let Some(expected) = fence_bytes.as_ref()
                                            && matches!(&ev, Event::Packet(pkt) if is_fence_packet(pkt, expected))
                                        {
                                            seen_fence = true;
                                        } else if should_keep_discarded_event(&ev) {
                                            deferred_keep.push_back((ev, lease.take()));
                                        }
                                    }
                                }
                            }
                            if !tail_parts.is_empty() {
                                let ts = Instant::now();
                                if let Some(l) = lease.take() {
                                    post_fence.push_back((Received::Bundle(tail_parts, l), ts));
                                } else {
                                    for p in tail_parts {
                                        match p {
                                            super::super::raw_backlog::BundlePart::Chunk(fmt) => {
                                                post_fence
                                                    .push_back((Received::Chunk(fmt, None), ts));
                                            }
                                            super::super::raw_backlog::BundlePart::Event(ev) => {
                                                post_fence
                                                    .push_back((Received::Event(ev, None), ts));
                                            }
                                        }
                                    }
                                }
                            }
                            if seen_fence {
                                while let Some(tail) = pre.pop_front() {
                                    post_fence.push_back(tail);
                                }
                                break;
                            }
                        }
                    }
                }
            }

            while !seen_fence && Instant::now() < deadline {
                let batch = match self.remote.as_ref() {
                    Some(r) => r.session.poll(),
                    None => break,
                };
                if batch.is_empty() {
                    if fence_bytes.is_none() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let now = Instant::now();
                for receipt in batch {
                    let (ev, credit) = receipt.into_parts();
                    if !seen_fence {
                        match ev {
                            Event::Bundle(bundle) => {
                                let mut lease = Some(credit);
                                let mut tail_events = Vec::new();
                                for bev in Vec::from(bundle) {
                                    if seen_fence {
                                        tail_events.push(bev);
                                    } else if let Some(expected) = fence_bytes.as_ref()
                                        && matches!(&bev, Event::Packet(pkt) if is_fence_packet(pkt, expected))
                                    {
                                        seen_fence = true;
                                    } else if should_keep_discarded_event(&bev) {
                                        deferred_keep.push_back((bev, lease.take()));
                                    }
                                }
                                if !tail_events.is_empty()
                                    && let Some(r) = self.remote.as_ref()
                                {
                                    for bev in tail_events {
                                        let l = lease.take();
                                        let rec = match bev {
                                            Event::Packet(p)
                                                if matches!(*p, C::LevelChunkWithLight(_)) =>
                                            {
                                                match r.decoder.submit(r.chunk_format.clone(), p) {
                                                    None => {
                                                        Received::Chunk(r.chunk_format.clone(), l)
                                                    }
                                                    Some(p) => Received::Event(Event::Packet(p), l),
                                                }
                                            }
                                            other => Received::Event(other, l),
                                        };
                                        post_fence.push_back((rec, now));
                                    }
                                }
                            }
                            ev => {
                                if let Some(expected) = fence_bytes.as_ref()
                                    && matches!(&ev, Event::Packet(pkt) if is_fence_packet(pkt, expected))
                                {
                                    seen_fence = true;
                                    continue;
                                }
                                if should_keep_discarded_event(&ev) {
                                    deferred_keep.push_back((ev, Some(credit)));
                                }
                            }
                        }
                    } else if let Some(r) = self.remote.as_ref() {
                        let received = match ev {
                            Event::Bundle(bundle) => {
                                let mut parts = Vec::with_capacity(bundle.len());
                                for bev in Vec::from(bundle) {
                                    match bev {
                                        Event::Packet(p)
                                            if matches!(*p, C::LevelChunkWithLight(_)) =>
                                        {
                                            match r.decoder.submit(r.chunk_format.clone(), p) {
                                                None => parts.push(
                                                    super::super::raw_backlog::BundlePart::Chunk(
                                                        r.chunk_format.clone(),
                                                    ),
                                                ),
                                                Some(p) => parts.push(
                                                    super::super::raw_backlog::BundlePart::Event(
                                                        Event::Packet(p),
                                                    ),
                                                ),
                                            }
                                        }
                                        other => parts.push(
                                            super::super::raw_backlog::BundlePart::Event(other),
                                        ),
                                    }
                                }
                                Received::Bundle(parts, credit)
                            }
                            Event::Packet(p) if matches!(*p, C::LevelChunkWithLight(_)) => {
                                match r.decoder.submit(r.chunk_format.clone(), p) {
                                    None => Received::Chunk(r.chunk_format.clone(), Some(credit)),
                                    Some(p) => Received::Event(Event::Packet(p), Some(credit)),
                                }
                            }
                            event => Received::Event(event, Some(credit)),
                        };
                        post_fence.push_back((received, now));
                    }
                }
                if seen_fence || fence_bytes.is_none() {
                    break;
                }
            }

            if let Some(r) = self.remote.as_mut() {
                let keep_at = Instant::now();
                r.predictions.clear();
                r.backlog.clear();
                for (ev, credit) in deferred_keep {
                    r.backlog.push_back((Received::Event(ev, credit), keep_at));
                }
                r.backlog.extend(post_fence);
                r.backlog_since = r.backlog.front().map(|(_, t)| *t);
            }
            return;
        }

        loop {
            if let Some(r) = self.remote.as_mut() {
                let mut events = std::mem::take(&mut r.backlog);
                if !seen_fence {
                    r.receive_credited_backlog(&mut events);
                    if let Some(expected) = fence_bytes.as_ref()
                        && let Some(pos) = events.iter().position(|(item, _)| {
                            matches!(item, Received::Event(Event::Packet(pkt), _) if is_fence_packet(pkt, expected))
                        })
                    {
                        seen_fence = true;
                        let mut tail = events.split_off(pos);
                        let _ = tail.pop_front();
                        post_fence.extend(tail);
                    }
                }
                r.backlog_since = events.front().map(|(_, t)| *t);
                r.backlog = events;
            }
            while self.remote.as_ref().is_some_and(|r| !r.backlog.is_empty())
                && Instant::now() < deadline
            {
                let _ = self.poll_remote_events(Ingress::Tick);
                if self.remote.as_ref().is_some_and(|r| !r.backlog.is_empty()) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            let backlog_empty = self.remote.as_ref().is_none_or(|r| r.backlog.is_empty());
            if ((fence_bytes.is_none() || seen_fence) && backlog_empty)
                || Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }

        if let Some(r) = self.remote.as_mut() {
            r.backlog.extend(post_fence);
            r.backlog_since = r.backlog.front().map(|(_, t)| *t);
        }
    }

    fn rreturn_capture_remote_mining(&self) -> Option<RemoteMiningSnapshot> {
        let r = self.remote.as_ref()?;
        Some(RemoteMiningSnapshot {
            destroying: r.destroying,
            destroying_item: r.destroying_item.clone(),
            is_destroying: r.is_destroying,
            destroy_delay: r.destroy_delay,
        })
    }

    fn rreturn_restore_remote_mining(&mut self, snap: Option<&RemoteMiningSnapshot>) {
        if let Some(r) = self.remote.as_mut() {
            r.stop_mining = false;
            if let Some(s) = snap {
                r.destroying = s.destroying;
                r.destroying_item = s.destroying_item.clone();
                r.is_destroying = s.is_destroying;
                r.destroy_delay = s.destroy_delay;
            } else {
                r.destroying = None;
                r.destroying_item = None;
                r.is_destroying = false;
                r.destroy_delay = 0;
            }
        }
    }
}

impl RemoteExt for Remote {
    fn rreturn_set_use_target(&mut self, target: Option<[i32; 3]>) {
        self.use_target = target;
    }

    fn rreturn_clear_remote_menu(&mut self) {
        clear_remote_craft_table_pos();
        clear_remote_merchant_mob_uuid();
        self.menu = ClientMenu::default();
        self.craft_result = None;
        self.menu_title = None;
        self.menu_extra = None;
    }

    fn rreturn_clear_transient_menu_state(&mut self) {
        clear_remote_craft_table_pos();
        clear_remote_merchant_mob_uuid();
        self.menu = ClientMenu::default();
        self.craft_result = None;
        self.menu_title = None;
        self.menu_extra = None;
        self.use_target = None;
        self.pending_keys.clear();
    }

    fn rreturn_reset_client_state(&mut self) {
        clear_remote_craft_table_pos();
        clear_remote_merchant_mob_uuid();
        self.camera = None;
        self.use_item = None;
        self.predictions.clear();
        self.menu = ClientMenu::default();
        self.craft_result = None;
        self.menu_title = None;
        self.use_target = None;
        self.menu_extra = None;
        self.lerps.clear();
        self.cart_lerps.clear();
        self.stepped.clear();
        self.head_lerps.clear();
        self.ghast_dismount = None;
        self.pending_items.clear();
        self.flash_on_set_health = false;
        self.destroying = None;
        self.destroying_item = None;
        self.is_destroying = false;
        self.destroy_delay = 0;
        self.pending_keys.clear();
        self.swap_answer = [false; 2];
        self.stop_mining = false;
        self.placing = None;
        self.death_message = None;
        self.splash_sound = Default::default();
    }
}
