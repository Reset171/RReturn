use horizon_core::geometry::Vec3;

use super::rrtl::MobPoseRecord;
use super::rrtl_client::ParticleTickState;
use super::rrtl_mob_patches::MobCompactPatch;

pub fn rrtl_push_shuffled_u64(raw: &mut Vec<u8>, vals: &[u64]) {
    raw.extend_from_slice(&(vals.len() as u32).to_le_bytes());
    for byte_idx in 0..8 {
        let shift = byte_idx * 8;
        for &v in vals {
            raw.push((v >> shift) as u8);
        }
    }
}

pub fn rrtl_read_shuffled_u64(raw: &[u8], pos: &mut usize) -> Option<Vec<u64>> {
    let n = u32::from_le_bytes(raw.get(*pos..*pos + 4)?.try_into().ok()?) as usize;
    *pos += 4;
    let bytes = raw.get(*pos..*pos + n.checked_mul(8)?)?;
    *pos += n * 8;
    let mut out = vec![0u64; n];
    for byte_idx in 0..8 {
        let shift = byte_idx * 8;
        let plane = &bytes[byte_idx * n..(byte_idx + 1) * n];
        for (o, &b) in out.iter_mut().zip(plane.iter()) {
            *o |= u64::from(b) << shift;
        }
    }
    Some(out)
}

pub fn rrtl_push_shuffled_u32(raw: &mut Vec<u8>, vals: &[u32]) {
    raw.extend_from_slice(&(vals.len() as u32).to_le_bytes());
    for byte_idx in 0..4 {
        let shift = byte_idx * 8;
        for &v in vals {
            raw.push((v >> shift) as u8);
        }
    }
}

pub fn rrtl_read_shuffled_u32(raw: &[u8], pos: &mut usize) -> Option<Vec<u32>> {
    let n = u32::from_le_bytes(raw.get(*pos..*pos + 4)?.try_into().ok()?) as usize;
    *pos += 4;
    let bytes = raw.get(*pos..*pos + n.checked_mul(4)?)?;
    *pos += n * 4;
    let mut out = vec![0u32; n];
    for byte_idx in 0..4 {
        let shift = byte_idx * 8;
        let plane = &bytes[byte_idx * n..(byte_idx + 1) * n];
        for (o, &b) in out.iter_mut().zip(plane.iter()) {
            *o |= u32::from(b) << shift;
        }
    }
    Some(out)
}

pub fn decode_particles_v1(raw: &[u8]) -> Option<Vec<Vec<ParticleTickState>>> {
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

pub fn decode_client_mobs_v1(raw: &[u8]) -> Option<Vec<Vec<MobPoseRecord>>> {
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

pub fn decode_mob_patch_batches_v1(
    raw: &[u8],
) -> Option<Vec<(u16, u16, Vec<MobCompactPatch>)>> {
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

    let batch_count = read_u32(raw, &mut pos)? as usize;
    let total = read_u32(raw, &mut pos)? as usize;
    let mut headers = Vec::with_capacity(batch_count);
    for _ in 0..batch_count {
        let t = read_u16(raw, &mut pos)?;
        let d = read_u16(raw, &mut pos)?;
        let n = read_u32(raw, &mut pos)? as usize;
        headers.push((t, d, n));
    }

    let mut ids = Vec::with_capacity(total);
    let mut prev_id = 0u32;
    for _ in 0..total {
        prev_id = prev_id.wrapping_add(read_u32(raw, &mut pos)?);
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

    let px = read_f64_col(raw, &mut pos)?;
    let py = read_f64_col(raw, &mut pos)?;
    let pz = read_f64_col(raw, &mut pos)?;
    let prx = read_f64_col(raw, &mut pos)?;
    let pry = read_f64_col(raw, &mut pos)?;
    let prz = read_f64_col(raw, &mut pos)?;
    let vx = read_f64_col(raw, &mut pos)?;
    let vy = read_f64_col(raw, &mut pos)?;
    let vz = read_f64_col(raw, &mut pos)?;
    let vec0 = read_f64_col(raw, &mut pos)?;
    let vec1 = read_f64_col(raw, &mut pos)?;
    let vec2 = read_f64_col(raw, &mut pos)?;

    let yaw = read_f32_col(raw, &mut pos)?;
    let pyaw = read_f32_col(raw, &mut pos)?;
    let byaw = read_f32_col(raw, &mut pos)?;
    let pbyaw = read_f32_col(raw, &mut pos)?;
    let hyaw = read_f32_col(raw, &mut pos)?;
    let phyaw = read_f32_col(raw, &mut pos)?;
    let hpitch = read_f32_col(raw, &mut pos)?;
    let phpitch = read_f32_col(raw, &mut pos)?;
    let limb_pos = read_f32_col(raw, &mut pos)?;
    let limb_spd = read_f32_col(raw, &mut pos)?;
    let plimb_spd = read_f32_col(raw, &mut pos)?;
    let attack = read_f32_col(raw, &mut pos)?;
    let health = read_f32_col(raw, &mut pos)?;
    let last_hurt = read_f32_col(raw, &mut pos)?;

    let hurt_time = read_i32_col(raw, &mut pos)?;
    let invuln = read_i32_col(raw, &mut pos)?;
    let death_time = read_i32_col(raw, &mut pos)?;
    let age = read_i32_col(raw, &mut pos)?;
    let swell = read_i32_col(raw, &mut pos)?;
    let pswell = read_i32_col(raw, &mut pos)?;
    let amb = read_i32_col(raw, &mut pos)?;
    let anger = read_i32_col(raw, &mut pos)?;
    let counter = read_i32_col(raw, &mut pos)?;
    let counter2 = read_i32_col(raw, &mut pos)?;
    let anim_ticks = read_i32_col(raw, &mut pos)?;
    let egg_time = read_i32_col(raw, &mut pos)?;
    let size = read_i32_col(raw, &mut pos)?;
    let i0 = read_i32_col(raw, &mut pos)?;
    let i1 = read_i32_col(raw, &mut pos)?;
    let i2 = read_i32_col(raw, &mut pos)?;
    let i3 = read_i32_col(raw, &mut pos)?;
    let i4 = read_i32_col(raw, &mut pos)?;
    let i5 = read_i32_col(raw, &mut pos)?;
    let mount = read_i32_col(raw, &mut pos)?;
    let rider = read_i32_col(raw, &mut pos)?;
    let leader = read_i32_col(raw, &mut pos)?;
    let vill_lvl = read_i32_col(raw, &mut pos)?;

    let rng_state = read_u64_col(raw, &mut pos)?;
    let anger_end = read_u64_col(raw, &mut pos)?;
    let rng_g_bits = read_u64_col(raw, &mut pos)?;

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
