//! OS kernel worker priority lowering (`BELOW_NORMAL` / `nice(10)`), `catch_unwind`
//! isolation, and `CORRUPT_FILE` quarantine job execution for HERA's background DSP scanner.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use lofty::file::AudioFile;
use log::warn;

use hera_node_rs::bpm_engine::v2_core::audio_ingest::ProcessLimiter;
use hera_node_rs::scanner::fast_seek::run_fast_scan_on_file;
use hera_node_rs::scanner::full_pass::run_full_pass_on_file;
use hera_node_rs::scanner::scheduler::ScanPriority;

use crate::libs::db_scanner_queries::ScannerRowUpdate;
use crate::libs::track::HotCuePin;

#[cfg(windows)]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut core::ffi::c_void;
    fn SetThreadPriority(hThread: *mut core::ffi::c_void, nPriority: i32) -> i32;
    fn GetSystemPowerStatus(lp: *mut [u32; 3]) -> i32;
}

pub(super) fn detect_on_battery_power() -> bool {
    #[cfg(windows)]
    {
        let mut s = [0_u32; 3];
        // SAFETY: `[u32; 3]` matches Win32 `SYSTEM_POWER_STATUS` size (12 B) and 4-byte align.
        unsafe { GetSystemPowerStatus(&mut s) != 0 && s[0].to_ne_bytes()[0] == 0 }
    }
    #[cfg(not(windows))]
    {
        std::fs::read_dir("/sys/class/power_supply")
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                std::fs::read_to_string(e.path().join("status"))
                    .is_ok_and(|x| x.trim() == "Discharging")
            })
    }
}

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

pub(super) fn drain_fs_discovered_tracks() -> Vec<(String, String)> {
    fs_discovered_queue()
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default()
}

pub(super) fn make_scanner_row_patch_json(
    u: &ScannerRowUpdate,
    hot_cues: &Option<Vec<HotCuePin>>,
) -> serde_json::Value {
    serde_json::json!({
        "track_id": u.track_id, "bpm": u.bpm, "camelot": u.camelot, "energy": u.energy,
        "duration": u.duration_sec, "hot_cues": hot_cues, "scan_level": u.scan_level,
        "is_transition_candidate": u.is_transition_candidate, "is_fake_320kbps": u.is_fake_320kbps,
        "replay_gain_db": u.replay_gain_db, "loudness_lufs": u.loudness_lufs,
        "waveform_peaks_b64": u.waveform_peaks_b64, "has_intro_vocals": u.has_intro_vocals,
        "has_outro_vocals": u.has_outro_vocals, "has_audio_skips": u.has_audio_skips,
        "entry_bpm": u.entry_bpm, "exit_bpm": u.exit_bpm,
    })
}

#[cfg(unix)]
unsafe extern "C" {
    fn nice(inc: i32) -> i32;
}

/// Lowers the current OS worker thread scheduling priority so background DSP analysis never
/// starves live DJ booth audio callbacks, UI rendering, or VirtualDJ/Ableton real-time threads.
pub fn lower_current_worker_thread_priority() {
    #[cfg(windows)]
    {
        const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
        // SAFETY: `GetCurrentThread` returns a pseudo-handle valid for the calling thread,
        // and `SetThreadPriority` is safe to invoke with `THREAD_PRIORITY_BELOW_NORMAL`.
        unsafe {
            let handle = GetCurrentThread();
            let _ = SetThreadPriority(handle, THREAD_PRIORITY_BELOW_NORMAL);
        }
    }

    #[cfg(unix)]
    {
        // SAFETY: `nice(10)` adjusts the calling thread/process scheduling niceness upward
        // without dereferencing pointers or mutating Rust memory.
        unsafe {
            let _ = nice(10);
        }
    }
}

/// Executes a DSP scan job inside `catch_unwind`, converting any decoder or container parser
/// panic into a deterministic `Err("PANIC_IN_SCAN_WORKER: ...")` string.
pub fn run_isolated_scan_job<F, T>(job: F) -> Result<T, String>
where
    F: FnOnce() -> T,
{
    catch_unwind(AssertUnwindSafe(job)).map_err(|payload| {
        let msg = if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic payload".to_owned()
        };
        format!("PANIC_IN_SCAN_WORKER: {msg}")
    })
}

pub(super) struct ProcessedTrackOutcome {
    pub update: ScannerRowUpdate,
    pub hot_cues: Option<Vec<HotCuePin>>,
    pub corrupt_issue: Option<(String, String)>,
}

fn check_unreadable_or_zero_byte_file(path: &Path) -> Option<String> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() == 0 => {
            Some("ZERO_BYTE_FILE: audio container has 0 bytes".to_owned())
        }
        Ok(_) => None,
        Err(err) => Some(format!("UNREADABLE_FILE: {err}")),
    }
}

fn probe_duration_fast_secs(path: &Path) -> u32 {
    let is_video = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "webm" | "mkv" | "mp4" | "mov" | "avi" | "flv" | "m4v"
            )
        });
    if !is_video {
        return lofty::probe::Probe::open(path)
            .ok()
            .and_then(|p| {
                p.options(lofty::config::ParseOptions::new().read_cover_art(false))
                    .read()
                    .ok()
            })
            .map(|tf| tf.properties().duration().as_secs() as u32)
            .unwrap_or(0);
    }
    let mut cmd = std::process::Command::new("ffprobe");
    cmd.args([
        "-v",
        "quiet",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
    ])
    .arg(path)
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| d.round() as u32)
        .unwrap_or(0)
}

