use horizon_client::fast_hash::FxHashMap;
use horizon_core::{
    geometry::Vec3,
    nbt::{self, Limits as NbtLimits, Tag},
    random::LegacyRandom,
};
use horizon_world::compression::Compression;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};


use super::rrtl::*;

pub struct ParticleTickState {
    pub id: u32,
    pub template_id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub size: f32,
    pub rgba: [f32; 4],
    pub age: i32,
}

fn encode_particles_soa_raw(frames: &[Vec<ParticleTickState>]) -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    for states in frames {
        let n = states.len();
        raw.extend_from_slice(&(n as u32).to_le_bytes());
        let mut prev_id = 0u32;
        for s in states {
            raw.extend_from_slice(&s.id.wrapping_sub(prev_id).to_le_bytes());
            prev_id = s.id;
        }
        let mut prev_tpl = 0u32;
        for s in states {
            raw.extend_from_slice(&(s.template_id ^ prev_tpl).to_le_bytes());
            prev_tpl = s.template_id;
        }
        for axis in 0..3 {
            let mut prev = 0u64;
            for s in states {
                let bits = s.pos[axis].to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }
        for axis in 0..3 {
            let mut prev = 0u64;
            for s in states {
                let bits = s.vel[axis].to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }
        let mut prev_sz = 0u32;
        for s in states {
            let bits = s.size.to_bits();
            raw.extend_from_slice(&(bits ^ prev_sz).to_le_bytes());
            prev_sz = bits;
        }
        for ch in 0..4 {
            let mut prev = 0u32;
            for s in states {
                let bits = s.rgba[ch].to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }
        for s in states {
            raw.extend_from_slice(&s.age.to_le_bytes());
        }
    }
    raw
}

fn decode_particles_soa_raw(raw: &[u8]) -> Option<Vec<Vec<ParticleTickState>>> {
    let mut pos = 0usize;
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let slice = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let read_u64 = |buf: &[u8], idx: &mut usize| -> Option<u64> {
        let slice = buf.get(*idx..*idx + 8)?;
        *idx += 8;
        Some(u64::from_le_bytes(slice.try_into().ok()?))
    };
    let frame_count = read_u32(raw, &mut pos)? as usize;
    let mut out = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        let n = read_u32(raw, &mut pos)? as usize;
        let mut ids = Vec::with_capacity(n);
        let mut prev_id = 0u32;
        for _ in 0..n {
            prev_id = prev_id.wrapping_add(read_u32(raw, &mut pos)?);
            ids.push(prev_id);
        }
        let mut tpls = Vec::with_capacity(n);
        let mut prev_tpl = 0u32;
        for _ in 0..n {
            prev_tpl ^= read_u32(raw, &mut pos)?;
            tpls.push(prev_tpl);
        }
        let mut read_f64_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f64>> {
            let mut col = Vec::with_capacity(n);
            let mut prev = 0u64;
            for _ in 0..n {
                prev ^= read_u64(buf, idx)?;
                col.push(f64::from_bits(prev));
            }
            Some(col)
        };
        let mut read_f32_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f32>> {
            let mut col = Vec::with_capacity(n);
            let mut prev = 0u32;
            for _ in 0..n {
                prev ^= read_u32(buf, idx)?;
                col.push(f32::from_bits(prev));
            }
            Some(col)
        };
        let px = read_f64_col(raw, &mut pos)?;
        let py = read_f64_col(raw, &mut pos)?;
        let pz = read_f64_col(raw, &mut pos)?;
        let vx = read_f64_col(raw, &mut pos)?;
        let vy = read_f64_col(raw, &mut pos)?;
        let vz = read_f64_col(raw, &mut pos)?;
        let sz = read_f32_col(raw, &mut pos)?;
        let r = read_f32_col(raw, &mut pos)?;
        let g = read_f32_col(raw, &mut pos)?;
        let b = read_f32_col(raw, &mut pos)?;
        let a = read_f32_col(raw, &mut pos)?;
        let mut frame = Vec::with_capacity(n);
        for i in 0..n {
            let age = read_u32(raw, &mut pos)? as i32;
            frame.push(ParticleTickState {
                id: ids[i],
                template_id: tpls[i],
                pos: [px[i], py[i], pz[i]],
                vel: [vx[i], vy[i], vz[i]],
                size: sz[i],
                rgba: [r[i], g[i], b[i], a[i]],
                age,
            });
        }
        out.push(frame);
    }
    Some(out)
}

fn encode_client_mobs_soa_raw(frames: &[Vec<MobPoseRecord>]) -> Vec<u8> {
    let mut raw = Vec::new();
    let total: usize = frames.iter().map(Vec::len).sum();
    raw.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    raw.extend_from_slice(&(total as u32).to_le_bytes());
    for f in frames {
        raw.extend_from_slice(&(f.len() as u32).to_le_bytes());
    }
    let flat: Vec<&MobPoseRecord> = frames.iter().flat_map(|f| f.iter()).collect();
    let mut prev_id = 0u32;
    for p in &flat {
        raw.extend_from_slice(&p.id.wrapping_sub(prev_id).to_le_bytes());
        prev_id = p.id;
    }
    for axis in 0..3 {
        let mut prev = 0u64;
        for p in &flat {
            let bits = p.pos[axis].to_bits();
            raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
            prev = bits;
        }
    }
    macro_rules! c_f32 {
        ($get:expr) => {{
            let mut prev = 0u32;
            for p in &flat {
                let bits = ($get)(*p).to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }
    macro_rules! c_i32 {
        ($get:expr) => {{
            let mut prev = 0u32;
            for p in &flat {
                let bits = ($get)(*p) as u32;
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }
    c_f32!(|p: &MobPoseRecord| p.yaw);
    c_f32!(|p: &MobPoseRecord| p.body_yaw);
    c_f32!(|p: &MobPoseRecord| p.head_yaw);
    c_f32!(|p: &MobPoseRecord| p.head_pitch);
    c_f32!(|p: &MobPoseRecord| p.limb_position);
    c_f32!(|p: &MobPoseRecord| p.limb_speed);
    c_f32!(|p: &MobPoseRecord| p.attack_anim);
    c_f32!(|p: &MobPoseRecord| p.swell);
    c_f32!(|p: &MobPoseRecord| p.health);
    c_i32!(|p: &MobPoseRecord| p.hurt_time);
    c_i32!(|p: &MobPoseRecord| p.death_time);
    c_i32!(|p: &MobPoseRecord| p.size);
    c_i32!(|p: &MobPoseRecord| p.villager_level);
    c_i32!(|p: &MobPoseRecord| p.age);
    c_i32!(|p: &MobPoseRecord| p.fire_ticks);
    {
        let mut prev = 0u32;
        for p in &flat {
            raw.extend_from_slice(&(p.template_idx ^ prev).to_le_bytes());
            prev = p.template_idx;
        }
    }
    for p in &flat {
        let mut flags = 0u8;
        if p.alive {
            flags |= 1;
        }
        if p.sheared {
            flags |= 2;
        }
        if p.sitting {
            flags |= 4;
        }
        if p.sitting_pose {
            flags |= 8;
        }
        if p.charged {
            flags |= 16;
        }
        if p.invisible {
            flags |= 32;
        }
        if p.glowing {
            flags |= 64;
        }
        if p.fire_ticks > 0 {
            flags |= 128;
        }
        raw.push(flags);
    }
    for p in &flat {
        raw.push(p.color);
    }
    for p in &flat {
        raw.push(p.profession);
    }
    for p in &flat {
        raw.push(p.variant);
    }
    for p in &flat {
        raw.push(p.variant2);
    }
    for p in &flat {
        raw.push(p.variant3);
    }
    raw
}

fn decode_client_mobs_soa_raw(raw: &[u8]) -> Option<Vec<Vec<MobPoseRecord>>> {
    let mut pos = 0usize;
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let slice = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let read_u64 = |buf: &[u8], idx: &mut usize| -> Option<u64> {
        let slice = buf.get(*idx..*idx + 8)?;
        *idx += 8;
        Some(u64::from_le_bytes(slice.try_into().ok()?))
    };
    let frame_count = read_u32(raw, &mut pos)? as usize;
    let total = read_u32(raw, &mut pos)? as usize;
    let mut lens = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        lens.push(read_u32(raw, &mut pos)? as usize);
    }
    let mut ids = Vec::with_capacity(total);
    let mut prev_id = 0u32;
    for _ in 0..total {
        prev_id = prev_id.wrapping_add(read_u32(raw, &mut pos)?);
        ids.push(prev_id);
    }
    let mut read_f64_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f64>> {
        let mut col = Vec::with_capacity(total);
        let mut prev = 0u64;
        for _ in 0..total {
            prev ^= read_u64(buf, idx)?;
            col.push(f64::from_bits(prev));
        }
        Some(col)
    };
    let mut read_f32_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f32>> {
        let mut col = Vec::with_capacity(total);
        let mut prev = 0u32;
        for _ in 0..total {
            prev ^= read_u32(buf, idx)?;
            col.push(f32::from_bits(prev));
        }
        Some(col)
    };
    let mut read_i32_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<i32>> {
        let mut col = Vec::with_capacity(total);
        let mut prev = 0u32;
        for _ in 0..total {
            prev ^= read_u32(buf, idx)?;
            col.push(prev as i32);
        }
        Some(col)
    };
    let px = read_f64_col(raw, &mut pos)?;
    let py = read_f64_col(raw, &mut pos)?;
    let pz = read_f64_col(raw, &mut pos)?;
    let yaw = read_f32_col(raw, &mut pos)?;
    let byaw = read_f32_col(raw, &mut pos)?;
    let hyaw = read_f32_col(raw, &mut pos)?;
    let hpitch = read_f32_col(raw, &mut pos)?;
    let lpos = read_f32_col(raw, &mut pos)?;
    let lspd = read_f32_col(raw, &mut pos)?;
    let atk = read_f32_col(raw, &mut pos)?;
    let sw = read_f32_col(raw, &mut pos)?;
    let hp = read_f32_col(raw, &mut pos)?;
    let ht = read_i32_col(raw, &mut pos)?;
    let dt = read_i32_col(raw, &mut pos)?;
    let sz = read_i32_col(raw, &mut pos)?;
    let vill_lvl = read_i32_col(raw, &mut pos)?;
    let age = read_i32_col(raw, &mut pos)?;
    let fire_ticks = read_i32_col(raw, &mut pos)?;
    let mut template_idxs = Vec::with_capacity(total);
    {
        let mut prev = 0u32;
        for _ in 0..total {
            prev ^= read_u32(raw, &mut pos)?;
            template_idxs.push(prev);
        }
    }
    let flags = raw.get(pos..pos + total)?;
    pos += total;
    let colors = raw.get(pos..pos + total)?;
    pos += total;
    let professions = raw.get(pos..pos + total)?;
    pos += total;
    let variants = raw.get(pos..pos + total)?;
    pos += total;
    let variants2 = raw.get(pos..pos + total)?;
    pos += total;
    let variants3 = raw.get(pos..pos + total)?;
    let mut out = Vec::with_capacity(frame_count);
    let mut cursor = 0usize;
    for len in lens {
        let mut frame = Vec::with_capacity(len);
        for _ in 0..len {
            let i = cursor;
            cursor += 1;
            let f = flags[i];
            frame.push(MobPoseRecord {
                id: ids[i],
                template_idx: template_idxs[i],
                pos: [px[i], py[i], pz[i]],
                yaw: yaw[i],
                body_yaw: byaw[i],
                head_yaw: hyaw[i],
                head_pitch: hpitch[i],
                limb_position: lpos[i],
                limb_speed: lspd[i],
                attack_anim: atk[i],
                swell: sw[i],
                health: hp[i],
                alive: f & 1 != 0,
                hurt_time: ht[i],
                death_time: dt[i],
                sheared: f & 2 != 0,
                color: colors[i],
                size: sz[i],
                profession: professions[i],
                villager_level: vill_lvl[i],
                variant: variants[i],
                variant2: variants2[i],
                variant3: variants3[i],
                age: age[i],
                sitting: f & 4 != 0,
                sitting_pose: f & 8 != 0,
                charged: f & 16 != 0,
                invisible: f & 32 != 0,
                glowing: f & 64 != 0,
                fire_ticks: fire_ticks[i],
            });
        }
        out.push(frame);
    }
    Some(out)
}

pub fn rrtl_seal_client_segment(
    seg_id: u64,
    start_tick: i64,
    end_tick: i64,
    particle_frames: Vec<Vec<ParticleTickState>>,
    mob_frames: Vec<Vec<MobPoseRecord>>,
) {
    let p_raw = encode_particles_soa_raw(&particle_frames);
    let p_raw_len = p_raw.len();
    let p_lz4 = Compression::Lz4.encode(&p_raw).unwrap_or(p_raw);
    let m_raw = encode_client_mobs_soa_raw(&mob_frames);
    let m_raw_len = m_raw.len();
    let m_lz4 = Compression::Lz4.encode(&m_raw).unwrap_or(m_raw);
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_segments.push_back(RrtlClientSegment {
            seg_id,
            start_tick,
            end_tick,
            blob: RrtlBlob::RamLz4 {
                data: p_lz4,
                raw_len: p_raw_len,
            },
        });
        st.client_mob_segments.push_back(RrtlClientSegment {
            seg_id,
            start_tick,
            end_tick,
            blob: RrtlBlob::RamLz4 {
                data: m_lz4,
                raw_len: m_raw_len,
            },
        });
        st.maybe_spill_client();
    }
}

pub fn rrtl_load_particle_frame(seg_id: u64, offset: usize) -> Vec<ParticleTickState> {
    let Ok(mut st) = rrtl_store().lock() else {
        return Vec::new();
    };
    if let Some(pos) = st.particle_lru.iter().position(|(id, _)| *id == seg_id) {
        let entry = st.particle_lru.remove(pos).unwrap();
        let res = entry.1.get(offset).cloned().unwrap_or_default();
        st.particle_lru.push_back(entry);
        return res;
    }
    let blob = match st.particle_segments.iter().find(|s| s.seg_id == seg_id) {
        Some(seg) => seg.blob.clone(),
        None => return Vec::new(),
    };
    let Some(raw) = st.decode_blob_raw(&blob) else {
        return Vec::new();
    };
    let Some(decoded) = decode_particles_soa_raw(&raw) else {
        return Vec::new();
    };
    let res = decoded.get(offset).cloned().unwrap_or_default();
    if st.particle_lru.len() >= PARTICLE_LRU_CAP {
        st.particle_lru.pop_front();
    }
    st.particle_lru.push_back((seg_id, decoded));
    res
}

pub fn rrtl_load_client_mobs_frame(seg_id: u64, offset: usize) -> Vec<MobPoseRecord> {
    let Ok(mut st) = rrtl_store().lock() else {
        return Vec::new();
    };
    if let Some(pos) = st.client_mob_lru.iter().position(|(id, _)| *id == seg_id) {
        let entry = st.client_mob_lru.remove(pos).unwrap();
        let res = entry.1.get(offset).cloned().unwrap_or_default();
        st.client_mob_lru.push_back(entry);
        return res;
    }
    let blob = match st.client_mob_segments.iter().find(|s| s.seg_id == seg_id) {
        Some(seg) => seg.blob.clone(),
        None => return Vec::new(),
    };
    let Some(raw) = st.decode_blob_raw(&blob) else {
        return Vec::new();
    };
    let Some(decoded) = decode_client_mobs_soa_raw(&raw) else {
        return Vec::new();
    };
    let res = decoded.get(offset).cloned().unwrap_or_default();
    if st.client_mob_lru.len() >= PARTICLE_LRU_CAP {
        st.client_mob_lru.pop_front();
    }
    st.client_mob_lru.push_back((seg_id, decoded));
    res
}

pub fn rrtl_truncate_client_after(max_tick: i64) {
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_segments.retain(|s| s.start_tick <= max_tick);
        st.particle_lru.clear();
        st.client_mob_segments.retain(|s| s.start_tick <= max_tick);
        st.client_mob_lru.clear();
        st.recompute_client_stats();
    }
}

pub fn rrtl_clear_client() {
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_segments.clear();
        st.particle_lru.clear();
        st.client_mob_segments.clear();
        st.client_mob_lru.clear();
        st.recompute_client_stats();
    }
}

#[derive(Clone, Copy)]
