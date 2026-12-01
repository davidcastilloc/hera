use hera_node_rs::bpm_engine::v2_core::hints::{parse_virtualdj_bpm_value, VirtualDjDbIndex};
use hera_node_rs::export::{generate_virtualdj_exports, ExportTrackItem};
use hera_node_rs::forensics::decode_audio_bytes;
use std::path::Path;

#[test]
fn vdj_index_rejects_fake_volume_1_scan_and_uses_beatgrid_bpm() {
    let xml = r#"<VirtualDJ_Database Version="2023">
  <Song FilePath="C:\Music\La Makina - Toda mi vida [126 BPM - 3A].mp3" FileSize="3810645">
    <Tags Author="La Makina" Title="Toda mi vida" Bpm="0.476190" Key="A#m" Flag="1" />
    <Scan Version="801" Bpm="0.476190" Volume="1.0" Key="A#m" Flag="2" />
    <Poi Name="1. INTRO BEAT" Pos="0.20" Num="1" Type="cue" />
  </Song>
  <Song FilePath="C:\Music\Dile - Don Omar [126 BPM - 9A].mp4" FileSize="7208576">
    <Tags Author="Dile" Title="Don Omar" Bpm="0.476190" Key="Em" Flag="1" />
    <Scan Version="801" Bpm="0.638277" AltBpm="0.478707" Volume="1.160801" Key="A" Flag="32768" />
    <Poi Pos="0.494875" Type="automix" Point="realStart" />
  </Song>
  <Song FilePath="C:\Music\Jerry Rivera - Desnudate Mujer [133 BPM - 10B].mp3" FileSize="6840427">
    <Tags Author="Jerry Rivera" Title="Desnudate Mujer" Bpm="0.451128" Key="D" Flag="1" />
    <Scan Version="801" Bpm="0.225564" AltBpm="0.913492" Volume="0.746502" Key="G" Flag="32768" />
    <Poi Pos="0.922902" Type="beatgrid" Bpm="98.510796" />
  </Song>
</VirtualDJ_Database>"#;

    let idx = VirtualDjDbIndex::from_xml_str(xml);

    assert_eq!(
        idx.lookup_bpm(Path::new(
            r"C:\Music\La Makina - Toda mi vida [126 BPM - 3A].mp3"
        )),
        None,
        "fake Volume=1.0 scan (without AltBpm/realStart/32768) must be rejected"
    );

    let dile = idx
        .lookup_bpm(Path::new(r"C:\Music\Dile - Don Omar [126 BPM - 9A].mp4"))
        .expect("real VDJ scan for Dile must be resolved");
    assert!((dile - 94.0).abs() < 0.05, "expected ~94.0 BPM, got {dile}");

    let salsa = idx
        .lookup_bpm(Path::new(
            r"C:\Music\Jerry Rivera - Desnudate Mujer [133 BPM - 10B].mp3",
        ))
        .expect("Desnudate Mujer beatgrid BPM must be resolved");
    assert!(
        (salsa - 98.51).abs() < 0.05,
        "expected ~98.51 BPM from beatgrid Poi (not 266 or 133), got {salsa}"
    );

    assert_eq!(
        parse_virtualdj_bpm_value("0.225564"),
        None,
        "266 BPM (0.225564 s/beat) must be rejected as out of DJ range"
    );
}

