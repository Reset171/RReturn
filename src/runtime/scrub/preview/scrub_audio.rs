use super::super::Game;
use super::scrub_timeline::{with_scrub_ring, SoundRecord};
use super::ui::scrub_reverse_audio_enabled;
use horizon_client::fast_hash::FxHashMap;
use horizon_core::random::LegacyRandom;
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::Cursor,
    sync::{mpsc, Arc, Mutex, OnceLock},
};

const MAX_AUDIO_CACHE_ENTRIES: usize = 192;
const MAX_AUDIO_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_SINGLE_CLIP_BYTES: usize = 10 * 1024 * 1024;
const DOWNSAMPLE_THRESHOLD_SECS: f64 = 25.0;

const TAPE_SAMPLE_RATE: u32 = 44_100;
const MAX_TAPE_SLOTS: usize = 12;
const MAX_TAPE_SPEED: f64 = 4.5;
const MOD_AUDIO_RANGE_F32: f32 = 48.0;
const FADE_OUT_SAMPLES: usize = 352; // ~8 ms at 44.1 kHz
const EDGE_RAMP_SAMPLES: usize = 128; // ~2.9 ms at 44.1 kHz

struct AudioPcmCache {
    map: FxHashMap<String, (Arc<Vec<i16>>, u32)>,
    order: VecDeque<String>,
    in_flight: Vec<String>,
    total_bytes: usize,
}

impl Default for AudioPcmCache {
    fn default() -> Self {
        Self {
            map: FxHashMap::default(),
            order: VecDeque::new(),
            in_flight: Vec::new(),
            total_bytes: 0,
        }
    }
}

struct DecodeAudioJob {
    key: String,
    bytes: Vec<u8>,
}

static AUDIO_CACHE: OnceLock<Mutex<AudioPcmCache>> = OnceLock::new();
static AUDIO_TX: OnceLock<mpsc::Sender<DecodeAudioJob>> = OnceLock::new();

fn audio_cache() -> &'static Mutex<AudioPcmCache> {
    AUDIO_CACHE.get_or_init(|| Mutex::new(AudioPcmCache::default()))
}

#[derive(Clone, Copy)]
struct TapeVoiceSlot {
    key: (i64, usize),
    last_sample: f32,
    at: Option<[f64; 3]>,
    last_dir: i8,
}

struct ScrubTapeMixer {
    slots: [Option<TapeVoiceSlot>; MAX_TAPE_SLOTS],
    streams: [Option<mod_api::AudioStreamRef>; MAX_TAPE_SLOTS],
    scratch: Vec<f32>,
    pcm_i16: Vec<i16>,
    frames_streamed: u64,
    last_active_voices: usize,
    last_rms: f32,
    last_direction: i8,
}

impl Default for ScrubTapeMixer {
    fn default() -> Self {
        Self {
            slots: [None; MAX_TAPE_SLOTS],
            streams: std::array::from_fn(|_| None),
            scratch: Vec::with_capacity(2048),
            pcm_i16: Vec::with_capacity(2048),
            frames_streamed: 0,
            last_active_voices: 0,
            last_rms: 0.0,
            last_direction: 0,
        }
    }
}

thread_local! {
    static TAPE_MIXER: RefCell<ScrubTapeMixer> = RefCell::new(ScrubTapeMixer::default());
}

fn decode_ogg_bytes_forward(bytes: Vec<u8>) -> Option<(Vec<i16>, u32)> {
    use symphonia::core::{
        audio::SampleBuffer, codecs::DecoderOptions, formats::FormatOptions, io::MediaSourceStream,
        meta::MetadataOptions, probe::Hint,
    };
    let cursor = Cursor::new(bytes);
    let stream = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("ogg");
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?;
    let mut format = probed.format;
    let track = format.default_track()?;
    let id = track.id;
    let mut rate = track.codec_params.sample_rate?;
    if rate == 0 {
        return None;
    }
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .ok()?;
    let max_raw_samples = (MAX_SINGLE_CLIP_BYTES / 2).saturating_mul(2);
    let mut mono_samples = Vec::new();
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != id {
            continue;
        }
        let Ok(buffer) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *buffer.spec();
        let frame_channels = spec.channels.count().max(1);
        let mut decoded = SampleBuffer::<f32>::new(buffer.capacity() as u64, spec);
        decoded.copy_interleaved_ref(buffer);
        let raw_samples = decoded.samples();
        if frame_channels == 1 {
            mono_samples.extend_from_slice(raw_samples);
        } else {
            for frame in raw_samples.chunks(frame_channels) {
                let sum: f32 = frame.iter().sum();
                mono_samples.push(sum / frame_channels as f32);
            }
        }
        if mono_samples.len() >= max_raw_samples {
            break;
        }
    }
    if mono_samples.is_empty() {
        return None;
    }
    let threshold = (DOWNSAMPLE_THRESHOLD_SECS * f64::from(rate)) as usize;
    if mono_samples.len() > threshold && rate >= 32_000 {
        let half = mono_samples.len() / 2;
        let mut decimated = Vec::with_capacity(half);
        for pair in mono_samples.chunks_exact(2) {
            decimated.push(0.5 * (pair[0] + pair[1]));
        }
        mono_samples = decimated;
        rate /= 2;
    }
    let max_samples = MAX_SINGLE_CLIP_BYTES / 2;
    if mono_samples.len() > max_samples {
        mono_samples.truncate(max_samples);
    }
    let pcm_i16: Vec<i16> = mono_samples
        .into_iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect();
    Some((pcm_i16, rate))
}

