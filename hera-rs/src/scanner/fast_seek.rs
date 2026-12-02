use crate::bpm_engine::{
    analyze_bpm_consensus,
    v2_core::{
        hints::BpmHint, key_engine::detect_song_key, multiband_onset::trim_leading_trailing_silence,
    },
    ExternalBpmHint,
};
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FastWindowPlan {
    pub use_full_file: bool,
    pub win_a_start_sec: f64,
    pub win_a_dur_sec: f64,
    pub win_b_start_sec: f64,
    pub win_b_dur_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FastScanResult {
    pub bpm: f64,
    pub camelot_key: String,
    pub is_transition_candidate: bool,
    pub is_fake_320kbps: bool,
    pub bpm_window_a: f64,
    pub bpm_window_b: f64,
    pub entry_bpm: Option<f64>,
    pub exit_bpm: Option<f64>,
}

pub fn plan_fast_windows(total_duration_sec: f64) -> FastWindowPlan {
    if total_duration_sec <= 75.0 {
        return FastWindowPlan {
            use_full_file: true,
            win_a_start_sec: 0.0,
            win_a_dur_sec: total_duration_sec.max(0.0),
            win_b_start_sec: 0.0,
            win_b_dur_sec: 0.0,
        };
    }
    let start_a = (0.35 * total_duration_sec - 12.0).max(0.0);
    let start_b = (0.65 * total_duration_sec - 8.0).max(start_a + 24.0);
    FastWindowPlan {
        use_full_file: false,
        win_a_start_sec: start_a,
        win_a_dur_sec: 24.0,
        win_b_start_sec: start_b,
        win_b_dur_sec: 16.0,
    }
}

#[inline]
pub fn is_transition_candidate(bpm_a: f64, bpm_b: f64) -> bool {
    (bpm_a - bpm_b).abs() > 1.5
        && (bpm_a - bpm_b * 2.0).abs() > 2.0
        && (bpm_b - bpm_a * 2.0).abs() > 2.0
}

#[inline]
pub fn is_fake_320kbps(effective_bandwidth_hz: f32, claimed_bitrate_kbps: u32) -> bool {
    claimed_bitrate_kbps >= 320 && effective_bandwidth_hz < 16_200.0
}

#[inline]
fn round_bpm_2(bpm: f32) -> f64 {
    (f64::from(bpm) * 100.0).round() / 100.0
}

#[inline]
fn trim_or_full(slice: &[f32], sample_rate: u32) -> &[f32] {
    let (trimmed, _, _) = trim_leading_trailing_silence(slice, sample_rate);
    if trimmed.len() >= 2048 {
        trimmed
    } else {
        slice
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn window_rms(samples: &[f32]) -> f32 {
    let n = samples.len().max(1) as f64;
    let sum_sq: f64 = samples.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    (sum_sq / n).sqrt() as f32
}

pub fn analyze_fast_windows(
    samples_a: &[f32],
    samples_b: &[f32],
    sample_rate: u32,
    hint: Option<BpmHint>,
    effective_bandwidth_hz: f32,
    claimed_bitrate_kbps: u32,
) -> FastScanResult {
    let mut planner = FftPlanner::<f32>::new();
    let ext_hint = hint.map(|h| ExternalBpmHint {
        bpm: h.bpm as f32,
        genre: None,
        source: format!("{:?}", h.source),
    });
    let clean_a = trim_or_full(samples_a, sample_rate);
    let rep_a = analyze_bpm_consensus(clean_a, sample_rate, ext_hint.clone());
    let bpm_a = round_bpm_2(rep_a.bpm);

    let (bpm_b, final_bpm, key_samples) = if samples_b.is_empty() {
        (bpm_a, bpm_a, clean_a.to_vec())
    } else {
        let clean_b = trim_or_full(samples_b, sample_rate);
        let rep_b = analyze_bpm_consensus(clean_b, sample_rate, ext_hint);
        let bpm_b = round_bpm_2(rep_b.bpm);
        let mut merged = Vec::with_capacity(clean_a.len() + clean_b.len());
        merged.extend_from_slice(clean_a);
        merged.extend_from_slice(clean_b);
        let final_bpm = if is_transition_candidate(bpm_a, bpm_b) {
            bpm_a
        } else if rep_b.bpm_confidence > rep_a.bpm_confidence + 0.05 {
            bpm_b
        } else {
            bpm_a
        };
        (bpm_b, final_bpm, merged)
    };

    let key = detect_song_key(&key_samples, sample_rate, &mut planner);
    let is_trans = !samples_b.is_empty() && is_transition_candidate(bpm_a, bpm_b);
    FastScanResult {
        bpm: final_bpm,
        camelot_key: key.camelot,
        is_transition_candidate: is_trans,
        is_fake_320kbps: is_fake_320kbps(effective_bandwidth_hz, claimed_bitrate_kbps),
        bpm_window_a: bpm_a,
        bpm_window_b: bpm_b,
        entry_bpm: is_trans.then_some(bpm_a),
        exit_bpm: is_trans.then_some(bpm_b),
    }
}

pub fn estimate_effective_bandwidth_hz(
    samples: &[f32],
    sample_rate: u32,
    planner: &mut FftPlanner<f32>,
) -> f32 {
    if samples.len() < 2048 || sample_rate == 0 {
        return (sample_rate as f32) * 0.5;
    }
    const N: usize = 2048;
    let fft = planner.plan_fft_forward(N);
    let (mut mag_acc, mut windows) = ([0.0_f64; N / 2], 0_usize);
    let mut buf = vec![rustfft::num_complex::Complex::new(0.0_f32, 0.0); N];
    for chunk in samples.chunks_exact(N).take(32) {
        for (i, &s) in chunk.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i as f32) / (N as f32)).cos();
            buf[i] = rustfft::num_complex::Complex::new(s * w, 0.0);
        }
        fft.process(&mut buf);
        buf.iter()
            .take(N / 2)
            .enumerate()
            .for_each(|(k, c)| mag_acc[k] += (c.re * c.re + c.im * c.im) as f64);
        windows += 1;
    }
    if windows == 0 {
        return (sample_rate as f32) * 0.5;
    }
    let threshold = mag_acc.iter().copied().fold(0.0_f64, f64::max).max(1e-12) * 1e-5;
    let max_bin = mag_acc.iter().rposition(|&m| m >= threshold).unwrap_or(0);
    (max_bin as f32) * (sample_rate as f32) / (N as f32)
}

