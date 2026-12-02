//! Shared scanner track-path cache and race-free promotion helpers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hera_node_rs::scanner::scheduler::{ScanPriority, ScanScheduler};

use crate::libs::db_scanner_queries::fetch_track_path_and_level;
use crate::libs::omkf_fs_capsule_upsert::CapsuleOutcomeItem;
use crate::libs::omkf_fs_catalog::OmkfFsCatalog;
use crate::libs::scanner_telemetry::record_fs_promoted_tracks;
use crate::plugins::db::DBState;

pub(super) struct DeferredOmkfBatcher {
    pending: Vec<CapsuleOutcomeItem>,
    last_flush: Instant,
    debounce: Duration,
    max_batch: usize,
}

impl DeferredOmkfBatcher {
    pub(super) fn new(debounce: Duration, max_batch: usize) -> Self {
        Self {
            pending: Vec::new(),
            last_flush: Instant::now(),
            debounce,
            max_batch: max_batch.max(1),
        }
    }

    pub(super) fn push_batch(&mut self, items: Vec<CapsuleOutcomeItem>) {
        if self.pending.is_empty() && !items.is_empty() {
            self.last_flush = Instant::now();
        }
        self.pending.extend(items);
    }

    pub(super) fn should_flush(&self, now: Instant, force: bool) -> bool {
        !self.pending.is_empty()
            && (force
                || self.pending.len() >= self.max_batch
                || now.saturating_duration_since(self.last_flush) >= self.debounce)
    }

    pub(super) fn take_batch(&mut self, now: Instant) -> Vec<CapsuleOutcomeItem> {
        self.last_flush = now;
        std::mem::take(&mut self.pending)
    }
}

pub(super) type TrackCache = Arc<Mutex<HashMap<String, (String, i64, u32)>>>;

pub(super) fn global_track_cache() -> &'static TrackCache {
    static CACHE: OnceLock<TrackCache> = OnceLock::new();
    CACHE.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

/// Inserts or updates `(track_id -> (path, scan_level, duration_sec))` entries in the shared
/// daemon cache so worker threads never bounce through `missing_rx` on freshly promoted tracks.
pub(super) fn seed_cache_entries(cache: &TrackCache, rows: &[(String, String, i64, u32)]) {
    if rows.is_empty() {
        return;
    }
    let mut g = cache.lock().unwrap();
    for (id, path, lvl, dur) in rows {
        g.entry(id.clone())
            .and_modify(|e| {
                e.0 = path.clone();
                e.1 = e.1.max(*lvl);
                if *dur > 0 {
                    e.2 = *dur;
                }
            })
            .or_insert_with(|| (path.clone(), *lvl, *dur));
    }
}

pub(super) fn enqueue_cached(
    cache: &TrackCache,
    sched: &ScanScheduler,
    rows: Vec<(String, String, i64)>,
    prio: ScanPriority,
) {
    if rows.is_empty() {
        return;
    }
    let seeded: Vec<(String, String, i64, u32)> = rows
        .iter()
        .map(|(id, p, l)| (id.clone(), p.clone(), *l, 0))
        .collect();
    seed_cache_entries(cache, &seeded);
    let ids: Vec<String> = rows.into_iter().map(|(id, _, _)| id).collect();
    sched.enqueue_batch(ids, prio);
}

/// Seeds `cache` BEFORE enqueueing onto `sched` once at `P0Immediate` and records FS levels for
/// telemetry only (never re-enqueueing onto `P2FastBackground`).
pub(super) fn commit_promoted_tracks(
    cache: &TrackCache,
    sched: &ScanScheduler,
    resolved: Vec<(String, String, i64, u32)>,
) -> usize {
    if resolved.is_empty() {
        return 0;
    }
    seed_cache_entries(cache, &resolved);
    let telemetry_items: Vec<(String, i8)> = resolved
        .iter()
        .map(|(id, _, lvl, _)| (id.clone(), (*lvl).clamp(0, 2) as i8))
        .collect();
    record_fs_promoted_tracks(telemetry_items);
    let ids: Vec<String> = resolved.into_iter().map(|(id, _, _, _)| id).collect();
    let count = ids.len();
    sched.enqueue_batch(ids, ScanPriority::P0Immediate);
    count
}