fn audio_worker_tx() -> &'static mpsc::Sender<DecodeAudioJob> {
    AUDIO_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DecodeAudioJob>();
        let _ = std::thread::Builder::new()
            .name("rreturn-tape-audio".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let decoded = decode_ogg_bytes_forward(job.bytes);
                    if let Ok(mut cache) = audio_cache().lock() {
                        cache.in_flight.retain(|k| k != &job.key);
                        if let Some((samples, rate)) = decoded {
                            let new_bytes = samples.len().saturating_mul(2);
                            if let Some((old_samples, _)) = cache.map.remove(&job.key) {
                                cache.total_bytes = cache
                                    .total_bytes
                                    .saturating_sub(old_samples.len().saturating_mul(2));
                            } else {
                                cache.order.push_back(job.key.clone());
                            }
                            cache.total_bytes = cache.total_bytes.saturating_add(new_bytes);
                            cache.map.insert(job.key, (Arc::new(samples), rate));
                            while cache.order.len() > MAX_AUDIO_CACHE_ENTRIES
                                || cache.total_bytes > MAX_AUDIO_CACHE_BYTES
                            {
                                if let Some(oldest) = cache.order.pop_front() {
                                    if let Some((evicted, _)) = cache.map.remove(&oldest) {
                                        cache.total_bytes = cache
                                            .total_bytes
                                            .saturating_sub(evicted.len().saturating_mul(2));
                                    }
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                }
            });
        tx
    })
}

pub fn scrub_audio_cache_bytes() -> usize {
    audio_cache().lock().map(|c| c.total_bytes).unwrap_or(0)
}

fn prewarm_audio_cache_key(game: &Game<'_>, cache_key: &str, namespace: &str, sound_path: &str) {
    let needs_decode = audio_cache()
        .lock()
        .map(|mut c| {
            if c.map.contains_key(cache_key) || c.in_flight.iter().any(|k| k == cache_key) {
                false
            } else {
                c.in_flight.push(cache_key.to_owned());
                true
            }
        })
        .unwrap_or(false);
    if !needs_decode {
        return;
    }
    let asset_path = format!("assets/{namespace}/{sound_path}");
    if let Ok(bytes) = game.pack.source.read(&asset_path) {
        let _ = audio_worker_tx().send(DecodeAudioJob {
            key: cache_key.to_owned(),
            bytes,
        });
    } else if let Ok(mut c) = audio_cache().lock() {
        c.in_flight.retain(|k| k != cache_key);
    }
}

fn prewarm_by_cache_key(game: &Game<'_>, cache_key: &str) {
    if let Some((ns, path)) = cache_key.split_once(':') {
        prewarm_audio_cache_key(game, cache_key, ns, path);
    }
}

pub fn resolve_and_prewarm_sound(
    game: &Game<'_>,
    identifier: &str,
    seed: u64,
) -> Option<(String, f32, f32, i32)> {
    let norm = if identifier.contains(':') {
        identifier.to_owned()
    } else {
        format!("minecraft:{identifier}")
    };
    if norm.starts_with("minecraft:music.") {
        return None;
    }
    let mut rng = LegacyRandom::new(seed as i64);
    let sound_def = game.audio.engine.registry.sound(&norm, &mut rng)?;
    if sound_def.event
        || sound_def.location == "minecraft:empty"
        || sound_def.location == "minecraft:intentionally_empty"
    {
        return None;
    }
    let def_vol = sound_def.volume.sample(&mut rng).clamp(0.0, 4.0);
    let def_pitch = sound_def.pitch.sample(&mut rng).clamp(0.5, 2.0);
    let atten_dist = sound_def.attenuation_distance.max(1);
    let (namespace, sound_path) = sound_def.path();
    let cache_key = format!("{namespace}:{sound_path}");
    prewarm_audio_cache_key(game, &cache_key, namespace, &sound_path);
    Some((cache_key, def_vol, def_pitch, atten_dist))
}

