use horizon_world::compression::Compression;

use super::rrtl::*;
use super::rrtl_legacy::*;

#[derive(Clone, Copy, Debug)]
pub struct ParticleTickState {
    pub id: u32,
    pub template_id: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub size: f32,
    pub rgba: [f32; 4],
    pub age: i32,
}

const PV2_MAGIC: [u8; 4] = *b"PV2\0";
const PV3_MAGIC: [u8; 4] = *b"PV3\0";
const CMV2_MAGIC: [u8; 4] = *b"CMV2";

fn encode_particles_soa_raw(frames: &[Vec<ParticleTickState>]) -> Vec<u8> {
    let mut tracks: std::collections::BTreeMap<u32, Vec<(u16, &ParticleTickState)>> =
        std::collections::BTreeMap::new();
    let mut total = 0usize;
    for (fi, states) in frames.iter().enumerate() {
        for s in states {
            tracks.entry(s.id).or_default().push((fi as u16, s));
            total += 1;
        }
    }
    let tc = tracks.len();
    let dc = total.saturating_sub(tc);
    let mut raw = Vec::with_capacity(tc * 64 + dc * 16);
    raw.extend_from_slice(&PV3_MAGIC);
    raw.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    raw.extend_from_slice(&(tc as u32).to_le_bytes());
    raw.extend_from_slice(&(total as u32).to_le_bytes());

    let mut id_deltas = Vec::with_capacity(tc);
    let mut lens = Vec::with_capacity(tc);
    let mut first_fi = Vec::with_capacity(tc);
    let mut first_u64 = Vec::with_capacity(tc * 6);
    let mut first_u32 = Vec::with_capacity(tc * 7);
    let mut prev_id = 0u32;

    let mut fi_deltas = Vec::with_capacity(dc);
    let mut masks = Vec::with_capacity(dc);
    let mut f64_vals = Vec::new();
    let mut u32_vals = Vec::new();

    for (&pid, samples) in &tracks {
        id_deltas.push(pid.wrapping_sub(prev_id));
        prev_id = pid;
        lens.push(samples.len() as u32);
        first_fi.push(samples[0].0);
        let f = samples[0].1;
        first_u64.extend_from_slice(&[
            f.pos[0].to_bits(),
            f.pos[1].to_bits(),
            f.pos[2].to_bits(),
            f.vel[0].to_bits(),
            f.vel[1].to_bits(),
            f.vel[2].to_bits(),
        ]);
        first_u32.extend_from_slice(&[
            f.template_id,
            f.size.to_bits(),
            f.rgba[0].to_bits(),
            f.rgba[1].to_bits(),
            f.rgba[2].to_bits(),
            f.rgba[3].to_bits(),
            f.age as u32,
        ]);

        let mut pfi = samples[0].0;
        let mut prev = f;
        for &(fi, cur) in samples.iter().skip(1) {
            let dt = fi.wrapping_sub(pfi);
            fi_deltas.push(dt.min(255) as u8);
            let mut m = 0u16;
            if dt >= 255 {
                m |= 1 << 13;
                u32_vals.push(u32::from(dt));
            }
            let exp_pos = if dt == 1 {
                [
                    prev.pos[0] + prev.vel[0],
                    prev.pos[1] + prev.vel[1],
                    prev.pos[2] + prev.vel[2],
                ]
            } else {
                prev.pos
            };
            for ax in 0..3 {
                if cur.pos[ax].to_bits() != exp_pos[ax].to_bits() {
                    m |= 1 << ax;
                    f64_vals.push(cur.pos[ax].to_bits() ^ exp_pos[ax].to_bits());
                }
            }
            for ax in 0..3 {
                if cur.vel[ax].to_bits() != prev.vel[ax].to_bits() {
                    m |= 1 << (3 + ax);
                    f64_vals.push(cur.vel[ax].to_bits() ^ prev.vel[ax].to_bits());
                }
            }
            if cur.template_id != prev.template_id {
                m |= 1 << 6;
                u32_vals.push(cur.template_id ^ prev.template_id);
            }
            if cur.size.to_bits() != prev.size.to_bits() {
                m |= 1 << 7;
                u32_vals.push(cur.size.to_bits() ^ prev.size.to_bits());
            }
            for ch in 0..4 {
                if cur.rgba[ch].to_bits() != prev.rgba[ch].to_bits() {
                    m |= 1 << (8 + ch);
                    u32_vals.push(cur.rgba[ch].to_bits() ^ prev.rgba[ch].to_bits());
                }
            }
            let exp_age = prev.age.wrapping_add(i32::from(dt));
            if cur.age != exp_age {
                m |= 1 << 12;
                u32_vals.push(cur.age.wrapping_sub(exp_age) as u32);
            }
            masks.push(u32::from(m));
            pfi = fi;
            prev = cur;
        }
    }

    rrtl_push_shuffled_u32(&mut raw, &id_deltas);
    rrtl_push_shuffled_u32(&mut raw, &lens);
    for &fi in &first_fi {
        raw.extend_from_slice(&fi.to_le_bytes());
    }
    rrtl_push_shuffled_u64(&mut raw, &first_u64);
    rrtl_push_shuffled_u32(&mut raw, &first_u32);
    raw.extend_from_slice(&fi_deltas);
    rrtl_push_shuffled_u32(&mut raw, &masks);
    rrtl_push_shuffled_u64(&mut raw, &f64_vals);
    rrtl_push_shuffled_u32(&mut raw, &u32_vals);
    raw
}

