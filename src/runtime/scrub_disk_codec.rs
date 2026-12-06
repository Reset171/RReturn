use super::super::{Dim, Game, Mob, dragon::Crystal, fangs::Fangs};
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
    let biomes = if let Some(u) = sec.biomes.uniform() {
        DiskBiomesData::Uniform(u)
    } else {
        let mut arr = [0u32; 64];
        sec.biomes.unpack(&mut arr);
        if let Some((palette, data)) = pack_paletted_u32(&arr) {
            DiskBiomesData::Paletted { palette, data }
        } else {
            DiskBiomesData::Array(arr.to_vec())
        }
    };
    let light = match &sec.light {
        Light::Uniform(v) => DiskLightData::Uniform(*v),
        Light::Sky(layer, b) => DiskLightData::Sky(layer.to_vec(), *b),
        Light::Block(layer, s) => DiskLightData::Block(layer.to_vec(), *s),
        Light::Full(arr) => DiskLightData::Full(arr.to_vec()),
    };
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
    let biomes = match &d.biomes {
        DiskBiomesData::Uniform(u) => PalettedContainer::new(BIOME_STRATEGY, *u),
        DiskBiomesData::Paletted { palette, data } => {
            let unpacked = unpack_paletted_u32(palette, data, 64)?;
            PalettedContainer::from_values(BIOME_STRATEGY, &unpacked)
        }
        DiskBiomesData::Array(v) => PalettedContainer::from_values(BIOME_STRATEGY, v),
    };
    let light = match &d.light {
        DiskLightData::Uniform(v) => Light::Uniform(*v),
        DiskLightData::Sky(v, b) => {
            let arr: [u8; 2048] = v.as_slice().try_into().ok()?;
            Light::Sky(Box::new(arr), *b)
        }
        DiskLightData::Block(v, s) => {
            let arr: [u8; 2048] = v.as_slice().try_into().ok()?;
            Light::Block(Box::new(arr), *s)
        }
        DiskLightData::Full(v) => {
            let arr: [u8; 4096] = v.as_slice().try_into().ok()?;
            Light::Full(Box::new(arr))
        }
    };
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
    uniform_map: FxHashMap<(u32, u32, u8), u32>,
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
            if let Some(&id) = self.uniform_map.get(&(bu, biu, *lu)) {
                self.pinned.push(Arc::clone(sec));
                self.ptr_map.insert(ptr, id);
                return id;
            }
            let id = self.pool.len() as u32;
            self.pool.push(section_to_disk(sec));
            self.pinned.push(Arc::clone(sec));
            self.ptr_map.insert(ptr, id);
            self.uniform_map.insert((bu, biu, *lu), id);
            return id;
        }
        let id = self.pool.len() as u32;
        self.pool.push(section_to_disk(sec));
        self.pinned.push(Arc::clone(sec));
        self.ptr_map.insert(ptr, id);
        id
    }
}

pub fn pooled_chunk_to_disk(c: &Chunk, enc: &mut DiskSectionPoolEncoder) -> DiskPooledChunk {
    let section_ids = c.sections.iter().map(|s| enc.intern(s)).collect();
    DiskPooledChunk {
        x: c.x,
        z: c.z,
        min_y: c.min_y(),
        section_ids,
        lit: c.lit,
        light_loaded: c.light_loaded,
        fresh: c.fresh,
        generated: c.generated,
    }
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
        let rand = EntityRandom::own(LegacyRandom::from((
            d.rt.rng_state,
            d.rt.rng_gaussian_bits.map(f64::from_bits),
        )));
        mob_from_nbt_with_random(&tag, mob_types, d.id, registry, rand)?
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
    if let Some(ext) = &d.rt.extra {
        ext.apply_to_mob_with_orig(&mut m, d.id);
    }
    Some(m)
}

pub fn weather_to_disk(w: Weather) -> DiskWeather {
    DiskWeather {
        clear_time: w.clear_time,
        rain_time: w.rain_time,
        thunder_time: w.thunder_time,
        raining: w.raining,
        thundering: w.thundering,
        rain_level: [w.rain_level.0, w.rain_level.1],
        thunder_level: [w.thunder_level.0, w.thunder_level.1],
    }
}

pub fn disk_to_weather(d: &DiskWeather) -> Weather {
    Weather {
        clear_time: d.clear_time,
        rain_time: d.rain_time,
        thunder_time: d.thunder_time,
        raining: d.raining,
        thundering: d.thundering,
        rain_level: (d.rain_level[0], d.rain_level[1]),
        thunder_level: (d.thunder_level[0], d.thunder_level[1]),
    }
}

