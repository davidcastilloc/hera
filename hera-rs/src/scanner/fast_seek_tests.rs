//! Unit tests for `scanner::fast_seek`.

use super::*;

#[test]
fn test_fast_window_plan_and_forensic_flags() {
    let short = plan_fast_windows(60.0);
    assert!(short.use_full_file);

    let long = plan_fast_windows(200.0);
    assert!(!long.use_full_file);
    assert!((long.win_a_start_sec - 58.0).abs() < 1e-6);
    assert!((long.win_a_dur_sec - 24.0).abs() < 1e-6);
    assert!((long.win_b_start_sec - 122.0).abs() < 1e-6);
    assert!((long.win_b_dur_sec - 16.0).abs() < 1e-6);

    assert!(is_transition_candidate(100.0, 126.0));
    assert!(!is_transition_candidate(126.0, 126.5));
    assert!(!is_transition_candidate(85.0, 170.0));

    assert!(is_fake_320kbps(15_800.0, 320));
    assert!(!is_fake_320kbps(19_500.0, 320));
}

#[test]
fn test_fast_windows_populates_entry_and_exit_bpm_on_transition() {
    let sr = 22_050_u32;
    let len = (sr as usize) * 16;
    let make_kicks = |bpm: f64| -> Vec<f32> {
        let beat = 60.0 / bpm;
        (0..len)
            .map(|i| {
                let p = ((i as f64) / (sr as f64)).rem_euclid(beat);
                if p < 0.08 {
                    (0.75 * (-p * 40.0).exp() * (2.0 * std::f64::consts::PI * 60.0 * p).sin())
                        as f32
                } else {
                    0.0
                }
            })
            .collect()
    };
    let res = analyze_fast_windows(&make_kicks(96.0), &make_kicks(128.0), sr, None, 20e3, 320);
    assert!(res.is_transition_candidate);
    assert!(res.entry_bpm.is_some_and(|v| (v - 96.0).abs() <= 2.0));
    assert!(res.exit_bpm.is_some_and(|v| (v - 128.0).abs() <= 2.0));
}

#[test]
fn test_fast_seek_and_full_pass_agree_on_5_layer_bpm_with_leading_silence() {
    use crate::scanner::full_pass::run_full_pass_from_pcm;

    let sr = 22_050_u32;
    let bpm = 125.0_f64;
    let beat = 60.0 / bpm;
    let lead_silence = vec![0.0_f32; (sr as usize) * 4];
    let body_len = (sr as usize) * 40;
    let mut body = Vec::with_capacity(body_len);
    for i in 0..body_len {
        let t = (i as f64) / (sr as f64);
        let beat_idx = (t / beat).floor() as usize;
        let p = t.rem_euclid(beat);
        // Half-time deep sub every 2 beats + crisp quarter-note Afro kick & percussion
        let sub = if beat_idx.is_multiple_of(2) && p < 0.12 {
            0.70 * (-p * 24.0).exp() * (2.0 * std::f64::consts::PI * 52.0 * p).sin()
        } else {
            0.0
        };
        let kick = if p < 0.06 {
            0.55 * (-p * 55.0).exp() * (2.0 * std::f64::consts::PI * 95.0 * p).sin()
        } else {
            0.0
        };
        let half_p = (t + beat * 0.5).rem_euclid(beat);
        let hat = if half_p < 0.02 {
            0.18 * (-half_p * 120.0).exp() * (2.0 * std::f64::consts::PI * 5_500.0 * half_p).sin()
        } else {
            0.0
        };
        body.push((sub + kick + hat) as f32);
    }

    let mut full_with_silence = lead_silence;
    full_with_silence.extend_from_slice(&body);

    let full_res = run_full_pass_from_pcm(&full_with_silence, sr, None);
    let win_a = &body[..(sr as usize) * 20];
    // Window B starts at an off-beat fractional offset (phase discontinuity if spliced naively)
    let off_b = ((sr as f64) * 21.37) as usize;
    let win_b = &body[off_b..off_b + (sr as usize) * 16];
    let fast_res = analyze_fast_windows(win_a, win_b, sr, None, 20e3, 320);

    assert!(
        (full_res.bpm - bpm).abs() <= 1.0,
        "full_pass must lock onto 125 BPM Afro groove even with 4s leading silence, got {:.2}",
        full_res.bpm
    );
    assert!(
        (fast_res.bpm - bpm).abs() <= 1.0,
        "fast_seek must lock onto 125 BPM without phase-splice corruption, got {:.2}",
        fast_res.bpm
    );
    assert!(
        (full_res.bpm - fast_res.bpm).abs() <= 1.0,
        "Level 1 ({:.2}) and Level 2 ({:.2}) BPM must stay aligned",
        fast_res.bpm,
        full_res.bpm
    );
    assert!(
        full_res.first_beat_seconds >= 3.5,
        "first_beat_seconds must account for 4s trimmed leading silence, got {:.2}",
        full_res.first_beat_seconds
    );
    assert!(!fast_res.is_transition_candidate);
    assert!(!full_res.is_transition_candidate);
}