fn decode_particles_v2_or_v3(raw: &[u8], predict_pos: bool) -> Option<Vec<Vec<ParticleTickState>>> {
    let mut pos = 4usize;
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let s = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    };
    let read_u16 = |buf: &[u8], idx: &mut usize| -> Option<u16> {
        let s = buf.get(*idx..*idx + 2)?;
        *idx += 2;
        Some(u16::from_le_bytes(s.try_into().ok()?))
    };
    let frame_count = read_u32(raw, &mut pos)? as usize;
    let tc = read_u32(raw, &mut pos)? as usize;
    let total = read_u32(raw, &mut pos)? as usize;
    let dc = total.checked_sub(tc)?;

    let id_deltas = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let lens = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if id_deltas.len() != tc || lens.len() != tc {
        return None;
    }
    let mut first_fi = Vec::with_capacity(tc);
    for _ in 0..tc {
        first_fi.push(read_u16(raw, &mut pos)?);
    }
    let first_u64 = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let first_u32 = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if first_u64.len() != tc * 6 || first_u32.len() != tc * 7 {
        return None;
    }
    let fi_deltas = raw.get(pos..pos + dc)?;
    pos += dc;
    let masks = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if masks.len() != dc {
        return None;
    }
    let f64_vals = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let u32_vals = rrtl_read_shuffled_u32(raw, &mut pos)?;

    let avg = (total / frame_count.max(1)).max(8);
    let mut out = (0..frame_count).map(|_| Vec::with_capacity(avg)).collect::<Vec<_>>();
    let mut pid = 0u32;
    let mut d_i = 0usize;
    let mut f64_i = 0usize;
    let mut u32_i = 0usize;

    for ti in 0..tc {
        pid = pid.wrapping_add(id_deltas[ti]);
        let len = lens[ti] as usize;
        if len == 0 {
            continue;
        }
        let u64s = &first_u64[ti * 6..(ti + 1) * 6];
        let u32s = &first_u32[ti * 7..(ti + 1) * 7];
        let mut cur = ParticleTickState {
            id: pid,
            template_id: u32s[0],
            pos: [
                f64::from_bits(u64s[0]),
                f64::from_bits(u64s[1]),
                f64::from_bits(u64s[2]),
            ],
            vel: [
                f64::from_bits(u64s[3]),
                f64::from_bits(u64s[4]),
                f64::from_bits(u64s[5]),
            ],
            size: f32::from_bits(u32s[1]),
            rgba: [
                f32::from_bits(u32s[2]),
                f32::from_bits(u32s[3]),
                f32::from_bits(u32s[4]),
                f32::from_bits(u32s[5]),
            ],
            age: u32s[6] as i32,
        };
        let mut fi = first_fi[ti] as usize;
        if let Some(slot) = out.get_mut(fi) {
            slot.push(cur);
        }
        for _ in 1..len {
            let m = *masks.get(d_i)?;
            let dt_b = *fi_deltas.get(d_i)?;
            d_i += 1;
            let dt = if m & (1 << 13) != 0 {
                let v = *u32_vals.get(u32_i)? as usize;
                u32_i += 1;
                v
            } else {
                usize::from(dt_b)
            };
            fi += dt;
            let exp_pos = if predict_pos && dt == 1 {
                [
                    cur.pos[0] + cur.vel[0],
                    cur.pos[1] + cur.vel[1],
                    cur.pos[2] + cur.vel[2],
                ]
            } else {
                cur.pos
            };
            for ax in 0..3 {
                if m & (1 << ax) != 0 {
                    cur.pos[ax] = f64::from_bits(exp_pos[ax].to_bits() ^ *f64_vals.get(f64_i)?);
                    f64_i += 1;
                } else {
                    cur.pos[ax] = exp_pos[ax];
                }
            }
            for ax in 0..3 {
                if m & (1 << (3 + ax)) != 0 {
                    cur.vel[ax] = f64::from_bits(cur.vel[ax].to_bits() ^ *f64_vals.get(f64_i)?);
                    f64_i += 1;
                }
            }
            if m & (1 << 6) != 0 {
                cur.template_id ^= *u32_vals.get(u32_i)?;
                u32_i += 1;
            }
            if m & (1 << 7) != 0 {
                cur.size = f32::from_bits(cur.size.to_bits() ^ *u32_vals.get(u32_i)?);
                u32_i += 1;
            }
            for ch in 0..4 {
                if m & (1 << (8 + ch)) != 0 {
                    cur.rgba[ch] = f32::from_bits(cur.rgba[ch].to_bits() ^ *u32_vals.get(u32_i)?);
                    u32_i += 1;
                }
            }
            let exp_age = cur.age.wrapping_add(dt as i32);
            cur.age = if m & (1 << 12) != 0 {
                let d = *u32_vals.get(u32_i)? as i32;
                u32_i += 1;
                exp_age.wrapping_add(d)
            } else {
                exp_age
            };
            if let Some(slot) = out.get_mut(fi) {
                slot.push(cur);
            }
        }
    }
    Some(out)
}

