use horizon_core::{
    geometry::Vec3,
    nbt::{self, Limits as NbtLimits, Tag},
    random::LegacyRandom,
};
use horizon_world::compression::Compression;

use super::rrtl::*;
use super::rrtl_legacy::*;

#[derive(Clone, Copy)]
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
        m.extra.profession =
            horizon_client::mobs::villager::ProfessionState::from_index(self.profession);
        m.extra.villager_level = self.villager_level;
        m.extra.variant = self.variant;
        m.extra.variant2 = self.variant2;
    }
}

const MPV2_MAGIC: [u8; 4] = *b"MPV2";
const LCG_MUL: u64 = 0x5_deec_e66d;
const LCG_ADD: u64 = 11;
const LCG_MASK: u64 = (1u64 << 48) - 1;
const LCG_MAX_STEPS: u8 = 128;

#[inline]
fn lcg_find_steps(prev: u64, target: u64) -> Option<u8> {
    if prev == target {
        return Some(0);
    }
    if (target & !LCG_MASK) != 0 {
        return None;
    }
    let mut s = prev & LCG_MASK;
    for k in 1..=LCG_MAX_STEPS {
        s = s.wrapping_mul(LCG_MUL).wrapping_add(LCG_ADD) & LCG_MASK;
        if s == target {
            return Some(k);
        }
    }
    None
}

#[inline]
fn lcg_advance(prev: u64, steps: u8) -> u64 {
    if steps == 0 {
        return prev;
    }
    let mut s = prev & LCG_MASK;
    for _ in 0..steps {
        s = s.wrapping_mul(LCG_MUL).wrapping_add(LCG_ADD) & LCG_MASK;
    }
    s
}

#[inline]
fn pack_mob_flags(p: &MobCompactPatch) -> u8 {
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
    flags
}

#[inline]
fn expected_egg_time(prev_egg: i32, dt: i32) -> i32 {
    if prev_egg > 0 {
        prev_egg.wrapping_sub(dt)
    } else {
        prev_egg
    }
}

