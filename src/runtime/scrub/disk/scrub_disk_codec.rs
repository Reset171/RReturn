use super::super::{Dim, Game, Mob, dragon::Crystal, fangs::Fangs};
use super::det_rng::{det_rng_raw_state, mark_det_rng_server_thread, set_det_rng_uniquifier};
use super::disk_schema::*;
use super::mob_disk_extra::DiskMobExtra;
use super::potions_ext::{potion_victims_from_disk, potion_victims_to_disk};
use super::rrbin::{rrbin_decode, rrbin_encode};
use super::rrtl::{
    rrtl_crc32, rrtl_decode_tag_bytes, rrtl_encode_tag_bytes, MobPoseRecord, ParticleTickState,
};
use super::scrub_continuity::{ClientContinuityTick, RemoteMiningSnapshot};
use super::scrub_disk_types::*;
use super::scrub_timeline::{
    ArmSwingRecord, BiomeDeltaRecord, BlockDeltaRecord, BreakProgressRecord, EntityPoseRecord,
    HookVisualRecord, LightDeltaRecord, MobPoseFrameRef, ParticleFrameRef, SectionSwapDelta,
    SoundRecord, SpawnerSpinRecord, TickHistoryFrame,
};
use super::scrub_visual_fx::ClientVisualFxSnapshot;
use super::snapshots::*;
use super::ui_snapshot::ClientUiSnapshot;
use horizon_client::{
    block_entity_anim::{
        Bell, BlockEntityAnims, ChestLid, Conduit, EnchantingBook, EndGateway, PotWobble, Shulker,
        ShulkerStatus, Skull, WobbleStyle,
    },
    boss_overlay::{self, BossOverlay},
    chunk::{block_strategy, Chunk, ColumnLayout, LevelShape, Light, Section, BIOME_STRATEGY},
    containers::BlockEntity,
    effects::PlayerEffects,
    entities::{ArmorStand, Cushion, Experience, ItemFrame, Painting},
    entity_nbt::{self, mob_from_nbt_remote, mob_from_nbt_with_random},
    fast_hash::FxHashMap,
    first_person::{
        Clicks, Destroying, Hand, HandHeights, HandSway, SwingAnimation, SwingDescription,
        SwingState,
    },
    hud_overlays::Titles,
    item_activation::ItemActivation,
    items::ItemStack,
    lan::abilities::PlayerAbilities,
    particles::{Particle, ParticleOptions, ParticleType},
    save::{block_entity_encode, decode_block_entity, item_from_nbt, item_to_nbt},
    screen_effects::ScreenEffects,
    text::Text,
    world::Weather,
    worldborder::WorldBorder,
};
use horizon_core::{
    biome::BiomeZoom,
    geometry::{Direction, Vec3},
    nbt::Tag,
    paletted::PalettedContainer,
    random::{EntityRandom, LegacyRandom},
};
use horizon_protocol::packets::play::{BossAction, BossEvent};
use horizon_world::{compression::Compression, ground_support::GroundState, level::BlockStateId};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

pub fn scrub_blob_encode(raw: &[u8]) -> std::io::Result<(u8, Vec<u8>)> {
    if raw.len() < 64 {
        return Ok((SCRUB_DISK_CODEC_NONE, raw.to_vec()));
    }
    match Compression::Lz4.encode(raw) {
        Ok(encoded) if encoded.len() < raw.len() => Ok((SCRUB_DISK_CODEC_LZ4, encoded)),
        _ => Ok((SCRUB_DISK_CODEC_NONE, raw.to_vec())),
    }
}

pub fn scrub_blob_decode(codec: u8, stored: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    if raw_len > SCRUB_DISK_MAX_BLOB {
        return None;
    }
    let limit = raw_len.saturating_add(64).min(SCRUB_DISK_MAX_BLOB);
    match codec {
        SCRUB_DISK_CODEC_NONE => (stored.len() == raw_len).then(|| stored.to_vec()),
        SCRUB_DISK_CODEC_LZ4 => Compression::Lz4.decode(stored, limit).ok(),
        SCRUB_DISK_CODEC_ZLIB => Compression::Zlib.decode(stored, limit).ok(),
        _ => None,
    }
}

pub fn pack_tag_bytes(tag: &Tag) -> Vec<u8> {
    rrtl_encode_tag_bytes(tag).unwrap_or_default()
}