#[test]
fn virtualdj_export_writes_direct_bpm_in_beatgrid_and_seconds_per_beat_in_tags() {
    let item = ExportTrackItem {
        track_id: "trk-vdj-01".to_string(),
        artist: "DaviDJ".to_string(),
        title: "Noches en Medallo".to_string(),
        version: None,
        file_path: "Music/Noches en Medallo.wav".to_string(),
        bpm: 125.0,
        camelot: "11A".to_string(),
        duration_seconds: 210.0,
        bitrate_kbps: 1411,
        energy: 0.85,
        file_size_bytes: 32_000_000,
        is_video: false,
        is_own_production: true,
        hot_cues: Vec::new(),
    };

    let (_folder_xml, db_xml) = generate_virtualdj_exports("Test Crate", &[item]);
    assert!(
        db_xml.contains(r#"Type="beatgrid" Bpm="125.000000""#),
        "VDJ <Poi Type=\"beatgrid\"> expects direct BPM (125.000000), not seconds/beat. Got:\n{db_xml}"
    );
    assert!(
        db_xml.contains(r#"<Tags Author="DaviDJ" Title="Noches en Medallo" Bpm="0.480000""#),
        "VDJ <Tags Bpm> expects seconds/beat (0.480000 = 60/125). Got:\n{db_xml}"
    );
}

#[test]
fn decode_audio_bytes_tolerates_corrupt_leading_mp3_frame_after_id3() {
    // Build a valid minimal MPEG1 Layer3 128kbps 44.1kHz mono frame (417 bytes, silent payload)
    // preceded by an ID3v2.3 header and one intentionally corrupted MP3 frame header+payload.
    let mut bytes = Vec::new();
    // ID3v2.3 header with 16-byte dummy payload (synchsafe size = 16)
    bytes.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x10");
    bytes.extend_from_slice(&[0u8; 16]);

    // Corrupted MPEG1 Layer3 frame with invalid main_data / sideinfo that triggers DecodeError
    let mut bad_frame = vec![0xFFu8; 417];
    bad_frame[0] = 0xFF;
    bad_frame[1] = 0xFB; // MPEG1 Layer3, no CRC
    bad_frame[2] = 0x90; // 128 kbps, 44100 Hz, no padding
    bad_frame[3] = 0xC4; // mono
    bytes.extend_from_slice(&bad_frame);

    // 40 clean silent MPEG1 Layer3 frames (40 * 26.12 ms ~= 1.04 s)
    let mut good_frame = vec![0x00u8; 417];
    good_frame[0] = 0xFF;
    good_frame[1] = 0xFB;
    good_frame[2] = 0x90;
    good_frame[3] = 0xC4;
    for _ in 0..40 {
        bytes.extend_from_slice(&good_frame);
    }

    let decoded = decode_audio_bytes(&bytes, Some("mp3"), 10.0).expect(
        "decode_audio_bytes must skip corrupt leading MP3 frames instead of aborting at 0 samples",
    );
    assert!(
        decoded.mono.len() > 10_000,
        "expected > 10_000 decoded samples, got {}",
        decoded.mono.len()
    );
}

fn lcg_next(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (((*state >> 32) as u32 as f64) / (u32::MAX as f64)) * 2.0 - 1.0
}

#[test]
fn half_time_62_5_afro_house_resolves_to_125_not_62_5() {
    use hera_node_rs::bpm_engine::analyze_bpm_consensus;
    use hera_node_rs::bpm_engine::v2_core::{
        consensus_ai::analyze_bpm_consensus_v2, multiband_onset::extract_multiband_novelty,
    };
    use rustfft::FftPlanner;

    // Reproduces Bailalo Rocky (Afro Version, 125 BPM): strong 62.5 BPM sub-kick on alternate beats
    // + off-beat 808 bounce (so 125 BPM has v34=false, guiro<0.65) while true pulse is 125 BPM.
    let sr = 44_100_u32;
    let dur = 28.0_f64;
    let n = (dur * sr as f64) as usize;
    let beat_sec = 60.0 / 125.0;
    let two_beat = beat_sec * 2.0;
    let mut pcm = vec![0.0_f32; n];
    for (i, out) in pcm.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b2 = t.rem_euclid(two_beat);
        let b1 = t.rem_euclid(beat_sec);
        // Strong downbeat every 2 beats (62.5 BPM) + off-beat afro bass bounce at +0.5 beat
        let kick_strong = if b2 < 0.09 {
            0.78 * (-b2 * 32.0).exp() * (std::f64::consts::TAU * 55.0 * b2).sin()
        } else {
            0.0
        };
        let off_bass_p = (b1 - beat_sec * 0.5).rem_euclid(beat_sec);
        let off_bass = if off_bass_p < 0.08 {
            0.46 * (-off_bass_p * 36.0).exp() * (std::f64::consts::TAU * 68.0 * off_bass_p).sin()
        } else {
            0.0
        };
        let perc_mid = if b1 < 0.045 {
            0.42 * (-b1 * 60.0).exp() * (std::f64::consts::TAU * 1250.0 * b1).sin()
        } else {
            0.0
        };
        *out = (kick_strong + off_bass + perc_mid).clamp(-0.98, 0.98) as f32;
    }

    let mut planner = FftPlanner::<f32>::new();
    let nov = extract_multiband_novelty(&pcm, sr, 0.0, &mut planner);
    let v2 = analyze_bpm_consensus_v2(&nov, None);
    assert!(
        (v2.bpm - 125.0).abs() <= 0.8,
        "v2_core must unfold 62.5 BPM half-time Afro House to ~125.0 BPM, got {:.2} ({:?})",
        v2.bpm,
        v2.detected_style
    );

    let full = analyze_bpm_consensus(&pcm, sr, None);
    assert!(
        (full.bpm - 125.0).abs() <= 0.8,
        "analyze_bpm_consensus must keep ~125.0 BPM Afro House (not Salsa override to 88/62), got {:.2} ({})",
        full.bpm,
        full.detected_rhythm_family
    );
}

#[test]
fn reggaeton_95_with_broadband_shaker_beats_4_3x_126_alias() {
    use hera_node_rs::bpm_engine::v2_core::{
        consensus_ai::analyze_bpm_consensus_v2, multiband_onset::extract_multiband_novelty,
    };
    use rustfft::FftPlanner;

    // Reproduces Callaita (95 BPM): broadband studio hi-hat/air fills all 16 hi_guiro steps (~0.90),
    // with 3:4 tresillo snare creating a 126.67 BPM alias that previously won via fake MerengueDrive +0.20.
    let sr = 44_100_u32;
    let dur = 28.0_f64;
    let n = (dur * sr as f64) as usize;
    let beat = 60.0 / 95.0;
    let bar = beat * 4.0;
    let mut pcm = vec![0.0_f32; n];
    let mut rng = 0xCA11_A17A_9500_u64;
    for (i, out) in pcm.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let bp = t.rem_euclid(beat);
        let bar_p = t.rem_euclid(bar);
        let step16 = (bar_p / (bar / 16.0)).fract();
        let kick = if bp < 0.08 {
            0.58 * (-bp * 36.0).exp() * (std::f64::consts::TAU * 58.0 * bp).sin()
        } else {
            0.0
        };
        // Off-beat 808 sub bounce (typical of Callaita) lowers sub_kick_phase_score at 95 BPM
        let sub_off_p = (bp - beat * 0.5).rem_euclid(beat);
        let sub_off = if sub_off_p < 0.09 {
            0.44 * (-sub_off_p * 32.0).exp() * (std::f64::consts::TAU * 66.0 * sub_off_p).sin()
        } else {
            0.0
        };
        // Tresillo snare at 4/3x tempo (126.67 BPM)
        let tri = bar_p.rem_euclid(bar / 3.0);
        let snare = if tri < 0.05 {
            0.52 * (-tri * 55.0).exp() * (std::f64::consts::TAU * 1650.0 * tri).sin()
        } else {
            0.0
        };
        // Continuous broadband air/hi-hat across all 16 steps
        let air = lcg_next(&mut rng) * (0.18 + 0.08 * (1.0 - step16));
        *out = (kick + sub_off + snare + air).clamp(-0.98, 0.98) as f32;
    }

    let mut planner = FftPlanner::<f32>::new();
    let nov = extract_multiband_novelty(&pcm, sr, 0.0, &mut planner);
    let v2 = analyze_bpm_consensus_v2(&nov, None);
    assert!(
        (v2.bpm - 95.0).abs() <= 0.8,
        "95 BPM Reggaeton with broadband air must beat 126.67 4/3x alias, got {:.2} ({:?})",
        v2.bpm,
        v2.detected_style
    );
}

