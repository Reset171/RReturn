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

pub struct MobCompactPatch {
    pub id: u32,
    pub position: Vec3,
    pub previous: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub previous_yaw: f32,
    pub body_yaw: f32,
    pub previous_body_yaw: f32,
    pub head_yaw: f32,
    pub previous_head_yaw: f32,
    pub head_pitch: f32,
    pub previous_head_pitch: f32,
    pub limb_position: f32,
    pub limb_speed: f32,
    pub previous_limb_speed: f32,
    pub attack_anim: f32,
    pub health: f32,
    pub hurt_time: i32,
    pub invulnerable: i32,
    pub last_hurt: f32,
    pub death_time: i32,
    pub age: u32,
    pub swell: i32,
    pub previous_swell: i32,
    pub ambient_timer: i32,
    pub rng_state: u64,
    pub rng_gaussian: Option<f64>,
    pub anger: i32,
    pub anger_end: i64,
    pub counter: i32,
    pub counter2: i32,
    pub anim_ticks: i32,
    pub egg_time: i32,
    pub flag: bool,
    pub flag2: bool,
    pub sheared: bool,
    pub color: u8,
    pub size: i32,
    pub mount: Option<u32>,
    pub rider: Option<u32>,
    pub leader: Option<u32>,
    pub aggressive: bool,
    pub vector: [f64; 3],
    pub ints: [i32; 6],
    pub profession: u8,
    pub villager_level: i32,
    pub variant: u8,
    pub variant2: u8,
}

impl MobCompactPatch {
    pub fn from_mob(m: &super::super::Mob) -> Self {
        Self {
            id: m.id,
            position: m.position,
            previous: m.previous,
            velocity: m.velocity,
            yaw: m.yaw,
            previous_yaw: m.previous_yaw,
            body_yaw: m.body_yaw,
            previous_body_yaw: m.previous_body_yaw,
            head_yaw: m.head_yaw,
            previous_head_yaw: m.previous_head_yaw,
            head_pitch: m.head_pitch,
            previous_head_pitch: m.previous_head_pitch,
            limb_position: m.limb_position,
            limb_speed: m.limb_speed,
            previous_limb_speed: m.previous_limb_speed,
            attack_anim: m.anim.attack_anim,
            health: m.health,
            hurt_time: m.hurt_time,
            invulnerable: m.invulnerable,
            last_hurt: m.last_hurt,
            death_time: m.death_time,
            age: m.age,
            swell: m.swell,
            previous_swell: m.previous_swell,
            ambient_timer: m.ambient_timer,
            rng_state: m.random.state(),
            rng_gaussian: m.random.cached_gaussian(),
            anger: m.extra.anger,
            anger_end: m.extra.anger_end,
            counter: m.extra.counter,
            counter2: m.extra.counter2,
            anim_ticks: m.extra.anim_ticks,
            egg_time: m.extra.egg_time,
            flag: m.extra.flag,
            flag2: m.extra.flag2,
            sheared: m.extra.sheared,
            color: m.extra.color,
            size: m.extra.size,
            mount: m.extra.mount,
            rider: m.extra.rider,
            leader: m.extra.leader,
            aggressive: m.ai.aggressive,
            vector: m.extra.vector,
            ints: m.extra.ints,
            profession: m.extra.profession.index().unwrap_or(0),
            villager_level: m.extra.villager_level,
            variant: m.extra.variant,
            variant2: m.extra.variant2,
        }
    }