fn decode_particles_soa_raw(raw: &[u8]) -> Option<Vec<Vec<ParticleTickState>>> {
    if raw.get(0..4) == Some(&PV3_MAGIC) {
        return decode_particles_v2_or_v3(raw, true);
    }
    if raw.get(0..4) == Some(&PV2_MAGIC) {
        return decode_particles_v2_or_v3(raw, false);
    }
    decode_particles_v1(raw)
}

#[inline]
fn pack_cli_mob_flags(p: &MobPoseRecord) -> u8 {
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
    flags
}

fn encode_client_mobs_soa_raw(frames: &[Vec<MobPoseRecord>]) -> Vec<u8> {
    let mut tracks: std::collections::BTreeMap<u32, Vec<(u16, &MobPoseRecord)>> =
        std::collections::BTreeMap::new();
    let mut total = 0usize;
    for (fi, list) in frames.iter().enumerate() {
        for p in list {
            tracks.entry(p.id).or_default().push((fi as u16, p));
            total += 1;
        }
    }
    let tc = tracks.len();
    let dc = total.saturating_sub(tc);
    let mut raw = Vec::with_capacity(tc * 96 + dc * 16);
    raw.extend_from_slice(&CMV2_MAGIC);
    raw.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    raw.extend_from_slice(&(tc as u32).to_le_bytes());
    raw.extend_from_slice(&(total as u32).to_le_bytes());

    let mut id_deltas = Vec::with_capacity(tc);
    let mut lens = Vec::with_capacity(tc);
    let mut first_fi = Vec::with_capacity(tc);
    let mut first_u64 = Vec::with_capacity(tc * 3);
    let mut first_u32 = Vec::with_capacity(tc * 16);
    let mut first_u8 = Vec::with_capacity(tc * 6);
    let mut prev_id = 0u32;

    let mut fi_deltas = Vec::with_capacity(dc);
    let mut masks = Vec::with_capacity(dc);
    let mut f64_vals = Vec::new();
    let mut u32_vals = Vec::new();
    let mut u8_vals = Vec::new();

    for (&mid, samples) in &tracks {
        id_deltas.push(mid.wrapping_sub(prev_id));
        prev_id = mid;
        lens.push(samples.len() as u32);
        first_fi.push(samples[0].0);
        let f = samples[0].1;
        first_u64.extend_from_slice(&[
            f.pos[0].to_bits(),
            f.pos[1].to_bits(),
            f.pos[2].to_bits(),
        ]);
        first_u32.extend_from_slice(&[
            f.yaw.to_bits(),
            f.body_yaw.to_bits(),
            f.head_yaw.to_bits(),
            f.head_pitch.to_bits(),
            f.limb_position.to_bits(),
            f.limb_speed.to_bits(),
            f.attack_anim.to_bits(),
            f.swell.to_bits(),
            f.health.to_bits(),
            f.hurt_time as u32,
            f.death_time as u32,
            f.size as u32,
            f.villager_level as u32,
            f.age as u32,
            f.fire_ticks as u32,
            f.template_idx,
        ]);
        first_u8.extend_from_slice(&[
            pack_cli_mob_flags(f),
            f.color,
            f.profession,
            f.variant,
            f.variant2,
            f.variant3,
        ]);

        let mut pfi = samples[0].0;
        let mut prev = f;
        for &(fi, cur) in samples.iter().skip(1) {
            let dt = fi.wrapping_sub(pfi);
            fi_deltas.push(dt.min(255) as u8);
            let mut m = 0u32;
            if dt >= 255 {
                m |= 1 << 21;
                u32_vals.push(u32::from(dt));
            }
            for ax in 0..3 {
                if cur.pos[ax].to_bits() != prev.pos[ax].to_bits() {
                    m |= 1 << ax;
                    f64_vals.push(cur.pos[ax].to_bits() ^ prev.pos[ax].to_bits());
                }
            }
            macro_rules! cmp_f32 {
                ($bit:expr, $field:ident) => {
                    if cur.$field.to_bits() != prev.$field.to_bits() {
                        m |= 1 << $bit;
                        u32_vals.push(cur.$field.to_bits() ^ prev.$field.to_bits());
                    }
                };
            }
            cmp_f32!(3, yaw);
            cmp_f32!(4, body_yaw);
            cmp_f32!(5, head_yaw);
            cmp_f32!(6, head_pitch);
            cmp_f32!(7, limb_position);
            cmp_f32!(8, limb_speed);
            cmp_f32!(9, attack_anim);
            cmp_f32!(10, swell);
            cmp_f32!(11, health);
            if cur.hurt_time != prev.hurt_time {
                m |= 1 << 12;
                u32_vals.push(cur.hurt_time.wrapping_sub(prev.hurt_time) as u32);
            }
            if cur.death_time != prev.death_time {
                m |= 1 << 13;
                u32_vals.push(cur.death_time.wrapping_sub(prev.death_time) as u32);
            }
            if cur.size != prev.size {
                m |= 1 << 14;
                u32_vals.push(cur.size as u32);
            }
            if cur.villager_level != prev.villager_level {
                m |= 1 << 15;
                u32_vals.push(cur.villager_level as u32);
            }
            let exp_age = prev.age.wrapping_add(i32::from(dt));
            if cur.age != exp_age {
                m |= 1 << 16;
                u32_vals.push(cur.age.wrapping_sub(exp_age) as u32);
            }
            if cur.fire_ticks != prev.fire_ticks {
                m |= 1 << 17;
                u32_vals.push(cur.fire_ticks.wrapping_sub(prev.fire_ticks) as u32);
            }
            if cur.template_idx != prev.template_idx {
                m |= 1 << 18;
                u32_vals.push(cur.template_idx ^ prev.template_idx);
            }
            let cf = pack_cli_mob_flags(cur);
            if cf != pack_cli_mob_flags(prev) {
                m |= 1 << 19;
                u8_vals.push(cf);
            }
            if cur.color != prev.color
                || cur.profession != prev.profession
                || cur.variant != prev.variant
                || cur.variant2 != prev.variant2
                || cur.variant3 != prev.variant3
            {
                m |= 1 << 20;
                u8_vals.extend_from_slice(&[
                    cur.color,
                    cur.profession,
                    cur.variant,
                    cur.variant2,
                    cur.variant3,
                ]);
            }
            masks.push(m);
            pfi = fi;
            prev = cur;
        }
    }

    rrtl_push_shuffled_u32(&mut raw, &id_deltas);
    rrtl_push_shuffled_u32(&mut raw, &lens);
    for &fi in &first_fi {
        raw.extend_from_slice(&fi.to_le_bytes());
    }
    rrtl_push_shuffled_u64(&mut raw, &first_u64);
    rrtl_push_shuffled_u32(&mut raw, &first_u32);
    raw.extend_from_slice(&first_u8);
    raw.extend_from_slice(&fi_deltas);
    rrtl_push_shuffled_u32(&mut raw, &masks);
    rrtl_push_shuffled_u64(&mut raw, &f64_vals);
    rrtl_push_shuffled_u32(&mut raw, &u32_vals);
    raw.extend_from_slice(&(u8_vals.len() as u32).to_le_bytes());
    raw.extend_from_slice(&u8_vals);
    raw
}