#[test]
fn slow_salsa_79_and_82_75_with_maraca_beat_4_3x_and_2x_aliases() {
    use hera_node_rs::bpm_engine::v2_core::{
        consensus_ai::analyze_bpm_consensus_v2, multiband_onset::extract_multiband_novelty,
    };
    use rustfft::FftPlanner;

    for target_bpm in [79.0_f64, 82.75_f64] {
        let sr = 44_100_u32;
        let dur = 32.0_f64;
        let n = (dur * sr as f64) as usize;
        let beat = 60.0 / target_bpm;
        let bar = beat * 4.0;
        let mut pcm = vec![0.0_f32; n];
        let mut rng = 0x5A15_A790_0001_u64 ^ (target_bpm.to_bits());
        for (i, out) in pcm.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let bar_p = t.rem_euclid(bar);
            let beat_num = (bar_p / bar) * 4.0;
            let half_beat = (beat_num * 2.0).fract();
            let tresillo = (beat_num * 4.0 / 3.0).fract();

            // Baby-bass tumbao on 2.5 and 4.0 + gentle pulse on beat 1/3
            let d25 = (beat_num - 2.5).abs();
            let d40 = (beat_num - 3.95).abs().min((beat_num + 0.05).abs());
            let bass_env = if d25 < 0.16 {
                (1.0 - d25 / 0.16).powi(2)
            } else if d40 < 0.16 {
                (1.0 - d40 / 0.16).powi(2)
            } else if beat_num.fract() < 0.12 {
                0.35 * (1.0 - beat_num.fract() / 0.12)
            } else {
                0.0
            };
            let bass = 0.58
                * bass_env
                * (0.6 * (std::f64::consts::TAU * 105.0 * t).sin()
                    + 0.4 * (std::f64::consts::TAU * 210.0 * t).sin());

            // Strong eighth-note campana (creates strong 2x octave at 158 / 165.5 BPM)
            let campana = if half_beat < 0.14 {
                0.34 * (1.0 - half_beat / 0.14).powi(3) * (std::f64::consts::TAU * 1320.0 * t).sin()
            } else {
                0.0
            };
            // Syncopated clave/piano creating 4/3x alias (105.3 / 110.3 BPM)
            let clave = if tresillo < 0.14 {
                0.36 * (1.0 - tresillo / 0.14).powi(3) * (std::f64::consts::TAU * 2150.0 * t).sin()
            } else {
                0.0
            };
            // Constant maraca across all 16 steps (guiro = 1.0)
            let maraca = lcg_next(&mut rng) * 0.18;
            *out = (bass + campana + clave + maraca).clamp(-0.98, 0.98) as f32;
        }

        let mut planner = FftPlanner::<f32>::new();
        let nov = extract_multiband_novelty(&pcm, sr, 0.0, &mut planner);
        let v2 = analyze_bpm_consensus_v2(&nov, None);
        assert!(
            (v2.bpm - target_bpm).abs() <= 0.9,
            "Salsa at {target_bpm} BPM must resolve near {target_bpm} (not 4/3x {:.1} or 2x {:.1}), got {:.2} ({:?})",
            target_bpm * 4.0 / 3.0,
            target_bpm * 2.0,
            v2.bpm,
            v2.detected_style
        );
    }
}

