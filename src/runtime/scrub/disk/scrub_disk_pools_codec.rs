use super::super::{Dim, Game};
use super::remote_ext::ClientDimVisualState;
use super::scrub_disk_codec::*;
use super::scrub_disk_types::*;
use super::scrub_timeline::ScrubHistoryRing;
use super::scrub_timeline_types::MobTemplateSlot;
use horizon_client::{
    chunk::LevelShape,
    fast_hash::FxHashMap,
    particles::{Particle, ParticleOptions, ParticleType},
};
use horizon_core::biome::BiomeZoom;
use std::sync::Arc;

fn particle_template_to_disk(p: &Particle) -> Option<DiskParticleTemplate> {
    Some(DiskParticleTemplate {
        ty_name: p.ty.name().to_owned(),
        pos: p.position,
        prev: p.previous,
        vel: p.velocity,
        on_ground: p.on_ground,
        age: p.age,
        lifetime: p.lifetime,
        gravity: p.gravity,
        size: p.size,
        rgba: p.rgba,
        uv: p.uv,
    })
}

pub fn client_pools_to_disk(
    ring: &ScrubHistoryRing,
    game: &Game<'_>,
) -> DiskClientPools {
    let registry = Some(game.pack.assets.registry);
    let mob_templates = ring
        .entity_pool
        .mob_templates
        .iter()
        .map(|opt| {
            opt.as_ref().map(|slot| match slot {
                MobTemplateSlot::Live(m) => mob_full_to_disk(m, None, registry),
                MobTemplateSlot::DiskRaw(raw) => (**raw).clone(),
            })
        })
        .collect();
    let particle_templates = if !ring.pending_disk_particles.is_empty() {
        let mut out = ring.pending_disk_particles.clone();
        out.extend(
            ring.deferred_live_particles
                .iter()
                .map(particle_template_to_disk),
        );
        out
    } else {
        ring.particle_templates
            .iter()
            .map(particle_template_to_disk)
            .collect()
    };
    let mut sec_pool = DiskSectionPoolEncoder::default();
    let mut raw_remap: FxHashMap<u32, u32> = FxHashMap::default();
    let mut unloaded_chunks: Vec<(String, i32, i32, i64, DiskPooledChunk)> = ring
        .unloaded_chunks
        .iter()
        .map(|(&(dim, cx, cz), (tick, c))| {
            (
                dim.id().to_owned(),
                cx,
                cz,
                *tick,
                pooled_chunk_to_disk(c, &mut sec_pool),
            )
        })
        .collect();
    for &(dim, cx, cz, tick, ref cd) in &ring.pending_disk_unloaded_chunks {
        if ring.unloaded_chunks.contains_key(&(dim, cx, cz))
            || ring.superseded_disk_unloaded.contains(&(dim, cx, cz))
        {
            continue;
        }
        unloaded_chunks.push((
            dim.id().to_owned(),
            cx,
            cz,
            tick,
            pooled_chunk_remap_raw(
                cd,
                &mut sec_pool,
                &ring.pending_disk_section_data,
                &mut raw_remap,
            ),
        ));
    }
    let mut dim_snapshots: Vec<(String, i64, Vec<DiskPooledChunk>)> = ring
        .dim_snapshots
        .iter()
        .map(|(&dim, map)| {
            let tick = ring.dim_snapshot_ticks.get(&dim).copied().unwrap_or(0);
            let chunks = map
                .values()
                .map(|c| pooled_chunk_to_disk(c, &mut sec_pool))
                .collect();
            (dim.id().to_owned(), tick, chunks)
        })
        .collect();
    for (&dim, (tick, raw_chunks)) in &ring.pending_disk_dim_snapshots {
        if ring.dim_snapshots.contains_key(&dim) {
            continue;
        }
        let chunks = raw_chunks
            .iter()
            .map(|cd| {
                pooled_chunk_remap_raw(
                    cd,
                    &mut sec_pool,
                    &ring.pending_disk_section_data,
                    &mut raw_remap,
                )
            })
            .collect();
        dim_snapshots.push((dim.id().to_owned(), *tick, chunks));
    }
    let dim_visuals = ring
        .dim_visuals
        .iter()
        .map(|(&dim, v)| DiskDimVisualEntry {
            dim: dim.id().to_owned(),
            shape_sky_light: v.shape.sky_light,
            shape_has_ceiling: v.shape.has_ceiling,
            shape_min_y: v.shape.min_y,
            shape_height: v.shape.height,
            shape_logical_height: v.shape.logical_height,
            sky_light: v.sky_light,
            nether_shading: v.nether_shading,
        })
        .collect();
    DiskClientPools {
        section_pool: sec_pool.pool,
        mob_templates,
        mob_template_ticks: ring.entity_pool.mob_template_ticks.clone(),
        particle_templates,
        unloaded_chunks,
        dim_snapshots,
        dim_visuals,
        checkpoint_markers: ring.checkpoint_markers.clone(),
        dim_markers: ring
            .dim_markers
            .iter()
            .map(|&(t, d)| (t, d.id().to_owned()))
            .collect(),
        damage_markers: ring.damage_markers.clone(),
    }
}

