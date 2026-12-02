use crate::bpm_engine::{
    analyze_bpm_consensus, analyze_bpm_consensus_with_grid,
    v2_core::{
        hints::BpmHint, key_engine::detect_song_key, multiband_onset::trim_leading_trailing_silence,
    },
    ExternalBpmHint,
};
use crate::cue_engine::{merge_and_place_8_hot_cues, CueCandidate, CueOrigin};
use crate::forensics_glitch::{scan_pcm_for_cd_skips, GlitchScanReport};
use crate::scanner::audio_metrics::{
    build_rgb_waveform_blob, compute_loudness_and_lead_in, quantize_embedding_64d,
    AudioLoudnessMetrics,
};
use crate::scanner::fast_seek::is_transition_candidate;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullHotCue {
    pub num: u8,
    pub name: String,
    pub seconds: f64,
    #[serde(default = "default_cue_role")]
    pub role: String,
    #[serde(default = "default_cue_origin")]
    pub origin: CueOrigin,
}

fn default_cue_role() -> String {
    "Structural".to_string()
}

fn default_cue_origin() -> CueOrigin {
    CueOrigin::HeraAuto
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullPassResult {
    pub bpm: f64,
    pub camelot_key: String,
    pub first_beat_seconds: f64,
    pub hot_cues: Vec<FullHotCue>,
    pub waveform_peaks_blob: Vec<u8>,
    pub entry_bpm: Option<f64>,
    pub exit_bpm: Option<f64>,
    pub is_transition_candidate: bool,
    pub has_intro_vocals: bool,
    pub has_outro_vocals: bool,
    pub embedding_64d_q8: Vec<i8>,
    pub rgb_waveform_blob: Vec<u8>,
    pub loudness: AudioLoudnessMetrics,
    pub glitch_report: GlitchScanReport,
}

pub fn build_waveform_peaks_blob(samples: &[f32], bins: usize) -> Vec<u8> {
    if samples.is_empty() || bins == 0 {
        return vec![0; bins * 2];
    }
    let mut out = Vec::with_capacity(bins * 2);
    let step = (samples.len() as f64) / (bins as f64);
    for b in 0..bins {
        let start = (b as f64 * step) as usize;
        let end = (((b + 1) as f64 * step) as usize)
            .min(samples.len())
            .max(start + 1);
        let mut min_v = 1.0_f32;
        let mut max_v = -1.0_f32;
        for &s in &samples[start..end] {
            if s < min_v {
                min_v = s;
            }
            if s > max_v {
                max_v = s;
            }
        }
        let min_q = (min_v.clamp(-1.0, 1.0) * 127.0).round() as i8;
        let max_q = (max_v.clamp(-1.0, 1.0) * 127.0).round() as i8;
        out.push(min_q as u8);
        out.push(max_q as u8);
    }
    out
}

#[inline]
fn round_bpm_2(bpm: f32) -> f64 {
    (f64::from(bpm) * 100.0).round() / 100.0
}

#[inline]
fn to_external_bpm_hint(hint: Option<BpmHint>) -> Option<ExternalBpmHint> {
    hint.map(|h| ExternalBpmHint {
        bpm: h.bpm as f32,
        genre: None,
        source: format!("{:?}", h.source),
    })
}

pub fn run_full_pass_from_pcm(
    samples: &[f32],
    sample_rate: u32,
    hint: Option<BpmHint>,
) -> FullPassResult {
    run_full_pass_from_pcm_with_manual_cues(samples, sample_rate, hint, &[])
}

pub fn run_full_pass_from_pcm_with_manual_cues(
    samples: &[f32],
    sample_rate: u32,
    hint: Option<BpmHint>,
    manual_cues: &[CueCandidate],
) -> FullPassResult {
    let mut planner = FftPlanner::<f32>::new();
    let (trimmed, lead_sec, _trail_sec) = trim_leading_trailing_silence(samples, sample_rate);
    let (analysis_pcm, analysis_lead) = if trimmed.len() >= 2048 {
        (trimmed, lead_sec)
    } else {
        (samples, 0.0)
    };
    let ext_hint = to_external_bpm_hint(hint);
    let (bpm_report, raw_first_beat) =
        analyze_bpm_consensus_with_grid(analysis_pcm, sample_rate, analysis_lead, ext_hint.clone());
    let final_bpm = round_bpm_2(bpm_report.bpm);
    let key_res = detect_song_key(analysis_pcm, sample_rate, &mut planner);

    let dur_sec = (samples.len() as f64) / (sample_rate.max(8_000) as f64);
    let first_beat = raw_first_beat.clamp(0.0, dur_sec.max(0.0));
    let loudness = compute_loudness_and_lead_in(samples, sample_rate);
    let rgb_waveform_blob = build_rgb_waveform_blob(samples, sample_rate, 256);
    let glitch_report = scan_pcm_for_cd_skips(samples, sample_rate, 0);

    let min_quarter = (sample_rate.max(8_000) as usize) * 12;
    let may_be_transition = bpm_report.is_variable_bpm
        || is_transition_candidate(
            f64::from(bpm_report.entry_bpm),
            f64::from(bpm_report.exit_bpm),
        );
    let (entry_bpm, exit_bpm, is_trans) =
        if dur_sec >= 75.0 && may_be_transition && analysis_pcm.len() / 4 >= min_quarter {
            let q = analysis_pcm.len() / 4;
            let bpm_in = round_bpm_2(
                analyze_bpm_consensus(&analysis_pcm[..q], sample_rate, ext_hint.clone()).bpm,
            );
            let bpm_out = round_bpm_2(
                analyze_bpm_consensus(
                    &analysis_pcm[analysis_pcm.len() - q..],
                    sample_rate,
                    ext_hint,
                )
                .bpm,
            );
            if is_transition_candidate(bpm_in, bpm_out) {
                (Some(bpm_in), Some(bpm_out), true)
            } else {
                (None, None, false)
            }
        } else {
            (None, None, false)
        };

    let structure = crate::structure::analyze_structure_and_style(
        samples,
        sample_rate,
        Some(dur_sec as f32),
        Some(final_bpm as f32),
    );
    let base_4_cues: Vec<CueCandidate> = structure
        .hot_cues
        .into_iter()
        .take(4)
        .map(|c| CueCandidate {
            num: c.num,
            name: c.name,
            seconds: c.seconds as f64,
            role: c.role,
            origin: CueOrigin::HeraAuto,
        })
        .collect();

    let merged_cues = merge_and_place_8_hot_cues(
        samples,
        sample_rate,
        final_bpm,
        first_beat,
        loudness.first_audible_sec,
        &base_4_cues,
        manual_cues,
        None,
    );
    let hot_cues = merged_cues
        .into_iter()
        .map(|c| FullHotCue {
            num: c.num,
            name: c.name,
            seconds: c.seconds,
            role: c.role,
            origin: c.origin,
        })
        .collect();

    FullPassResult {
        bpm: final_bpm,
        camelot_key: key_res.camelot,
        first_beat_seconds: first_beat,
        hot_cues,
        waveform_peaks_blob: build_waveform_peaks_blob(samples, 256),
        entry_bpm,
        exit_bpm,
        is_transition_candidate: is_trans,
        has_intro_vocals: structure.has_intro_vocals,
        has_outro_vocals: structure.has_outro_vocals,
        embedding_64d_q8: quantize_embedding_64d(&structure.embedding_64d).to_vec(),
        rgb_waveform_blob,
        loudness,
        glitch_report,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_full_pass_on_file(
    path: &std::path::Path,
    hint: Option<BpmHint>,
    limiter: Option<&crate::bpm_engine::v2_core::audio_ingest::ProcessLimiter>,
) -> Result<FullPassResult, crate::bpm_engine::v2_core::types::EngineError> {
    run_full_pass_on_file_with_manual_cues(path, hint, &[], limiter)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_full_pass_on_file_with_manual_cues(
    path: &std::path::Path,
    hint: Option<BpmHint>,
    manual_cues: &[CueCandidate],
    limiter: Option<&crate::bpm_engine::v2_core::audio_ingest::ProcessLimiter>,
) -> Result<FullPassResult, crate::bpm_engine::v2_core::types::EngineError> {
    let dec = crate::bpm_engine::v2_core::audio_ingest::load_audio_mono_native_sr(path, limiter)?;
    Ok(run_full_pass_from_pcm_with_manual_cues(
        &dec.samples,
        dec.sample_rate,
        hint,
        manual_cues,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_full_pass_single_decode_produces_4_cues_and_512b_peaks() {
        let sr = 44_100_u32;
        let samples = vec![0.25_f32; (sr as usize) * 10];
        let res = run_full_pass_from_pcm(&samples, sr, None);
        assert_eq!(res.hot_cues.len(), 4);
        assert_eq!(res.waveform_peaks_blob.len(), 512);
        assert!(res.bpm >= 70.0 && res.bpm <= 190.0);
        assert!(!res.camelot_key.is_empty());
    }

    #[test]
    fn test_full_pass_zero_io_harvest_flags_cd_skips_and_8_cues() {
        let sr = 22_050_u32;
        let n = (sr as usize) * 36;
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let t = (i as f32) / (sr as f32);
            samples.push(0.55 * (2.0 * std::f32::consts::PI * 220.0 * t).sin());
        }
        let drop_start = (sr as usize) * 10;
        let drop_len = ((sr as f32) * 0.080) as usize;
        samples[drop_start - 1] = 0.75;
        samples[drop_start..drop_start + drop_len].fill(0.0);
        samples[drop_start + drop_len] = -0.75;

        let stutter_len = ((sr as f32) * 0.060) as usize;
        let stutter_pos = stutter_len * 80;
        for k in 0..stutter_len {
            let v = 0.65 * ((k as f32 * 0.37).sin() + 0.5 * (k as f32 * 0.11).cos());
            samples[stutter_pos + k] = v;
            samples[stutter_pos + stutter_len + k] = v;
        }

        let res = run_full_pass_from_pcm(&samples, sr, None);
        assert!(res.glitch_report.has_audio_skips);
        assert!(res.glitch_report.micro_dropout_count >= 1);
        assert!(res.glitch_report.buffer_repeat_stutter_count >= 1);
        assert_eq!(res.rgb_waveform_blob.len(), 768);
        assert_eq!(res.embedding_64d_q8.len(), 64);
        assert_eq!(res.hot_cues.len(), 8);
    }
}