fn decode_client_mobs_v2(raw: &[u8]) -> Option<Vec<Vec<MobPoseRecord>>> {
    let mut pos = 4usize;
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let s = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    };
    let read_u16 = |buf: &[u8], idx: &mut usize| -> Option<u16> {
        let s = buf.get(*idx..*idx + 2)?;
        *idx += 2;
        Some(u16::from_le_bytes(s.try_into().ok()?))
    };
    let frame_count = read_u32(raw, &mut pos)? as usize;
    let tc = read_u32(raw, &mut pos)? as usize;
    let total = read_u32(raw, &mut pos)? as usize;
    let dc = total.checked_sub(tc)?;

    let id_deltas = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let lens = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if id_deltas.len() != tc || lens.len() != tc {
        return None;
    }
    let mut first_fi = Vec::with_capacity(tc);
    for _ in 0..tc {
        first_fi.push(read_u16(raw, &mut pos)?);
    }
    let first_u64 = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let first_u32 = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let first_u8 = raw.get(pos..pos + tc.checked_mul(6)?)?;
    pos += tc * 6;
    if first_u64.len() != tc * 3 || first_u32.len() != tc * 16 {
        return None;
    }
    let fi_deltas = raw.get(pos..pos + dc)?;
    pos += dc;
    let masks = rrtl_read_shuffled_u32(raw, &mut pos)?;
    if masks.len() != dc {
        return None;
    }
    let f64_vals = rrtl_read_shuffled_u64(raw, &mut pos)?;
    let u32_vals = rrtl_read_shuffled_u32(raw, &mut pos)?;
    let u8_len = read_u32(raw, &mut pos)? as usize;
    let u8_vals = raw.get(pos..pos + u8_len)?;

    let avg = (total / frame_count.max(1)).max(8);
    let mut out = (0..frame_count).map(|_| Vec::with_capacity(avg)).collect::<Vec<_>>();
    let mut mid = 0u32;
    let mut d_i = 0usize;
    let mut f64_i = 0usize;
    let mut u32_i = 0usize;
    let mut u8_i = 0usize;

    for ti in 0..tc {
        mid = mid.wrapping_add(id_deltas[ti]);
        let len = lens[ti] as usize;
        if len == 0 {
            continue;
        }
        let u64s = &first_u64[ti * 3..(ti + 1) * 3];
        let u32s = &first_u32[ti * 16..(ti + 1) * 16];
        let u8s = &first_u8[ti * 6..(ti + 1) * 6];
        let fl = u8s[0];
        let mut cur = MobPoseRecord {
            id: mid,
            pos: [
                f64::from_bits(u64s[0]),
                f64::from_bits(u64s[1]),
                f64::from_bits(u64s[2]),
            ],
            yaw: f32::from_bits(u32s[0]),
            body_yaw: f32::from_bits(u32s[1]),
            head_yaw: f32::from_bits(u32s[2]),
            head_pitch: f32::from_bits(u32s[3]),
            limb_position: f32::from_bits(u32s[4]),
            limb_speed: f32::from_bits(u32s[5]),
            attack_anim: f32::from_bits(u32s[6]),
            swell: f32::from_bits(u32s[7]),
            health: f32::from_bits(u32s[8]),
            hurt_time: u32s[9] as i32,
            death_time: u32s[10] as i32,
            size: u32s[11] as i32,
            villager_level: u32s[12] as i32,
            age: u32s[13] as i32,
            fire_ticks: u32s[14] as i32,
            template_idx: u32s[15],
            alive: fl & 1 != 0,
            sheared: fl & 2 != 0,
            sitting: fl & 4 != 0,
            sitting_pose: fl & 8 != 0,
            charged: fl & 16 != 0,
            invisible: fl & 32 != 0,
            glowing: fl & 64 != 0,
            color: u8s[1],
            profession: u8s[2],
            variant: u8s[3],
            variant2: u8s[4],
            variant3: u8s[5],
        };
        let mut fi = first_fi[ti] as usize;
        if let Some(slot) = out.get_mut(fi) {
            slot.push(cur);
        }
        for _ in 1..len {
            let m = *masks.get(d_i)?;
            let dt_b = *fi_deltas.get(d_i)?;
            d_i += 1;
            let dt = if m & (1 << 21) != 0 {
                let v = *u32_vals.get(u32_i)? as usize;
                u32_i += 1;
                v
            } else {
                usize::from(dt_b)
            };
            fi += dt;
            for ax in 0..3 {
                if m & (1 << ax) != 0 {
                    cur.pos[ax] = f64::from_bits(cur.pos[ax].to_bits() ^ *f64_vals.get(f64_i)?);
                    f64_i += 1;
                }
            }
            macro_rules! dec_f32 {
                ($bit:expr, $field:ident) => {
                    if m & (1 << $bit) != 0 {
                        cur.$field = f32::from_bits(cur.$field.to_bits() ^ *u32_vals.get(u32_i)?);
                        u32_i += 1;
                    }
                };
            }
            dec_f32!(3, yaw);
            dec_f32!(4, body_yaw);
            dec_f32!(5, head_yaw);
            dec_f32!(6, head_pitch);
            dec_f32!(7, limb_position);
            dec_f32!(8, limb_speed);
            dec_f32!(9, attack_anim);
            dec_f32!(10, swell);
            dec_f32!(11, health);
            if m & (1 << 12) != 0 {
                cur.hurt_time = cur.hurt_time.wrapping_add(*u32_vals.get(u32_i)? as i32);
                u32_i += 1;
            }
            if m & (1 << 13) != 0 {
                cur.death_time = cur.death_time.wrapping_add(*u32_vals.get(u32_i)? as i32);
                u32_i += 1;
            }
            if m & (1 << 14) != 0 {
                cur.size = *u32_vals.get(u32_i)? as i32;
                u32_i += 1;
            }
            if m & (1 << 15) != 0 {
                cur.villager_level = *u32_vals.get(u32_i)? as i32;
                u32_i += 1;
            }
            let exp_age = cur.age.wrapping_add(dt as i32);
            cur.age = if m & (1 << 16) != 0 {
                let d = *u32_vals.get(u32_i)? as i32;
                u32_i += 1;
                exp_age.wrapping_add(d)
            } else {
                exp_age
            };
            if m & (1 << 17) != 0 {
                cur.fire_ticks = cur.fire_ticks.wrapping_add(*u32_vals.get(u32_i)? as i32);
                u32_i += 1;
            }
            if m & (1 << 18) != 0 {
                cur.template_idx ^= *u32_vals.get(u32_i)?;
                u32_i += 1;
            }
            if m & (1 << 19) != 0 {
                let cf = *u8_vals.get(u8_i)?;
                u8_i += 1;
                cur.alive = cf & 1 != 0;
                cur.sheared = cf & 2 != 0;
                cur.sitting = cf & 4 != 0;
                cur.sitting_pose = cf & 8 != 0;
                cur.charged = cf & 16 != 0;
                cur.invisible = cf & 32 != 0;
                cur.glowing = cf & 64 != 0;
            }
            if m & (1 << 20) != 0 {
                cur.color = *u8_vals.get(u8_i)?;
                cur.profession = *u8_vals.get(u8_i + 1)?;
                cur.variant = *u8_vals.get(u8_i + 2)?;
                cur.variant2 = *u8_vals.get(u8_i + 3)?;
                cur.variant3 = *u8_vals.get(u8_i + 4)?;
                u8_i += 5;
            }
            if let Some(slot) = out.get_mut(fi) {
                slot.push(cur);
            }
        }
    }
    Some(out)
}