pub fn encode_mob_patch_batches_rrtl(
    batches: &[(u16, u16, Vec<MobCompactPatch>)],
) -> RrtlBlob {
    let mut tracks: std::collections::BTreeMap<(u16, u32), Vec<(u16, &MobCompactPatch)>> =
        std::collections::BTreeMap::new();
    let mut total_samples = 0usize;
    for (tick_idx, dim_idx, list) in batches {
        for p in list {
            tracks.entry((*dim_idx, p.id)).or_default().push((*tick_idx, p));
            total_samples += 1;
        }
    }
    let track_count = tracks.len();
    let delta_count = total_samples.saturating_sub(track_count);

    let mut raw = Vec::with_capacity(track_count * 128 + delta_count * 16);
    raw.extend_from_slice(&MPV2_MAGIC);
    raw.extend_from_slice(&(track_count as u32).to_le_bytes());
    raw.extend_from_slice(&(total_samples as u32).to_le_bytes());

    let mut track_dims = Vec::with_capacity(track_count);
    let mut track_ids = Vec::with_capacity(track_count);
    let mut track_lens = Vec::with_capacity(track_count);
    let mut first_ticks = Vec::with_capacity(track_count);
    let mut firsts: Vec<&MobCompactPatch> = Vec::with_capacity(track_count);

    let mut tick_deltas_u8 = Vec::with_capacity(delta_count);
    let mut tick_deltas_ext = Vec::new();
    let mut rng_steps = Vec::with_capacity(delta_count);
    let mut rng_raw = Vec::new();
    let mut masks = Vec::with_capacity(delta_count);
    let mut f64_vals: Vec<u64> = Vec::new();
    let mut f32_vals: Vec<u32> = Vec::new();
    let mut i32_vals: Vec<u32> = Vec::new();
    let mut u64_vals: Vec<u64> = Vec::new();
    let mut byte_vals: Vec<u8> = Vec::new();

    for ((dim_idx, mob_id), samples) in &tracks {
        track_dims.push(*dim_idx);
        track_ids.push(*mob_id);
        track_lens.push(samples.len() as u32);
        first_ticks.push(samples[0].0);
        firsts.push(samples[0].1);

        let mut prev_tick = samples[0].0;
        let mut prev = samples[0].1;
        for &(t, cur) in samples.iter().skip(1) {
            let dt = t.wrapping_sub(prev_tick);
            if dt < 255 {
                tick_deltas_u8.push(dt as u8);
            } else {
                tick_deltas_u8.push(255);
                tick_deltas_ext.push(dt);
            }
            if let Some(k) = lcg_find_steps(prev.rng_state, cur.rng_state) {
                rng_steps.push(k);
            } else {
                rng_steps.push(255);
                rng_raw.push(cur.rng_state);
            }

            let mut mask = 0u64;
            macro_rules! enc_f64 {
                ($bit:expr, $cur:expr, $prev:expr) => {
                    if ($cur).to_bits() != ($prev).to_bits() {
                        mask |= 1u64 << $bit;
                        f64_vals.push(($cur).to_bits() ^ ($prev).to_bits());
                    }
                };
            }
            macro_rules! enc_f32 {
                ($bit:expr, $cur:expr, $prev:expr) => {
                    if ($cur).to_bits() != ($prev).to_bits() {
                        mask |= 1u64 << $bit;
                        f32_vals.push(($cur).to_bits() ^ ($prev).to_bits());
                    }
                };
            }
            macro_rules! enc_i32_d {
                ($bit:expr, $cur:expr, $prev:expr) => {
                    if ($cur) != ($prev) {
                        mask |= 1u64 << $bit;
                        i32_vals.push(($cur).wrapping_sub($prev) as u32);
                    }
                };
            }

            enc_f64!(0, cur.position.x, prev.position.x);
            enc_f64!(1, cur.position.y, prev.position.y);
            enc_f64!(2, cur.position.z, prev.position.z);
            if cur.previous.x.to_bits() != prev.position.x.to_bits()
                || cur.previous.y.to_bits() != prev.position.y.to_bits()
                || cur.previous.z.to_bits() != prev.position.z.to_bits()
            {
                mask |= 1 << 3;
                f64_vals.push(cur.previous.x.to_bits() ^ prev.position.x.to_bits());
                f64_vals.push(cur.previous.y.to_bits() ^ prev.position.y.to_bits());
                f64_vals.push(cur.previous.z.to_bits() ^ prev.position.z.to_bits());
            }
            enc_f64!(4, cur.velocity.x, prev.velocity.x);
            enc_f64!(5, cur.velocity.y, prev.velocity.y);
            enc_f64!(6, cur.velocity.z, prev.velocity.z);
            enc_f32!(7, cur.yaw, prev.yaw);
            enc_f32!(8, cur.body_yaw, prev.body_yaw);
            enc_f32!(9, cur.head_yaw, prev.head_yaw);
            enc_f32!(10, cur.head_pitch, prev.head_pitch);
            enc_f32!(11, cur.limb_position, prev.limb_position);
            enc_f32!(12, cur.limb_speed, prev.limb_speed);
            if cur.previous_yaw.to_bits() != prev.yaw.to_bits()
                || cur.previous_body_yaw.to_bits() != prev.body_yaw.to_bits()
                || cur.previous_head_yaw.to_bits() != prev.head_yaw.to_bits()
                || cur.previous_head_pitch.to_bits() != prev.head_pitch.to_bits()
                || cur.previous_limb_speed.to_bits() != prev.limb_speed.to_bits()
                || cur.previous_swell != prev.swell
            {
                mask |= 1 << 13;
                f32_vals.push(cur.previous_yaw.to_bits() ^ prev.yaw.to_bits());
                f32_vals.push(cur.previous_body_yaw.to_bits() ^ prev.body_yaw.to_bits());
                f32_vals.push(cur.previous_head_yaw.to_bits() ^ prev.head_yaw.to_bits());
                f32_vals.push(cur.previous_head_pitch.to_bits() ^ prev.head_pitch.to_bits());
                f32_vals.push(cur.previous_limb_speed.to_bits() ^ prev.limb_speed.to_bits());
                i32_vals.push(cur.previous_swell.wrapping_sub(prev.swell) as u32);
            }
            let exp_age = prev.age.wrapping_add(u32::from(dt));
            if cur.age != exp_age {
                mask |= 1 << 14;
                i32_vals.push(cur.age.wrapping_sub(exp_age));
            }
            enc_i32_d!(15, cur.ambient_timer, prev.ambient_timer.wrapping_add(i32::from(dt)));
            enc_f32!(16, cur.attack_anim, prev.attack_anim);
            enc_f32!(17, cur.health, prev.health);
            enc_f32!(18, cur.last_hurt, prev.last_hurt);
            enc_i32_d!(19, cur.hurt_time, prev.hurt_time);
            enc_i32_d!(20, cur.invulnerable, prev.invulnerable);
            enc_i32_d!(21, cur.death_time, prev.death_time);
            enc_i32_d!(22, cur.swell, prev.swell);
            if cur.anger != prev.anger || cur.anger_end != prev.anger_end {
                mask |= 1 << 23;
                i32_vals.push(cur.anger as u32);
                u64_vals.push(cur.anger_end as u64);
            }
            enc_i32_d!(24, cur.counter, prev.counter);
            enc_i32_d!(25, cur.counter2, prev.counter2);
            enc_i32_d!(26, cur.anim_ticks, prev.anim_ticks);
            enc_i32_d!(27, cur.egg_time, expected_egg_time(prev.egg_time, i32::from(dt)));
            if cur.size != prev.size {
                mask |= 1 << 28;
                i32_vals.push(cur.size as u32);
            }
            if cur.ints != prev.ints {
                mask |= 1 << 29;
                let mut im = 0u8;
                for k in 0..6 {
                    if cur.ints[k] != prev.ints[k] {
                        im |= 1 << k;
                        i32_vals.push(cur.ints[k].wrapping_sub(prev.ints[k]) as u32);
                    }
                }
                byte_vals.push(im);
            }
            if cur.vector[0].to_bits() != prev.vector[0].to_bits()
                || cur.vector[1].to_bits() != prev.vector[1].to_bits()
                || cur.vector[2].to_bits() != prev.vector[2].to_bits()
            {
                mask |= 1 << 30;
                f64_vals.push(cur.vector[0].to_bits() ^ prev.vector[0].to_bits());
                f64_vals.push(cur.vector[1].to_bits() ^ prev.vector[1].to_bits());
                f64_vals.push(cur.vector[2].to_bits() ^ prev.vector[2].to_bits());
            }
            if cur.mount != prev.mount || cur.rider != prev.rider || cur.leader != prev.leader {
                mask |= 1 << 31;
                i32_vals.push(cur.mount.map_or(-1, |v| v as i32) as u32);
                i32_vals.push(cur.rider.map_or(-1, |v| v as i32) as u32);
                i32_vals.push(cur.leader.map_or(-1, |v| v as i32) as u32);
            }
            if cur.rng_gaussian.map(f64::to_bits) != prev.rng_gaussian.map(f64::to_bits) {
                mask |= 1 << 32;
                match cur.rng_gaussian {
                    Some(g) => {
                        byte_vals.push(1);
                        u64_vals.push(g.to_bits());
                    }
                    None => byte_vals.push(0),
                }
            }
            if cur.flag != prev.flag
                || cur.flag2 != prev.flag2
                || cur.sheared != prev.sheared
                || cur.aggressive != prev.aggressive
                || cur.color != prev.color
                || cur.profession != prev.profession
                || cur.villager_level != prev.villager_level
                || cur.variant != prev.variant
                || cur.variant2 != prev.variant2
            {
                mask |= 1 << 33;
                byte_vals.extend_from_slice(&[
                    pack_mob_flags(cur) & 0x0F,
                    cur.color,
                    cur.profession,
                    cur.variant,
                    cur.variant2,
                ]);
                i32_vals.push(cur.villager_level as u32);
            }
            masks.push(mask);
            prev_tick = t;
            prev = cur;
        }
    }

    for &d in &track_dims {
        raw.extend_from_slice(&d.to_le_bytes());
    }
    let mut prev_id = 0u32;
    let id_deltas: Vec<u32> = track_ids
        .iter()
        .map(|&id| {
            let d = id.wrapping_sub(prev_id);
            prev_id = id;
            d
        })
        .collect();
    rrtl_push_shuffled_u32(&mut raw, &id_deltas);
    rrtl_push_shuffled_u32(&mut raw, &track_lens);
    for &ft in &first_ticks {
        raw.extend_from_slice(&ft.to_le_bytes());
    }

    let mut f64_first = Vec::with_capacity(track_count * 15);
    let mut f32_first = Vec::with_capacity(track_count * 14);
    let mut i32_first = Vec::with_capacity(track_count * 23);
    let mut u8_first = Vec::with_capacity(track_count * 5);
    for &p in &firsts {
        f64_first.extend_from_slice(&[
            p.position.x.to_bits(),
            p.position.y.to_bits(),
            p.position.z.to_bits(),
            p.previous.x.to_bits(),
            p.previous.y.to_bits(),
            p.previous.z.to_bits(),
            p.velocity.x.to_bits(),
            p.velocity.y.to_bits(),
            p.velocity.z.to_bits(),
            p.vector[0].to_bits(),
            p.vector[1].to_bits(),
            p.vector[2].to_bits(),
            p.rng_state,
            p.anger_end as u64,
            p.rng_gaussian.map_or(0, f64::to_bits),
        ]);
        f32_first.extend_from_slice(&[
            p.yaw.to_bits(),
            p.previous_yaw.to_bits(),
            p.body_yaw.to_bits(),
            p.previous_body_yaw.to_bits(),
            p.head_yaw.to_bits(),
            p.previous_head_yaw.to_bits(),
            p.head_pitch.to_bits(),
            p.previous_head_pitch.to_bits(),
            p.limb_position.to_bits(),
            p.limb_speed.to_bits(),
            p.previous_limb_speed.to_bits(),
            p.attack_anim.to_bits(),
            p.health.to_bits(),
            p.last_hurt.to_bits(),
        ]);
        i32_first.extend_from_slice(&[
            p.hurt_time as u32,
            p.invulnerable as u32,
            p.death_time as u32,
            p.age,
            p.swell as u32,
            p.previous_swell as u32,
            p.ambient_timer as u32,
            p.anger as u32,
            p.counter as u32,
            p.counter2 as u32,
            p.anim_ticks as u32,
            p.egg_time as u32,
            p.size as u32,
            p.ints[0] as u32,
            p.ints[1] as u32,
            p.ints[2] as u32,
            p.ints[3] as u32,
            p.ints[4] as u32,
            p.ints[5] as u32,
            p.mount.map_or(-1, |v| v as i32) as u32,
            p.rider.map_or(-1, |v| v as i32) as u32,
            p.leader.map_or(-1, |v| v as i32) as u32,
            p.villager_level as u32,
        ]);
        u8_first.extend_from_slice(&[
            pack_mob_flags(p),
            p.color,
            p.profession,
            p.variant,
            p.variant2,
        ]);
    }
    rrtl_push_shuffled_u64(&mut raw, &f64_first);
    rrtl_push_shuffled_u32(&mut raw, &f32_first);
    rrtl_push_shuffled_u32(&mut raw, &i32_first);
    raw.extend_from_slice(&u8_first);

    raw.extend_from_slice(&tick_deltas_u8);
    raw.extend_from_slice(&(tick_deltas_ext.len() as u32).to_le_bytes());
    for &dt in &tick_deltas_ext {
        raw.extend_from_slice(&dt.to_le_bytes());
    }
    raw.extend_from_slice(&rng_steps);
    rrtl_push_shuffled_u64(&mut raw, &rng_raw);
    rrtl_push_shuffled_u64(&mut raw, &masks);
    rrtl_push_shuffled_u64(&mut raw, &f64_vals);
    rrtl_push_shuffled_u32(&mut raw, &f32_vals);
    rrtl_push_shuffled_u32(&mut raw, &i32_vals);
    rrtl_push_shuffled_u64(&mut raw, &u64_vals);
    raw.extend_from_slice(&(byte_vals.len() as u32).to_le_bytes());
    raw.extend_from_slice(&byte_vals);

    let raw_len = raw.len();
    let data = Compression::Lz4.encode(&raw).unwrap_or(raw);
    RrtlBlob::RamLz4 { data, raw_len }
}