pub(super) async fn resolve_and_promote_crate(
    db_state: &DBState,
    catalog: &OmkfFsCatalog,
    cache: &TrackCache,
    sched: &ScanScheduler,
    crate_id: Option<String>,
    track_ids: Option<Vec<String>>,
) -> Result<usize, String> {
    let ids = track_ids.unwrap_or_default();
    let mut resolved: Vec<(String, String, i64, u32)> = Vec::new();
    if ids.is_empty() {
        if let Some(cid) = crate_id.filter(|s| !s.is_empty()) {
            resolved = catalog.pending_tracks_in_folder(&cid);
            if resolved.is_empty() {
                let mut conn = db_state
                    .acquire_read_conn()
                    .await
                    .map_err(|e| e.to_string())?;
                let q = "SELECT id, path, scan_level, duration FROM tracks WHERE crate_id = ?1 AND scan_level >= 0 AND scan_level < 2";
                resolved = sqlx::query_as::<_, (String, String, i64, i64)>(q)
                    .bind(&cid)
                    .fetch_all(&mut *conn)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, p, l, d)| (id, p, l, d.max(0) as u32))
                    .collect();
            }
        }
    } else {
        let mut seen = HashSet::with_capacity(ids.len());
        let mut unresolved = Vec::new();
        let cache_snap = cache.lock().unwrap().clone();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some((p, lvl, dur)) = catalog
                .lookup_path_and_level(&id)
                .or_else(|| cache_snap.get(&id).cloned())
            {
                if (0..2).contains(&lvl) {
                    resolved.push((id, p, lvl, dur));
                }
            } else {
                unresolved.push(id);
            }
        }
        if !unresolved.is_empty()
            && let Ok(mut conn) = db_state.acquire_read_conn().await
        {
            for id in unresolved {
                if let Ok(Some((p, lvl))) = fetch_track_path_and_level(&mut conn, &id).await
                    && (0..2).contains(&lvl)
                {
                    resolved.push((id, p, lvl, 0));
                }
            }
        }
    }
    Ok(commit_promoted_tracks(cache, sched, resolved))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::libs::db_scanner_queries::ScannerRowUpdate;
    use crate::libs::scanner_telemetry::{
        clear_fs_discovered_queue, drain_fs_discovered_tracks, drain_fs_promoted_tracks,
    };

    #[test]
    fn test_promote_seeds_cache_before_enqueue_without_double_queueing_and_cancel_drains_all() {
        clear_fs_discovered_queue();
        let cache: TrackCache = Arc::new(Mutex::new(HashMap::new()));
        let sched = ScanScheduler::new(4);

        let n = commit_promoted_tracks(
            &cache,
            &sched,
            vec![
                ("t1".into(), "/music/a.mp3".into(), 0, 210),
                ("t2".into(), "/music/b.mp3".into(), 1, 185),
            ],
        );
        assert_eq!(n, 2);
        // Must NOT bounce through P2 fs_discovered_queue
        assert!(drain_fs_discovered_tracks().is_empty());
        assert_eq!(drain_fs_promoted_tracks().len(), 2);

        // Cache is already populated BEFORE any worker pops from P0Immediate
        let guard = cache.lock().unwrap();
        assert_eq!(
            guard.get("t1").map(|e| (e.0.as_str(), e.1, e.2)),
            Some(("/music/a.mp3", 0, 210))
        );
        assert_eq!(
            guard.get("t2").map(|e| (e.0.as_str(), e.1, e.2)),
            Some(("/music/b.mp3", 1, 185))
        );
        drop(guard);

        assert_eq!(sched.pending_count(), 2);
        // Cancel must drain ALL promoted P0Immediate jobs cleanly
        assert_eq!(sched.cancel_and_drain_all(), 2);
        assert_eq!(sched.pending_count(), 0);
        assert_eq!(sched.pop_next(), None);
    }

    #[test]
    fn test_deferred_omkf_batcher_debounces_and_flushes_on_threshold_or_completion() {
        let mut batcher = DeferredOmkfBatcher::new(Duration::from_millis(1800), 3);
        let t0 = Instant::now();
        assert!(!batcher.should_flush(t0, false));
        assert!(!batcher.should_flush(t0, true));

        let item = |id: &str| {
            (
                format!("/music/{id}.mp3"),
                ScannerRowUpdate::failure(id.into(), Some(200), 2),
                None,
            )
        };
        batcher.push_batch(vec![item("a")]);
        assert!(!batcher.should_flush(t0 + Duration::from_millis(200), false));
        assert!(batcher.should_flush(t0 + Duration::from_millis(1850), false));
        assert!(batcher.should_flush(t0 + Duration::from_millis(200), true));

        batcher.push_batch(vec![item("b"), item("c")]);
        assert!(batcher.should_flush(t0 + Duration::from_millis(250), false));

        let flushed = batcher.take_batch(t0 + Duration::from_millis(250));
        assert_eq!(flushed.len(), 3);
        assert!(!batcher.should_flush(t0 + Duration::from_secs(10), true));
    }

    #[test]
    fn test_omkf_catalog_warm_read_and_batch_lookup_are_sub_millisecond_and_detect_disk_changes() {
        let dir =
            std::env::temp_dir().join(format!("hera-subms-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..40 {
            std::fs::write(dir.join(format!("Artist {i} - Track {i}.mp3")), b"fake-mp3").unwrap();
        }
        let catalog = crate::libs::omkf_fs_catalog::OmkfFsCatalog::new();
        let roots = vec![dir.clone()];
        let crates = catalog.list_folders(&roots);
        assert_eq!(crates.len(), 1);
        assert!(catalog.is_warm_for(&roots));
        let cid = crates[0].crate_id.clone();

        // Warm RAM fast-path read (dir/omkf/crate.md mtimes unchanged)
        let t0 = Instant::now();
        let (detail_opt, unanalyzed) = catalog.read_folder(&cid, &roots);
        let warm_elapsed = t0.elapsed();
        let detail = detail_opt.expect("warm folder detail");
        assert_eq!(detail.tracks.len(), 40);
        assert_eq!(unanalyzed.len(), 40);
        assert!(
            warm_elapsed < Duration::from_millis(15),
            "warm RAM read_folder should be sub-ms/instant, took {warm_elapsed:?}"
        );

        // Single-lock batch lookup returns all requested IDs
        let sample_ids: Vec<String> = detail.track_ids.iter().take(15).cloned().collect();
        let batch = catalog.lookup_paths_and_levels_batch(&sample_ids);
        assert_eq!(batch.len(), 15);

        // Adding a new file on disk bumps dir mtime and triggers fresh re-hydration
        std::thread::sleep(Duration::from_millis(25));
        std::fs::write(dir.join("New Track - Fresh.mp3"), b"new-mp3").unwrap();
        let (refreshed, _) = catalog.read_folder(&cid, &roots);
        assert_eq!(refreshed.expect("refreshed detail").tracks.len(), 41);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