fn decode_client_mobs_soa_raw(raw: &[u8]) -> Option<Vec<Vec<MobPoseRecord>>> {
    if raw.get(0..4) == Some(&CMV2_MAGIC) {
        return decode_client_mobs_v2(raw);
    }
    decode_client_mobs_v1(raw)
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
        st.recompute_client_stats();
    }
    let _ = rrtl_prefetch_tx().send(RrtlClientBgJob::CompactOld);
}

enum RrtlClientBgJob {
    Prefetch(u64),
    CompactOld,
}

enum PrefetchRawBlob {
    Lz4(Vec<u8>, usize),
    Zlib(Vec<u8>, usize),
}

fn decode_prefetch_raw(blob: PrefetchRawBlob) -> Option<Vec<u8>> {
    match blob {
        PrefetchRawBlob::Lz4(d, n) => Compression::Lz4.decode(&d, n.saturating_add(64).max(64 * 1024 * 1024)).ok(),
        PrefetchRawBlob::Zlib(d, n) => Compression::Zlib.decode(&d, n.saturating_add(64).max(64 * 1024 * 1024)).ok(),
    }
}

fn extract_prefetch_blob(st: &mut RrtlGlobalStore, blob: &RrtlBlob) -> Option<PrefetchRawBlob> {
    match blob {
        RrtlBlob::RamLz4 { data, raw_len } => Some(PrefetchRawBlob::Lz4(data.clone(), *raw_len)),
        RrtlBlob::RamZlib { data, raw_len } => Some(PrefetchRawBlob::Zlib(data.clone(), *raw_len)),
        RrtlBlob::DiskZlib { slice, raw_len } => Some(PrefetchRawBlob::Zlib(st.disk.as_mut()?.read_slice(*slice)?, *raw_len)),
    }
}

