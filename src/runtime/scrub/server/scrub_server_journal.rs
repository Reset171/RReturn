use super::super::{Dim, Game};
use super::snapshots::*;
use super::types::*;
use horizon_client::{
    chunk::Chunk,
    containers::BlockEntity,
    fast_hash::FxHashMap,
};
use horizon_core::{
    geometry::Vec3,
    nbt::Tag,
    position::ChunkPos,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub fn in_chunk(pos: Vec3, cx: i32, cz: i32) -> bool {
    (pos.x.floor() as i32 >> 4) == cx && (pos.z.floor() as i32 >> 4) == cz
}

pub fn in_chunk_arr(pos: [f64; 3], cx: i32, cz: i32) -> bool {
    (pos[0].floor() as i32 >> 4) == cx && (pos[2].floor() as i32 >> 4) == cz
}

pub fn in_chunk_block(pos: [i32; 3], cx: i32, cz: i32) -> bool {
    (pos[0] >> 4) == cx && (pos[2] >> 4) == cz
}

pub fn capture_chunk_entities_active(game: &Game<'_>, cx: i32, cz: i32) -> UnloadedChunkEntities {
    let mut out = UnloadedChunkEntities::default();
    let mut ids = HashSet::new();
    for m in game.mobs.iter() {
        if !m.removed && in_chunk(m.position, cx, cz) {
            ids.insert(m.id);
            out.mobs.push(m.clone());
        }
    }
    for d in game.dropped.iter() {
        if in_chunk(d.position, cx, cz) {
            ids.insert(d.id);
            out.dropped.push(d.clone());
        }
    }
    for o in game.orbs.iter() {
        if in_chunk(o.position, cx, cz) {
            ids.insert(o.id);
            out.orbs.push(o.clone());
        }
    }
    for p in game.creatures.projectiles.iter() {
        if in_chunk(p.position, cx, cz) {
            ids.insert(p.id);
            out.projectiles.push(p.clone());
        }
    }
    for b in game.boats.iter() {
        if in_chunk(b.position, cx, cz) {
            ids.insert(b.id);
            out.boats.push(b.clone());
        }
    }
    for c in game.carts.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.carts.push(c.clone());
        }
    }
    for t in game.tnts.iter() {
        if in_chunk(t.position, cx, cz) {
            ids.insert(t.id);
            out.tnts.push(t.clone());
        }
    }
    for f in game.falling.iter() {
        if in_chunk(f.position, cx, cz) {
            ids.insert(f.id);
            out.falling.push((**f).clone());
        }
    }
    for p in game.paintings.iter() {
        if in_chunk_block(p.pos, cx, cz) {
            ids.insert(p.id);
            out.paintings.push(p.clone());
        }
    }
    for f in game.item_frames.iter() {
        if in_chunk_block(f.pos, cx, cz) {
            ids.insert(f.id);
            out.item_frames.push(f.clone());
        }
    }
    for a in game.armor_stands.iter() {
        if in_chunk(a.position, cx, cz) {
            ids.insert(a.id);
            out.armor_stands.push(a.clone());
        }
    }
    for c in game.cushions.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.cushions.push(c.clone());
        }
    }
    for c in game.crystals.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.crystals.push(c.clone());
        }
    }
    let registry = game.pack.assets.registry;
    for t in game.tridents.iter() {
        if in_chunk(t.position, cx, cz) {
            ids.insert(t.id);
            let uuid = game.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&t.id);
            out.tridents.push(TridentSnapshot {
                join: t.join,
                id: t.id,
                nbt: t.to_nbt(uuid, registry, raw),
                previous: t.previous,
                in_ground_time: t.in_ground_time,
                no_physics: t.no_physics,
                owner: t.owner,
                guest: t.guest,
            });
        }
    }
    for r in game.rockets.iter() {
        if in_chunk(r.position, cx, cz) {
            ids.insert(r.id);
            let uuid = game.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&r.id);
            out.rockets.push(RocketSnapshot {
                id: r.id,
                nbt: r.to_nbt(uuid, None, raw),
                attached: r.attached,
                guest: r.guest,
                owner: r.owner,
                attached_to: r.attached_to,
            });
        }
    }
    for c in game.breath_clouds.iter() {
        if in_chunk_arr(c.at, cx, cz) {
            ids.insert(c.id);
            let uuid = game.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = game.persist.raw.get(&c.id);
            out.breath_clouds.push(BreathSnapshot {
                id: c.id,
                nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                at: c.at,
                motion: c.motion,
                radius: c.radius,
                age: c.age,
                duration: c.duration,
                from_dragon: c.from_dragon,
                potion_none: c.potion.is_none(),
                victims: c.victims.clone(),
            });
        }
    }
    for f in game.fangs.list.iter() {
        if in_chunk_arr(f.pos, cx, cz) {
            ids.insert(f.id);
            out.fangs.push(f.clone());
        }
    }
    for s in game.ominous_spawners.iter() {
        if in_chunk_arr(s.position, cx, cz) {
            ids.insert(s.id);
            out.ominous_spawners.push((
                s.id,
                horizon_client::entity_nbt::ominous_item_spawner_to_nbt(
                    &s.item,
                    Vec3::new(s.position[0], s.position[1], s.position[2]),
                    s.spawn_item_after,
                    s.uuid,
                    s.raw.as_deref(),
                ),
            ));
        }
    }
    for id in ids {
        if let Some(&u) = game.persist.uuids.get(&id) {
            out.persist_uuids.insert(id, u);
        }
        if let Some(tag) = game.persist.raw.get(&id) {
            out.persist_raw.insert(id, tag.clone());
        }
        if let Some(slots) = game.persist.passenger_slots.get(&id) {
            out.persist_passenger_slots.insert(id, slots.clone());
        }
    }
    out
}