pub fn unpack_tag_bytes(bytes: &[u8]) -> Option<Tag> {
    if bytes.is_empty() {
        None
    } else {
        rrtl_decode_tag_bytes(bytes)
    }
}

pub fn pack_opt_item(item: &Option<ItemStack>) -> Option<Vec<u8>> {
    item_to_raw_nbt(item)
}

pub fn unpack_opt_item(bytes: &Option<Vec<u8>>) -> Option<ItemStack> {
    item_from_raw_nbt(bytes)
}

pub fn dir_to_u8(d: Direction) -> u8 {
    match d {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    }
}

pub fn u8_to_dir(v: u8) -> Direction {
    match v {
        0 => Direction::Down,
        1 => Direction::Up,
        2 => Direction::North,
        3 => Direction::South,
        4 => Direction::West,
        _ => Direction::East,
    }
}

fn pack_paletted_u32(values: &[u32]) -> Option<(Vec<u32>, Vec<u8>)> {
    let n = values.len();
    if n == 0 || n > 4096 {
        return None;
    }
    let mut palette: Vec<u32> = Vec::with_capacity(16);
    let mut map: Option<FxHashMap<u32, u8>> = None;
    let mut indices = [0u8; 4096];
    let mut last_v = values[0];
    let mut last_idx = 0u8;
    palette.push(last_v);
    for (pos, &v) in values.iter().enumerate().skip(1) {
        if v == last_v {
            indices[pos] = last_idx;
            continue;
        }
        let idx = if let Some(ref mut hm) = map {
            if let Some(&existing) = hm.get(&v) {
                existing
            } else {
                if palette.len() >= 256 {
                    return None;
                }
                let ni = palette.len() as u8;
                palette.push(v);
                hm.insert(v, ni);
                ni
            }
        } else if let Some(existing) = palette.iter().position(|&p| p == v) {
            existing as u8
        } else {
            if palette.len() >= 256 {
                return None;
            }
            let ni = palette.len() as u8;
            palette.push(v);
            if palette.len() >= 24 {
                let mut hm = FxHashMap::default();
                for (i, &p) in palette.iter().enumerate() {
                    hm.insert(p, i as u8);
                }
                map = Some(hm);
            }
            ni
        };
        last_v = v;
        last_idx = idx;
        indices[pos] = idx;
    }
    let idx_slice = &indices[..n];
    let bits: usize = if palette.len() <= 2 {
        1
    } else if palette.len() <= 4 {
        2
    } else if palette.len() <= 16 {
        4
    } else {
        8
    };
    let data = if bits == 8 {
        idx_slice.to_vec()
    } else {
        let per_byte = 8 / bits;
        let mut out = Vec::with_capacity((n * bits).div_ceil(8));
        for chunk in idx_slice.chunks(per_byte) {
            let mut b = 0u8;
            for (i, &idx) in chunk.iter().enumerate() {
                b |= idx << (i * bits);
            }
            out.push(b);
        }
        out
    };
    Some((palette, data))
}

fn unpack_paletted_u32(palette: &[u32], data: &[u8], expected_len: usize) -> Option<Vec<u32>> {
    if palette.is_empty() || palette.len() > 256 {
        return None;
    }
    let bits: usize = if palette.len() <= 2 {
        1
    } else if palette.len() <= 4 {
        2
    } else if palette.len() <= 16 {
        4
    } else {
        8
    };
    let mut out = Vec::with_capacity(expected_len);
    if bits == 8 {
        if data.len() != expected_len {
            return None;
        }
        for &idx in data {
            out.push(*palette.get(idx as usize)?);
        }
    } else {
        let per_byte = 8 / bits;
        let mask = (1u8 << bits) - 1;
        for &b in data {
            for i in 0..per_byte {
                if out.len() == expected_len {
                    break;
                }
                let idx = ((b >> (i * bits)) & mask) as usize;
                out.push(*palette.get(idx)?);
            }
        }
        if out.len() != expected_len {
            return None;
        }
    }
    Some(out)
}

pub fn biomes_to_disk(biomes: &PalettedContainer) -> DiskBiomesData {
    let biome_entries = biomes.strategy().entries();
    if let Some(u) = biomes.uniform() {
        if biome_entries == 4096 {
            DiskBiomesData::BlockUniform(u)
        } else {
            DiskBiomesData::Uniform(u)
        }
    } else {
        let mut arr = vec![0u32; biome_entries];
        biomes.unpack(&mut arr);
        if let Some((palette, data)) = pack_paletted_u32(&arr) {
            DiskBiomesData::Paletted { palette, data }
        } else {
            DiskBiomesData::Array(arr)
        }
    }
}