static RRTL_PREFETCH_TX: std::sync::OnceLock<std::sync::mpsc::Sender<RrtlClientBgJob>> = std::sync::OnceLock::new();

fn rrtl_prefetch_tx() -> &'static std::sync::mpsc::Sender<RrtlClientBgJob> {
    RRTL_PREFETCH_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<RrtlClientBgJob>();
        let _ = std::thread::Builder::new().name("rreturn-rrtl-client-bg".to_owned()).spawn(move || {
            while let Ok(job) = rx.recv() {
                match job {
                    RrtlClientBgJob::CompactOld => {
                        rrtl_compact_client_segments_bg();
                    }
                    RrtlClientBgJob::Prefetch(seg_id) => {
                        let (pgen, p_blob, m_blob) = {
                            let Ok(mut st) = rrtl_store().lock() else { continue; };
                            let pgen = st.prefetch_gen;
                            let p_blob = (!st.particle_lru.iter().any(|(id, _)| *id == seg_id)).then(|| {
                                st.particle_segments.iter().find(|s| s.seg_id == seg_id).map(|s| s.blob.clone())
                            }).flatten().and_then(|b| extract_prefetch_blob(&mut st, &b));
                            let m_blob = (!st.client_mob_lru.iter().any(|(id, _)| *id == seg_id)).then(|| {
                                st.client_mob_segments.iter().find(|s| s.seg_id == seg_id).map(|s| s.blob.clone())
                            }).flatten().and_then(|b| extract_prefetch_blob(&mut st, &b));
                            (pgen, p_blob, m_blob)
                        };
                        let dec_p = p_blob.and_then(decode_prefetch_raw).and_then(|r| decode_particles_soa_raw(&r)).map(std::sync::Arc::new);
                        let dec_m = m_blob.and_then(decode_prefetch_raw).and_then(|r| decode_client_mobs_soa_raw(&r)).map(std::sync::Arc::new);
                        if let Ok(mut st) = rrtl_store().lock() {
                            st.prefetch_in_flight.remove(&seg_id);
                            if st.prefetch_gen == pgen {
                                if let Some(p) = dec_p && !st.particle_lru.iter().any(|(id, _)| *id == seg_id) {
                                    if st.particle_lru.len() >= PARTICLE_LRU_CAP { st.particle_lru.pop_front(); }
                                    st.particle_lru.push_back((seg_id, p));
                                }
                                if let Some(m) = dec_m && !st.client_mob_lru.iter().any(|(id, _)| *id == seg_id) {
                                    if st.client_mob_lru.len() >= PARTICLE_LRU_CAP { st.client_mob_lru.pop_front(); }
                                    st.client_mob_lru.push_back((seg_id, m));
                                }
                            }
                        }
                    }
                }
            }
        });
        tx
    })
}