pub fn apply_disk_pools_to_ring(
    ring: &mut ScrubHistoryRing,
    pools: DiskClientPools,
    world_seed: i64,
) {
    ring.entity_pool.mob_templates.clear();
    ring.entity_pool.mob_latest.clear();
    ring.entity_pool
        .mob_templates
        .reserve(pools.mob_templates.len());
    for (idx, opt) in pools.mob_templates.into_iter().enumerate() {
        if let Some(dm) = opt {
            ring.entity_pool.mob_latest.insert(dm.id, idx as u32);
            ring.entity_pool
                .mob_templates
                .push(Some(MobTemplateSlot::DiskRaw(Box::new(dm))));
        } else {
            ring.entity_pool.mob_templates.push(None);
        }
    }
    ring.entity_pool.mob_template_ticks = pools.mob_template_ticks;

    ring.pending_disk_particles = pools.particle_templates;
    ring.pending_disk_section_data = pools.section_pool;
    ring.pending_disk_sections_decoded.clear();
    ring.pending_disk_unloaded_chunks.clear();
    ring.pending_disk_unloaded_chunks
        .reserve(pools.unloaded_chunks.len());
    for (dim_s, cx, cz, tick, cd) in pools.unloaded_chunks {
        let dim = Dim::from_id(&dim_s);
        if !ring.unloaded_chunks.contains_key(&(dim, cx, cz))
            && !ring.superseded_disk_unloaded.contains(&(dim, cx, cz))
        {
            ring.pending_disk_unloaded_chunks
                .push((dim, cx, cz, tick, cd));
        }
    }
    ring.pending_disk_dim_snapshots.clear();
    for (dim_s, tick, chunks) in pools.dim_snapshots {
        let dim = Dim::from_id(&dim_s);
        if ring.dim_snapshots.contains_key(&dim) {
            continue;
        }
        ring.dim_snapshot_ticks.entry(dim).or_insert(tick);
        ring.pending_disk_dim_snapshots.insert(dim, (tick, chunks));
    }
    let zoom = BiomeZoom::new(horizon_core::biome::obfuscate_seed(world_seed));
    for dv in &pools.dim_visuals {
        let dim = Dim::from_id(&dv.dim);
        ring.dim_visuals.entry(dim).or_insert(ClientDimVisualState {
            dim,
            shape: LevelShape {
                sky_light: dv.shape_sky_light,
                has_ceiling: dv.shape_has_ceiling,
                min_y: dv.shape_min_y,
                height: dv.shape_height,
                logical_height: dv.shape_logical_height,
            },
            sky_light: dv.sky_light,
            nether_shading: dv.nether_shading,
            biome_zoom: zoom,
            remote: None,
        });
    }
    for &t in &pools.checkpoint_markers {
        if !ring.checkpoint_markers.contains(&t) {
            ring.checkpoint_markers.push(t);
        }
    }
    ring.checkpoint_markers.sort_unstable();
    for (t, dim_s) in &pools.dim_markers {
        let pair = (*t, Dim::from_id(dim_s));
        if !ring.dim_markers.contains(&pair) {
            ring.dim_markers.push(pair);
        }
    }
    ring.dim_markers.sort_by_key(|&(t, _)| t);
    for &t in &pools.damage_markers {
        if !ring.damage_markers.contains(&t) {
            ring.damage_markers.push(t);
        }
    }
    ring.damage_markers.sort_unstable();
}

pub fn hydrate_pending_particle_templates(
    game: &mut Game<'_>,
    pending: &mut Vec<Option<DiskParticleTemplate>>,
    ring_templates: &mut Vec<Particle>,
) {
    if pending.is_empty() {
        return;
    }
    let items = std::mem::take(pending);
    ring_templates.clear();
    ring_templates.reserve(items.len());
    game.particles.clear();
    for opt in items {
        let Some(t) = opt else {
            // Preserve slot alignment even for empty slots.
            game.particles.clear();
            game.particles
                .add_with(&ParticleOptions::simple(ParticleType::Smoke), [0.0; 3], [0.0; 3], true, true);
            if let Some(p) = game.particles.live().next().cloned() {
                ring_templates.push(p);
            }
            continue;
        };
        let Some(ty) = ParticleType::from_name(&t.ty_name) else {
            game.particles.clear();
            game.particles
                .add_with(&ParticleOptions::simple(ParticleType::Smoke), [0.0; 3], [0.0; 3], true, true);
            if let Some(p) = game.particles.live().next().cloned() {
                ring_templates.push(p);
            }
            continue;
        };
        game.particles.clear();
        game.particles
            .add_with(&ParticleOptions::simple(ty), t.pos, t.vel, true, true);
        if let Some(mut p) = game.particles.live().next().cloned() {
            p.position = t.pos;
            p.previous = t.prev;
            p.velocity = t.vel;
            p.on_ground = t.on_ground;
            p.age = t.age;
            p.lifetime = t.lifetime;
            p.gravity = t.gravity;
            p.size = t.size;
            p.rgba = t.rgba;
            p.uv = t.uv;
            ring_templates.push(p);
        }
    }
    game.particles.clear();
}