    pub fn apply_to(&self, m: &mut super::super::Mob) {
        m.position = self.position;
        m.previous = self.previous;
        m.velocity = self.velocity;
        m.yaw = self.yaw;
        m.previous_yaw = self.previous_yaw;
        m.body_yaw = self.body_yaw;
        m.previous_body_yaw = self.previous_body_yaw;
        m.head_yaw = self.head_yaw;
        m.previous_head_yaw = self.previous_head_yaw;
        m.head_pitch = self.head_pitch;
        m.previous_head_pitch = self.previous_head_pitch;
        m.limb_position = self.limb_position;
        m.limb_speed = self.limb_speed;
        m.previous_limb_speed = self.previous_limb_speed;
        m.anim.attack_anim = self.attack_anim;
        m.anim.attack_anim_o = self.attack_anim;
        m.health = self.health;
        m.hurt_time = self.hurt_time;
        m.invulnerable = self.invulnerable;
        m.last_hurt = self.last_hurt;
        m.death_time = self.death_time;
        m.age = self.age;
        m.swell = self.swell;
        m.previous_swell = self.previous_swell;
        m.ambient_timer = self.ambient_timer;
        if self.rng_state != 0 || self.rng_gaussian.is_some() {
            m.random = horizon_core::random::EntityRandom::own(LegacyRandom::from((
                self.rng_state,
                self.rng_gaussian,
            )));
        }
        m.extra.anger = self.anger;
        m.extra.anger_end = self.anger_end;
        m.extra.counter = self.counter;
        m.extra.counter2 = self.counter2;
        m.extra.anim_ticks = self.anim_ticks;
        m.extra.egg_time = self.egg_time;
        m.extra.flag = self.flag;
        m.extra.flag2 = self.flag2;
        m.extra.sheared = self.sheared;
        m.extra.color = self.color;
        m.extra.size = self.size;
        m.extra.mount = self.mount;
        m.extra.rider = self.rider;
        m.extra.leader = self.leader;
        m.ai.aggressive = self.aggressive;
        m.extra.vector = self.vector;
        m.extra.ints = self.ints;
        m.extra.profession = horizon_client::mobs::villager::ProfessionState::from_index(self.profession);
        m.extra.villager_level = self.villager_level;
        m.extra.variant = self.variant;
        m.extra.variant2 = self.variant2;
    }
}

