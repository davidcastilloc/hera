//! Unified OMKF filesystem + SQLite scanner queue and honest telemetry counters.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Runtime};

fn fs_discovered_queue() -> &'static Mutex<Vec<(String, String)>> {
    static Q: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

fn fs_promoted_queue() -> &'static Mutex<Vec<(String, i8)>> {
    static Q: OnceLock<Mutex<Vec<(String, i8)>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn enqueue_fs_discovered_tracks(items: Vec<(String, String)>) {
    if !items.is_empty()
        && let Ok(mut g) = fs_discovered_queue().lock()
    {
        g.extend(items);
    }
}

pub fn drain_fs_discovered_tracks() -> Vec<(String, String)> {
    fs_discovered_queue()
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default()
}

/// Registers FS tracks promoted directly to `P0Immediate` for telemetry accounting only
/// (without re-enqueueing them onto `P2FastBackground`).
pub fn record_fs_promoted_tracks(items: Vec<(String, i8)>) {
    if !items.is_empty()
        && let Ok(mut g) = fs_promoted_queue().lock()
    {
        g.extend(items);
    }
}

pub fn drain_fs_promoted_tracks() -> Vec<(String, i8)> {
    fs_promoted_queue()
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default()
}

pub fn clear_fs_discovered_queue() {
    if let Ok(mut g) = fs_discovered_queue().lock() {
        g.clear();
    }
    if let Ok(mut g) = fs_promoted_queue().lock() {
        g.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombinedScannerCounts {
    pub total: usize,
    pub fast_done: usize,
    pub full_done: usize,
    pub is_busy: bool,
}

#[derive(Default)]
pub struct FsScanSessionTracker {
    db_ids: HashSet<String>,
    fs_levels: HashMap<String, i8>,
}

impl FsScanSessionTracker {
    pub fn mark_db_seeded(&mut self, id: String) {
        self.fs_levels.remove(&id);
        self.db_ids.insert(id);
    }

    pub fn record_fs_discovered(&mut self, id: &str, level: i8) {
        if self.db_ids.contains(id) {
            return;
        }
        self.fs_levels
            .entry(id.to_string())
            .and_modify(|cur| {
                if *cur >= 0 {
                    *cur = (*cur).max(level);
                }
            })
            .or_insert(level);
    }

    pub fn update_level(&mut self, id: &str, level: i8) {
        if self.db_ids.contains(id) {
            return;
        }
        self.fs_levels
            .entry(id.to_string())
            .and_modify(|slot| *slot = if level < 0 { -1 } else { (*slot).max(level) })
            .or_insert(if level < 0 { -1 } else { level });
    }

    pub fn remove_ids(&mut self, ids: &[String]) {
        for id in ids {
            self.db_ids.remove(id);
            self.fs_levels.remove(id);
        }
    }

    pub fn clear_pending_on_cancel(&mut self) {
        self.fs_levels.retain(|_, lvl| *lvl >= 2);
    }

    pub fn combine(
        &self,
        db_total: usize,
        db_fast: usize,
        db_full: usize,
        pending_queue: usize,
        active_in_flight: usize,
        cancelled: bool,
    ) -> CombinedScannerCounts {
        let mut fs_valid = 0_usize;
        let mut fs_fast = 0_usize;
        let mut fs_full = 0_usize;
        for &lvl in self.fs_levels.values() {
            if lvl < 0 {
                continue;
            }
            fs_valid += 1;
            if lvl >= 1 {
                fs_fast += 1;
            }
            if lvl >= 2 {
                fs_full += 1;
            }
        }
        let total = db_total + fs_valid;
        let fast_done = (db_fast + fs_fast).min(total);
        let full_done = (db_full + fs_full).min(total);
        let is_busy = !cancelled
            && (fast_done < total
                || full_done < total
                || pending_queue > 0
                || active_in_flight > 0);
        CombinedScannerCounts {
            total,
            fast_done,
            full_done,
            is_busy,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RateSample {
    at: Instant,
    fast_done: usize,
    full_done: usize,
}

pub struct TelemetryRateState {
    samples: VecDeque<RateSample>,
    pub ema_tps: f64,
    ema_stage_rate: f64,
    pub was_idle: bool,
}

impl Default for TelemetryRateState {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            ema_tps: 0.0,
            ema_stage_rate: 0.0,
            was_idle: true,
        }
    }
}

impl TelemetryRateState {
    pub fn sample_at(&mut self, now: Instant, counts: CombinedScannerCounts) -> (f64, u64) {
        if !counts.is_busy {
            self.samples.clear();
            self.ema_tps = 0.0;
            self.ema_stage_rate = 0.0;
            return (0.0, 0);
        }
        if self.was_idle || self.samples.is_empty() {
            self.samples.clear();
            self.ema_tps = 0.0;
            self.ema_stage_rate = 0.0;
            self.samples.push_back(RateSample {
                at: now,
                fast_done: counts.fast_done,
                full_done: counts.full_done,
            });
            return (0.0, 0);
        }
        let should_push = self.samples.back().is_none_or(|last| {
            now.saturating_duration_since(last.at) >= Duration::from_millis(500)
        });
        if should_push {
            self.samples.push_back(RateSample {
                at: now,
                fast_done: counts.fast_done,
                full_done: counts.full_done,
            });
        }
        let window = Duration::from_secs(6);
        while self.samples.len() > 2
            && self
                .samples
                .front()
                .is_some_and(|old| now.saturating_duration_since(old.at) > window)
        {
            self.samples.pop_front();
        }
        if let Some(oldest) = self.samples.front() {
            let elapsed = now.saturating_duration_since(oldest.at).as_secs_f64();
            if elapsed >= 1.2 {
                let d_fast = counts.fast_done.saturating_sub(oldest.fast_done);
                let d_full = counts.full_done.saturating_sub(oldest.full_done);
                let d_stages = d_fast + d_full;
                // When direct P0 full-pass advances both fast & full together (0 -> 2),
                // report actual tracks/sec instead of double-counting both stages.
                let d_tracks = if d_fast > 0 && d_full > 0 {
                    d_fast.max(d_full)
                } else {
                    d_stages
                };
                let win_stage_rate = (d_stages as f64) / elapsed;
                let win_tps = (d_tracks as f64) / elapsed;
                self.ema_stage_rate = if self.ema_stage_rate == 0.0 {
                    win_stage_rate
                } else {
                    0.82 * self.ema_stage_rate + 0.18 * win_stage_rate
                };
                self.ema_tps = if self.ema_tps == 0.0 {
                    win_tps
                } else {
                    0.82 * self.ema_tps + 0.18 * win_tps
                };
            }
        }
        let rem_stages = counts.total.saturating_sub(counts.fast_done)
            + counts.total.saturating_sub(counts.full_done);
        let eta = if self.ema_stage_rate > 0.1 && rem_stages > 0 {
            (rem_stages as f64 / self.ema_stage_rate).round() as u64
        } else {
            0
        };
        ((self.ema_tps * 10.0).round() / 10.0, eta)
    }
}

pub fn emit_combined_scanner_telemetry<R: Runtime>(
    app_handle: &AppHandle<R>,
    counts: CombinedScannerCounts,
    updates_flushed: bool,
    governor_active: bool,
    external_booth_mode: bool,
    rate: &mut TelemetryRateState,
) {
    if !(counts.is_busy || updates_flushed || !rate.was_idle) {
        return;
    }
    let (tracks_per_sec, eta) = rate.sample_at(Instant::now(), counts);
    let ev = serde_json::json!({
        "phase": if counts.is_busy { "analyzing" } else { "idle" },
        "fastDone": counts.fast_done,
        "fullDone": counts.full_done,
        "total": counts.total,
        "tracksPerSec": tracks_per_sec,
        "etaSec": eta,
        "governorActive": governor_active,
        "externalBoothMode": external_booth_mode,
    });
    let _ = app_handle.emit("hera:scanner-telemetry", ev);
    crate::libs::tray::update_tray_scanner_status(
        app_handle,
        counts.fast_done,
        counts.full_done,
        counts.total,
        counts.is_busy,
    );
    rate.was_idle = !counts.is_busy && !updates_flushed;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_combined_telemetry_merges_sqlite_and_omkf_fs_session_without_double_counting() {
        let mut tracker = FsScanSessionTracker::default();
        tracker.mark_db_seeded("db-1".to_string());

        // Attempting to add an already-SQLite track must not double-count.
        tracker.record_fs_discovered("db-1", 0);
        for i in 0..122 {
            tracker.record_fs_discovered(&format!("fs-{i}"), 0);
        }

        let snap = tracker.combine(38, 38, 0, 122, 2, false);
        assert_eq!(snap.total, 160);
        assert_eq!(snap.fast_done, 38);
        assert_eq!(snap.full_done, 0);
        assert!(snap.is_busy);

        // First 5 FS tracks finish BPM (level 1), 1 corrupt track quarantined (-1).
        for i in 0..5 {
            tracker.update_level(&format!("fs-{i}"), 1);
        }
        tracker.update_level("fs-5", -1);
        let mid = tracker.combine(38, 38, 0, 116, 1, false);
        assert_eq!(mid.total, 159);
        assert_eq!(mid.fast_done, 43);
        assert_eq!(mid.full_done, 0);
        assert!(mid.is_busy);

        // User clicks Cancelar: is_busy immediately becomes false.
        tracker.clear_pending_on_cancel();
        let cancelled = tracker.combine(38, 38, 0, 0, 0, true);
        assert!(!cancelled.is_busy);
        assert_eq!(cancelled.total, 38);
    }

    #[test]
    fn test_telemetry_rate_state_resets_on_idle_and_reports_honest_full_pass_speed() {
        let mut rate = TelemetryRateState::default();
        let t0 = Instant::now();

        // First busy tick after idle must NOT spike even when 500 tracks were already done earlier
        let (tps0, eta0) = rate.sample_at(
            t0,
            CombinedScannerCounts {
                total: 600,
                fast_done: 500,
                full_done: 500,
                is_busy: true,
            },
        );
        rate.was_idle = false;
        assert_eq!((tps0, eta0), (0.0, 0));

        // 4 seconds later, 8 tracks completed direct 0 -> 2 (2.0 tracks/sec, 92 remaining -> ~46s ETA)
        let (tps1, eta1) = rate.sample_at(
            t0 + Duration::from_secs(4),
            CombinedScannerCounts {
                total: 600,
                fast_done: 508,
                full_done: 508,
                is_busy: true,
            },
        );
        assert!((tps1 - 2.0).abs() <= 0.15, "expected ~2.0/s, got {tps1}");
        assert!((40..=52).contains(&eta1), "expected ~46s ETA, got {eta1}s");

        // 1.5s quiet gap while decoding a large file stays smooth without collapsing to 0
        let (tps2, eta2) = rate.sample_at(
            t0 + Duration::from_millis(5500),
            CombinedScannerCounts {
                total: 600,
                fast_done: 508,
                full_done: 508,
                is_busy: true,
            },
        );
        assert!(tps2 >= 1.5, "rolling window must stay smooth, got {tps2}");
        assert!(
            (40..=65).contains(&eta2),
            "ETA must not wildly spike, got {eta2}"
        );

        // Idle clears state cleanly
        let (tps_idle, eta_idle) = rate.sample_at(
            t0 + Duration::from_secs(6),
            CombinedScannerCounts {
                total: 600,
                fast_done: 600,
                full_done: 600,
                is_busy: false,
            },
        );
        assert_eq!((tps_idle, eta_idle), (0.0, 0));
    }
}
