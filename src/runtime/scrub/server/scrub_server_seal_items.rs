use super::super::ItemEntity;
use super::disk_schema::DiskItemRtEntry;
use super::rrbin::{rrbin_decode, rrbin_encode};
use super::rrtl_legacy::{
    rrtl_push_shuffled_u32, rrtl_push_shuffled_u64, rrtl_read_shuffled_u32, rrtl_read_shuffled_u64,
};
use super::scrub_disk_server_entities::{disk_server_to_item_entity, item_entity_to_disk_server};
use horizon_core::{geometry::Vec3, position::BlockPos};
use std::collections::BTreeMap;
use std::sync::Arc;

const IDV2_MAGIC: [u8; 4] = *b"IDV2";

#[derive(serde::Serialize, serde::Deserialize)]
struct SealedItemFullRec {
    ti: u16,
    di: u16,
    id: u32,
    nbt: Vec<u8>,
    rt: DiskItemRtEntry,
    bgt: i64,
    ticking: bool,
}

#[inline]
fn pack_item_flags(it: &ItemEntity, ticking: bool) -> u8 {
    let mut f = 0u8;
    if it.on_ground {
        f |= 1;
    }
    if it.was_touching_water {
        f |= 2;
    }
    if it.no_gravity {
        f |= 4;
    }
    if it.vertical_collision {
        f |= 8;
    }
    if it.horizontal_collision {
        f |= 16;
    }
    if it.needs_sync {
        f |= 32;
    }
    if ticking {
        f |= 64;
    }
    f
}

#[inline]
fn unpack_item_flags(it: &mut ItemEntity, f: u8) -> bool {
    it.on_ground = f & 1 != 0;
    it.was_touching_water = f & 2 != 0;
    it.no_gravity = f & 4 != 0;
    it.vertical_collision = f & 8 != 0;
    it.horizontal_collision = f & 16 != 0;
    it.needs_sync = f & 32 != 0;
    f & 64 != 0
}

#[inline]
fn item_static_eq(a: &ItemEntity, b: &ItemEntity) -> bool {
    a.id == b.id
        && a.join == b.join
        && a.rotation[0].to_bits() == b.rotation[0].to_bits()
        && a.rotation[1].to_bits() == b.rotation[1].to_bits()
        && a.bob_offset.to_bits() == b.bob_offset.to_bits()
        && a.thrower == b.thrower
        && a.target == b.target
        && a.size_answer == b.size_answer
        && a.stack == b.stack
}

#[inline]
fn item_pickup_delay_step(base: i64, dt: i64) -> i64 {
    if dt > 0 && base > 0 && base != i64::from(i16::MAX) && base != i64::from(u32::MAX) {
        (base - dt).max(0)
    } else {
        base
    }
}