pub fn capture_chunk_entities_parked(
    game: &Game<'_>,
    p: &crate::game::levels::Parked,
    cx: i32,
    cz: i32,
) -> UnloadedChunkEntities {
    let mut out = UnloadedChunkEntities::default();
    let mut ids = HashSet::new();
    for m in p.mobs.iter() {
        if !m.removed && in_chunk(m.position, cx, cz) {
            ids.insert(m.id);
            out.mobs.push(m.clone());
        }
    }
    for d in p.dropped.iter() {
        if in_chunk(d.position, cx, cz) {
            ids.insert(d.id);
            out.dropped.push(d.clone());
        }
    }
    for o in p.orbs.iter() {
        if in_chunk(o.position, cx, cz) {
            ids.insert(o.id);
            out.orbs.push(o.clone());
        }
    }
    for pr in p.projectiles.iter() {
        if in_chunk(pr.position, cx, cz) {
            ids.insert(pr.id);
            out.projectiles.push(pr.clone());
        }
    }
    for b in p.boats.iter() {
        if in_chunk(b.position, cx, cz) {
            ids.insert(b.id);
            out.boats.push(b.clone());
        }
    }
    for c in p.carts.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.carts.push(c.clone());
        }
    }
    for t in p.tnts.iter() {
        if in_chunk(t.position, cx, cz) {
            ids.insert(t.id);
            out.tnts.push(t.clone());
        }
    }
    for f in p.falling.iter() {
        if in_chunk(f.position, cx, cz) {
            ids.insert(f.id);
            out.falling.push((**f).clone());
        }
    }
    for pa in p.paintings.iter() {
        if in_chunk_block(pa.pos, cx, cz) {
            ids.insert(pa.id);
            out.paintings.push(pa.clone());
        }
    }
    for f in p.item_frames.iter() {
        if in_chunk_block(f.pos, cx, cz) {
            ids.insert(f.id);
            out.item_frames.push(f.clone());
        }
    }
    for a in p.armor_stands.iter() {
        if in_chunk(a.position, cx, cz) {
            ids.insert(a.id);
            out.armor_stands.push(a.clone());
        }
    }
    for c in p.cushions.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.cushions.push(c.clone());
        }
    }
    for c in p.crystals.iter() {
        if in_chunk(c.position, cx, cz) {
            ids.insert(c.id);
            out.crystals.push(c.clone());
        }
    }
    let registry = game.pack.assets.registry;
    for t in p.tridents.iter() {
        if in_chunk(t.position, cx, cz) {
            ids.insert(t.id);
            let uuid = p.persist.uuids.get(&t.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&t.id);
            out.tridents.push(TridentSnapshot {
                join: t.join,
                id: t.id,
                nbt: t.to_nbt(uuid, registry, raw),
                previous: t.previous,
                in_ground_time: t.in_ground_time,
                no_physics: t.no_physics,
                owner: t.owner,
                guest: t.guest,
            });
        }
    }
    for r in p.rockets.iter() {
        if in_chunk(r.position, cx, cz) {
            ids.insert(r.id);
            let uuid = p.persist.uuids.get(&r.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&r.id);
            out.rockets.push(RocketSnapshot {
                id: r.id,
                nbt: r.to_nbt(uuid, None, raw),
                attached: r.attached,
                guest: r.guest,
                owner: r.owner,
                attached_to: r.attached_to,
            });
        }
    }
    for c in p.breath_clouds.iter() {
        if in_chunk_arr(c.at, cx, cz) {
            ids.insert(c.id);
            let uuid = p.persist.uuids.get(&c.id).copied().unwrap_or([0; 4]);
            let raw = p.persist.raw.get(&c.id);
            out.breath_clouds.push(BreathSnapshot {
                id: c.id,
                nbt: super::super::potions::potion_cloud_to_nbt(c, uuid, raw),
                at: c.at,
                motion: c.motion,
                radius: c.radius,
                age: c.age,
                duration: c.duration,
                from_dragon: c.from_dragon,
                potion_none: c.potion.is_none(),
                victims: c.victims.clone(),
            });
        }
    }
    for f in p.fangs.list.iter() {
        if in_chunk_arr(f.pos, cx, cz) {
            ids.insert(f.id);
            out.fangs.push(f.clone());
        }
    }
    for s in p.ominous_spawners.iter() {
        if in_chunk_arr(s.position, cx, cz) {
            ids.insert(s.id);
            out.ominous_spawners.push((
                s.id,
                horizon_client::entity_nbt::ominous_item_spawner_to_nbt(
                    &s.item,
                    Vec3::new(s.position[0], s.position[1], s.position[2]),
                    s.spawn_item_after,
                    s.uuid,
                    s.raw.as_deref(),
                ),
            ));
        }
    }
    for id in ids {
        if let Some(&u) = p.persist.uuids.get(&id) {
            out.persist_uuids.insert(id, u);
        }
        if let Some(tag) = p.persist.raw.get(&id) {
            out.persist_raw.insert(id, tag.clone());
        }
        if let Some(slots) = p.persist.passenger_slots.get(&id) {
            out.persist_passenger_slots.insert(id, slots.clone());
        }
    }
    out
}

