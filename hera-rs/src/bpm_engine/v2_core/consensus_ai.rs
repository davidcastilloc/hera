use super::hints::BpmHint;
use super::latin_heuristics::{evaluate_groove_at_bpm, GrooveSignature, GrooveStyle};
use super::multiband_onset::MultibandNovelty;
use super::phase_lock::fine_grid_phase_lock_and_beats;
use super::qm_comb_tracker::analyze_qm_comb_tempogram;
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BpmConsensusResult {
    pub bpm: f64,
    pub first_beat_sec: f64,
    pub beats_sec: Vec<f64>,
    pub confidence: f32,
    pub detected_style: GrooveStyle,
    pub applied_ratio_note: String,
}

pub fn analyze_bpm_consensus_v2(
    nov: &MultibandNovelty,
    bpm_hint: Option<BpmHint>,
) -> BpmConsensusResult {
    let qm = analyze_qm_comb_tempogram(nov);
    let fps = nov.onset_fps;

    let mut base_seeds: Vec<f64> = qm.top_comb_peaks.iter().take(3).map(|p| p.0).collect();
    base_seeds.push(qm.viterbi_bpm);
    if let Some(h) = bpm_hint {
        base_seeds.push(h.bpm);
    }

    let ratios = [1.0_f64, 0.75, 4.0 / 3.0, 0.5, 2.0, 2.0 / 3.0, 1.5];
    let mut candidates: Vec<(f64, &'static str)> = Vec::new();

    for &seed in &base_seeds {
        for &r in &ratios {
            let c = seed * r;
            if (55.0..=210.0).contains(&c)
                && !candidates
                    .iter()
                    .any(|existing| (existing.0 - c).abs() < 0.85)
            {
                let tag = if (r - 1.0).abs() < 1e-3 {
                    "1.0x"
                } else if (r - 0.75).abs() < 1e-3 {
                    "0.75x (3:4)"
                } else if (r - 4.0 / 3.0).abs() < 1e-2 {
                    "1.33x (4:3)"
                } else if (r - 0.5).abs() < 1e-3 {
                    "0.5x"
                } else if (r - 2.0).abs() < 1e-3 {
                    "2.0x"
                } else {
                    "3:2 metric"
                };
                candidates.push((c, tag));
            }
        }
    }

    let max_comp_comb = qm
        .composite_comb_by_lag
        .iter()
        .copied()
        .fold(1e-9_f64, f64::max);
    let max_sub_comb = qm
        .sub_kick_comb_by_lag
        .iter()
        .copied()
        .fold(1e-9_f64, f64::max);

    let evals: Vec<(f64, &'static str, GrooveSignature, f64, f64)> = candidates
        .iter()
        .map(|&(bpm, label)| {
            let sig = evaluate_groove_at_bpm(nov, bpm);
            let exact_lag = ((60.0 * fps) / bpm).clamp(qm.min_lag as f64, qm.max_lag as f64);
            // Interpolación lineal en el espectro peine (evita escalones discretos)
            let l0 = exact_lag.floor() as usize;
            let l1 = (l0 + 1).min(qm.max_lag);
            let frac = exact_lag - (l0 as f64);
            let comp_e = ((1.0 - frac) * qm.composite_comb_by_lag[l0]
                + frac * qm.composite_comb_by_lag[l1])
                / max_comp_comb;
            let sub_e = ((1.0 - frac) * qm.sub_kick_comb_by_lag[l0]
                + frac * qm.sub_kick_comb_by_lag[l1])
                / max_sub_comb;
            (bpm, label, sig, comp_e, sub_e)
        })
        .collect();

    let mut best_idx = 0_usize;
    let mut best_total_score = -1e9_f64;

    for (idx, (bpm, _label, sig, comp_e, sub_e)) in evals.iter().enumerate() {
        let mut score = 0.44 * comp_e
            + 0.24 * sub_e
            + 0.20 * sig.sub_kick_phase_score
            + 0.12 * sig.kick_quarter_hit_ratio;

        let parent_4_3 = bpm * (4.0 / 3.0);
        let parent_is_club_veto = evals
            .iter()
            .any(|e| (e.0 - parent_4_3).abs() <= 1.6 && e.2.veto_three_quarter_alias);
        if let Some((_, _, parent_sig, _, parent_sub_e)) =
            evals.iter().find(|e| (e.0 - parent_4_3).abs() <= 1.6)
        {
            if parent_sig.veto_three_quarter_alias && *parent_sub_e >= *sub_e * 0.90 {
                score -= 0.55;
            }
        }

        match sig.style {
            GrooveStyle::FourOnTheFloorClub | GrooveStyle::UrbanLatinFourFourHybrid => {
                score += 0.22;
            }
            GrooveStyle::MerengueDrive => {
                let child_3_4 = bpm * 0.75;
                let weaker_than_3_4_sub = (78.0..=104.0).contains(&child_3_4)
                    && evals.iter().any(|e| {
                        let child_has_2x_octave = evals
                            .iter()
                            .any(|o| (o.0 - e.0 * 2.0).abs() <= 2.2 && o.3 >= 0.85 && o.4 >= 0.70);
                        (e.0 - child_3_4).abs() <= 1.6
                            && (e.4 >= *sub_e * 1.15
                                || (sig.sub_kick_phase_score < 0.44
                                    && e.3 >= *comp_e * 0.95
                                    && e.4 >= *sub_e * 0.95
                                    && e.2.sub_kick_phase_score > sig.sub_kick_phase_score + 0.04)
                                || (!sig.veto_three_quarter_alias
                                    && sig.sub_kick_phase_score <= 0.52
                                    && e.3 >= *comp_e * 0.92
                                    && e.4 >= *sub_e * 0.90
                                    && child_has_2x_octave))
                    });
                if !weaker_than_3_4_sub {
                    score += 0.20;
                }
            }
            GrooveStyle::ReggaetonDembow => {
                score += 0.21;
            }
            GrooveStyle::SalsaTumbao => {
                if !parent_is_club_veto {
                    score += 0.26;
                }
            }
            GrooveStyle::BachataGroove => {
                score += 0.16;
            }
            GrooveStyle::GeneralGroove => {}
        }

        // 2x octave harmonic coherence: genuine 76..104 BPM Salsa/Reggaeton fundamentals exhibit
        // strong periodicity at both f and 2*f (152..208 BPM), unlike 4/3x cross-rhythm aliases.
        if (76.0..=104.0).contains(bpm) && !parent_is_club_veto {
            let oct_2x = bpm * 2.0;
            if let Some((_, _, _, dbl_comp, dbl_sub)) =
                evals.iter().find(|e| (e.0 - oct_2x).abs() <= 2.2)
            {
                if *dbl_comp >= 0.85 && *dbl_sub >= 0.75 {
                    score += 0.12;
                } else if *dbl_comp >= 0.80 && *dbl_sub >= 0.65 {
                    score += 0.08;
                }
            }
        }

        // 0.5x octave-locked club/afro reinforcement: 112..136 BPM Afro House & Afrobeats often
        // drop their strongest sub-bass every 2 beats (56..68 BPM) while maintaining a steady 1.0x
        // quarter-note pulse; grant club-equivalent weight and suppress 2/3x tresillo aliases.
        let is_half_octave_locked =
            |cand_bpm: f64, cand_sig: &GrooveSignature, cand_comp: f64| -> bool {
                (112.0..=136.0).contains(&cand_bpm)
                    && cand_comp >= 0.72
                    && cand_sig.kick_quarter_hit_ratio >= 0.78
                    && evals
                        .iter()
                        .any(|e| (e.0 - cand_bpm * 0.5).abs() <= 1.6 && e.3 >= 0.78 && e.4 >= 0.85)
            };
        if sig.style == GrooveStyle::GeneralGroove && is_half_octave_locked(*bpm, sig, *comp_e) {
            score += 0.22;
        }
        if (74.0..=92.0).contains(bpm) {
            let parent_3_2 = bpm * 1.5;
            if evals.iter().any(|e| {
                (e.0 - parent_3_2).abs() <= 1.8
                    && (is_half_octave_locked(e.0, &e.2, e.3)
                        || (e.2.veto_three_quarter_alias && e.3 >= 0.85 && e.4 >= *sub_e * 0.85))
            }) {
                score -= 0.22;
            }
        }

        if *bpm > 155.0 {
            let half_bpm = bpm * 0.5;
            if let Some((_, _, half_sig, half_comp, half_sub)) =
                evals.iter().find(|e| (e.0 - half_bpm).abs() <= 1.6)
            {
                let is_authentic_tecno = sig.style == GrooveStyle::MerengueDrive
                    && *bpm <= 164.0
                    && !matches!(
                        half_sig.style,
                        GrooveStyle::ReggaetonDembow | GrooveStyle::SalsaTumbao
                    )
                    && ((*sub_e >= *half_sub * 0.96 && nov.band_ratios[3] >= 0.31)
                        || nov.band_ratios[3] >= 0.35);
                if !is_authentic_tecno
                    && (matches!(
                        half_sig.style,
                        GrooveStyle::ReggaetonDembow | GrooveStyle::SalsaTumbao
                    ) || *half_sub >= *sub_e * 0.92
                        || ((76.0..=108.0).contains(&half_bpm) && *half_comp >= *comp_e * 0.78))
                {
                    score -= 0.38;
                }
            }
        }
        if *bpm < 74.0 {
            let double_bpm = bpm * 2.0;
            if let Some((_, _, dbl_sig, dbl_comp, _)) =
                evals.iter().find(|e| (e.0 - double_bpm).abs() <= 2.2)
            {
                if (*dbl_comp >= *comp_e * 0.68 && dbl_sig.kick_quarter_hit_ratio >= 0.65)
                    || dbl_sig.veto_three_quarter_alias
                {
                    score -= 0.48;
                }
            }
        } else if *bpm < 82.0 {
            let double_bpm = bpm * 2.0;
            if let Some((_, _, dbl_sig, _, _)) =
                evals.iter().find(|e| (e.0 - double_bpm).abs() <= 2.2)
            {
                let authentic_fast_merengue = dbl_sig.style == GrooveStyle::MerengueDrive
                    && (nov.band_ratios[3] >= 0.36 || dbl_sig.sub_kick_phase_score >= 0.56);
                let club_double = dbl_sig.veto_three_quarter_alias && double_bpm <= 152.0;
                if authentic_fast_merengue || club_double {
                    score -= 0.42;
                }
            }
        }

        if let Some(hint) = bpm_hint {
            score += crate::bpm_engine::latin_heuristics::compute_cross_audited_hint_adjustment(
                *bpm, sig, hint, &evals,
            );
        }

        if score > best_total_score {
            best_total_score = score;
            best_idx = idx;
        }
    }

    let (winning_coarse_bpm, winning_label, winning_sig, _, _) = &evals[best_idx];
    let prefer_kick = winning_sig.veto_three_quarter_alias
        || matches!(
            winning_sig.style,
            GrooveStyle::ReggaetonDembow | GrooveStyle::MerengueDrive
        );

    let (locked_bpm, first_beat_sec, beats_sec, coherence) =
        fine_grid_phase_lock_and_beats(*winning_coarse_bpm, nov, prefer_kick);

    let confidence =
        (0.55 * coherence + 0.45 * best_total_score.clamp(0.0, 1.0)).clamp(0.0, 1.0) as f32;

    BpmConsensusResult {
        bpm: locked_bpm,
        first_beat_sec,
        beats_sec,
        confidence,
        detected_style: winning_sig.style,
        applied_ratio_note: (*winning_label).to_string(),
    }
}