fn push_tape_slot_pcm(
    game: &Game<'_>,
    stream_slot: &mut Option<mod_api::AudioStreamRef>,
    samples_f32: &[f32],
    pcm_i16: &mut Vec<i16>,
    at: Option<[f64; 3]>,
) {
    if samples_f32.is_empty() {
        return;
    }
    pcm_i16.clear();
    pcm_i16.reserve(samples_f32.len());
    for &s in samples_f32 {
        pcm_i16.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
    let placement = match at {
        Some(position) => mod_api::StreamPlacement::At {
            position,
            range: MOD_AUDIO_RANGE_F32,
        },
        None => mod_api::StreamPlacement::Flat,
    };
    let reuse = stream_slot
        .as_ref()
        .is_some_and(|s| s.state() != mod_api::AudioStreamState::Stopped);
    if !reuse {
        let spec = mod_api::StreamSpec::new(
            TAPE_SAMPLE_RATE,
            1,
            mod_api::SoundSource::Master,
        )
        .with_placement(placement)
        .with_prebuffer_ms(1);
        match game.audio.open_mod_audio_stream("rreturn", &spec, at) {
            Ok(stream) => *stream_slot = Some(stream),
            Err(_) => {
                *stream_slot = None;
                return;
            }
        }
    }
    if let Some(stream) = stream_slot.as_ref() {
        let _ = stream.set_placement(placement);
        let _ = stream.push(pcm_i16);
    }
}

fn push_slot_fade_out(
    game: &Game<'_>,
    stream_slot: &mut Option<mod_api::AudioStreamRef>,
    slot: TapeVoiceSlot,
    scratch: &mut Vec<f32>,
    pcm_i16: &mut Vec<i16>,
) {
    if slot.last_sample.abs() <= 1e-4 {
        return;
    }
    if stream_slot
        .as_ref()
        .is_none_or(|s| s.state() == mod_api::AudioStreamState::Stopped)
    {
        return;
    }
    scratch.clear();
    scratch.reserve(FADE_OUT_SAMPLES);
    let inv = 1.0 / FADE_OUT_SAMPLES as f32;
    for i in 0..FADE_OUT_SAMPLES {
        let t = 1.0 - (i as f32 + 1.0) * inv;
        scratch.push(slot.last_sample * t);
    }
    push_tape_slot_pcm(game, stream_slot, scratch, pcm_i16, slot.at);
}

fn fade_out_all_slots(game: Option<&Game<'_>>, mixer: &mut ScrubTapeMixer) {
    for idx in 0..MAX_TAPE_SLOTS {
        if let Some(slot) = mixer.slots[idx].take()
            && let Some(g) = game
        {
            push_slot_fade_out(
                g,
                &mut mixer.streams[idx],
                slot,
                &mut mixer.scratch,
                &mut mixer.pcm_i16,
            );
        }
    }
    mixer.last_active_voices = 0;
    mixer.last_rms = 0.0;
    mixer.last_direction = 0;
}

pub fn reset_scrub_audio_tape(game: Option<&Game<'_>>, reset_counter: bool) {
    TAPE_MIXER.with(|cell| {
        let mut mixer = cell.borrow_mut();
        fade_out_all_slots(game, &mut mixer);
        if reset_counter {
            for stream in &mut mixer.streams {
                if let Some(s) = stream.take() {
                    s.stop();
                }
            }
            mixer.frames_streamed = 0;
        }
    });
}

pub fn scrub_audio_tape_telemetry() -> (u64, usize, f32, i8) {
    TAPE_MIXER.with(|cell| {
        let m = cell.borrow();
        (
            m.frames_streamed,
            m.last_active_voices,
            m.last_rms,
            m.last_direction,
        )
    })
}

fn soft_clip_sample(x: f32) -> f32 {
    let ax = x.abs();
    if ax <= 0.85 {
        x
    } else {
        let excess = (ax - 0.85) / 0.15;
        (0.85 + 0.15 * excess.tanh()).copysign(x)
    }
}

struct ActiveTapeCandidate {
    key: (i64, usize),
    start_tick: f64,
    samples: Arc<Vec<i16>>,
    src_rate: u32,
    pitch: f32,
    gain: f32,
    at: Option<[f64; 3]>,
}

pub fn stream_scrub_audio_frame(
    game: &Game<'_>,
    prev_time: f64,
    curr_time: f64,
    dt_sec: f64,
) {
    let master = game.audio.master.clamp(0.0, 1.0);
    if !scrub_reverse_audio_enabled() || master <= 0.001 {
        TAPE_MIXER.with(|cell| {
            let mut mixer = cell.borrow_mut();
            fade_out_all_slots(Some(game), &mut mixer);
        });
        return;
    }

    let delta_ticks = curr_time - prev_time;
    if delta_ticks.abs() < 1e-4 {
        TAPE_MIXER.with(|cell| {
            let mut mixer = cell.borrow_mut();
            fade_out_all_slots(Some(game), &mut mixer);
        });
        return;
    }

    let dir: i8 = if delta_ticks < 0.0 { -1 } else { 1 };
    let frame_dur = if dt_sec > 1e-4 {
        dt_sec.clamp(0.005, 0.06)
    } else {
        (delta_ticks.abs() / 20.0).clamp(0.016, 0.045)
    };
    let max_ticks = MAX_TAPE_SPEED * 20.0 * frame_dur;
    let (sample_t0, sample_t1, speed_atten) = if delta_ticks.abs() > max_ticks {
        let signed = max_ticks.copysign(delta_ticks);
        (curr_time - signed, curr_time, 0.72f32)
    } else {
        (prev_time, curr_time, 1.0f32)
    };
    let win_min = sample_t0.min(sample_t1);
    let win_max = sample_t0.max(sample_t1);
    let out_frames = (frame_dur * f64::from(TAPE_SAMPLE_RATE))
        .round()
        .clamp(128.0, 2646.0) as usize;

    let listener = game
        .player
        .as_ref()
        .map(|p| {
            [
                p.position.x,
                p.position.y + f64::from(game.view.eye_height),
                p.position.z,
            ]
        })
        .unwrap_or(game.audio.listener);

    let mut raw_records: Vec<((i64, usize), SoundRecord)> = Vec::new();
    with_scrub_ring(|ring| {
        if ring.time_range().is_none() {
            return;
        }
        let lookback_start = (win_min.floor() as i64).saturating_sub(ring.max_sound_lookback_ticks);
        let max_frame_tick = win_max.ceil() as i64;
        ring.collect_sound_records_in_range(lookback_start, max_frame_tick, &mut raw_records);
    });

    let mut missing_keys: Vec<String> = Vec::new();
    let mut candidates: Vec<ActiveTapeCandidate> = Vec::new();
    if !raw_records.is_empty()
        && let Ok(cache) = audio_cache().lock()
    {
        for (key, rec) in raw_records {
            let Some(sound_key) = rec.sound_key.as_deref() else {
                continue;
            };
            let Some((samples, src_rate)) = cache.map.get(sound_key) else {
                if !missing_keys.iter().any(|k| k == sound_key) {
                    missing_keys.push(sound_key.to_owned());
                }
                continue;
            };
            if samples.len() < 2 || *src_rate == 0 {
                continue;
            }
            let pitch = rec.pitch.clamp(0.5, 2.0);
            let raw_dur_sec = samples.len() as f64 / (f64::from(*src_rate) * f64::from(pitch));
            let eff_dur_sec = if rec.looping {
                raw_dur_sec.min(4.0)
            } else {
                raw_dur_sec
            };
            let dur_ticks = eff_dur_sec * 20.0;
            let start_tick = key.0 as f64;
            if start_tick >= win_max || start_tick + dur_ticks <= win_min {
                continue;
            }
            let (at, dist_corr) = if rec.relative {
                (None, 1.0f32)
            } else {
                let dx = rec.position[0] - listener[0];
                let dy = rec.position[1] - listener[1];
                let dz = rec.position[2] - listener[2];
                let dist = (dx * dx + dy * dy + dz * dz).sqrt() as f32;
                let vanilla_range =
                    (rec.volume.max(1.0) * rec.attenuation_distance.max(1) as f32).max(16.0);
                if dist >= vanilla_range {
                    continue;
                }
                let vanilla_gain = (1.0 - dist / vanilla_range).clamp(0.0, 1.0);
                let horizon_gain = (1.0 - dist / MOD_AUDIO_RANGE_F32).clamp(0.0, 1.0);
                if horizon_gain <= 0.02 {
                    continue;
                }
                let corr = (vanilla_gain / horizon_gain).clamp(0.0, 1.5);
                (Some(rec.position), corr)
            };
            let gain = (rec.volume.clamp(0.0, 4.0) * master * speed_atten * dist_corr).min(1.5);
            if gain <= 0.002 {
                continue;
            }
            candidates.push(ActiveTapeCandidate {
                key,
                start_tick,
                samples: Arc::clone(samples),
                src_rate: *src_rate,
                pitch,
                gain,
                at,
            });
        }
    }
    for k in missing_keys {
        prewarm_by_cache_key(game, &k);
    }

    if candidates.len() > MAX_TAPE_SLOTS {
        candidates.sort_by(|a, b| {
            b.gain
                .partial_cmp(&a.gain)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.truncate(MAX_TAPE_SLOTS);
    }

    TAPE_MIXER.with(|cell| {
        let mut mixer = cell.borrow_mut();

        // Fade out slots whose sound no longer overlaps the current timeline window.
        for slot_idx in 0..MAX_TAPE_SLOTS {
            if let Some(slot) = mixer.slots[slot_idx]
                && !candidates.iter().any(|c| c.key == slot.key)
            {
                mixer.slots[slot_idx] = None;
                let m = &mut *mixer;
                push_slot_fade_out(
                    game,
                    &mut m.streams[slot_idx],
                    slot,
                    &mut m.scratch,
                    &mut m.pcm_i16,
                );
            }
        }

        let mut active_count = 0usize;
        let mut energy_sum = 0.0f64;
        let mut total_samples = 0usize;

        for cand in candidates {
            let slot_idx = if let Some(idx) = mixer
                .slots
                .iter()
                .position(|s| s.is_some_and(|v| v.key == cand.key))
            {
                idx
            } else if let Some(idx) = mixer.slots.iter().position(|s| s.is_none()) {
                idx
            } else {
                continue;
            };

            let prev_slot = mixer.slots[slot_idx];
            let prev_last = prev_slot.map_or(0.0, |s| s.last_sample);
            let needs_ramp = prev_slot.is_none_or(|s| s.last_dir != dir);
            let ramp_len = if needs_ramp {
                EDGE_RAMP_SAMPLES.min(out_frames)
            } else {
                0
            };

            mixer.scratch.clear();
            mixer.scratch.reserve(out_frames);
            let inv_frames = 1.0 / out_frames as f64;
            let rate_pitch = f64::from(cand.src_rate) * f64::from(cand.pitch);
            let max_idx = (cand.samples.len() - 1) as f64;
            let t_span = sample_t1 - sample_t0;

            for i in 0..out_frames {
                let u = (i as f64 + 0.5) * inv_frames;
                let t_tick = sample_t0 + t_span * u;
                let rel_sec = (t_tick - cand.start_tick) / 20.0;
                let mut sample = if rel_sec >= 0.0 {
                    let idx_f = rel_sec * rate_pitch;
                    if idx_f >= 0.0 && idx_f < max_idx {
                        let i0 = idx_f as usize;
                        let frac = (idx_f - i0 as f64) as f32;
                        let s0 = f32::from(cand.samples[i0]) * (1.0 / 32767.0);
                        let s1 = f32::from(cand.samples[i0 + 1]) * (1.0 / 32767.0);
                        let raw = s0 * (1.0 - frac) + s1 * frac;
                        soft_clip_sample(raw * cand.gain)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                if i < ramp_len {
                    let blend = (i as f32 + 1.0) / ramp_len as f32;
                    sample = prev_last * (1.0 - blend) + sample * blend;
                }
                energy_sum += f64::from(sample) * f64::from(sample);
                mixer.scratch.push(sample);
            }

            let last_sample = mixer.scratch.last().copied().unwrap_or(0.0);
            let m = &mut *mixer;
            push_tape_slot_pcm(
                game,
                &mut m.streams[slot_idx],
                &m.scratch,
                &mut m.pcm_i16,
                cand.at,
            );
            mixer.slots[slot_idx] = Some(TapeVoiceSlot {
                key: cand.key,
                last_sample,
                at: cand.at,
                last_dir: dir,
            });
            active_count += 1;
            total_samples += out_frames;
        }

        if active_count > 0 {
            mixer.frames_streamed = mixer.frames_streamed.saturating_add(1);
        }
        mixer.last_active_voices = active_count;
        mixer.last_rms = if total_samples > 0 {
            (energy_sum / total_samples as f64).sqrt() as f32
        } else {
            0.0
        };
        mixer.last_direction = if active_count > 0 { dir } else { 0 };
    });
}

pub fn clear_reverse_audio_cache() {
    reset_scrub_audio_tape(None, true);
    if let Ok(mut c) = audio_cache().lock() {
        c.map.clear();
        c.order.clear();
        c.in_flight.clear();
        c.total_bytes = 0;
    }
}