pub fn be_anims_to_disk(a: &BlockEntityAnims) -> DiskBeAnims {
    DiskBeAnims {
        chests: a
            .chests
            .iter()
            .map(|(&p, c)| (p, c.should_be_open, c.openness, c.o_openness))
            .collect(),
        shulkers: a
            .shulkers
            .iter()
            .map(|(&p, s)| {
                let st = match s.status {
                    ShulkerStatus::Closed => 0,
                    ShulkerStatus::Opening => 1,
                    ShulkerStatus::Opened => 2,
                    ShulkerStatus::Closing => 3,
                };
                (p, s.open_count, st, s.progress, s.progress_old)
            })
            .collect(),
        books: a
            .books
            .iter()
            .map(|(&p, b)| {
                (
                    p, b.time, b.flip, b.o_flip, b.flip_t, b.flip_a, b.open, b.o_open, b.rot,
                    b.o_rot, b.t_rot,
                )
            })
            .collect(),
        bells: a
            .bells
            .iter()
            .map(|(&p, b)| {
                (
                    p,
                    b.ticks,
                    b.shaking,
                    b.click_direction,
                    b.last_ring_timestamp,
                    b.resonating,
                    b.resonation_ticks,
                )
            })
            .collect(),
        conduits: a
            .conduits
            .iter()
            .map(|(&p, c)| {
                (
                    p,
                    c.tick_count,
                    c.active_rotation,
                    c.is_active,
                    c.is_hunting,
                    c.effect_blocks.clone(),
                )
            })
            .collect(),
        skulls: a
            .skulls
            .iter()
            .map(|(&p, s)| (p, s.animating, s.tick_count))
            .collect(),
        pots: a
            .pots
            .iter()
            .map(|(&p, pw)| {
                let st = pw.style.map(|s| match s {
                    WobbleStyle::Positive => 0,
                    WobbleStyle::Negative => 1,
                });
                (p, pw.started_at, st)
            })
            .collect(),
        gateways: a
            .gateways
            .iter()
            .map(|(&p, g)| (p, g.age, g.teleport_cooldown))
            .collect(),
        gateway_servers: a
            .gateway_servers
            .iter()
            .map(|(&p, g)| (p, g.age, g.teleport_cooldown))
            .collect(),
    }
}

pub fn disk_to_be_anims(d: &DiskBeAnims) -> BlockEntityAnims {
    let mut a = BlockEntityAnims::default();
    for &(p, should_be_open, openness, o_openness) in &d.chests {
        a.chests.insert(
            p,
            ChestLid {
                should_be_open,
                openness,
                o_openness,
            },
        );
    }
    for &(p, open_count, st, progress, progress_old) in &d.shulkers {
        let status = match st {
            1 => ShulkerStatus::Opening,
            2 => ShulkerStatus::Opened,
            3 => ShulkerStatus::Closing,
            _ => ShulkerStatus::Closed,
        };
        a.shulkers.insert(
            p,
            Shulker {
                open_count,
                status,
                progress,
                progress_old,
            },
        );
    }
    for &(p, time, flip, o_flip, flip_t, flip_a, open, o_open, rot, o_rot, t_rot) in &d.books {
        a.books.insert(
            p,
            EnchantingBook {
                time,
                flip,
                o_flip,
                flip_t,
                flip_a,
                open,
                o_open,
                rot,
                o_rot,
                t_rot,
            },
        );
    }
    for &(p, ticks, shaking, click_direction, last_ring_timestamp, resonating, resonation_ticks) in
        &d.bells
    {
        a.bells.insert(
            p,
            Bell {
                ticks,
                shaking,
                click_direction,
                last_ring_timestamp,
                nearby: None,
                resonating,
                resonation_ticks,
            },
        );
    }
    for (p, tick_count, active_rotation, is_active, is_hunting, effect_blocks) in &d.conduits {
        a.conduits.insert(
            *p,
            Conduit {
                tick_count: *tick_count,
                active_rotation: *active_rotation,
                is_active: *is_active,
                is_hunting: *is_hunting,
                effect_blocks: effect_blocks.clone(),
            },
        );
    }
    for &(p, animating, tick_count) in &d.skulls {
        a.skulls.insert(
            p,
            Skull {
                animating,
                tick_count,
            },
        );
    }
    for &(p, started_at, st) in &d.pots {
        let style = st.map(|v| {
            if v == 0 {
                WobbleStyle::Positive
            } else {
                WobbleStyle::Negative
            }
        });
        a.pots.insert(p, PotWobble { started_at, style });
    }
    for &(p, age, teleport_cooldown) in &d.gateways {
        a.gateways.insert(
            p,
            EndGateway {
                age,
                teleport_cooldown,
            },
        );
    }
    for &(p, age, teleport_cooldown) in &d.gateway_servers {
        a.gateway_servers.insert(
            p,
            EndGateway {
                age,
                teleport_cooldown,
            },
        );
    }
    a
}