fn decode_mob_patch_batches_v2(raw: &[u8]) -> Option<Vec<(u16, u16, Vec<MobCompactPatch>)>> {
    let mut pos = 4usize;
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
    let track_count = read_u32(raw, &mut pos)? as usize;
    let total_samples = read_u32(raw, &mut pos)? as usize;
    let delta_count = total_samples.checked_sub(track_count)?;

    let mut track_dims = Vec::with_capacity(track_count);
    for _ in 0..track_count {
        track_dims.push(read_u16(raw, &mut pos)?);
    }
    let id_deltas = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let track_lens = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if id_deltas.len() != track_count || track_lens.len() != track_count {
        return None;
    }
    let mut first_ticks = Vec::with_capacity(track_count);
    for _ in 0..track_count {
        first_ticks.push(read_u16(raw, &mut pos)?);
    }
    let f64_first = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let f32_first = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let i32_first = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let u8_first = raw.get(pos..pos + track_count.checked_mul(5)?)?;
    pos += track_count * 5;
    if f64_first.len() != track_count * 15
        || f32_first.len() != track_count * 14
        || i32_first.len() != track_count * 23
    {
        return None;
    }
    let tick_deltas_u8 = raw.get(pos..pos + delta_count)?;
    pos += delta_count;
    let ext_len = read_u32(raw, &mut pos)? as usize;
    let mut tick_deltas_ext = Vec::with_capacity(ext_len);
    for _ in 0..ext_len {
        tick_deltas_ext.push(read_u16(raw, &mut pos)?);
    }
    let rng_steps = raw.get(pos..pos + delta_count)?;
    pos += delta_count;
    let rng_raw = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let masks = rrtl_read_shuffled_u64(raw, &mut pos)?;
    if masks.len() != delta_count {
        return None;
    }
    let f64_vals = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let f32_vals = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let i32_vals = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let u64_vals = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let byte_len = read_u32(raw, &mut pos)? as usize;
    let byte_vals = raw.get(pos..pos + byte_len)?;

    let mut td_idx = 0usize;
    let mut tde_idx = 0usize;
    let mut rs_idx = 0usize;
    let mut rr_idx = 0usize;
    let mut m_idx = 0usize;
    let mut f64_i = 0usize;
    let mut f32_i = 0usize;
    let mut i32_i = 0usize;
    let mut u64_i = 0usize;
    let mut b_i = 0usize;
    let mut prev_id = 0u32;

    let mut by_batch: std::collections::BTreeMap<(u16, u16), Vec<MobCompactPatch>> =
        std::collections::BTreeMap::new();

    for ti in 0..track_count {
        prev_id = prev_id.wrapping_add(id_deltas[ti]);
        let dim_idx = track_dims[ti];
        let mob_id = prev_id;
        let len = track_lens[ti] as usize;
        if len == 0 {
            continue;
        }
        let f64s = &f64_first[ti * 15..(ti + 1) * 15];
        let f32s = &f32_first[ti * 14..(ti + 1) * 14];
        let i32s = &i32_first[ti * 23..(ti + 1) * 23];
        let u8s = &u8_first[ti * 5..(ti + 1) * 5];
        let fl = u8s[0];
        let mnt = i32s[19] as i32;
        let rdr = i32s[20] as i32;
        let ldr = i32s[21] as i32;

        let mut cur = MobCompactPatch {
            id: mob_id,
            position: Vec3::new(
                f64::from_bits(f64s[0]),
                f64::from_bits(f64s[1]),
                f64::from_bits(f64s[2]),
            ),
            previous: Vec3::new(
                f64::from_bits(f64s[3]),
                f64::from_bits(f64s[4]),
                f64::from_bits(f64s[5]),
            ),
            velocity: Vec3::new(
                f64::from_bits(f64s[6]),
                f64::from_bits(f64s[7]),
                f64::from_bits(f64s[8]),
            ),
            vector: [
                f64::from_bits(f64s[9]),
                f64::from_bits(f64s[10]),
                f64::from_bits(f64s[11]),
            ],
            rng_state: f64s[12],
            anger_end: f64s[13] as i64,
            rng_gaussian: (fl & 16 != 0).then(|| f64::from_bits(f64s[14])),
            yaw: f32::from_bits(f32s[0]),
            previous_yaw: f32::from_bits(f32s[1]),
            body_yaw: f32::from_bits(f32s[2]),
            previous_body_yaw: f32::from_bits(f32s[3]),
            head_yaw: f32::from_bits(f32s[4]),
            previous_head_yaw: f32::from_bits(f32s[5]),
            head_pitch: f32::from_bits(f32s[6]),
            previous_head_pitch: f32::from_bits(f32s[7]),
            limb_position: f32::from_bits(f32s[8]),
            limb_speed: f32::from_bits(f32s[9]),
            previous_limb_speed: f32::from_bits(f32s[10]),
            attack_anim: f32::from_bits(f32s[11]),
            health: f32::from_bits(f32s[12]),
            last_hurt: f32::from_bits(f32s[13]),
            hurt_time: i32s[0] as i32,
            invulnerable: i32s[1] as i32,
            death_time: i32s[2] as i32,
            age: i32s[3],
            swell: i32s[4] as i32,
            previous_swell: i32s[5] as i32,
            ambient_timer: i32s[6] as i32,
            anger: i32s[7] as i32,
            counter: i32s[8] as i32,
            counter2: i32s[9] as i32,
            anim_ticks: i32s[10] as i32,
            egg_time: i32s[11] as i32,
            size: i32s[12] as i32,
            ints: [
                i32s[13] as i32,
                i32s[14] as i32,
                i32s[15] as i32,
                i32s[16] as i32,
                i32s[17] as i32,
                i32s[18] as i32,
            ],
            mount: (mnt >= 0).then_some(mnt as u32),
            rider: (rdr >= 0).then_some(rdr as u32),
            leader: (ldr >= 0).then_some(ldr as u32),
            villager_level: i32s[22] as i32,
            flag: fl & 1 != 0,
            flag2: fl & 2 != 0,
            sheared: fl & 4 != 0,
            aggressive: fl & 8 != 0,
            color: u8s[1],
            profession: u8s[2],
            variant: u8s[3],
            variant2: u8s[4],
        };
        let mut tick = first_ticks[ti];
        by_batch.entry((tick, dim_idx)).or_default().push(cur);

        for _ in 1..len {
            let td_raw = *tick_deltas_u8.get(td_idx)?;
            td_idx += 1;
            let dt = if td_raw == 255 {
                let ext = *tick_deltas_ext.get(tde_idx)?;
                tde_idx += 1;
                ext
            } else {
                u16::from(td_raw)
            };
            tick = tick.wrapping_add(dt);

            let prev_pos = cur.position;
            let prev_yaw = cur.yaw;
            let prev_byaw = cur.body_yaw;
            let prev_hyaw = cur.head_yaw;
            let prev_hpitch = cur.head_pitch;
            let prev_lspd = cur.limb_speed;
            let prev_swell = cur.swell;

            let k = *rng_steps.get(rs_idx)?;
            rs_idx += 1;
            cur.rng_state = if k == 255 {
                let v = *rng_raw.get(rr_idx)?;
                rr_idx += 1;
                v
            } else {
                lcg_advance(cur.rng_state, k)
            };

            let mask = *masks.get(m_idx)?;
            m_idx += 1;

            macro_rules! dec_f64 {
                ($bit:expr, $dst:expr) => {
                    if mask & (1u64 << $bit) != 0 {
                        $dst = f64::from_bits(($dst).to_bits() ^ *f64_vals.get(f64_i)?);
                        f64_i += 1;
                    }
                };
            }
            macro_rules! dec_f32 {
                ($bit:expr, $dst:expr) => {
                    if mask & (1u64 << $bit) != 0 {
                        $dst = f32::from_bits(($dst).to_bits() ^ *f32_vals.get(f32_i)?);
                        f32_i += 1;
                    }
                };
            }
            macro_rules! dec_i32_d {
                ($bit:expr, $dst:expr) => {
                    if mask & (1u64 << $bit) != 0 {
                        $dst = ($dst).wrapping_add(*i32_vals.get(i32_i)? as i32);
                        i32_i += 1;
                    }
                };
            }

            dec_f64!(0, cur.position.x);
            dec_f64!(1, cur.position.y);
            dec_f64!(2, cur.position.z);
            if mask & (1 << 3) != 0 {
                cur.previous.x = f64::from_bits(prev_pos.x.to_bits() ^ *f64_vals.get(f64_i)?);
                cur.previous.y = f64::from_bits(prev_pos.y.to_bits() ^ *f64_vals.get(f64_i + 1)?);
                cur.previous.z = f64::from_bits(prev_pos.z.to_bits() ^ *f64_vals.get(f64_i + 2)?);
                f64_i += 3;
            } else {
                cur.previous = prev_pos;
            }
            dec_f64!(4, cur.velocity.x);
            dec_f64!(5, cur.velocity.y);
            dec_f64!(6, cur.velocity.z);
            dec_f32!(7, cur.yaw);
            dec_f32!(8, cur.body_yaw);
            dec_f32!(9, cur.head_yaw);
            dec_f32!(10, cur.head_pitch);
            dec_f32!(11, cur.limb_position);
            dec_f32!(12, cur.limb_speed);
            if mask & (1 << 13) != 0 {
                cur.previous_yaw = f32::from_bits(prev_yaw.to_bits() ^ *f32_vals.get(f32_i)?);
                cur.previous_body_yaw =
                    f32::from_bits(prev_byaw.to_bits() ^ *f32_vals.get(f32_i + 1)?);
                cur.previous_head_yaw =
                    f32::from_bits(prev_hyaw.to_bits() ^ *f32_vals.get(f32_i + 2)?);
                cur.previous_head_pitch =
                    f32::from_bits(prev_hpitch.to_bits() ^ *f32_vals.get(f32_i + 3)?);
                cur.previous_limb_speed =
                    f32::from_bits(prev_lspd.to_bits() ^ *f32_vals.get(f32_i + 4)?);
                f32_i += 5;
                cur.previous_swell = prev_swell.wrapping_add(*i32_vals.get(i32_i)? as i32);
                i32_i += 1;
            } else {
                cur.previous_yaw = prev_yaw;
                cur.previous_body_yaw = prev_byaw;
                cur.previous_head_yaw = prev_hyaw;
                cur.previous_head_pitch = prev_hpitch;
                cur.previous_limb_speed = prev_lspd;
                cur.previous_swell = prev_swell;
            }
            let exp_age = cur.age.wrapping_add(u32::from(dt));
            cur.age = if mask & (1 << 14) != 0 {
                let d = *i32_vals.get(i32_i)?;
                i32_i += 1;
                exp_age.wrapping_add(d)
            } else {
                exp_age
            };
            cur.ambient_timer = cur.ambient_timer.wrapping_add(i32::from(dt));
            dec_i32_d!(15, cur.ambient_timer);
            dec_f32!(16, cur.attack_anim);
            dec_f32!(17, cur.health);
            dec_f32!(18, cur.last_hurt);
            dec_i32_d!(19, cur.hurt_time);
            dec_i32_d!(20, cur.invulnerable);
            dec_i32_d!(21, cur.death_time);
            dec_i32_d!(22, cur.swell);
            if mask & (1 << 23) != 0 {
                cur.anger = *i32_vals.get(i32_i)? as i32;
                i32_i += 1;
                cur.anger_end = *u64_vals.get(u64_i)? as i64;
                u64_i += 1;
            }
            dec_i32_d!(24, cur.counter);
            dec_i32_d!(25, cur.counter2);
            dec_i32_d!(26, cur.anim_ticks);
            cur.egg_time = expected_egg_time(cur.egg_time, i32::from(dt));
            dec_i32_d!(27, cur.egg_time);
            if mask & (1 << 28) != 0 {
                cur.size = *i32_vals.get(i32_i)? as i32;
                i32_i += 1;
            }
            if mask & (1 << 29) != 0 {
                let im = *byte_vals.get(b_i)?;
                b_i += 1;
                for k in 0..6 {
                    if im & (1 << k) != 0 {
                        cur.ints[k] = cur.ints[k].wrapping_add(*i32_vals.get(i32_i)? as i32);
                        i32_i += 1;
                    }
                }
            }
            if mask & (1 << 30) != 0 {
                cur.vector[0] = f64::from_bits(cur.vector[0].to_bits() ^ *f64_vals.get(f64_i)?);
                cur.vector[1] =
                    f64::from_bits(cur.vector[1].to_bits() ^ *f64_vals.get(f64_i + 1)?);
                cur.vector[2] =
                    f64::from_bits(cur.vector[2].to_bits() ^ *f64_vals.get(f64_i + 2)?);
                f64_i += 3;
            }
            if mask & (1 << 31) != 0 {
                let mnt = *i32_vals.get(i32_i)? as i32;
                let rdr = *i32_vals.get(i32_i + 1)? as i32;
                let ldr = *i32_vals.get(i32_i + 2)? as i32;
                i32_i += 3;
                cur.mount = (mnt >= 0).then_some(mnt as u32);
                cur.rider = (rdr >= 0).then_some(rdr as u32);
                cur.leader = (ldr >= 0).then_some(ldr as u32);
            }
            if mask & (1 << 32) != 0 {
                let has_g = *byte_vals.get(b_i)?;
                b_i += 1;
                cur.rng_gaussian = if has_g != 0 {
                    let v = *u64_vals.get(u64_i)?;
                    u64_i += 1;
                    Some(f64::from_bits(v))
                } else {
                    None
                };
            }
            if mask & (1 << 33) != 0 {
                let f = *byte_vals.get(b_i)?;
                cur.flag = f & 1 != 0;
                cur.flag2 = f & 2 != 0;
                cur.sheared = f & 4 != 0;
                cur.aggressive = f & 8 != 0;
                cur.color = *byte_vals.get(b_i + 1)?;
                cur.profession = *byte_vals.get(b_i + 2)?;
                cur.variant = *byte_vals.get(b_i + 3)?;
                cur.variant2 = *byte_vals.get(b_i + 4)?;
                b_i += 5;
                cur.villager_level = *i32_vals.get(i32_i)? as i32;
                i32_i += 1;
            }

            by_batch.entry((tick, dim_idx)).or_default().push(cur);
        }
    }

    Some(
        by_batch
            .into_iter()
            .map(|((t, d), list)| (t, d, list))
            .collect(),
    )
}

pub fn decode_mob_patch_batches_rrtl(
    blob: &RrtlBlob,
) -> Option<Vec<(u16, u16, Vec<MobCompactPatch>)>> {
    let raw = rrtl_decode_blob_raw(blob)?;
    if raw.get(0..4) == Some(&MPV2_MAGIC) {
        return decode_mob_patch_batches_v2(&raw);
    }
    decode_mob_patch_batches_v1(&raw)
}

pub fn rrtl_encode_tag_bytes(tag: &Tag) -> Option<Vec<u8>> {
    nbt::write_network(tag, NbtLimits::saved()).ok()
}

pub fn rrtl_decode_tag_bytes(bytes: &[u8]) -> Option<Tag> {
    nbt::read_network(bytes, NbtLimits::saved())
        .ok()
        .map(|(t, _)| t)
}