pub(super) fn execute_isolated_worker_job(
    track_id: String,
    path: String,
    current_level: i64,
    cached_dur: u32,
    prio: ScanPriority,
    limiter: &ProcessLimiter,
) -> Option<ProcessedTrackOutcome> {
    let path_obj = Path::new(&path);
    if let Some(reason) = check_unreadable_or_zero_byte_file(path_obj) {
        warn!("Quarantining unreadable/zero-byte track {path}: {reason}");
        return Some(ProcessedTrackOutcome {
            update: ScannerRowUpdate::failure(track_id, None, -1),
            hot_cues: None,
            corrupt_issue: Some((path, reason)),
        });
    }
    let is_level_2 = matches!(
        prio,
        ScanPriority::P0Immediate | ScanPriority::P3FullElastic
    );
    if (is_level_2 && current_level >= 2) || (!is_level_2 && current_level >= 1) {
        return None;
    }
    let measured_dur = if cached_dur > 0 {
        0
    } else {
        probe_duration_fast_secs(path_obj)
    };
    let duration_opt = (measured_dur > 0).then_some(measured_dur);

    if is_level_2 {
        match run_isolated_scan_job(|| run_full_pass_on_file(path_obj, None, Some(limiter))) {
            Ok(Ok(res)) => {
                let (update, pins) = ScannerRowUpdate::from_full_pass(track_id, res, duration_opt);
                Some(ProcessedTrackOutcome {
                    update,
                    hot_cues: Some(pins),
                    corrupt_issue: None,
                })
            }
            Ok(Err(e)) => {
                warn!("Full pass failed for {path}: {e}");
                let quarantine = current_level <= 0;
                Some(ProcessedTrackOutcome {
                    update: ScannerRowUpdate::failure(
                        track_id,
                        duration_opt,
                        if quarantine { -1 } else { 2 },
                    ),
                    hot_cues: None,
                    corrupt_issue: quarantine.then(|| (path, format!("DECODE_ERROR: {e}"))),
                })
            }
            Err(panic_err) => {
                warn!("Full pass panicked for {path}: {panic_err}");
                Some(ProcessedTrackOutcome {
                    update: ScannerRowUpdate::failure(track_id, duration_opt, -1),
                    hot_cues: None,
                    corrupt_issue: Some((path, panic_err)),
                })
            }
        }
    } else {
        match run_isolated_scan_job(|| run_fast_scan_on_file(path_obj, None, 320, Some(limiter))) {
            Ok(Ok(res)) => Some(ProcessedTrackOutcome {
                update: ScannerRowUpdate::from_fast_scan(track_id, res, duration_opt),
                hot_cues: None,
                corrupt_issue: None,
            }),
            Ok(Err(e)) => {
                warn!("Fast scan failed for {path}: {e}");
                let quarantine = current_level <= 0;
                Some(ProcessedTrackOutcome {
                    update: ScannerRowUpdate::failure(
                        track_id,
                        duration_opt,
                        if quarantine { -1 } else { 1 },
                    ),
                    hot_cues: None,
                    corrupt_issue: quarantine.then(|| (path, format!("DECODE_ERROR: {e}"))),
                })
            }
            Err(panic_err) => {
                warn!("Fast scan panicked for {path}: {panic_err}");
                Some(ProcessedTrackOutcome {
                    update: ScannerRowUpdate::failure(track_id, duration_opt, -1),
                    hot_cues: None,
                    corrupt_issue: Some((path, panic_err)),
                })
            }
        }
    }
}

fn log_worker_err(op: &str, err: &(impl std::fmt::Display + std::fmt::Debug), bt: bool) {
    crate::libs::diagnostics::record_error(
        "ERROR",
        "scanner_worker",
        op,
        err.to_string(),
        Some(format!("{err:#?}")),
        None,
        bt,
    );
}

pub async fn persist_scanner_db_batch(
    db_state: &crate::plugins::db::DBState,
    corrupt_issues: &[(String, String, String)],
    short_sfx_ids: &[String],
    updates_to_apply: &[ScannerRowUpdate],
) {
    if corrupt_issues.is_empty() && short_sfx_ids.is_empty() && updates_to_apply.is_empty() {
        return;
    }
    let mut db = db_state.get_lock().await;
    for (tid, bp, d) in corrupt_issues {
        if let Err(e) = crate::libs::db_scanner_queries::record_doctor_issue(
            &mut db.connection,
            tid,
            bp,
            "CORRUPT_FILE",
            "error",
            d,
        )
        .await
        {
            log_worker_err("record_doctor_issue", &e, false);
        }
    }
    if !short_sfx_ids.is_empty()
        && let Err(e) = crate::libs::db_scanner_queries::delete_short_sfx_tracks(
            &mut db.connection,
            short_sfx_ids,
        )
        .await
    {
        log_worker_err("delete_short_sfx_tracks", &e, false);
    }
    if !updates_to_apply.is_empty()
        && let Err(e) = crate::libs::db_scanner_queries::apply_scanner_batch_updates(
            &mut db.connection,
            updates_to_apply,
        )
        .await
    {
        log_worker_err("apply_scanner_batch_updates", &e, true);
    }
}