pub fn boss_overlay_to_disk(b: &BossOverlay) -> DiskBossOverlay {
    let now = boss_overlay::now_millis();
    let bars = b
        .bars(now)
        .into_iter()
        .map(|bar| DiskBossBarEntry {
            title_text: serde_json::to_string(&bar.name.component()).unwrap_or_default(),
            progress: bar.progress,
            color: bar.color,
            overlay: bar.overlay,
        })
        .collect();
    DiskBossOverlay {
        bars,
        darken: b.should_darken(),
        music: b.should_play_music(),
        fog: b.should_create_world_fog(),
    }
}

pub fn disk_to_boss_overlay(d: &DiskBossOverlay) -> BossOverlay {
    let mut b = BossOverlay::default();
    let now = boss_overlay::now_millis();
    for (i, bar) in d.bars.iter().enumerate() {
        let name_text: Text = serde_json::from_str::<serde_json::Value>(&bar.title_text)
            .map(Text::from)
            .unwrap_or_else(|_| Text::literal(&bar.title_text));
        let event = BossEvent {
            id: (i as u128).saturating_add(1),
            action: BossAction::Add {
                name: Tag::String(name_text.plain().as_str().into()),
                progress: bar.progress,
                color: bar.color as i32,
                overlay: bar.overlay as i32,
                darken: d.darken,
                music: d.music,
                fog: d.fog,
            },
        };
        b.apply(&event, now);
    }
    b
}

pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(data)?;
    drop(f);
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn write_compressed_blob<T: serde::Serialize>(
    path: &Path,
    magic: [u8; 4],
    val: &T,
) -> std::io::Result<(u64, u64, u32)> {
    let raw = rrbin_encode(val).map_err(|e| std::io::Error::other(e.0))?;
    let (codec, stored) = scrub_blob_encode(&raw)?;
    let raw_len = u32::try_from(raw.len()).map_err(|_| std::io::Error::other("blob too big"))?;
    let z_len = u32::try_from(stored.len()).map_err(|_| std::io::Error::other("zblob too big"))?;
    let crc = rrtl_crc32(&stored);
    let mut buf = Vec::with_capacity(19 + stored.len());
    buf.extend_from_slice(&magic);
    buf.extend_from_slice(&SCRUB_DISK_FORMAT_VER.to_le_bytes());
    buf.push(codec);
    buf.extend_from_slice(&raw_len.to_le_bytes());
    buf.extend_from_slice(&z_len.to_le_bytes());
    buf.extend_from_slice(&crc.to_le_bytes());
    buf.extend_from_slice(&stored);
    atomic_write_bytes(path, &buf)?;
    Ok((buf.len() as u64, raw.len() as u64, crc))
}

pub fn read_compressed_blob<T: for<'a> serde::Deserialize<'a>>(
    path: &Path,
    magic: [u8; 4],
) -> Option<T> {
    let mut f = File::open(path).ok()?;
    let mut hdr = [0u8; 19];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != magic {
        return None;
    }
    let ver = u16::from_le_bytes([hdr[4], hdr[5]]);
    if ver != SCRUB_DISK_FORMAT_VER {
        return None;
    }
    let codec = hdr[6];
    let raw_len = u32::from_le_bytes(hdr[7..11].try_into().ok()?) as usize;
    let z_len = u32::from_le_bytes(hdr[11..15].try_into().ok()?) as usize;
    let crc = u32::from_le_bytes(hdr[15..19].try_into().ok()?);
    if z_len > SCRUB_DISK_MAX_BLOB || raw_len > SCRUB_DISK_MAX_BLOB {
        return None;
    }
    let mut stored = vec![0u8; z_len];
    f.read_exact(&mut stored).ok()?;
    if rrtl_crc32(&stored) != crc {
        return None;
    }
    let raw = scrub_blob_decode(codec, &stored, raw_len)?;
    rrbin_decode(&raw).ok()
}

pub struct ClientBlobStats {
    pub total_bytes: u64,
    pub raw_bytes: u64,
    pub block_zlib_len: u32,
    pub block_raw_len: u32,
    pub full_zlib_len: u32,
    pub full_raw_len: u32,
    pub crc32: u32,
}

