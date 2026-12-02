//! Persistent forensic error logging (`logs/hera-errors.log`) and structured crash/error
//! dumps (`logs/dumps/*.dmp.json`) for HERA Desktop.
//!
//! Captures Rust `MuseeksError` failures, unhandled panics, background scanner/SQLite errors,
//! and WebView frontend exceptions without ever recursing into the `log` crate.

use std::backtrace::Backtrace;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri_plugin_log::fern;

const MAX_ERROR_LOG_BYTES: u64 = 5 * 1024 * 1024; // 5 MB
const MAX_DUMP_FILES: usize = 50;
const MAX_BREADCRUMBS: usize = 50;
const DUMP_DEDUP_WINDOW: Duration = Duration::from_secs(2);

static ERROR_SEQ: AtomicU64 = AtomicU64::new(1);

fn io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn breadcrumbs() -> &'static Mutex<VecDeque<String>> {
    static RING: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_BREADCRUMBS)))
}

fn dedup_cache() -> &'static Mutex<HashMap<String, Instant>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone)]
pub struct DiagnosticInput {
    pub severity: String,
    pub subsystem: String,
    pub operation: String,
    pub message: String,
    pub debug_chain: Option<String>,
    pub sqlite_code: Option<String>,
    pub location: Option<String>,
    pub backtrace: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RuntimeSnapshot {
    pub storage_dir: String,
    pub db_bytes: Option<u64>,
    pub wal_bytes: Option<u64>,
    pub shm_bytes: Option<u64>,
    pub scanner_pending: usize,
    pub scanner_in_flight: usize,
    pub deck_playing: bool,
    pub external_booth_mode: bool,
    pub recent_events: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DiagnosticDump {
    pub schema_version: u32,
    pub error_id: String,
    pub timestamp_utc: String,
    pub unix_ms: u64,
    pub app_version: String,
    pub pid: u32,
    pub os: String,
    pub arch: String,
    pub thread_name: String,
    pub severity: String,
    pub subsystem: String,
    pub operation: String,
    pub message: String,
    pub debug_chain: Option<String>,
    pub sqlite_code: Option<String>,
    pub location: Option<String>,
    pub backtrace: Option<String>,
    pub runtime_snapshot: RuntimeSnapshot,
}

pub fn get_logs_dir() -> PathBuf {
    crate::plugins::config::get_storage_dir().join("logs")
}

pub fn push_breadcrumb(entry: String) {
    if let Ok(mut ring) = breadcrumbs().lock() {
        if ring.len() >= MAX_BREADCRUMBS {
            ring.pop_front();
        }
        ring.push_back(entry);
    }
}

pub fn extract_sqlite_code(text: &str) -> Option<String> {
    let marker = "(code: ";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find(')')?;
    let code = rest[..end].trim();
    (!code.is_empty()).then(|| code.to_string())
}

fn format_utc_parts(now: SystemTime) -> (u64, String, String) {
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let unix_ms = dur.as_millis() as u64;

    let days = (total_secs / 86_400) as i64;
    let rem_secs = total_secs % 86_400;
    let hh = rem_secs / 3_600;
    let mm = (rem_secs % 3_600) / 60;
    let ss = rem_secs % 60;

    // Howard Hinnant civil-from-days algorithm (UTC Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    let iso = format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z");
    let compact = format!("{year:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}");
    (unix_ms, iso, compact)
}

fn sanitize_tag(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(28)
        .collect();
    if clean.is_empty() {
        "general".to_string()
    } else {
        clean
    }
}

fn collect_runtime_snapshot(storage_dir: &Path) -> RuntimeSnapshot {
    let file_len = |name: &str| fs::metadata(storage_dir.join(name)).ok().map(|m| m.len());
    let sched = crate::plugins::hera_dj::scanner_v3::global_scheduler();
    let recent_events = breadcrumbs()
        .lock()
        .map(|r| r.iter().cloned().collect())
        .unwrap_or_default();

    RuntimeSnapshot {
        storage_dir: storage_dir.to_string_lossy().into_owned(),
        db_bytes: file_len("hera.db"),
        wal_bytes: file_len("hera.db-wal"),
        shm_bytes: file_len("hera.db-shm"),
        scanner_pending: sched.pending_count(),
        scanner_in_flight: sched.active_count(),
        deck_playing: sched.governor.is_deck_playing(),
        external_booth_mode: sched.governor.is_external_booth_mode(),
        recent_events,
    }
}

fn rotate_error_log_if_needed(log_path: &Path) {
    if fs::metadata(log_path).is_ok_and(|m| m.len() >= MAX_ERROR_LOG_BYTES) {
        let prev_path = log_path.with_extension("prev.log");
        let _ = fs::remove_file(&prev_path);
        let _ = fs::rename(log_path, &prev_path);
    }
}

fn prune_old_dumps(dumps_dir: &Path) {
    let Ok(entries) = fs::read_dir(dumps_dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                let mtime = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(UNIX_EPOCH);
                Some((mtime, p))
            } else {
                None
            }
        })
        .collect();
    if files.len() <= MAX_DUMP_FILES {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    let to_remove = files.len().saturating_sub(MAX_DUMP_FILES);
    for (_, path) in files.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
}

fn should_write_dump(dedup_key: &str, force_dump: bool) -> bool {
    if force_dump {
        return true;
    }
    let Ok(mut cache) = dedup_cache().lock() else {
        return true;
    };
    let now = Instant::now();
    if cache
        .get(dedup_key)
        .is_some_and(|prev| now.duration_since(*prev) < DUMP_DEDUP_WINDOW)
    {
        return false;
    }
    if cache.len() > 256 {
        cache.retain(|_, ts| now.duration_since(*ts) < DUMP_DEDUP_WINDOW);
    }
    cache.insert(dedup_key.to_string(), now);
    true
}

pub fn record_diagnostic_to_dir(
    storage_dir: &Path,
    logs_dir: &Path,
    input: DiagnosticInput,
) -> Option<PathBuf> {
    let _guard = io_lock().lock().ok()?;
    let dumps_dir = logs_dir.join("dumps");
    let _ = fs::create_dir_all(&dumps_dir);

    let seq = ERROR_SEQ.fetch_add(1, Ordering::Relaxed);
    let (unix_ms, timestamp_utc, compact_ts) = format_utc_parts(SystemTime::now());
    let sev_tag = sanitize_tag(&input.severity);
    let sub_tag = sanitize_tag(&input.subsystem);
    let error_id = format!("{sev_tag}-{unix_ms}-{seq}");
    let thread_name = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();

    let sqlite_code = input
        .sqlite_code
        .or_else(|| extract_sqlite_code(&input.message))
        .or_else(|| input.debug_chain.as_deref().and_then(extract_sqlite_code));

    let snapshot = collect_runtime_snapshot(storage_dir);
    let force_dump = matches!(input.severity.as_str(), "PANIC" | "FATAL");
    let dedup_key = format!("{}|{}|{}", input.subsystem, input.operation, input.message);

    let dump_path = if should_write_dump(&dedup_key, force_dump) {
        let filename = format!("{sev_tag}-{compact_ts}-{seq}-{sub_tag}.dmp.json");
        let path = dumps_dir.join(filename);
        let dump = DiagnosticDump {
            schema_version: 1,
            error_id: error_id.clone(),
            timestamp_utc: timestamp_utc.clone(),
            unix_ms,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            pid: std::process::id(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            thread_name: thread_name.clone(),
            severity: input.severity.clone(),
            subsystem: input.subsystem.clone(),
            operation: input.operation.clone(),
            message: input.message.clone(),
            debug_chain: input.debug_chain.clone(),
            sqlite_code: sqlite_code.clone(),
            location: input.location.clone(),
            backtrace: input.backtrace.clone(),
            runtime_snapshot: snapshot,
        };
        if let Ok(json) = serde_json::to_string_pretty(&dump) {
            let _ = fs::write(&path, json);
            prune_old_dumps(&dumps_dir);
            Some(path)
        } else {
            None
        }
    } else {
        None
    };

    let log_path = logs_dir.join("hera-errors.log");
    rotate_error_log_if_needed(&log_path);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let snap = collect_runtime_snapshot(storage_dir);
        let _ = writeln!(
            f,
            "================================================================================"
        );
        let _ = writeln!(
            f,
            "[{timestamp_utc}] [{}] id={error_id} subsystem={} operation={}",
            input.severity, input.subsystem, input.operation
        );
        let _ = writeln!(
            f,
            "App: hera-desktop v{} | PID: {} | OS: {}/{} | Thread: {thread_name}",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        if let Some(ref code) = sqlite_code {
            let _ = writeln!(f, "SQLite Code: {code}");
        }
        if let Some(ref loc) = input.location {
            let _ = writeln!(f, "Location: {loc}");
        }
        let _ = writeln!(f, "Message: {}", input.message);
        if let Some(ref dbg) = input.debug_chain {
            let _ = writeln!(f, "Debug: {dbg}");
        }
        if let Some(ref dp) = dump_path {
            let _ = writeln!(f, "Dump: {}", dp.display());
        } else {
            let _ = writeln!(f, "Dump: (deduplicated within 2s window)");
        }
        let _ = writeln!(
            f,
            "DB/WAL/SHM: db={:?}B wal={:?}B shm={:?}B | Scanner: pending={} in_flight={} deck_playing={} booth_mode={}",
            snap.db_bytes,
            snap.wal_bytes,
            snap.shm_bytes,
            snap.scanner_pending,
            snap.scanner_in_flight,
            snap.deck_playing,
            snap.external_booth_mode
        );
        if let Some(ref bt) = input.backtrace
            && !bt.trim().is_empty()
        {
            let _ = writeln!(f, "Backtrace:\n{bt}");
        }
        let _ = writeln!(
            f,
            "================================================================================"
        );
    }

    dump_path
}

pub fn record_error(
    severity: &str,
    subsystem: &str,
    operation: &str,
    message: impl Into<String>,
    debug_chain: Option<String>,
    sqlite_code: Option<String>,
    include_backtrace: bool,
) -> Option<PathBuf> {
    let storage_dir = crate::plugins::config::get_storage_dir();
    let logs_dir = storage_dir.join("logs");
    let backtrace = include_backtrace.then(|| Backtrace::force_capture().to_string());
    record_diagnostic_to_dir(
        &storage_dir,
        &logs_dir,
        DiagnosticInput {
            severity: severity.to_string(),
            subsystem: subsystem.to_string(),
            operation: operation.to_string(),
            message: message.into(),
            debug_chain,
            sqlite_code,
            location: None,
            backtrace,
        },
    )
}

pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_string());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let bt = Backtrace::force_capture().to_string();
        let storage_dir = crate::plugins::config::get_storage_dir();
        let logs_dir = storage_dir.join("logs");
        let _ = record_diagnostic_to_dir(
            &storage_dir,
            &logs_dir,
            DiagnosticInput {
                severity: "PANIC".to_string(),
                subsystem: "rust_runtime".to_string(),
                operation: "panic_hook".to_string(),
                message: payload,
                debug_chain: Some(info.to_string()),
                sqlite_code: None,
                location,
                backtrace: Some(bt),
            },
        );
        prev(info);
    }));
}