fn enqueue_prefetch_locked(st: &mut RrtlGlobalStore, seg_id: u64) {
    if seg_id == 0 || st.prefetch_in_flight.contains(&seg_id) { return; }
    if st.particle_lru.iter().any(|(id, _)| *id == seg_id) && st.client_mob_lru.iter().any(|(id, _)| *id == seg_id) { return; }
    if !st.particle_segments.iter().any(|s| s.seg_id == seg_id) && !st.client_mob_segments.iter().any(|s| s.seg_id == seg_id) { return; }
    st.prefetch_in_flight.insert(seg_id);
    let _ = rrtl_prefetch_tx().send(RrtlClientBgJob::Prefetch(seg_id));
}

pub fn rrtl_prefetch_client_neighbors(seg_id: u64) {
    if let Ok(mut st) = rrtl_store().lock() {
        for cand in [
            seg_id,
            seg_id.saturating_sub(1),
            seg_id.saturating_sub(2),
            seg_id.saturating_add(1),
            seg_id.saturating_add(2),
        ] {
            enqueue_prefetch_locked(&mut st, cand);
        }
    }
}

pub fn rrtl_prefetch_latest_client_segments(count: usize) {
    if let Ok(mut st) = rrtl_store().lock() {
        let ids: Vec<u64> = st.particle_segments.iter().rev().take(count).map(|s| s.seg_id).collect();
        for sid in ids { enqueue_prefetch_locked(&mut st, sid); }
    }
}