pub fn write_client_seg_blob(
    path: &Path,
    blocks: &DiskClientSegBlocks,
    full: &DiskClientSegFull,
) -> std::io::Result<ClientBlobStats> {
    let b_raw = rrbin_encode(blocks).map_err(|e| std::io::Error::other(e.0))?;
    let (b_codec, b_z) = scrub_blob_encode(&b_raw)?;
    let f_raw = rrbin_encode(full).map_err(|e| std::io::Error::other(e.0))?;
    let (f_codec, f_z) = scrub_blob_encode(&f_raw)?;
    let b_raw_len = u32::try_from(b_raw.len()).map_err(|_| std::io::Error::other("b_raw too big"))?;
    let b_z_len = u32::try_from(b_z.len()).map_err(|_| std::io::Error::other("b_z too big"))?;
    let b_crc = rrtl_crc32(&b_z);
    let f_raw_len = u32::try_from(f_raw.len()).map_err(|_| std::io::Error::other("f_raw too big"))?;
    let f_z_len = u32::try_from(f_z.len()).map_err(|_| std::io::Error::other("f_z too big"))?;
    let f_crc = rrtl_crc32(&f_z);
    let mut buf = Vec::with_capacity(32 + b_z.len() + f_z.len());
    buf.extend_from_slice(&SCRUB_DISK_CLIENT_MAGIC);
    buf.extend_from_slice(&SCRUB_DISK_FORMAT_VER.to_le_bytes());
    buf.push(b_codec);
    buf.push(f_codec);
    buf.extend_from_slice(&b_raw_len.to_le_bytes());
    buf.extend_from_slice(&b_z_len.to_le_bytes());
    buf.extend_from_slice(&b_crc.to_le_bytes());
    buf.extend_from_slice(&f_raw_len.to_le_bytes());
    buf.extend_from_slice(&f_z_len.to_le_bytes());
    buf.extend_from_slice(&f_crc.to_le_bytes());
    buf.extend_from_slice(&b_z);
    buf.extend_from_slice(&f_z);
    atomic_write_bytes(path, &buf)?;
    Ok(ClientBlobStats {
        total_bytes: buf.len() as u64,
        raw_bytes: (b_raw.len() + f_raw.len()) as u64,
        block_zlib_len: b_z_len,
        block_raw_len: b_raw_len,
        full_zlib_len: f_z_len,
        full_raw_len: f_raw_len,
        crc32: b_crc ^ f_crc,
    })
}

pub fn read_client_seg_blocks(path: &Path) -> Option<DiskClientSegBlocks> {
    let mut f = File::open(path).ok()?;
    let mut hdr = [0u8; 32];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != SCRUB_DISK_CLIENT_MAGIC
        || u16::from_le_bytes([hdr[4], hdr[5]]) != SCRUB_DISK_FORMAT_VER
    {
        return None;
    }
    let b_codec = hdr[6];
    let b_raw_len = u32::from_le_bytes(hdr[8..12].try_into().ok()?) as usize;
    let b_z_len = u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize;
    let b_crc = u32::from_le_bytes(hdr[16..20].try_into().ok()?);
    if b_z_len > SCRUB_DISK_MAX_BLOB || b_raw_len > SCRUB_DISK_MAX_BLOB {
        return None;
    }
    let mut stored = vec![0u8; b_z_len];
    f.read_exact(&mut stored).ok()?;
    if rrtl_crc32(&stored) != b_crc {
        return None;
    }
    let raw = scrub_blob_decode(b_codec, &stored, b_raw_len)?;
    rrbin_decode(&raw).ok()
}

pub fn read_client_seg_full(path: &Path) -> Option<(DiskClientSegBlocks, DiskClientSegFull)> {
    let mut f = File::open(path).ok()?;
    let mut hdr = [0u8; 32];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != SCRUB_DISK_CLIENT_MAGIC
        || u16::from_le_bytes([hdr[4], hdr[5]]) != SCRUB_DISK_FORMAT_VER
    {
        return None;
    }
    let b_codec = hdr[6];
    let f_codec = hdr[7];
    let b_raw_len = u32::from_le_bytes(hdr[8..12].try_into().ok()?) as usize;
    let b_z_len = u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize;
    let b_crc = u32::from_le_bytes(hdr[16..20].try_into().ok()?);
    let f_raw_len = u32::from_le_bytes(hdr[20..24].try_into().ok()?) as usize;
    let f_z_len = u32::from_le_bytes(hdr[24..28].try_into().ok()?) as usize;
    let f_crc = u32::from_le_bytes(hdr[28..32].try_into().ok()?);
    if b_z_len.max(f_z_len) > SCRUB_DISK_MAX_BLOB || b_raw_len.max(f_raw_len) > SCRUB_DISK_MAX_BLOB {
        return None;
    }
    let mut b_stored = vec![0u8; b_z_len];
    f.read_exact(&mut b_stored).ok()?;
    if rrtl_crc32(&b_stored) != b_crc {
        return None;
    }
    let mut f_stored = vec![0u8; f_z_len];
    f.read_exact(&mut f_stored).ok()?;
    if rrtl_crc32(&f_stored) != f_crc {
        return None;
    }
    let b_raw = scrub_blob_decode(b_codec, &b_stored, b_raw_len)?;
    let f_raw = scrub_blob_decode(f_codec, &f_stored, f_raw_len)?;
    let blocks = rrbin_decode(&b_raw).ok()?;
    let full = rrbin_decode(&f_raw).ok()?;
    Some((blocks, full))
}

