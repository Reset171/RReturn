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

use super::scrub_disk_codec::*;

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