#[cfg(not(target_arch = "wasm32"))]
fn slice_decoded_windows(
    dec: crate::bpm_engine::v2_core::audio_ingest::DecodedAudio,
) -> (Vec<f32>, Vec<f32>, u32) {
    let sr = dec.sample_rate.max(1);
    let pcm = trim_or_full(&dec.samples, sr);
    let plan = plan_fast_windows((pcm.len() as f64) / (sr as f64));
    if plan.use_full_file {
        return (pcm.to_vec(), Vec::new(), sr);
    }
    let idx = |sec: f64| ((sec * sr as f64) as usize).min(pcm.len());
    let (a0, b0) = (idx(plan.win_a_start_sec), idx(plan.win_b_start_sec));
    let (a1, b1) = (
        (a0 + idx(plan.win_a_dur_sec)).min(pcm.len()),
        (b0 + idx(plan.win_b_dur_sec)).min(pcm.len()),
    );
    (pcm[a0..a1].to_vec(), pcm[b0..b1].to_vec(), sr)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_fast_scan_on_file(
    path: &std::path::Path,
    hint: Option<crate::bpm_engine::v2_core::hints::BpmHint>,
    claimed_bitrate_kbps: u32,
    limiter: Option<&crate::bpm_engine::v2_core::audio_ingest::ProcessLimiter>,
) -> Result<FastScanResult, crate::bpm_engine::v2_core::types::EngineError> {
    use crate::bpm_engine::v2_core::audio_ingest::load_audio_mono_native_sr;
    use crate::bpm_engine::v2_core::ffmpeg_hash::run_ffmpeg_f32le_pipe_bounded;

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let use_ffmpeg = matches!(ext.as_str(), "webm" | "mkv" | "weba" | "flv");

    let (samples_a, samples_b, sample_rate) = if !use_ffmpeg {
        if let Ok(wins) = try_symphonia_fast_windows(path) {
            wins
        } else {
            slice_decoded_windows(load_audio_mono_native_sr(path, limiter)?)
        }
    } else {
        let permit = limiter.map(|l| l.acquire());
        let a = run_ffmpeg_f32le_pipe_bounded(path, Some((58.0, 24.0)), 15).unwrap_or_default();
        let b = run_ffmpeg_f32le_pipe_bounded(path, Some((122.0, 16.0)), 15).unwrap_or_default();
        if a.len() >= 44_100 * 10 && window_rms(&a) >= 0.005 {
            (a, b, 44_100)
        } else {
            drop(permit);
            slice_decoded_windows(load_audio_mono_native_sr(path, limiter)?)
        }
    };

    let mut planner = FftPlanner::<f32>::new();
    let bw = estimate_effective_bandwidth_hz(&samples_a, sample_rate, &mut planner);
    Ok(analyze_fast_windows(
        &samples_a,
        &samples_b,
        sample_rate,
        hint,
        bw,
        claimed_bitrate_kbps,
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn try_symphonia_fast_windows(path: &std::path::Path) -> Result<(Vec<f32>, Vec<f32>, u32), ()> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymphError;
    use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    use symphonia::core::units::Time;

    let file = std::fs::File::open(path).map_err(|_| ())?;
    let mut hint = Hint::new();
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| hint.with_extension(ext));
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| ())?;
    let track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .or_else(|| probed.format.default_track())
        .ok_or(())?;
    let (track_id, time_base) = (track.id, track.codec_params.time_base);
    let mut sr = track.codec_params.sample_rate.unwrap_or(44_100);
    let total_dur = track
        .codec_params
        .n_frames
        .map_or(0.0, |n| n as f64 / sr.max(1) as f64);
    if total_dur <= 75.0 {
        return Err(());
    }
    let plan = plan_fast_windows(total_dur);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| ())?;

    let mut read_win = |start_sec: f64, dur_sec: f64| -> Result<Vec<f32>, ()> {
        let target = SeekTo::Time {
            time: Time::from(start_sec),
            track_id: Some(track_id),
        };
        let seeked = probed
            .format
            .seek(SeekMode::Coarse, target)
            .map_err(|_| ())?;
        if let Some(tb) = time_base {
            let to_s = |ts| {
                let t = tb.calc_time(ts);
                t.seconds as f64 + t.frac
            };
            if (to_s(seeked.actual_ts) - to_s(seeked.required_ts)).abs() > 8.0 {
                return Err(());
            }
        }
        decoder.reset();
        let (mut max_s, mut decode_errs) = ((dur_sec * sr as f64) as usize, 0_u32);
        let mut out = Vec::with_capacity(max_s);
        while out.len() < max_s {
            let Ok(pkt) = probed.format.next_packet() else {
                break;
            };
            if pkt.track_id() != track_id {
                continue;
            }
            match decoder.decode(&pkt) {
                Ok(abuf) => {
                    decode_errs = 0;
                    let spec = *abuf.spec();
                    if spec.rate > 0 && spec.rate != sr {
                        (sr, max_s) = (spec.rate, (dur_sec * spec.rate as f64) as usize);
                    }
                    let ch = spec.channels.count().max(1);
                    let mut sb = SampleBuffer::<f32>::new(abuf.capacity() as u64, spec);
                    sb.copy_interleaved_ref(abuf);
                    out.extend(
                        sb.samples()
                            .chunks_exact(ch)
                            .take(max_s.saturating_sub(out.len()))
                            .map(|f| f.iter().sum::<f32>() / ch as f32),
                    );
                }
                Err(SymphError::DecodeError(_)) if decode_errs < 64 => decode_errs += 1,
                Err(_) => break,
            }
        }
        if out.len() < (dur_sec * 0.75 * sr as f64) as usize || window_rms(&out) < 0.005 {
            return Err(());
        }
        Ok(out)
    };
    Ok((
        read_win(plan.win_a_start_sec, plan.win_a_dur_sec)?,
        read_win(plan.win_b_start_sec, plan.win_b_dur_sec)?,
        sr,
    ))
}

#[cfg(test)]
#[path = "fast_seek_tests.rs"]
mod tests;
