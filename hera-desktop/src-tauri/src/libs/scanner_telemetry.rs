//! Unified OMKF filesystem + SQLite scanner queue and honest telemetry counters.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Runtime};

fn fs_discovered_queue() -> &'static Mutex<Vec<(String, String)>> {
    static Q: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();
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

pub fn clear_fs_discovered_queue() {
    if let Ok(mut g) = fs_discovered_queue().lock() {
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
        if let Some(slot) = self.fs_levels.get_mut(id) {
            *slot = if level < 0 { -1 } else { (*slot).max(level) };
        }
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

pub struct TelemetryRateState {
    pub last_calc_time: Instant,
    pub last_completed: usize,
    pub ema_tps: f64,
    pub was_idle: bool,
}

impl Default for TelemetryRateState {
    fn default() -> Self {
        Self {
            last_calc_time: Instant::now(),
            last_completed: 0,
            ema_tps: 0.0,
            was_idle: true,
        }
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
    let elapsed_sec = rate.last_calc_time.elapsed().as_secs_f64();
    let completed_now = counts.fast_done + counts.full_done;
    if elapsed_sec >= 1.0 {
        let inst = (completed_now.saturating_sub(rate.last_completed) as f64) / elapsed_sec;
        rate.ema_tps = if rate.ema_tps == 0.0 {
            inst
        } else {
            0.7 * rate.ema_tps + 0.3 * inst
        };
        rate.last_completed = completed_now;
        rate.last_calc_time = Instant::now();
    }
    let rem = counts.total.saturating_sub(counts.fast_done)
        + counts.total.saturating_sub(counts.full_done);
    let eta = if counts.is_busy && rate.ema_tps > 0.1 {
        (rem as f64 / rate.ema_tps).round() as u64
    } else {
        0
    };
    let ev = serde_json::json!({
        "phase": if counts.is_busy { "analyzing" } else { "idle" },
        "fastDone": counts.fast_done,
        "fullDone": counts.full_done,
        "total": counts.total,
        "tracksPerSec": if counts.is_busy { (rate.ema_tps * 10.0).round() / 10.0 } else { 0.0 },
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
}