pub fn encode_mob_patch_batches_rrtl(
    batches: &[(u16, u16, Vec<MobCompactPatch>)],
) -> RrtlBlob {
    let mut raw = Vec::new();
    let total: usize = batches.iter().map(|(_, _, v)| v.len()).sum();
    raw.extend_from_slice(&(batches.len() as u32).to_le_bytes());
    raw.extend_from_slice(&(total as u32).to_le_bytes());
    for (tick_idx, dim_idx, list) in batches {
        raw.extend_from_slice(&tick_idx.to_le_bytes());
        raw.extend_from_slice(&dim_idx.to_le_bytes());
        raw.extend_from_slice(&(list.len() as u32).to_le_bytes());
    }
    let flat: Vec<&MobCompactPatch> = batches.iter().flat_map(|(_, _, v)| v.iter()).collect();
    let mut prev_u32 = 0u32;
    for p in &flat {
        raw.extend_from_slice(&p.id.wrapping_sub(prev_u32).to_le_bytes());
        prev_u32 = p.id;
    }
    macro_rules! col_f64 {
        ($get:expr) => {{
            let mut prev = 0u64;
            for p in &flat {
                let bits = ($get)(*p).to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }
    macro_rules! col_f32 {
        ($get:expr) => {{
            let mut prev = 0u32;
            for p in &flat {
                let bits = ($get)(*p).to_bits();
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }
    macro_rules! col_i32 {
        ($get:expr) => {{
            let mut prev = 0u32;
            for p in &flat {
                let bits = ($get)(*p) as u32;
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }
    macro_rules! col_u64 {
        ($get:expr) => {{
            let mut prev = 0u64;
            for p in &flat {
                let bits = ($get)(*p);
                raw.extend_from_slice(&(bits ^ prev).to_le_bytes());
                prev = bits;
            }
        }};
    }

    col_f64!(|p: &MobCompactPatch| p.position.x);
    col_f64!(|p: &MobCompactPatch| p.position.y);
    col_f64!(|p: &MobCompactPatch| p.position.z);
    col_f64!(|p: &MobCompactPatch| p.previous.x);
    col_f64!(|p: &MobCompactPatch| p.previous.y);
    col_f64!(|p: &MobCompactPatch| p.previous.z);
    col_f64!(|p: &MobCompactPatch| p.velocity.x);
    col_f64!(|p: &MobCompactPatch| p.velocity.y);
    col_f64!(|p: &MobCompactPatch| p.velocity.z);
    col_f64!(|p: &MobCompactPatch| p.vector[0]);
    col_f64!(|p: &MobCompactPatch| p.vector[1]);
    col_f64!(|p: &MobCompactPatch| p.vector[2]);

    col_f32!(|p: &MobCompactPatch| p.yaw);
    col_f32!(|p: &MobCompactPatch| p.previous_yaw);
    col_f32!(|p: &MobCompactPatch| p.body_yaw);
    col_f32!(|p: &MobCompactPatch| p.previous_body_yaw);
    col_f32!(|p: &MobCompactPatch| p.head_yaw);
    col_f32!(|p: &MobCompactPatch| p.previous_head_yaw);
    col_f32!(|p: &MobCompactPatch| p.head_pitch);
    col_f32!(|p: &MobCompactPatch| p.previous_head_pitch);
    col_f32!(|p: &MobCompactPatch| p.limb_position);
    col_f32!(|p: &MobCompactPatch| p.limb_speed);
    col_f32!(|p: &MobCompactPatch| p.previous_limb_speed);
    col_f32!(|p: &MobCompactPatch| p.attack_anim);
    col_f32!(|p: &MobCompactPatch| p.health);
    col_f32!(|p: &MobCompactPatch| p.last_hurt);

    col_i32!(|p: &MobCompactPatch| p.hurt_time);
    col_i32!(|p: &MobCompactPatch| p.invulnerable);
    col_i32!(|p: &MobCompactPatch| p.death_time);
    col_i32!(|p: &MobCompactPatch| p.age as i32);
    col_i32!(|p: &MobCompactPatch| p.swell);
    col_i32!(|p: &MobCompactPatch| p.previous_swell);
    col_i32!(|p: &MobCompactPatch| p.ambient_timer);
    col_i32!(|p: &MobCompactPatch| p.anger);
    col_i32!(|p: &MobCompactPatch| p.counter);
    col_i32!(|p: &MobCompactPatch| p.counter2);
    col_i32!(|p: &MobCompactPatch| p.anim_ticks);
    col_i32!(|p: &MobCompactPatch| p.egg_time);
    col_i32!(|p: &MobCompactPatch| p.size);
    for idx in 0..6 {
        col_i32!(|p: &MobCompactPatch| p.ints[idx]);
    }
    col_i32!(|p: &MobCompactPatch| p.mount.map_or(-1, |v| v as i32));
    col_i32!(|p: &MobCompactPatch| p.rider.map_or(-1, |v| v as i32));
    col_i32!(|p: &MobCompactPatch| p.leader.map_or(-1, |v| v as i32));
    col_i32!(|p: &MobCompactPatch| p.villager_level);

    col_u64!(|p: &MobCompactPatch| p.rng_state);
    col_u64!(|p: &MobCompactPatch| p.anger_end as u64);
    col_u64!(|p: &MobCompactPatch| p.rng_gaussian.map_or(0, f64::to_bits));

    for p in &flat {
        let mut flags = 0u8;
        if p.flag {
            flags |= 1;
        }
        if p.flag2 {
            flags |= 2;
        }
        if p.sheared {
            flags |= 4;
        }
        if p.aggressive {
            flags |= 8;
        }
        if p.rng_gaussian.is_some() {
            flags |= 16;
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

    let raw_len = raw.len();
    let data = Compression::Lz4.encode(&raw).unwrap_or(raw);
    RrtlBlob::RamLz4 { data, raw_len }
}

pub fn decode_mob_patch_batches_rrtl(
    blob: &RrtlBlob,
) -> Option<Vec<(u16, u16, Vec<MobCompactPatch>)>> {
    let raw = rrtl_decode_blob_raw(blob)?;
    let mut pos = 0usize;
    let read_u16 = |buf: &[u8], idx: &mut usize| -> Option<u16> {
        let s = buf.get(*idx..*idx + 2)?;
        *idx += 2;
        Some(u16::from_le_bytes(s.try_into().ok()?))
    };
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let s = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    };
    let read_u64 = |buf: &[u8], idx: &mut usize| -> Option<u64> {
        let s = buf.get(*idx..*idx + 8)?;
        *idx += 8;
        Some(u64::from_le_bytes(s.try_into().ok()?))
    };

    let batch_count = read_u32(&raw, &mut pos)? as usize;
    let total = read_u32(&raw, &mut pos)? as usize;
    let mut headers = Vec::with_capacity(batch_count);
    for _ in 0..batch_count {
        let t = read_u16(&raw, &mut pos)?;
        let d = read_u16(&raw, &mut pos)?;
        let n = read_u32(&raw, &mut pos)? as usize;
        headers.push((t, d, n));
    }

    let mut ids = Vec::with_capacity(total);
    let mut prev_id = 0u32;
    for _ in 0..total {
        prev_id = prev_id.wrapping_add(read_u32(&raw, &mut pos)?);
        ids.push(prev_id);
    }

    let mut read_f64_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f64>> {
        let mut out = Vec::with_capacity(total);
        let mut prev = 0u64;
        for _ in 0..total {
            prev ^= read_u64(buf, idx)?;
            out.push(f64::from_bits(prev));
        }
        Some(out)
    };
    let mut read_f32_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<f32>> {
        let mut out = Vec::with_capacity(total);
        let mut prev = 0u32;
        for _ in 0..total {
            prev ^= read_u32(buf, idx)?;
            out.push(f32::from_bits(prev));
        }
        Some(out)
    };
    let mut read_i32_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<i32>> {
        let mut out = Vec::with_capacity(total);
        let mut prev = 0u32;
        for _ in 0..total {
            prev ^= read_u32(buf, idx)?;
            out.push(prev as i32);
        }
        Some(out)
    };
    let mut read_u64_col = |buf: &[u8], idx: &mut usize| -> Option<Vec<u64>> {
        let mut out = Vec::with_capacity(total);
        let mut prev = 0u64;
        for _ in 0..total {
            prev ^= read_u64(buf, idx)?;
            out.push(prev);
        }
        Some(out)
    };

    let px = read_f64_col(&raw, &mut pos)?;
    let py = read_f64_col(&raw, &mut pos)?;
    let pz = read_f64_col(&raw, &mut pos)?;
    let prx = read_f64_col(&raw, &mut pos)?;
    let pry = read_f64_col(&raw, &mut pos)?;
    let prz = read_f64_col(&raw, &mut pos)?;
    let vx = read_f64_col(&raw, &mut pos)?;
    let vy = read_f64_col(&raw, &mut pos)?;
    let vz = read_f64_col(&raw, &mut pos)?;
    let vec0 = read_f64_col(&raw, &mut pos)?;
    let vec1 = read_f64_col(&raw, &mut pos)?;
    let vec2 = read_f64_col(&raw, &mut pos)?;

    let yaw = read_f32_col(&raw, &mut pos)?;
    let pyaw = read_f32_col(&raw, &mut pos)?;
    let byaw = read_f32_col(&raw, &mut pos)?;
    let pbyaw = read_f32_col(&raw, &mut pos)?;
    let hyaw = read_f32_col(&raw, &mut pos)?;
    let phyaw = read_f32_col(&raw, &mut pos)?;
    let hpitch = read_f32_col(&raw, &mut pos)?;
    let phpitch = read_f32_col(&raw, &mut pos)?;
    let limb_pos = read_f32_col(&raw, &mut pos)?;
    let limb_spd = read_f32_col(&raw, &mut pos)?;
    let plimb_spd = read_f32_col(&raw, &mut pos)?;
    let attack = read_f32_col(&raw, &mut pos)?;
    let health = read_f32_col(&raw, &mut pos)?;
    let last_hurt = read_f32_col(&raw, &mut pos)?;

    let hurt_time = read_i32_col(&raw, &mut pos)?;
    let invuln = read_i32_col(&raw, &mut pos)?;
    let death_time = read_i32_col(&raw, &mut pos)?;
    let age = read_i32_col(&raw, &mut pos)?;
    let swell = read_i32_col(&raw, &mut pos)?;
    let pswell = read_i32_col(&raw, &mut pos)?;
    let amb = read_i32_col(&raw, &mut pos)?;
    let anger = read_i32_col(&raw, &mut pos)?;
    let counter = read_i32_col(&raw, &mut pos)?;
    let counter2 = read_i32_col(&raw, &mut pos)?;
    let anim_ticks = read_i32_col(&raw, &mut pos)?;
    let egg_time = read_i32_col(&raw, &mut pos)?;
    let size = read_i32_col(&raw, &mut pos)?;
    let i0 = read_i32_col(&raw, &mut pos)?;
    let i1 = read_i32_col(&raw, &mut pos)?;
    let i2 = read_i32_col(&raw, &mut pos)?;
    let i3 = read_i32_col(&raw, &mut pos)?;
    let i4 = read_i32_col(&raw, &mut pos)?;
    let i5 = read_i32_col(&raw, &mut pos)?;
    let mount = read_i32_col(&raw, &mut pos)?;
    let rider = read_i32_col(&raw, &mut pos)?;
    let leader = read_i32_col(&raw, &mut pos)?;
    let vill_lvl = read_i32_col(&raw, &mut pos)?;

    let rng_state = read_u64_col(&raw, &mut pos)?;
    let anger_end = read_u64_col(&raw, &mut pos)?;
    let rng_g_bits = read_u64_col(&raw, &mut pos)?;

    let flags = raw.get(pos..pos + total)?;
    pos += total;
    let colors = raw.get(pos..pos + total)?;
    pos += total;
    let professions = raw.get(pos..pos + total)?;
    pos += total;
    let variants = raw.get(pos..pos + total)?;
    pos += total;
    let variants2 = raw.get(pos..pos + total)?;

    let mut out = Vec::with_capacity(batch_count);
    let mut cursor = 0usize;
    for (tick_idx, dim_idx, count) in headers {
        let mut list = Vec::with_capacity(count);
        for _ in 0..count {
            let i = cursor;
            cursor += 1;
            let f = flags[i];
            list.push(MobCompactPatch {
                id: ids[i],
                position: Vec3::new(px[i], py[i], pz[i]),
                previous: Vec3::new(prx[i], pry[i], prz[i]),
                velocity: Vec3::new(vx[i], vy[i], vz[i]),
                yaw: yaw[i],
                previous_yaw: pyaw[i],
                body_yaw: byaw[i],
                previous_body_yaw: pbyaw[i],
                head_yaw: hyaw[i],
                previous_head_yaw: phyaw[i],
                head_pitch: hpitch[i],
                previous_head_pitch: phpitch[i],
                limb_position: limb_pos[i],
                limb_speed: limb_spd[i],
                previous_limb_speed: plimb_spd[i],
                attack_anim: attack[i],
                health: health[i],
                hurt_time: hurt_time[i],
                invulnerable: invuln[i],
                last_hurt: last_hurt[i],
                death_time: death_time[i],
                age: age[i] as u32,
                swell: swell[i],
                previous_swell: pswell[i],
                ambient_timer: amb[i],
                rng_state: rng_state[i],
                rng_gaussian: (f & 16 != 0).then(|| f64::from_bits(rng_g_bits[i])),
                anger: anger[i],
                anger_end: anger_end[i] as i64,
                counter: counter[i],
                counter2: counter2[i],
                anim_ticks: anim_ticks[i],
                egg_time: egg_time[i],
                flag: f & 1 != 0,
                flag2: f & 2 != 0,
                sheared: f & 4 != 0,
                color: colors[i],
                size: size[i],
                mount: (mount[i] >= 0).then_some(mount[i] as u32),
                rider: (rider[i] >= 0).then_some(rider[i] as u32),
                leader: (leader[i] >= 0).then_some(leader[i] as u32),
                aggressive: f & 8 != 0,
                vector: [vec0[i], vec1[i], vec2[i]],
                ints: [i0[i], i1[i], i2[i], i3[i], i4[i], i5[i]],
                profession: professions[i],
                villager_level: vill_lvl[i],
                variant: variants[i],
                variant2: variants2[i],
            });
        }
        out.push((tick_idx, dim_idx, list));
    }
    Some(out)
}

pub fn rrtl_encode_tag_bytes(tag: &Tag) -> Option<Vec<u8>> {
    nbt::write_network(tag, NbtLimits::saved()).ok()
}

pub fn rrtl_decode_tag_bytes(bytes: &[u8]) -> Option<Tag> {
    nbt::read_network(bytes, NbtLimits::saved())
        .ok()
        .map(|(t, _)| t)
}