pub fn create_log_dispatch() -> fern::Dispatch {
    fern::Dispatch::new().chain(fern::Output::call(|record| {
        let target = record.target();
        let level = record.level();
        let msg = record.args().to_string();
        let (_, ts, _) = format_utc_parts(SystemTime::now());
        push_breadcrumb(format!("[{ts}][{level}][{target}] {msg}"));

        if level == log::Level::Error {
            let is_webview = target.starts_with("webview");
            let severity = if is_webview {
                "FRONTEND_ERROR"
            } else {
                "ERROR"
            };
            let subsystem = if is_webview { "webview" } else { target };
            let storage_dir = crate::plugins::config::get_storage_dir();
            let logs_dir = storage_dir.join("logs");
            let _ = record_diagnostic_to_dir(
                &storage_dir,
                &logs_dir,
                DiagnosticInput {
                    severity: severity.to_string(),
                    subsystem: subsystem.to_string(),
                    operation: if is_webview {
                        "webview_log_error".to_string()
                    } else {
                        "rust_log_error".to_string()
                    },
                    message: msg,
                    debug_chain: None,
                    sqlite_code: None,
                    location: Some(target.to_string()),
                    backtrace: (!is_webview).then(|| Backtrace::force_capture().to_string()),
                },
            );
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_sqlite_code_parses_sqlx_error_code() {
        assert_eq!(
            extract_sqlite_code("error returned from database: (code: 5) database is locked"),
            Some("5".to_string())
        );
        assert_eq!(extract_sqlite_code("plain error"), None);
    }

    #[test]
    fn test_record_diagnostic_writes_error_log_and_structured_dmp_json() {
        let root = std::env::temp_dir().join(format!(
            "hera_diag_test_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let logs_dir = root.join("logs");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("hera.db"), vec![1_u8; 4096]).unwrap();
        fs::write(root.join("hera.db-wal"), vec![2_u8; 8192]).unwrap();

        push_breadcrumb("[2026-12-02T02:31:28Z][INFO][db] Importing paths".to_string());

        let dump_path = record_diagnostic_to_dir(
            &root,
            &logs_dir,
            DiagnosticInput {
                severity: "ERROR".to_string(),
                subsystem: "database".to_string(),
                operation: "scan_library".to_string(),
                message: "error returned from database: (code: 5) database is locked".to_string(),
                debug_chain: Some("Sqlx(Database(code: 5))".to_string()),
                sqlite_code: None,
                location: Some("plugins/db.rs:150".to_string()),
                backtrace: Some("frame 0: scan_library".to_string()),
            },
        )
        .expect("should create .dmp.json file");

        assert!(dump_path.is_file());
        assert!(dump_path.to_string_lossy().ends_with(".dmp.json"));

        let dump_text = fs::read_to_string(&dump_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&dump_text).unwrap();
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["severity"], "ERROR");
        assert_eq!(parsed["subsystem"], "database");
        assert_eq!(parsed["sqlite_code"], "5");
        assert_eq!(parsed["runtime_snapshot"]["db_bytes"], 4096);
        assert_eq!(parsed["runtime_snapshot"]["wal_bytes"], 8192);
        assert!(
            parsed["runtime_snapshot"]["recent_events"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty())
        );

        let log_text = fs::read_to_string(logs_dir.join("hera-errors.log")).unwrap();
        assert!(log_text.contains("database is locked"));
        assert!(log_text.contains("SQLite Code: 5"));
        assert!(log_text.contains("frame 0: scan_library"));

        // Second identical non-fatal error within 2s is deduplicated for .dmp.json but still logged.
        let second = record_diagnostic_to_dir(
            &root,
            &logs_dir,
            DiagnosticInput {
                severity: "ERROR".to_string(),
                subsystem: "database".to_string(),
                operation: "scan_library".to_string(),
                message: "error returned from database: (code: 5) database is locked".to_string(),
                debug_chain: None,
                sqlite_code: None,
                location: None,
                backtrace: None,
            },
        );
        assert!(second.is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_prune_old_dumps_enforces_retention_cap() {
        let dir = std::env::temp_dir().join(format!(
            "hera_diag_prune_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..55 {
            fs::write(dir.join(format!("err-{i:03}.dmp.json")), "{}").unwrap();
        }
        prune_old_dumps(&dir);
        let remaining = fs::read_dir(&dir).unwrap().count();
        assert_eq!(remaining, MAX_DUMP_FILES);
        let _ = fs::remove_dir_all(&dir);
    }
}
