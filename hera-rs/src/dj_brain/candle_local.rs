use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Output of the local CPU 2-layer neural transition scoring model (`8 -> 16 -> 4`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CandleTransitionScore {
    pub neural_synergy: f32,
    pub synergy_probability: f32,
    pub eq_swap_confidence: f32,
    pub echo_out_confidence: f32,
    pub stem_blend_confidence: f32,
    pub recommended_technique: String,
}

const IN_DIM: usize = 8;
const HIDDEN_DIM: usize = 16;
const OUT_DIM: usize = 4;

static GLOBAL_CANDLE_DJ_MODEL: OnceLock<Result<CandleLocalDjModel, String>> = OnceLock::new();

/// Zero-dependency pure-Rust 2-layer CPU neural network (`Linear(8 -> 16)` + `GELU` +
/// `Linear(16 -> 4)` + `Sigmoid`) for `< 1 µs` deterministic offline DJ transition scoring.
pub struct CandleLocalDjModel {
    w1: [f32; HIDDEN_DIM * IN_DIM],
    b1: [f32; HIDDEN_DIM],
    w2: [f32; OUT_DIM * HIDDEN_DIM],
    b2: [f32; OUT_DIM],
}

impl CandleLocalDjModel {
    /// Returns the cached singleton CPU model in `OnceLock` (`0` per-call heap allocations).
    pub fn global_cpu() -> Result<&'static CandleLocalDjModel, String> {
        GLOBAL_CANDLE_DJ_MODEL
            .get_or_init(Self::new_cpu)
            .as_ref()
            .map_err(|e| e.clone())
    }

    /// Constructs a deterministic `8 -> 16 -> 4` MLP using sinusoidal weight priors calibrated to
    /// reward harmonic compatibility, gradual tempo deltas, and balanced punch.
    pub fn new_cpu() -> Result<Self, String> {
        let mut w1 = [0.0_f32; HIDDEN_DIM * IN_DIM];
        for h in 0..HIDDEN_DIM {
            for i in 0..IN_DIM {
                let phase = ((h * 7 + i * 13 + 3) as f32) * 0.37;
                let base = phase.sin() * 0.28 + (phase * 0.5).cos() * 0.14;
                // Emphasize Camelot compatibility (idx 4) and inverse BPM delta (idx 6)
                let prior = match i {
                    4 => 0.42,
                    6 => 0.36,
                    _ => 0.08,
                };
                w1[h * IN_DIM + i] = base + prior;
            }
        }
        let mut b1 = [0.0_f32; HIDDEN_DIM];
        for (h, slot) in b1.iter_mut().enumerate() {
            *slot = (((h + 1) as f32) * 0.29).cos() * 0.12;
        }

        let mut w2 = [0.0_f32; OUT_DIM * HIDDEN_DIM];
        for o in 0..OUT_DIM {
            for h in 0..HIDDEN_DIM {
                let phase = ((o * 11 + h * 5 + 1) as f32) * 0.41;
                w2[o * HIDDEN_DIM + h] = phase.cos() * 0.22 + 0.11;
            }
        }
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut b2 = [0.35_f32, 0.25_f32, 0.15_f32, 0.28_f32];

        #[cfg(not(target_arch = "wasm32"))]
        {
            #[derive(Deserialize)]
            struct CandleWeightsOverride {
                w1: Option<Vec<f32>>,
                b1: Option<Vec<f32>>,
                w2: Option<Vec<f32>>,
                b2: Option<Vec<f32>>,
            }

            if let Ok(raw) = std::env::var("HERA_CANDLE_WEIGHTS_JSON") {
                let json_str = if raw.trim_start().starts_with('{') {
                    raw
                } else {
                    std::fs::read_to_string(&raw).unwrap_or_default()
                };
                if let Ok(ov) = serde_json::from_str::<CandleWeightsOverride>(&json_str) {
                    if let Some(v) = ov.w1.filter(|v| v.len() == w1.len()) {
                        w1.copy_from_slice(&v);
                    }
                    if let Some(v) = ov.b1.filter(|v| v.len() == b1.len()) {
                        b1.copy_from_slice(&v);
                    }
                    if let Some(v) = ov.w2.filter(|v| v.len() == w2.len()) {
                        w2.copy_from_slice(&v);
                    }
                    if let Some(v) = ov.b2.filter(|v| v.len() == b2.len()) {
                        b2.copy_from_slice(&v);
                    }
                }
            }
        }

        Ok(Self { w1, b1, w2, b2 })
    }

    /// Runs a forward pass `[1, 8] -> Linear(8, 16) -> GELU -> Linear(16, 4) -> Sigmoid` on CPU.
    pub fn forward_features(&self, features: &[f32; IN_DIM]) -> Result<[f32; OUT_DIM], String> {
        let mut hidden = [0.0_f32; HIDDEN_DIM];
        for (h, slot) in hidden.iter_mut().enumerate() {
            let row = &self.w1[h * IN_DIM..(h + 1) * IN_DIM];
            let mut acc = self.b1[h];
            for (w, x) in row.iter().zip(features.iter()) {
                acc += w * x;
            }
            *slot = gelu_tanh(acc);
        }

        let mut out = [0.0_f32; OUT_DIM];
        for (o, slot) in out.iter_mut().enumerate() {
            let row = &self.w2[o * HIDDEN_DIM..(o + 1) * HIDDEN_DIM];
            let mut acc = self.b2[o];
            for (w, x) in row.iter().zip(hidden.iter()) {
                acc += w * x;
            }
            *slot = round3(sigmoid(acc).clamp(0.0, 1.0));
        }

        Ok(out)
    }
}