#[derive(Clone)]
pub enum BaselineData {
    Live {
        chunk: Arc<Chunk>,
        block_entities: Vec<((i32, i32, i32), BlockEntity)>,
        block_names: Vec<((i32, i32, i32), Tag)>,
        entities: UnloadedChunkEntities,
    },
    Sealed(Arc<Vec<u8>>),
}

#[derive(Clone)]
pub struct ChunkBaseline {
    pub first_seen_tick: i64,
    pub data: BaselineData,
}

impl ChunkBaseline {
    pub fn live_chunk(&self) -> Option<&Arc<Chunk>> {
        match &self.data {
            BaselineData::Live { chunk, .. } => Some(chunk),
            BaselineData::Sealed(_) => None,
        }
    }
}

#[derive(Clone)]
pub struct ChunkHistoryEntry {
    pub tick: i64,
    pub chunk: Arc<Chunk>,
    pub block_entities: Vec<((i32, i32, i32), BlockEntity)>,
    pub block_names: Vec<((i32, i32, i32), Tag)>,
    pub entities: UnloadedChunkEntities,
}

#[derive(Default)]
pub struct UnloadedChunkJournal {
    pub baselines: FxHashMap<(Dim, i32, i32), ChunkBaseline>,
    pub last_seen_chunks: FxHashMap<(Dim, i32, i32), Arc<Chunk>>,
    pub last_modified_tick: FxHashMap<(Dim, i32, i32), i64>,
    pub history: FxHashMap<(Dim, i32, i32), Vec<ChunkHistoryEntry>>,
    pub unloaded_set: HashSet<(Dim, i32, i32)>,
    pub region_first_seen: FxHashMap<PathBuf, i64>,
    pub regions_initialized: bool,
    pub dirty_rev: u64,
    touch_cursors: HashMap<Dim, (u64, u64)>,
}