pub fn rrtl_clear_client_lru() {
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_lru.clear();
        st.client_mob_lru.clear();
        st.prefetch_in_flight.clear();
        st.prefetch_gen = st.prefetch_gen.wrapping_add(1);
    }
}

pub fn rrtl_load_particle_frame(seg_id: u64, offset: usize) -> Vec<ParticleTickState> {
    let need = {
        let Ok(mut st) = rrtl_store().lock() else { return Vec::new(); };
        for cand in [
            seg_id.saturating_sub(1),
            seg_id.saturating_sub(2),
            seg_id.saturating_add(1),
            seg_id.saturating_add(2),
        ] {
            enqueue_prefetch_locked(&mut st, cand);
        }
        if let Some(pos) = st.particle_lru.iter().position(|(id, _)| *id == seg_id) {
            let entry = st.particle_lru.remove(pos).unwrap();
            let res = entry.1.get(offset).cloned().unwrap_or_default();
            st.particle_lru.push_back(entry);
            return res;
        }
        st.particle_segments.iter().find(|s| s.seg_id == seg_id).map(|s| s.blob.clone())
            .and_then(|b| extract_prefetch_blob(&mut st, &b).map(|rb| (st.prefetch_gen, rb)))
    };
    let Some((pgen, rb)) = need else { return Vec::new(); };
    let Some(decoded) = decode_prefetch_raw(rb).and_then(|r| decode_particles_soa_raw(&r)) else { return Vec::new(); };
    let res = decoded.get(offset).cloned().unwrap_or_default();
    let arc = std::sync::Arc::new(decoded);
    if let Ok(mut st) = rrtl_store().lock() && st.prefetch_gen == pgen && !st.particle_lru.iter().any(|(id, _)| *id == seg_id) {
        if st.particle_lru.len() >= PARTICLE_LRU_CAP { st.particle_lru.pop_front(); }
        st.particle_lru.push_back((seg_id, arc));
    }
    res
}

pub fn rrtl_load_client_mobs_frame(seg_id: u64, offset: usize) -> Vec<MobPoseRecord> {
    let need = {
        let Ok(mut st) = rrtl_store().lock() else { return Vec::new(); };
        for cand in [
            seg_id.saturating_sub(1),
            seg_id.saturating_sub(2),
            seg_id.saturating_add(1),
            seg_id.saturating_add(2),
        ] {
            enqueue_prefetch_locked(&mut st, cand);
        }
        if let Some(pos) = st.client_mob_lru.iter().position(|(id, _)| *id == seg_id) {
            let entry = st.client_mob_lru.remove(pos).unwrap();
            let res = entry.1.get(offset).cloned().unwrap_or_default();
            st.client_mob_lru.push_back(entry);
            return res;
        }
        st.client_mob_segments.iter().find(|s| s.seg_id == seg_id).map(|s| s.blob.clone())
            .and_then(|b| extract_prefetch_blob(&mut st, &b).map(|rb| (st.prefetch_gen, rb)))
    };
    let Some((pgen, rb)) = need else { return Vec::new(); };
    let Some(decoded) = decode_prefetch_raw(rb).and_then(|r| decode_client_mobs_soa_raw(&r)) else { return Vec::new(); };
    let res = decoded.get(offset).cloned().unwrap_or_default();
    let arc = std::sync::Arc::new(decoded);
    if let Ok(mut st) = rrtl_store().lock() && st.prefetch_gen == pgen && !st.client_mob_lru.iter().any(|(id, _)| *id == seg_id) {
        if st.client_mob_lru.len() >= PARTICLE_LRU_CAP { st.client_mob_lru.pop_front(); }
        st.client_mob_lru.push_back((seg_id, arc));
    }
    res
}

pub fn rrtl_truncate_client_after(max_tick: i64) {
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_segments.retain(|s| s.start_tick <= max_tick);
        st.particle_lru.clear();
        st.client_mob_segments.retain(|s| s.start_tick <= max_tick);
        st.client_mob_lru.clear();
        st.prefetch_in_flight.clear();
        st.prefetch_gen = st.prefetch_gen.wrapping_add(1);
        st.recompute_client_stats();
    }
}

pub fn rrtl_clear_client() {
    if let Ok(mut st) = rrtl_store().lock() {
        st.particle_segments.clear();
        st.particle_lru.clear();
        st.client_mob_segments.clear();
        st.client_mob_lru.clear();
        st.prefetch_in_flight.clear();
        st.prefetch_gen = st.prefetch_gen.wrapping_add(1);
        st.recompute_client_stats();
    }
}