#[test]
fn afro_house_125_and_merengueton_122_beat_two_thirds_tresillo_alias() {
    use hera_node_rs::bpm_engine::analyze_bpm_consensus;
    use hera_node_rs::bpm_engine::v2_core::{
        consensus_ai::analyze_bpm_consensus_v2, multiband_onset::extract_multiband_novelty,
    };
    use rustfft::FftPlanner;

    // Reproduces Bailalo Rocky (125 BPM Afro House) & Beéle - No Tiene Sentido (122 BPM Afrobeats):
    // Deep sub-bass accent every 2 beats (62.5 / 61.0 BPM), quarter-note percussion at 125 / 122,
    // plus a prominent 2/3x (83.33 / 81.33 BPM) afro log-drum / tresillo cross-rhythm.
    for target_bpm in [125.0_f64, 122.0_f64] {
        let sr = 44_100_u32;
        let dur = 30.0_f64;
        let n = (dur * sr as f64) as usize;
        let beat = 60.0 / target_bpm;
        let two_beat = beat * 2.0;
        let tri_period = beat * 1.5; // 2/3x tempo (83.33 / 81.33 BPM)
        let mut pcm = vec![0.0_f32; n];
        let mut rng = 0xAF00_1250_0001_u64 ^ (target_bpm.to_bits());
        for (i, out) in pcm.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b1 = t.rem_euclid(beat);
            let b2 = t.rem_euclid(two_beat);
            let bt = t.rem_euclid(tri_period);

            // Strong half-time sub-bass drop every 2 beats (62.5 / 61.0 BPM)
            let sub_half = if b2 < 0.11 {
                0.84 * (-b2 * 26.0).exp() * (std::f64::consts::TAU * 54.0 * b2).sin()
            } else {
                0.0
            };
            // Subtle off-beat afro bounce on beat 2.5 lowers 1.0x sub_kick_phase_score
            let off_p = (b2 - beat * 1.5).rem_euclid(two_beat);
            let off_sub = if off_p < 0.08 {
                0.34 * (-off_p * 34.0).exp() * (std::f64::consts::TAU * 68.0 * off_p).sin()
            } else {
                0.0
            };
            // Secondary 2/3x (83.33 / 81.33 BPM) afro log-drum (mid-body) + snare cross-rhythm
            let tri_hit = if bt < 0.075 {
                0.42 * (-bt * 38.0).exp() * (std::f64::consts::TAU * 155.0 * bt).sin()
                    + 0.34 * (-bt * 55.0).exp() * (std::f64::consts::TAU * 1850.0 * bt).sin()
            } else {
                0.0
            };
            // Quarter-note percussive pulse at true 1.0x tempo (125 / 122 BPM)
            let q_perc = if b1 < 0.045 {
                0.38 * (-b1 * 55.0).exp() * (std::f64::consts::TAU * 1150.0 * b1).sin()
            } else {
                0.0
            };
            let air = lcg_next(&mut rng) * 0.05;
            *out = (sub_half + off_sub + q_perc + tri_hit + air).clamp(-0.98, 0.98) as f32;
        }

        let mut planner = FftPlanner::<f32>::new();
        let nov = extract_multiband_novelty(&pcm, sr, 0.0, &mut planner);
        let sig_t = hera_node_rs::bpm_engine::v2_core::latin_heuristics::evaluate_groove_at_bpm(
            &nov, target_bpm,
        );
        let qm =
            hera_node_rs::bpm_engine::v2_core::qm_comb_tracker::analyze_qm_comb_tempogram(&nov);
        let v2 = analyze_bpm_consensus_v2(&nov, None);
        assert!(
            (v2.bpm - target_bpm).abs() <= 1.2,
            "v2_core must lock onto {target_bpm} BPM Afro/Merengueton, got {:.2} ({:?}); target sig={:?}, peaks={:?}",
            v2.bpm,
            v2.detected_style,
            sig_t,
            &qm.top_comb_peaks[..qm.top_comb_peaks.len().min(5)]
        );
        let full = analyze_bpm_consensus(&pcm, sr, None);
        assert!(
            ((full.bpm as f64) - target_bpm).abs() <= 1.2,
            "analyze_bpm_consensus must keep {target_bpm} BPM Afro/Merengueton, got {:.2} ({})",
            full.bpm,
            full.detected_rhythm_family
        );
    }
}