impl UnloadedChunkJournal {
    pub fn clear(&mut self) {
        self.baselines.clear();
        self.last_seen_chunks.clear();
        self.last_modified_tick.clear();
        self.history.clear();
        self.unloaded_set.clear();
        self.region_first_seen.clear();
        self.regions_initialized = false;
        self.dirty_rev = self.dirty_rev.wrapping_add(1);
        self.touch_cursors.clear();
    }

    pub fn scan_regions(&mut self, world_root: &Path, now_tick: i64) {
        let mut changed = false;
        let is_init = !self.regions_initialized;
        let mark_tick = if is_init {
            self.regions_initialized = true;
            i64::MIN
        } else {
            now_tick
        };
        let subfolders = ["region", "entities", "poi"];
        let dims = [
            "dimensions/minecraft/overworld",
            "dimensions/minecraft/the_nether",
            "dimensions/minecraft/the_end",
        ];
        for dim_path in dims {
            for sub in subfolders {
                let rdir = world_root.join(dim_path).join(sub);
                if let Ok(entries) = fs::read_dir(rdir) {
                    for e in entries.flatten() {
                        let p = e.path();
                        if p.is_file() && !self.region_first_seen.contains_key(&p) {
                            self.region_first_seen.insert(p, mark_tick);
                            if !is_init {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        if changed {
            self.dirty_rev = self.dirty_rev.wrapping_add(1);
        }
    }

    fn collect_chunk_bes(
        world: &horizon_client::world::World,
        cx: i32,
        cz: i32,
    ) -> (Vec<((i32, i32, i32), BlockEntity)>, Vec<((i32, i32, i32), Tag)>) {
        let mut bes = Vec::new();
        let mut names = Vec::new();
        for &pos in world.block_entities.in_chunk((cx, cz)) {
            if let Some(be) = world.block_entities.get(&pos) {
                bes.push((pos, be.clone()));
            }
            if let Some(tag) = world.block_names.get(&pos) {
                names.push((pos, tag.clone()));
            }
        }
        (bes, names)
    }

    fn chunks_differ(a: &Arc<Chunk>, b: &Arc<Chunk>) -> bool {
        if Arc::ptr_eq(a, b) {
            return false;
        }
        if a.sections.len() != b.sections.len() {
            return true;
        }
        a.sections.iter().zip(b.sections.iter()).any(|(sa, sb)| {
            !Arc::ptr_eq(sa, sb) && (sa.blocks != sb.blocks || sa.biomes != sb.biomes)
        })
    }

    fn observe_chunk_active(
        &mut self,
        game: &Game<'_>,
        cx: i32,
        cz: i32,
        chunk: &Arc<Chunk>,
        tick: i64,
    ) {
        let key = (game.dim, cx, cz);
        self.unloaded_set.remove(&key);
        if !self.baselines.contains_key(&key) {
            let (block_entities, block_names) = Self::collect_chunk_bes(&game.world, cx, cz);
            let entities = capture_chunk_entities_active(game, cx, cz);
            self.baselines.insert(
                key,
                ChunkBaseline {
                    first_seen_tick: tick,
                    data: BaselineData::Live {
                        chunk: Arc::clone(chunk),
                        block_entities,
                        block_names,
                        entities,
                    },
                },
            );
            self.last_seen_chunks.insert(key, Arc::clone(chunk));
        } else if let Some(prev) = self.last_seen_chunks.get(&key) {
            if !Arc::ptr_eq(prev, chunk) {
                let first_mod = !self.last_modified_tick.contains_key(&key);
                let in_hist = self.history.contains_key(&key);
                self.last_modified_tick.insert(key, tick);
                self.last_seen_chunks.insert(key, Arc::clone(chunk));
                if let Some(b) = self.baselines.get_mut(&key) {
                    let _ = seal_chunk_baseline(game, game.dim, cx, cz, b);
                }
                if first_mod || in_hist {
                    self.dirty_rev = self.dirty_rev.wrapping_add(1);
                }
            }
        } else {
            let changed_since_unload = self
                .history
                .get(&key)
                .and_then(|h| h.last())
                .is_some_and(|e| Self::chunks_differ(&e.chunk, chunk));
            if changed_since_unload {
                self.last_modified_tick.insert(key, tick);
                self.dirty_rev = self.dirty_rev.wrapping_add(1);
            }
            self.last_seen_chunks.insert(key, Arc::clone(chunk));
        }
    }

    fn observe_chunk_parked(
        &mut self,
        game: &Game<'_>,
        dim: Dim,
        parked: &crate::game::levels::Parked,
        cx: i32,
        cz: i32,
        chunk: &Arc<Chunk>,
        tick: i64,
    ) {
        let key = (dim, cx, cz);
        self.unloaded_set.remove(&key);
        if !self.baselines.contains_key(&key) {
            let (block_entities, block_names) = Self::collect_chunk_bes(&parked.world, cx, cz);
            let entities = capture_chunk_entities_parked(game, parked, cx, cz);
            self.baselines.insert(
                key,
                ChunkBaseline {
                    first_seen_tick: tick,
                    data: BaselineData::Live {
                        chunk: Arc::clone(chunk),
                        block_entities,
                        block_names,
                        entities,
                    },
                },
            );
            self.last_seen_chunks.insert(key, Arc::clone(chunk));
        } else if let Some(prev) = self.last_seen_chunks.get(&key) {
            if !Arc::ptr_eq(prev, chunk) {
                let first_mod = !self.last_modified_tick.contains_key(&key);
                let in_hist = self.history.contains_key(&key);
                self.last_modified_tick.insert(key, tick);
                self.last_seen_chunks.insert(key, Arc::clone(chunk));
                if let Some(b) = self.baselines.get_mut(&key) {
                    let _ = seal_chunk_baseline(game, dim, cx, cz, b);
                }
                if first_mod || in_hist {
                    self.dirty_rev = self.dirty_rev.wrapping_add(1);
                }
            }
        } else {
            let changed_since_unload = self
                .history
                .get(&key)
                .and_then(|h| h.last())
                .is_some_and(|e| Self::chunks_differ(&e.chunk, chunk));
            if changed_since_unload {
                self.last_modified_tick.insert(key, tick);
                self.dirty_rev = self.dirty_rev.wrapping_add(1);
            }
            self.last_seen_chunks.insert(key, Arc::clone(chunk));
        }
    }

    pub fn observe_game(&mut self, game: &Game<'_>, tick: i64) {
        if !self.regions_initialized {
            self.scan_regions(&game.world_root, tick);
        }
        let active_cursor = self.touch_cursors.get(&game.dim).copied();
        let active_touched: Option<Vec<(i32, i32)>> = active_cursor
            .and_then(|c| game.world.chunks.touched_since(c).map(|it| it.copied().collect()));
        if let Some(keys) = active_touched {
            let mut seen = HashSet::with_capacity(keys.len());
            for (cx, cz) in keys {
                if seen.insert((cx, cz))
                    && let Some(chunk) = game.world.chunks.get(&(cx, cz))
                {
                    self.observe_chunk_active(game, cx, cz, chunk, tick);
                }
            }
        } else {
            for (&(cx, cz), chunk) in game.world.chunks.iter() {
                self.observe_chunk_active(game, cx, cz, chunk, tick);
            }
        }
        self.touch_cursors
            .insert(game.dim, game.world.chunks.touch_cursor());

        for (&dim, parked) in &game.levels.parked {
            let p_cursor = self.touch_cursors.get(&dim).copied();
            let p_touched: Option<Vec<(i32, i32)>> = p_cursor
                .and_then(|c| parked.world.chunks.touched_since(c).map(|it| it.copied().collect()));
            if let Some(keys) = p_touched {
                let mut seen = HashSet::with_capacity(keys.len());
                for (cx, cz) in keys {
                    if seen.insert((cx, cz))
                        && let Some(chunk) = parked.world.chunks.get(&(cx, cz))
                    {
                        self.observe_chunk_parked(game, dim, parked, cx, cz, chunk, tick);
                    }
                }
            } else {
                for (&(cx, cz), chunk) in parked.world.chunks.iter() {
                    self.observe_chunk_parked(game, dim, parked, cx, cz, chunk, tick);
                }
            }
            self.touch_cursors
                .insert(dim, parked.world.chunks.touch_cursor());
        }
    }

    pub fn observe_loaded_keys(
        &mut self,
        game: &Game<'_>,
        keys: &[(i32, i32)],
        tick: i64,
    ) {
        if !self.regions_initialized {
            self.scan_regions(&game.world_root, tick);
        }
        for &(cx, cz) in keys {
            if let Some(chunk) = game.world.chunks.get(&(cx, cz)) {
                self.observe_chunk_active(game, cx, cz, chunk, tick);
            }
        }
    }

    pub fn observe_unloading_chunks(
        &mut self,
        game: &Game<'_>,
        chunks: &[Arc<Chunk>],
        tick: i64,
    ) {
        for chunk in chunks {
            let cx = chunk.x;
            let cz = chunk.z;
            if game
                .world
                .chunks
                .get(&(cx, cz))
                .is_some_and(|live| Arc::ptr_eq(live, chunk))
            {
                self.observe_chunk_active(game, cx, cz, chunk, tick);
                continue;
            }
            let mut matched_parked = false;
            for (&dim, parked) in &game.levels.parked {
                if parked
                    .world
                    .chunks
                    .get(&(cx, cz))
                    .is_some_and(|live| Arc::ptr_eq(live, chunk))
                {
                    self.observe_chunk_parked(game, dim, parked, cx, cz, chunk, tick);
                    matched_parked = true;
                    break;
                }
            }
            if matched_parked {
                continue;
            }
            if !game.world.chunks.contains_key(&(cx, cz))
                && self.last_seen_chunks.contains_key(&(game.dim, cx, cz))
            {
                self.observe_chunk_active(game, cx, cz, chunk, tick);
            } else {
                for (&dim, parked) in &game.levels.parked {
                    if !parked.world.chunks.contains_key(&(cx, cz))
                        && self.last_seen_chunks.contains_key(&(dim, cx, cz))
                    {
                        self.observe_chunk_parked(game, dim, parked, cx, cz, chunk, tick);
                        break;
                    }
                }
            }
        }
    }

    pub fn on_chunk_unloaded(
        &mut self,
        game: &Game<'_>,
        dim: Dim,
        cx: i32,
        cz: i32,
        tick: i64,
    ) {
        self.scan_regions(&game.world_root, tick);
        if game.dim == dim {
            if let Some(chunk) = game.world.chunks.get(&(cx, cz)).cloned() {
                self.observe_chunk_active(game, cx, cz, &chunk, tick);
            }
        } else if let Some(parked) = game.levels.parked.get(&dim)
            && let Some(chunk) = parked.world.chunks.get(&(cx, cz)).cloned()
        {
            self.observe_chunk_parked(game, dim, parked, cx, cz, &chunk, tick);
        }
        let key = (dim, cx, cz);
        let was_modified = self.last_modified_tick.contains_key(&key);
        if !was_modified {
            self.baselines.remove(&key);
            self.last_seen_chunks.remove(&key);
            return;
        }
        self.unloaded_set.insert(key);
        let mod_tick = self.last_modified_tick.get(&key).copied().unwrap_or(tick);
        if let Some(last_chunk) = self.last_seen_chunks.remove(&key) {
            let (block_entities, block_names, entities) = if game.dim == dim {
                let (bes, names) = Self::collect_chunk_bes(&game.world, cx, cz);
                let ents = capture_chunk_entities_active(game, cx, cz);
                (bes, names, ents)
            } else if let Some(parked) = game.levels.parked.get(&dim) {
                let (bes, names) = Self::collect_chunk_bes(&parked.world, cx, cz);
                let ents = capture_chunk_entities_parked(game, parked, cx, cz);
                (bes, names, ents)
            } else {
                (Vec::new(), Vec::new(), UnloadedChunkEntities::default())
            };
            let entry = ChunkHistoryEntry {
                tick: mod_tick,
                chunk: last_chunk,
                block_entities,
                block_names,
                entities,
            };
            let hist = self.history.entry(key).or_default();
            match hist.last_mut() {
                Some(last) if last.tick == mod_tick => *last = entry,
                Some(last) if last.tick > mod_tick => {}
                _ => hist.push(entry),
            }
            self.dirty_rev = self.dirty_rev.wrapping_add(1);
        }
    }

    pub fn build_unloaded_restores(
        &mut self,
        game: &Game<'_>,
        target_tick: i64,
    ) -> (Vec<UnloadedChunkRestore>, Vec<PathBuf>) {
        self.scan_regions(&game.world_root, game.world.game_time);
        let mut candidate_keys: Vec<(Dim, i32, i32)> = self.history.keys().copied().collect();
        for (&key, &mod_t) in &self.last_modified_tick {
            if mod_t > target_tick && !self.history.contains_key(&key) {
                candidate_keys.push(key);
            }
        }
        let mut restores = Vec::new();
        for key in candidate_keys {
            let hist = self.history.get(&key);
            let modified_after = hist.is_some_and(|h| h.iter().any(|e| e.tick > target_tick))
                || self
                    .last_modified_tick
                    .get(&key)
                    .is_some_and(|&t| t > target_tick);
            if !modified_after {
                continue;
            }
            let (dim, cx, cz) = key;
            let is_loaded_now = if game.dim == dim {
                game.world.chunks.contains_key(&(cx, cz))
            } else {
                game.levels
                    .parked
                    .get(&dim)
                    .is_some_and(|p| p.world.chunks.contains_key(&(cx, cz)))
            };
            if is_loaded_now {
                continue;
            }
            let at_target = hist
                .and_then(|h| h.iter().rev().find(|e| e.tick <= target_tick))
                .map(|e| {
                    (
                        Arc::clone(&e.chunk),
                        e.block_entities.clone(),
                        e.block_names.clone(),
                        e.entities.clone(),
                    )
                })
                .or_else(|| {
                    self.baselines
                        .get(&key)
                        .and_then(|b| unpack_chunk_baseline(game, b))
                });
            if let Some((chunk, block_entities, block_names, entities)) = at_target {
                restores.push(UnloadedChunkRestore {
                    dim,
                    pos: (cx, cz),
                    chunk: Some(chunk),
                    block_entities,
                    block_names,
                    entities,
                });
            }
        }
        let mut future_regions = Vec::new();
        for (path, &first_seen) in &self.region_first_seen {
            if first_seen > target_tick && path.is_file() {
                future_regions.push(path.clone());
            }
        }
        (restores, future_regions)
    }

    pub fn evict_before(&mut self, min_tick: i64) {
        let mut changed = false;
        for hist in self.history.values_mut() {
            if let Some(pos) = hist.iter().rposition(|e| e.tick <= min_tick) {
                if pos > 0 {
                    hist.drain(0..pos);
                    changed = true;
                }
            }
        }
        let prev_hlen = self.history.len();
        self.history.retain(|_, v| !v.is_empty());
        let prev_mlen = self.last_modified_tick.len();
        self.last_modified_tick.retain(|_, &mut t| t >= min_tick);
        if changed || self.history.len() != prev_hlen || self.last_modified_tick.len() != prev_mlen {
            self.dirty_rev = self.dirty_rev.wrapping_add(1);
        }
    }

    pub fn truncate_after(&mut self, max_tick: i64) {
        for hist in self.history.values_mut() {
            hist.retain(|e| e.tick <= max_tick);
        }
        self.history.retain(|_, v| !v.is_empty());
        self.last_modified_tick.retain(|_, &mut t| t <= max_tick);
        self.region_first_seen.retain(|_, &mut t| t <= max_tick);
        self.touch_cursors.clear();
        self.dirty_rev = self.dirty_rev.wrapping_add(1);
    }

    pub fn merge_from_disk(&mut self, disk: UnloadedChunkJournal) {
        for (k, b) in disk.baselines {
            match self.baselines.get_mut(&k) {
                Some(cur) if cur.first_seen_tick <= b.first_seen_tick => {}
                Some(cur) => *cur = b,
                None => {
                    self.baselines.insert(k, b);
                }
            }
        }
        for (k, t) in disk.last_modified_tick {
            self.last_modified_tick.entry(k).or_insert(t);
        }
        for (k, entries) in disk.history {
            if entries.is_empty() {
                continue;
            }
            let dst = self.history.entry(k).or_default();
            if dst.is_empty() {
                *dst = entries;
            } else {
                let mut merged = entries;
                merged.append(dst);
                merged.sort_by_key(|e| e.tick);
                merged.dedup_by_key(|e| e.tick);
                *dst = merged;
            }
        }
        for k in disk.unloaded_set {
            if !self.last_seen_chunks.contains_key(&k) {
                self.unloaded_set.insert(k);
            }
        }
        for (p, t) in disk.region_first_seen {
            self.region_first_seen
                .entry(p)
                .and_modify(|cur| {
                    if t < *cur {
                        *cur = t;
                    }
                })
                .or_insert(t);
        }
    }
}