pub fn light_to_disk(light: &Light) -> DiskLightData {
    match light {
        Light::Uniform(v) => DiskLightData::Uniform(*v),
        Light::Sky(layer, b) => DiskLightData::Sky(layer.to_layer().to_vec(), *b),
        Light::Block(layer, s) => DiskLightData::Block(layer.to_layer().to_vec(), *s),
        Light::Full(_) => {
            let mut buf = vec![0u8; 4096];
            light.copy_run(0, &mut buf);
            DiskLightData::Full(buf)
        }
    }
}

pub fn disk_to_biomes(d: &DiskBiomesData) -> Option<PalettedContainer> {
    Some(match d {
        DiskBiomesData::Uniform(u) => PalettedContainer::new(BIOME_STRATEGY, *u),
        DiskBiomesData::BlockUniform(u) => {
            PalettedContainer::new(horizon_client::chunk::BLOCK_BIOME_STRATEGY, *u)
        }
        DiskBiomesData::Paletted { palette, data } => {
            let bits: usize = if palette.len() <= 2 {
                1
            } else if palette.len() <= 4 {
                2
            } else if palette.len() <= 16 {
                4
            } else {
                8
            };
            let (expected_len, strategy) = if data.len() == (4096 * bits).div_ceil(8) {
                (4096, horizon_client::chunk::BLOCK_BIOME_STRATEGY)
            } else if data.len() == (64 * bits).div_ceil(8) {
                (64, BIOME_STRATEGY)
            } else {
                return None;
            };
            let unpacked = unpack_paletted_u32(palette, data, expected_len)?;
            PalettedContainer::from_values(strategy, &unpacked)
        }
        DiskBiomesData::Array(v) => {
            let strategy = match v.len() {
                4096 => horizon_client::chunk::BLOCK_BIOME_STRATEGY,
                64 => BIOME_STRATEGY,
                _ => return None,
            };
            PalettedContainer::from_values(strategy, v)
        }
    })
}

pub fn disk_to_light(d: &DiskLightData) -> Option<Light> {
    Some(match d {
        DiskLightData::Uniform(v) => Light::Uniform(*v),
        DiskLightData::Sky(v, b) => {
            let arr: [u8; 2048] = v.as_slice().try_into().ok()?;
            Light::Sky(horizon_client::chunk::NibbleRows::from_layer(&arr), *b)
        }
        DiskLightData::Block(v, s) => {
            let arr: [u8; 2048] = v.as_slice().try_into().ok()?;
            Light::Block(horizon_client::chunk::NibbleRows::from_layer(&arr), *s)
        }
        DiskLightData::Full(v) => {
            let arr: [u8; 4096] = v.as_slice().try_into().ok()?;
            Light::from_slice(&arr)
        }
    })
}

pub fn section_to_disk(sec: &Section) -> DiskSectionData {
    let blocks = if let Some(u) = sec.blocks.uniform() {
        DiskBlocksData::Uniform(u)
    } else {
        let mut arr = [0u32; 4096];
        sec.unpack(&mut arr);
        if let Some((palette, data)) = pack_paletted_u32(&arr) {
            DiskBlocksData::Paletted { palette, data }
        } else {
            DiskBlocksData::Array(arr.to_vec())
        }
    };
    let biomes = biomes_to_disk(&sec.biomes);
    let light = light_to_disk(&sec.light);
    DiskSectionData {
        blocks,
        biomes,
        light,
    }
}

pub fn disk_to_section(d: &DiskSectionData) -> Option<Section> {
    let blocks = match &d.blocks {
        DiskBlocksData::Uniform(u) => PalettedContainer::new(block_strategy(), *u),
        DiskBlocksData::Paletted { palette, data } => {
            let unpacked = unpack_paletted_u32(palette, data, 4096)?;
            let arr: &[u32; 4096] = unpacked.as_slice().try_into().ok()?;
            Section::from_blocks(arr)
        }
        DiskBlocksData::Array(v) => {
            if v.len() != 4096 {
                return None;
            }
            let arr: &[u32; 4096] = v.as_slice().try_into().ok()?;
            Section::from_blocks(arr)
        }
    };
    let biomes = disk_to_biomes(&d.biomes)?;
    let light = disk_to_light(&d.light)?;
    let needs_compact = matches!(d.blocks, DiskBlocksData::Array(_))
        || matches!(d.biomes, DiskBiomesData::Array(_))
        || matches!(d.light, DiskLightData::Full(_));
    let mut sec = Section {
        blocks,
        biomes,
        light,
    };
    if needs_compact {
        sec.compact();
    }
    Some(sec)
}