pub fn encode_sealed_items_v2(
    entries: &[(u16, u16, u32, Option<(Arc<ItemEntity>, i64, bool)>)],
) -> Vec<u8> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut tracks: BTreeMap<(u16, u32), Vec<(u16, Option<(&ItemEntity, i64, bool)>)>> =
        BTreeMap::new();
    for (ti, di, id, opt) in entries {
        tracks
            .entry((*di, *id))
            .or_default()
            .push((*ti, opt.as_ref().map(|(it, bgt, tk)| (it.as_ref(), *bgt, *tk))));
    }

    let mut fulls: Vec<SealedItemFullRec> = Vec::new();
    let mut removes: Vec<(u16, u16, u32)> = Vec::new();
    let mut patch_tracks: Vec<(u32, u32)> = Vec::new();
    let mut ti_deltas: Vec<u8> = Vec::new();
    let mut masks: Vec<u32> = Vec::new();
    let mut u64_vals: Vec<u64> = Vec::new();
    let mut u32_vals: Vec<u32> = Vec::new();
    let mut u8_vals: Vec<u8> = Vec::new();

    for ((di, id), samples) in tracks {
        let mut prev_state: Option<(&ItemEntity, u16, i64, bool)> = None;
        let mut cur_full_idx: u32 = 0;
        let mut cur_patch_count = 0u32;

        for (ti, opt) in samples {
            let Some((cur, bgt, ticking)) = opt else {
                removes.push((ti, di, id));
                continue;
            };
            let can_patch = prev_state.is_some_and(|(p, _, _, _)| item_static_eq(p, cur));
            if !can_patch {
                if cur_patch_count > 0 {
                    patch_tracks.push((cur_full_idx, cur_patch_count));
                    cur_patch_count = 0;
                }
                cur_full_idx = fulls.len() as u32;
                let (_, nbt, rt) = item_entity_to_disk_server(cur);
                fulls.push(SealedItemFullRec {
                    ti,
                    di,
                    id,
                    nbt,
                    rt,
                    bgt,
                    ticking,
                });
                prev_state = Some((cur, ti, bgt, ticking));
                continue;
            }
            let (prev, pti, pbgt, ptick) = prev_state.unwrap();
            let dti = ti.wrapping_sub(pti);
            let dt = i64::from(dti);
            ti_deltas.push(dti.min(255) as u8);
            let mut m = 0u32;
            if dti >= 255 {
                m |= 1 << 24;
                u32_vals.push(u32::from(dti));
            }
            let ppos = [prev.position.x, prev.position.y, prev.position.z];
            let cpos = [cur.position.x, cur.position.y, cur.position.z];
            for ax in 0..3 {
                if cpos[ax].to_bits() != ppos[ax].to_bits() {
                    m |= 1 << ax;
                    u64_vals.push(cpos[ax].to_bits() ^ ppos[ax].to_bits());
                }
            }
            let pprev = [prev.previous.x, prev.previous.y, prev.previous.z];
            let cprev = [cur.previous.x, cur.previous.y, cur.previous.z];
            if cprev[0].to_bits() == ppos[0].to_bits()
                && cprev[1].to_bits() == ppos[1].to_bits()
                && cprev[2].to_bits() == ppos[2].to_bits()
            {
                m |= 1 << 3;
            } else {
                for ax in 0..3 {
                    if cprev[ax].to_bits() != pprev[ax].to_bits() {
                        m |= 1 << (4 + ax);
                        u64_vals.push(cprev[ax].to_bits() ^ pprev[ax].to_bits());
                    }
                }
            }
            let pvel = [prev.velocity.x, prev.velocity.y, prev.velocity.z];
            let cvel = [cur.velocity.x, cur.velocity.y, cur.velocity.z];
            for ax in 0..3 {
                if cvel[ax].to_bits() != pvel[ax].to_bits() {
                    m |= 1 << (7 + ax);
                    u64_vals.push(cvel[ax].to_bits() ^ pvel[ax].to_bits());
                }
            }
            if cur.fall_distance.to_bits() != prev.fall_distance.to_bits() {
                m |= 1 << 10;
                u64_vals.push(cur.fall_distance.to_bits() ^ prev.fall_distance.to_bits());
            }
            let pst = [prev.stuck.x, prev.stuck.y, prev.stuck.z];
            let cst = [cur.stuck.x, cur.stuck.y, cur.stuck.z];
            for ax in 0..3 {
                if cst[ax].to_bits() != pst[ax].to_bits() {
                    m |= 1 << (11 + ax);
                    u64_vals.push(cst[ax].to_bits() ^ pst[ax].to_bits());
                }
            }
            let exp_age = prev.age.wrapping_add(i32::from(dti));
            if cur.age != exp_age {
                m |= 1 << 14;
                u32_vals.push(cur.age.wrapping_sub(exp_age) as u32);
            }
            let exp_ticks = prev.ticks.wrapping_add(u32::from(dti));
            if cur.ticks != exp_ticks {
                m |= 1 << 15;
                u32_vals.push(cur.ticks.wrapping_sub(exp_ticks));
            }
            let exp_delay = item_pickup_delay_step(prev.pickup_delay, dt);
            if cur.pickup_delay != exp_delay {
                m |= 1 << 16;
                u64_vals.push((cur.pickup_delay as u64) ^ (exp_delay as u64));
            }
            if cur.health != prev.health {
                m |= 1 << 17;
                u32_vals.push(cur.health as u32);
            }
            if cur.fire_ticks != prev.fire_ticks {
                m |= 1 << 18;
                u32_vals.push(cur.fire_ticks as u32);
            }
            if cur.section_order != prev.section_order {
                m |= 1 << 19;
                u64_vals.push(cur.section_order.wrapping_sub(prev.section_order));
            }
            if cur.support != prev.support {
                m |= 1 << 20;
                let mut sf = 0u8;
                if cur.support.on_ground {
                    sf |= 1;
                }
                if cur.support.horizontal_collision {
                    sf |= 2;
                }
                if cur.support.on_ground_no_blocks {
                    sf |= 4;
                }
                if let Some(sb) = cur.support.supporting_block {
                    sf |= 8;
                    u32_vals.push(sb.x as u32);
                    u32_vals.push(sb.y as u32);
                    u32_vals.push(sb.z as u32);
                }
                u8_vals.push(sf);
            }
            let pf = pack_item_flags(prev, ptick);
            let cf = pack_item_flags(cur, ticking);
            if cf != pf {
                m |= 1 << 21;
                u8_vals.push(cf);
            }
            let pg = prev.random.cached_gaussian().map(f64::to_bits);
            let cg = cur.random.cached_gaussian().map(f64::to_bits);
            if cur.random.state() != prev.random.state() || cg != pg {
                m |= 1 << 22;
                u64_vals.push(cur.random.state());
                if let Some(gb) = cg {
                    u8_vals.push(1);
                    u64_vals.push(gb);
                } else {
                    u8_vals.push(0);
                }
            }
            let exp_bgt = pbgt.wrapping_add(dt);
            if bgt != exp_bgt {
                m |= 1 << 23;
                u64_vals.push((bgt as u64) ^ (exp_bgt as u64));
            }
            masks.push(m);
            cur_patch_count += 1;
            prev_state = Some((cur, ti, bgt, ticking));
        }
        if cur_patch_count > 0 {
            patch_tracks.push((cur_full_idx, cur_patch_count));
        }
    }

    let fulls_bytes = rrbin_encode(&(&fulls, &removes, &patch_tracks)).unwrap_or_default();
    let mut raw = Vec::with_capacity(fulls_bytes.len() + masks.len() * 8 + 64);
    raw.extend_from_slice(&IDV2_MAGIC);
    raw.extend_from_slice(&(fulls_bytes.len() as u32).to_le_bytes());
    raw.extend_from_slice(&fulls_bytes);
    raw.extend_from_slice(&(ti_deltas.len() as u32).to_le_bytes());
    raw.extend_from_slice(&ti_deltas);
    rrtl_push_shuffled_u32(&mut raw, &masks);
    rrtl_push_shuffled_u64(&mut raw, &u64_vals);
    rrtl_push_shuffled_u32(&mut raw, &u32_vals);
    raw.extend_from_slice(&(u8_vals.len() as u32).to_le_bytes());
    raw.extend_from_slice(&u8_vals);
    raw
}