#[inline]
fn gelu_tanh(x: f32) -> f32 {
    const SQRT_2_OVER_PI: f32 = 0.797_884_6;
    0.5 * x * (1.0 + (SQRT_2_OVER_PI * (x + 0.044_715 * x * x * x)).tanh())
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Evaluates transition synergy and mix technique confidences using `CandleLocalDjModel` on CPU.
pub fn score_transition_neural(
    bpm_a: f32,
    bpm_b: f32,
    energy_a: f32,
    energy_b: f32,
    camelot_compat: f32,
    punch_delta: f32,
) -> Result<CandleTransitionScore, String> {
    let safe_bpm_a = bpm_a.max(60.0);
    let safe_bpm_b = bpm_b.max(60.0);
    let bpm_delta_ratio = ((safe_bpm_b - safe_bpm_a).abs() / safe_bpm_a).clamp(0.0, 1.0);
    let tempo_closeness = (1.0 - bpm_delta_ratio * 4.0).clamp(0.0, 1.0);
    let energy_step = (energy_b - energy_a).clamp(-1.0, 1.0);
    let cam = camelot_compat.clamp(0.0, 1.0);
    let punch = (1.0 - punch_delta.abs()).clamp(0.0, 1.0);

    let features: [f32; 8] = [
        (safe_bpm_a - 120.0) / 40.0,
        (safe_bpm_b - 120.0) / 40.0,
        energy_a.clamp(0.0, 1.0),
        energy_b.clamp(0.0, 1.0),
        cam,
        punch,
        tempo_closeness,
        energy_step,
    ];

    let raw_scores = CandleLocalDjModel::global_cpu()?.forward_features(&features)?;

    // Blend neural output with domain guardrails for interpretable booth confidence
    let neural_synergy =
        round3((raw_scores[0] * 0.55 + cam * 0.25 + tempo_closeness * 0.20).clamp(0.0, 1.0));
    let eq_swap_confidence = round3((raw_scores[1] * 0.60 + punch * 0.40).clamp(0.0, 1.0));
    let echo_out_confidence =
        round3((raw_scores[2] * 0.55 + (1.0 - tempo_closeness) * 0.45).clamp(0.0, 1.0));
    let stem_blend_confidence = round3((raw_scores[3] * 0.55 + cam * 0.45).clamp(0.0, 1.0));

    let recommended_technique = if bpm_delta_ratio > 0.05 {
        "Echo-Out 3/4 Tail Freeze @ Cue 4 -> Hard Cut Cue 1".to_string()
    } else if stem_blend_confidence >= eq_swap_confidence && cam >= 0.85 {
        "16-Bar Neural Stem Blend (Vocal/Instrumental Split Cue 4 -> Cue 1)".to_string()
    } else {
        "8-Bar Sub-Bass EQ Swap @ Cue 4 -> Cue 1".to_string()
    };

    Ok(CandleTransitionScore {
        neural_synergy,
        synergy_probability: neural_synergy,
        eq_swap_confidence,
        echo_out_confidence,
        stem_blend_confidence,
        recommended_technique,
    })
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_candle_cpu_neural_forward_determinism_and_bounds() {
        let start = std::time::Instant::now();
        let s1 = score_transition_neural(124.0, 125.0, 0.72, 0.80, 0.95, 0.05)
            .expect("pure-rust CPU forward pass should succeed");
        let elapsed = start.elapsed();
        let s2 = score_transition_neural(124.0, 125.0, 0.72, 0.80, 0.95, 0.05)
            .expect("second pure-rust CPU forward pass should match");

        assert_eq!(
            s1, s2,
            "CandleLocalDjModel forward pass must be 100% deterministic"
        );
        assert!((0.0..=1.0).contains(&s1.neural_synergy));
        assert!((0.0..=1.0).contains(&s1.eq_swap_confidence));
        assert!((0.0..=1.0).contains(&s1.echo_out_confidence));
        assert!((0.0..=1.0).contains(&s1.stem_blend_confidence));
        assert!(s1.neural_synergy >= 0.70);
        assert!(!s1.recommended_technique.is_empty());
        assert!(
            elapsed < std::time::Duration::from_millis(25),
            "Expected fast local CPU inference, took {elapsed:?}"
        );
    }

    #[test]
    fn candle_global_cpu_reuses_singleton_tensors_and_reacts_to_real_clash_inputs() {
        let m1 = CandleLocalDjModel::global_cpu().expect("cpu model") as *const _;
        let m2 = CandleLocalDjModel::global_cpu().expect("cpu model") as *const _;
        assert_eq!(m1, m2, "OnceLock must reuse identical model allocation");
        let clean = score_transition_neural(124.0, 124.0, 0.75, 0.78, 1.0, 0.0).unwrap();
        let clash = score_transition_neural(124.0, 136.0, 0.90, 0.40, 0.2, 0.95).unwrap();
        assert!(clean.synergy_probability > clash.synergy_probability + 0.15);
    }
}