fn empty_fallback_section() -> Arc<Section> {
    Arc::new(Section {
        blocks: Section::from_blocks(&[0u32; 4096]),
        biomes: horizon_core::paletted::PalettedContainer::new(BIOME_STRATEGY, 0),
        light: Light::Uniform(0),
    })
}

pub fn decode_section_pool_parallel(raw: &[DiskSectionData]) -> Vec<Arc<Section>> {
    let n = raw.len();
    if n < 128 {
        return raw
            .iter()
            .map(|sd| disk_to_section(sd).map(Arc::new).unwrap_or_else(empty_fallback_section))
            .collect();
    }
    let threads = std::thread::available_parallelism()
        .map(|p| p.get())
        .unwrap_or(2)
        .clamp(2, 4)
        .min(n);
    let chunk_size = n.div_ceil(threads);
    let parts: Vec<Vec<Arc<Section>>> = std::thread::scope(|s| {
        let handles: Vec<_> = raw
            .chunks(chunk_size)
            .map(|chunk| {
                s.spawn(move || {
                    chunk
                        .iter()
                        .map(|sd| {
                            disk_to_section(sd)
                                .map(Arc::new)
                                .unwrap_or_else(empty_fallback_section)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut out = Vec::with_capacity(n);
    for p in parts {
        out.extend(p);
    }
    out
}

#[derive(Default)]
pub struct DiskSectionPoolEncoder {
    pub pool: Vec<DiskSectionData>,
    pinned: Vec<Arc<Section>>,
    ptr_map: FxHashMap<usize, u32>,
    uniform_map: FxHashMap<(u32, u32, u8, bool), u32>,
}

impl DiskSectionPoolEncoder {
    pub fn intern(&mut self, sec: &Arc<Section>) -> u32 {
        let ptr = Arc::as_ptr(sec) as usize;
        if let Some(&id) = self.ptr_map.get(&ptr) {
            return id;
        }
        if let (Some(bu), Some(biu), Light::Uniform(lu)) =
            (sec.blocks.uniform(), sec.biomes.uniform(), &sec.light)
        {
            let key = (bu, biu, *lu, sec.biomes.strategy().entries() == 4096);
            if let Some(&id) = self.uniform_map.get(&key) {
                self.pinned.push(Arc::clone(sec));
                self.ptr_map.insert(ptr, id);
                return id;
            }
            let id = self.pool.len() as u32;
            self.pool.push(section_to_disk(sec));
            self.pinned.push(Arc::clone(sec));
            self.ptr_map.insert(ptr, id);
            self.uniform_map.insert(key, id);
            return id;
        }
        let id = self.pool.len() as u32;
        self.pool.push(section_to_disk(sec));
        self.pinned.push(Arc::clone(sec));
        self.ptr_map.insert(ptr, id);
        id
    }

    pub fn intern_raw_section(
        &mut self,
        old_id: u32,
        raw_pool: &[DiskSectionData],
        remap: &mut FxHashMap<u32, u32>,
    ) -> u32 {
        if let Some(&mapped) = remap.get(&old_id) {
            return mapped;
        }
        let Some(sd) = raw_pool.get(old_id as usize) else {
            return old_id;
        };
        let new_id = self.pool.len() as u32;
        self.pool.push(sd.clone());
        remap.insert(old_id, new_id);
        new_id
    }
}

pub fn pooled_chunk_to_disk(c: &Chunk, enc: &mut DiskSectionPoolEncoder) -> DiskPooledChunk {
    let section_ids = c.sections.iter().map(|s| enc.intern(s)).collect();
    let structure_refs = if c.structure_refs.is_empty() {
        Vec::new()
    } else {
        c.structure_refs
            .iter()
            .map(|(id, pos)| (id.as_ref().to_owned(), *pos))
            .collect()
    };
    DiskPooledChunk {
        x: c.x,
        z: c.z,
        min_y: c.min_y(),
        section_ids,
        lit: c.lit,
        light_loaded: c.light_loaded,
        fresh: c.fresh,
        generated: c.generated,
        postprocess: c.postprocess.clone(),
        structure_refs,
    }
}

pub fn pooled_chunk_remap_raw(
    d: &DiskPooledChunk,
    enc: &mut DiskSectionPoolEncoder,
    raw_pool: &[DiskSectionData],
    remap: &mut FxHashMap<u32, u32>,
) -> DiskPooledChunk {
    let section_ids = d
        .section_ids
        .iter()
        .map(|&id| enc.intern_raw_section(id, raw_pool, remap))
        .collect();
    DiskPooledChunk {
        x: d.x,
        z: d.z,
        min_y: d.min_y,
        section_ids,
        lit: d.lit,
        light_loaded: d.light_loaded,
        fresh: d.fresh,
        generated: d.generated,
        postprocess: d.postprocess.clone(),
        structure_refs: d.structure_refs.clone(),
    }
}

pub fn attach_chunk_immutable_meta_from_live(dst: &mut Chunk, live: &Chunk) {
    if dst.structure_refs.is_empty() && !live.structure_refs.is_empty() {
        dst.structure_refs = live.structure_refs.clone();
    }
    if dst.structure_starts.is_empty() && !live.structure_starts.is_empty() {
        dst.structure_starts = live.structure_starts.clone();
    }
    if dst.saved.is_none() && live.saved.is_some() {
        dst.saved = live.saved.clone();
    }
    if dst.container_stack_limits.is_empty() && !live.container_stack_limits.is_empty() {
        dst.container_stack_limits = live.container_stack_limits.clone();
    }
    if dst.dynamic_emission.is_empty() && !live.dynamic_emission.is_empty() {
        dst.dynamic_emission = live.dynamic_emission.clone();
        dst.dynamic_pending = live.dynamic_pending;
    }
}

pub fn reuse_or_wrap_decoded_chunk(
    mut disk_chunk: Chunk,
    live_chunk_opt: Option<&Arc<Chunk>>,
) -> Arc<Chunk> {
    if let Some(live_chunk) = live_chunk_opt {
        let mut all_live = live_chunk.sections.len() == disk_chunk.sections.len()
            && live_chunk.lit == disk_chunk.lit
            && live_chunk.light_loaded == disk_chunk.light_loaded
            && live_chunk.fresh == disk_chunk.fresh
            && live_chunk.generated == disk_chunk.generated
            && live_chunk.postprocess == disk_chunk.postprocess;
        for (s_idx, disk_sec) in disk_chunk.sections.iter_mut().enumerate() {
            if let Some(live_sec) = live_chunk.sections.get(s_idx)
                && live_sec.blocks == disk_sec.blocks
                && live_sec.biomes == disk_sec.biomes
                && live_sec.light.same_as(&disk_sec.light)
            {
                *disk_sec = Arc::clone(live_sec);
            } else {
                all_live = false;
            }
        }
        if all_live {
            return Arc::clone(live_chunk);
        }
        attach_chunk_immutable_meta_from_live(&mut disk_chunk, live_chunk);
    }
    Arc::new(disk_chunk)
}

pub fn disk_to_pooled_chunk(d: &DiskPooledChunk, pool: &[Arc<Section>]) -> Option<Chunk> {
    let layout = ColumnLayout {
        min_y: d.min_y,
        sections: d.section_ids.len(),
    };
    let mut chunk = Chunk::with_layout(d.x, d.z, layout);
    for (dst, &id) in chunk.sections.iter_mut().zip(d.section_ids.iter()) {
        *dst = Arc::clone(pool.get(id as usize)?);
    }
    chunk.lit = d.lit;
    chunk.light_loaded = d.light_loaded;
    chunk.fresh = d.fresh;
    chunk.generated = d.generated;
    if !d.postprocess.is_empty() {
        chunk.postprocess = d.postprocess.clone();
    }
    if !d.structure_refs.is_empty() {
        chunk.structure_refs = d
            .structure_refs
            .iter()
            .map(|(id, pos)| (Arc::from(id.as_str()), *pos))
            .collect();
    }
    Some(chunk)
}

pub fn disk_to_pooled_chunk_lazy(
    d: &DiskPooledChunk,
    raw_pool: &[DiskSectionData],
    decoded: &mut Vec<Option<Arc<Section>>>,
) -> Option<Chunk> {
    if decoded.len() < raw_pool.len() {
        decoded.resize_with(raw_pool.len(), || None);
    }
    let layout = ColumnLayout {
        min_y: d.min_y,
        sections: d.section_ids.len(),
    };
    let mut chunk = Chunk::with_layout(d.x, d.z, layout);
    for (dst, &id) in chunk.sections.iter_mut().zip(d.section_ids.iter()) {
        let idx = id as usize;
        let sd = raw_pool.get(idx)?;
        let slot = decoded.get_mut(idx)?;
        let arc = match slot {
            Some(existing) => Arc::clone(existing),
            None => {
                let sec = disk_to_section(sd)
                    .map(Arc::new)
                    .unwrap_or_else(empty_fallback_section);
                *slot = Some(Arc::clone(&sec));
                sec
            }
        };
        *dst = arc;
    }
    chunk.lit = d.lit;
    chunk.light_loaded = d.light_loaded;
    chunk.fresh = d.fresh;
    chunk.generated = d.generated;
    if !d.postprocess.is_empty() {
        chunk.postprocess = d.postprocess.clone();
    }
    if !d.structure_refs.is_empty() {
        chunk.structure_refs = d
            .structure_refs
            .iter()
            .map(|(id, pos)| (Arc::from(id.as_str()), *pos))
            .collect();
    }
    Some(chunk)
}

pub fn chunk_to_disk(c: &Chunk) -> DiskChunkData {
    DiskChunkData {
        x: c.x,
        z: c.z,
        min_y: c.min_y(),
        sections: c.sections.iter().map(|s| section_to_disk(s)).collect(),
        lit: c.lit,
        light_loaded: c.light_loaded,
        fresh: c.fresh,
        generated: c.generated,
    }
}

pub fn disk_to_chunk(d: &DiskChunkData) -> Option<Chunk> {
    let mut sections = Vec::with_capacity(d.sections.len());
    for sd in &d.sections {
        sections.push(disk_to_section(sd)?);
    }
    let layout = ColumnLayout {
        min_y: d.min_y,
        sections: sections.len(),
    };
    let mut chunk = Chunk::from_sections(d.x, d.z, layout, &mut sections);
    chunk.lit = d.lit;
    chunk.light_loaded = d.light_loaded;
    chunk.fresh = d.fresh;
    chunk.generated = d.generated;
    Some(chunk)
}

pub fn mob_full_to_disk(m: &Mob, raw: Option<&Tag>, registry: Option<&horizon_world::registry::BlockRegistry>) -> DiskMobFull {
    let tag = entity_nbt::mob_to_nbt(m, [0; 4], raw, registry, |_| None);
    let rt = DiskMobRtEntry {
        id: m.id,
        age: m.age,
        invulnerable: m.invulnerable,
        last_hurt_bits: m.last_hurt.to_bits(),
        swell: m.swell,
        previous_swell: m.previous_swell,
        ambient_timer: m.ambient_timer,
        rng_state: m.random.state(),
        rng_gaussian_bits: m.random.cached_gaussian().map(f64::to_bits),
        anger: m.extra.anger,
        anger_end: m.extra.anger_end,
        anger_stamp: m.extra.anger_stamp,
        counter: m.extra.counter,
        counter2: m.extra.counter2,
        anim_ticks: m.extra.anim_ticks,
        egg_time: m.extra.egg_time,
        flag: m.extra.flag,
        flag2: m.extra.flag2,
        vector_bits: [
            m.extra.vector[0].to_bits(),
            m.extra.vector[1].to_bits(),
            m.extra.vector[2].to_bits(),
        ],
        ints: m.extra.ints,
        body_adopted: m.extra.adopted_body.is_some(),
        extra: Some(DiskMobExtra::from_mob(m)),
    };
    DiskMobFull {
        id: m.id,
        kind_id: m.kind.id.clone(),
        nbt: pack_tag_bytes(&tag),
        rt,
        yaw: m.yaw,
        prev_yaw: m.previous_yaw,
        body_yaw: m.body_yaw,
        prev_body_yaw: m.previous_body_yaw,
        head_yaw: m.head_yaw,
        prev_head_yaw: m.previous_head_yaw,
        head_pitch: m.head_pitch,
        prev_head_pitch: m.previous_head_pitch,
        health: m.health,
        hurt_time: m.hurt_time,
        death_time: m.death_time,
        removed: m.removed,
        skin: m.skin.clone(),
        slim: m.slim,
        cape: m.cape.clone(),
        profile: m.profile.as_ref().map(|p| DiskMobProfile {
            name: p.name.clone(),
            uuid: p.uuid,
            properties: p
                .properties
                .iter()
                .map(|prop| (prop.name.clone(), prop.value.clone(), prop.signature.clone()))
                .collect(),
            body: p.body.clone(),
            cape: p.cape.clone(),
            elytra: p.elytra.clone(),
            slim: p.slim,
        }),
    }
}

pub fn disk_full_to_mob(
    d: &DiskMobFull,
    game: &Game<'_>,
    remote: bool,
) -> Option<Mob> {
    let tag = unpack_tag_bytes(&d.nbt)?;
    let mob_types = game.res.mob_types();
    let registry = Some(game.pack.assets.registry);
    let mut m = if remote {
        if d.kind_id == "minecraft:player" {
            let player_ty = game.res.player_type().clone()?;
            let pos = entity_nbt::position(&tag).unwrap_or(Vec3::ZERO);
            Mob::new_remote(d.id, player_ty, pos, d.yaw)
        } else {
            mob_from_nbt_remote(&tag, mob_types, d.id, registry)?
        }
    } else {
        let (saved_det_active, saved_det_u) = det_rng_raw_state();
        mark_det_rng_server_thread(false);
        let rand = EntityRandom::own(LegacyRandom::from((
            d.rt.rng_state,
            d.rt.rng_gaussian_bits.map(f64::from_bits),
        )));
        let loaded = mob_from_nbt_with_random(&tag, mob_types, d.id, registry, rand);
        set_det_rng_uniquifier(saved_det_u);
        mark_det_rng_server_thread(saved_det_active);
        loaded?
    };
    m.id = d.id;
    m.yaw = d.yaw;
    m.previous_yaw = d.prev_yaw;
    m.body_yaw = d.body_yaw;
    m.previous_body_yaw = d.prev_body_yaw;
    m.head_yaw = d.head_yaw;
    m.previous_head_yaw = d.prev_head_yaw;
    m.head_pitch = d.head_pitch;
    m.previous_head_pitch = d.prev_head_pitch;
    m.health = d.health;
    m.hurt_time = d.hurt_time;
    m.death_time = d.death_time;
    m.removed = d.removed;
    m.skin = d.skin.clone();
    m.slim = d.slim;
    m.cape = d.cape.clone();
    m.profile = d.profile.as_ref().map(|p| horizon_protocol::entity_data::Profile {
        name: p.name.clone(),
        uuid: p.uuid,
        properties: p
            .properties
            .iter()
            .map(|(n, v, s)| horizon_protocol::packets::login::Property {
                name: n.clone(),
                value: v.clone(),
                signature: s.clone(),
            })
            .collect(),
        body: p.body.clone(),
        cape: p.cape.clone(),
        elytra: p.elytra.clone(),
        slim: p.slim,
    });
    m.age = d.rt.age;
    m.invulnerable = d.rt.invulnerable;
    m.last_hurt = f32::from_bits(d.rt.last_hurt_bits);
    m.swell = d.rt.swell;
    m.previous_swell = d.rt.previous_swell;
    m.ambient_timer = d.rt.ambient_timer;
    if !remote && (d.rt.rng_state != 0 || d.rt.rng_gaussian_bits.is_some()) {
        m.random = EntityRandom::own(LegacyRandom::from((
            d.rt.rng_state,
            d.rt.rng_gaussian_bits.map(f64::from_bits),
        )));
    }
    m.extra.anger = d.rt.anger;
    m.extra.anger_end = d.rt.anger_end;
    m.extra.anger_stamp = d.rt.anger_stamp;
    m.extra.counter = d.rt.counter;
    m.extra.counter2 = d.rt.counter2;
    m.extra.anim_ticks = d.rt.anim_ticks;
    m.extra.egg_time = d.rt.egg_time;
    m.extra.flag = d.rt.flag;
    m.extra.flag2 = d.rt.flag2;
    m.extra.vector = [
        f64::from_bits(d.rt.vector_bits[0]),
        f64::from_bits(d.rt.vector_bits[1]),
        f64::from_bits(d.rt.vector_bits[2]),
    ];
    m.extra.ints = d.rt.ints;
    if let Some(ext) = &d.rt.extra {
        ext.apply_to_mob_with_orig(&mut m, d.id);
    }
    if d.rt.body_adopted {
        horizon_client::mobs::sulfur_cube::adopt_body(&mut m);
    }
    Some(m)
}