pub fn decode_sealed_items_v2(
    raw: &[u8],
) -> Vec<(u16, u16, u32, Option<(Arc<ItemEntity>, i64, bool)>)> {
    if raw.get(0..4) != Some(&IDV2_MAGIC) {
        return Vec::new();
    }
    let mut pos = 4usize;
    let read_u32 = |buf: &[u8], idx: &mut usize| -> Option<u32> {
        let s = buf.get(*idx..*idx + 4)?;
        *idx += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    };
    let Some(hdr_len) = read_u32(raw, &mut pos) else {
        return Vec::new();
    };
    let Some(hdr_bytes) = raw.get(pos..pos + hdr_len as usize) else {
        return Vec::new();
    };
    pos += hdr_len as usize;
    let Ok((fulls, removes, patch_tracks)): Result<
        (Vec<SealedItemFullRec>, Vec<(u16, u16, u32)>, Vec<(u32, u32)>),
        _,
    > = rrbin_decode(hdr_bytes) else {
        return Vec::new();
    };
    let Some(patch_total) = read_u32(raw, &mut pos).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(ti_deltas) = raw.get(pos..pos + patch_total) else {
        return Vec::new();
    };
    pos += patch_total;
    let Some(masks) = rrtl_read_shuffled_u32(raw, &mut pos) else {
        return Vec::new();
    };
    if masks.len() != patch_total {
        return Vec::new();
    }
    let Some(u64_vals) = rrtl_read_shuffled_u64(raw, &mut pos) else {
        return Vec::new();
    };
    let Some(u32_vals) = rrtl_read_shuffled_u32(raw, &mut pos) else {
        return Vec::new();
    };
    let Some(u8_len) = read_u32(raw, &mut pos).map(|v| v as usize) else {
        return Vec::new();
    };
    let Some(u8_vals) = raw.get(pos..pos + u8_len) else {
        return Vec::new();
    };

    let mut out: Vec<(u16, u16, u32, Option<(Arc<ItemEntity>, i64, bool)>)> =
        Vec::with_capacity(fulls.len() + removes.len() + patch_total);
    let mut decoded_fulls: Vec<Option<(u16, u16, u32, ItemEntity, i64, bool)>> =
        Vec::with_capacity(fulls.len());
    for f in fulls {
        if let Some(it) = disk_server_to_item_entity(f.id, &f.nbt, &f.rt) {
            out.push((f.ti, f.di, f.id, Some((Arc::new(it.clone()), f.bgt, f.ticking))));
            decoded_fulls.push(Some((f.ti, f.di, f.id, it, f.bgt, f.ticking)));
        } else {
            decoded_fulls.push(None);
        }
    }
    let mut p_i = 0usize;
    let mut u64_i = 0usize;
    let mut u32_i = 0usize;
    let mut u8_i = 0usize;

    for (full_idx, count) in patch_tracks {
        let Some((mut cur_ti, di, id, mut cur, mut cur_bgt, mut cur_tick)) = decoded_fulls
            .get(full_idx as usize)
            .and_then(|o| o.clone())
        else {
            break;
        };

        for _ in 0..count {
            let Some(&m) = masks.get(p_i) else { break };
            let Some(&dti_b) = ti_deltas.get(p_i) else { break };
            p_i += 1;
            let dti = if m & (1 << 24) != 0 {
                let Some(&v) = u32_vals.get(u32_i) else { break };
                u32_i += 1;
                v as u16
            } else {
                u16::from(dti_b)
            };
            let dt = i64::from(dti);
            cur_ti = cur_ti.wrapping_add(dti);
            let old_pos = cur.position;
            let mut cpos = [cur.position.x, cur.position.y, cur.position.z];
            for ax in 0..3 {
                if m & (1 << ax) != 0 {
                    let Some(&x) = u64_vals.get(u64_i) else { break };
                    u64_i += 1;
                    cpos[ax] = f64::from_bits(cpos[ax].to_bits() ^ x);
                }
            }
            cur.position = Vec3::new(cpos[0], cpos[1], cpos[2]);
            if m & (1 << 3) != 0 {
                cur.previous = old_pos;
            } else {
                let mut cprev = [cur.previous.x, cur.previous.y, cur.previous.z];
                for ax in 0..3 {
                    if m & (1 << (4 + ax)) != 0 {
                        let Some(&x) = u64_vals.get(u64_i) else { break };
                        u64_i += 1;
                        cprev[ax] = f64::from_bits(cprev[ax].to_bits() ^ x);
                    }
                }
                cur.previous = Vec3::new(cprev[0], cprev[1], cprev[2]);
            }
            let mut cvel = [cur.velocity.x, cur.velocity.y, cur.velocity.z];
            for ax in 0..3 {
                if m & (1 << (7 + ax)) != 0 {
                    let Some(&x) = u64_vals.get(u64_i) else { break };
                    u64_i += 1;
                    cvel[ax] = f64::from_bits(cvel[ax].to_bits() ^ x);
                }
            }
            cur.velocity = Vec3::new(cvel[0], cvel[1], cvel[2]);
            if m & (1 << 10) != 0 {
                if let Some(&x) = u64_vals.get(u64_i) {
                    u64_i += 1;
                    cur.fall_distance = f64::from_bits(cur.fall_distance.to_bits() ^ x);
                }
            }
            let mut cst = [cur.stuck.x, cur.stuck.y, cur.stuck.z];
            for ax in 0..3 {
                if m & (1 << (11 + ax)) != 0 {
                    let Some(&x) = u64_vals.get(u64_i) else { break };
                    u64_i += 1;
                    cst[ax] = f64::from_bits(cst[ax].to_bits() ^ x);
                }
            }
            cur.stuck = Vec3::new(cst[0], cst[1], cst[2]);
            let exp_age = cur.age.wrapping_add(i32::from(dti));
            cur.age = if m & (1 << 14) != 0 {
                let d = u32_vals.get(u32_i).copied().unwrap_or(0) as i32;
                u32_i += 1;
                exp_age.wrapping_add(d)
            } else {
                exp_age
            };
            let exp_ticks = cur.ticks.wrapping_add(u32::from(dti));
            cur.ticks = if m & (1 << 15) != 0 {
                let d = u32_vals.get(u32_i).copied().unwrap_or(0);
                u32_i += 1;
                exp_ticks.wrapping_add(d)
            } else {
                exp_ticks
            };
            let exp_delay = item_pickup_delay_step(cur.pickup_delay, dt);
            cur.pickup_delay = if m & (1 << 16) != 0 {
                let x = u64_vals.get(u64_i).copied().unwrap_or(0);
                u64_i += 1;
                ((exp_delay as u64) ^ x) as i64
            } else {
                exp_delay
            };
            if m & (1 << 17) != 0 {
                cur.health = u32_vals.get(u32_i).copied().unwrap_or(0) as i32;
                u32_i += 1;
            }
            if m & (1 << 18) != 0 {
                cur.fire_ticks = u32_vals.get(u32_i).copied().unwrap_or(0) as i32;
                u32_i += 1;
            }
            if m & (1 << 19) != 0 {
                let d = u64_vals.get(u64_i).copied().unwrap_or(0);
                u64_i += 1;
                cur.section_order = cur.section_order.wrapping_add(d);
            }
            if m & (1 << 20) != 0 {
                let sf = u8_vals.get(u8_i).copied().unwrap_or(0);
                u8_i += 1;
                let sb = if sf & 8 != 0 {
                    let sx = u32_vals.get(u32_i).copied().unwrap_or(0) as i32;
                    let sy = u32_vals.get(u32_i + 1).copied().unwrap_or(0) as i32;
                    let sz = u32_vals.get(u32_i + 2).copied().unwrap_or(0) as i32;
                    u32_i += 3;
                    Some(BlockPos::new(sx, sy, sz))
                } else {
                    None
                };
                cur.support = horizon_world::ground_support::GroundState {
                    on_ground: sf & 1 != 0,
                    horizontal_collision: sf & 2 != 0,
                    on_ground_no_blocks: sf & 4 != 0,
                    supporting_block: sb,
                };
            }
            if m & (1 << 21) != 0 {
                let cf = u8_vals.get(u8_i).copied().unwrap_or(0);
                u8_i += 1;
                cur_tick = unpack_item_flags(&mut cur, cf);
            }
            if m & (1 << 22) != 0 {
                let st = u64_vals.get(u64_i).copied().unwrap_or(0);
                u64_i += 1;
                let has_g = u8_vals.get(u8_i).copied().unwrap_or(0);
                u8_i += 1;
                let g = if has_g != 0 {
                    let gb = u64_vals.get(u64_i).copied().unwrap_or(0);
                    u64_i += 1;
                    Some(f64::from_bits(gb))
                } else {
                    None
                };
                cur.random = horizon_core::random::EntityRandom::own(
                    horizon_core::random::LegacyRandom::from((st, g)),
                );
            }
            let exp_bgt = cur_bgt.wrapping_add(dt);
            cur_bgt = if m & (1 << 23) != 0 {
                let x = u64_vals.get(u64_i).copied().unwrap_or(0);
                u64_i += 1;
                ((exp_bgt as u64) ^ x) as i64
            } else {
                exp_bgt
            };
            out.push((cur_ti, di, id, Some((Arc::new(cur.clone()), cur_bgt, cur_tick))));
        }
    }
    for (ti, di, id) in removes {
        out.push((ti, di, id, None));
    }
    out.sort_unstable_by_key(|e| (e.0, e.1, e.2));
    out
}