#[test]
fn dembow_113_not_hijacked_by_layer3_salsa_and_ballad_82_not_doubled_to_164() {
    use hera_node_rs::bpm_engine::analyze_bpm_consensus;
    use hera_node_rs::bpm_engine::v2_core::{
        consensus_ai::analyze_bpm_consensus_v2, multiband_onset::extract_multiband_novelty,
    };
    use rustfft::FftPlanner;

    // Case 1: 113 BPM Dominican Dembow (El Alfa - Singapur) with strong 56.5 half-time sub
    // and syncopated 90 BPM vocal/percussion rhythm that previously triggered Layer 3 Salsa hijack.
    let sr = 44_100_u32;
    let dur = 30.0_f64;
    let n = (dur * sr as f64) as usize;
    let beat = 60.0 / 113.0;
    let two_beat = beat * 2.0;
    let mut pcm = vec![0.0_f32; n];
    let mut rng = 0xD3EB_1130_0001_u64;
    for (i, out) in pcm.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b1 = t.rem_euclid(beat);
        let b2 = t.rem_euclid(two_beat);
        let sub_half = if b2 < 0.11 {
            0.82 * (-b2 * 26.0).exp() * (std::f64::consts::TAU * 52.0 * b2).sin()
        } else {
            0.0
        };
        let off_p = (b1 - beat * 0.5).rem_euclid(beat);
        let off_sub = if off_p < 0.08 {
            0.35 * (-off_p * 34.0).exp() * (std::f64::consts::TAU * 68.0 * off_p).sin()
        } else {
            0.0
        };
        let snare = if b1 < 0.05 {
            0.40 * (-b1 * 55.0).exp() * (std::f64::consts::TAU * 1350.0 * b1).sin()
        } else {
            0.0
        };
        // Standard Dominican dembow 3+3+2 snare syncopation at 113 BPM
        let bar = beat * 4.0;
        let bar_p = t.rem_euclid(bar);
        let step16 = (bar_p / (bar / 16.0)).fract();
        let step_idx = (bar_p / (bar / 16.0)).floor() as usize;
        let dembow_snare = if matches!(step_idx, 3 | 6 | 11 | 14) && step16 < 0.45 {
            0.34 * (1.0 - step16 / 0.45).powi(2) * (std::f64::consts::TAU * 1950.0 * t).sin()
        } else {
            0.0
        };
        let air = lcg_next(&mut rng) * 0.08;
        *out = (sub_half + off_sub + snare + dembow_snare + air).clamp(-0.98, 0.98) as f32;
    }
    let full_113 = analyze_bpm_consensus(&pcm, sr, None);
    assert!(
        ((full_113.bpm as f64) - 113.0).abs() <= 1.2,
        "113 BPM Dembow must not be hijacked by Layer 3 Salsa, got {:.2} ({})",
        full_113.bpm,
        full_113.detected_rhythm_family
    );

    // Case 2: 82 BPM slow ballad/ranchera (Ana Gabriel - El Cigarrillo) with strong 8th-note
    // guitar/mid pulse at 164 BPM but low high-band guira energy (band_ratios[3] < 0.32).
    let beat82 = 60.0 / 82.0;
    let eighth82 = beat82 * 0.5;
    let mut pcm82 = vec![0.0_f32; n];
    let mut rng2 = 0xBA11_AD82_0001_u64;
    for (i, out) in pcm82.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b1 = t.rem_euclid(beat82);
        let e1 = t.rem_euclid(eighth82);
        let bass = if b1 < 0.14 {
            0.78 * (-b1 * 18.0).exp() * (std::f64::consts::TAU * 72.0 * b1).sin()
        } else {
            0.0
        };
        let guitar_8th = if e1 < 0.08 {
            0.52 * (-e1 * 32.0).exp() * (std::f64::consts::TAU * 420.0 * e1).sin()
                + 0.30 * (-e1 * 42.0).exp() * (std::f64::consts::TAU * 1100.0 * e1).sin()
        } else {
            0.0
        };
        // Low broadband shimmer keeps guiro_sixteenth_density=1.0 while band_ratios[3] stays < 0.30
        let shimmer = lcg_next(&mut rng2) * 0.04;
        *out = (bass + guitar_8th + shimmer).clamp(-0.98, 0.98) as f32;
    }
    let mut planner = FftPlanner::<f32>::new();
    let nov82 = extract_multiband_novelty(&pcm82, sr, 0.0, &mut planner);
    let v2_82 = analyze_bpm_consensus_v2(&nov82, None);
    assert!(
        (v2_82.bpm - 82.0).abs() <= 1.2,
        "82 BPM slow ballad without guira must not double to 164 BPM, got {:.2} ({:?}, hi_ratio={:.3})",
        v2_82.bpm,
        v2_82.detected_style,
        nov82.band_ratios[3]
    );
}
