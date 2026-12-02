//! Zero-dependency, zero-allocation pure-Rust stereo master bus (`#![forbid(unsafe_code)]`):
//! 12 Hz 1st-order DC-blocker, subtle club low/high RBJ biquad shelves (`90 Hz` & `11.5 kHz`),
//! and analog-style `tanh` soft-clipping safety stage.

use std::f32::consts::TAU;

#[derive(Debug, Clone, Copy)]
struct DcBlocker {
    r: f32,
    prev_x: f32,
    prev_y: f32,
}

impl DcBlocker {
    fn new(cutoff_hz: f32, sample_rate: f32) -> Self {
        let r = (-TAU * cutoff_hz / sample_rate.max(8_000.0))
            .exp()
            .clamp(0.90, 0.9999);
        Self {
            r,
            prev_x: 0.0,
            prev_y: 0.0,
        }
    }

    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = x - self.prev_x + self.r * self.prev_y;
        self.prev_x = x;
        self.prev_y = if y.is_finite() { y } else { 0.0 };
        self.prev_y
    }
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    /// Robert Bristow-Johnson (RBJ) Audio EQ Cookbook low-shelf biquad.
    fn low_shelf(freq_hz: f32, q: f32, linear_gain: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(8_000.0);
        let f0 = freq_hz.clamp(20.0, sr * 0.45);
        let a = linear_gain.max(0.01).sqrt();
        let w0 = TAU * f0 / sr;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * q.max(0.1));
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::normalized(b0, b1, b2, a0, a1, a2)
    }

    /// Robert Bristow-Johnson (RBJ) Audio EQ Cookbook high-shelf biquad.
    fn high_shelf(freq_hz: f32, q: f32, linear_gain: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(8_000.0);
        let f0 = freq_hz.clamp(20.0, sr * 0.45);
        let a = linear_gain.max(0.01).sqrt();
        let w0 = TAU * f0 / sr;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * q.max(0.1));
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        Self::normalized(b0, b1, b2, a0, a1, a2)
    }

    fn normalized(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        let inv_a0 = 1.0 / a0.max(1e-12);
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Direct Form II Transposed tick (optimal numeric stability for `f32`).
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if y.is_finite() {
            y
        } else {
            self.z1 = 0.0;
            self.z2 = 0.0;
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ChannelStrip {
    dc: DcBlocker,
    low_shelf: Biquad,
    high_shelf: Biquad,
}

impl ChannelStrip {
    fn new(sample_rate: f32) -> Self {
        Self {
            dc: DcBlocker::new(12.0, sample_rate),
            low_shelf: Biquad::low_shelf(90.0, 0.707, 1.02, sample_rate),
            high_shelf: Biquad::high_shelf(11_500.0, 0.707, 1.02, sample_rate),
        }
    }

    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.dc.tick(x);
        let y = self.low_shelf.tick(y);
        let y = self.high_shelf.tick(y);
        let clipped = y.tanh();
        if clipped.is_finite() {
            clipped.clamp(-1.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Zero-allocation stereo master bus: 12 Hz DC-blocker, subtle club low/high shelves,
/// and analog-style `tanh` soft-clipping safety stage.
pub struct MasterDspBus {
    left: ChannelStrip,
    right: ChannelStrip,
}

impl MasterDspBus {
    /// Build the pure-Rust stereo master stage at `sample_rate` with zero heap allocations.
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        Self {
            left: ChannelStrip::new(sr),
            right: ChannelStrip::new(sr),
        }
    }

    /// Process interleaved `(L, R)` samples in-place with zero heap allocations and NaN protection.
    pub fn process_interleaved_in_place(
        &mut self,
        interleaved_stereo: &mut [f32],
        master_gain: f32,
    ) {
        let gain = if master_gain.is_finite() {
            master_gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let (frames_slice, _) = interleaved_stereo.as_chunks_mut::<2>();
        for frame in frames_slice {
            let in_l = if frame[0].is_finite() {
                frame[0] * gain
            } else {
                0.0
            };
            let in_r = if frame[1].is_finite() {
                frame[1] * gain
            } else {
                0.0
            };
            frame[0] = self.left.tick(in_l);
            frame[1] = self.right.tick(in_r);
        }
    }
}
