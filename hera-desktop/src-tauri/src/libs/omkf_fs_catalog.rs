//! In-memory hierarchical OMKF Filesystem Catalog (`Config.library_folders` + `.hera/tracks.omkf`).
//!
//! Designed for sub-millisecond UI reads: disk hydration never holds `inner.write()`, warm
//! `read_folder` serves directly from RAM when `(dir, tracks.omkf, crate.md)` mtimes match,
//! and concurrent `ensure_roots` calls share a single walk via `refresh_lock`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};

use hera_ipc::dj_types::{FolderCrateDetail, FolderCrateSummary};

use super::omkf_fs_capsule_upsert::{deduplicate_roots, dir_omkf_stamp, norm_cmp_key};
use super::omkf_fs_hydrate::{CatalogTrackRecord, hydrate_directory};
use super::omkf_fs_search::{
    assign_global_copy_counts, query_harmonic_candidates, search_catalog_deduplicated,
};
use super::omkf_fs_walk::{
    build_cached_folder_detail, commit_hydrated_folder_into_inner, walk_folder_tree,
};
use super::track::Track;

#[derive(Debug, Clone)]
pub(crate) struct CatalogFolderNode {
    pub dir: PathBuf,
    pub summary: FolderCrateSummary,
    pub rules_md: String,
    pub ledger: Vec<String>,
    pub from_omkf: bool,
    pub stamp: (i64, i64, i64),
    pub child_ids: Vec<String>,
    pub track_ids: Vec<String>,
}

#[derive(Default)]
pub(crate) struct CatalogInner {
    pub roots_sig: Vec<String>,
    pub stale: bool,
    pub folders_order: Vec<String>,
    pub folders_by_id: HashMap<String, CatalogFolderNode>,
    pub crate_id_by_norm_path: HashMap<String, String>,
    pub tracks_by_id: HashMap<String, CatalogTrackRecord>,
}

pub struct OmkfFsCatalog {
    refresh_lock: Mutex<()>,
    pub(crate) inner: RwLock<CatalogInner>,
}

impl Default for OmkfFsCatalog {
    fn default() -> Self {
        Self::new()
    }
}

pub fn global_omkf_catalog() -> &'static OmkfFsCatalog {
    static CATALOG: OnceLock<OmkfFsCatalog> = OnceLock::new();
    CATALOG.get_or_init(OmkfFsCatalog::new)
}

fn roots_signature(roots: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let deduped = deduplicate_roots(roots);
    let sig = deduped.iter().map(|p| norm_cmp_key(p)).collect();
    (deduped, sig)
}

impl OmkfFsCatalog {
    pub fn new() -> Self {
        Self {
            refresh_lock: Mutex::new(()),
            inner: RwLock::new(CatalogInner::default()),
        }
    }

    pub fn mark_stale(&self) {
        if let Ok(mut g) = self.inner.write() {
            g.stale = true;
        }
    }

    pub fn is_warm_for(&self, roots: &[PathBuf]) -> bool {
        let (_, sig) = roots_signature(roots);
        self.inner
            .read()
            .map(|g| !g.stale && g.roots_sig == sig)
            .unwrap_or(false)
    }

    pub fn ensure_roots(&self, roots: &[PathBuf]) {
        let (deduped, sig) = roots_signature(roots);
        let is_fresh = || {
            self.inner
                .read()
                .map(|g| !g.stale && g.roots_sig == sig)
                .unwrap_or(false)
        };
        if is_fresh() {
            return;
        }
        let _refresh_guard = self.refresh_lock.lock().unwrap();
        if is_fresh() {
            return;
        }
        let mut next = CatalogInner {
            roots_sig: sig,
            stale: false,
            ..Default::default()
        };
        for root in deduped {
            let root_label = root
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Raíz")
                .to_string();
            let _ = walk_folder_tree(&root, None, root_label, 0, &mut next);
        }
        assign_global_copy_counts(&mut next.tracks_by_id);
        if let Ok(mut g) = self.inner.write() {
            *g = next;
        }
    }

    pub fn invalidate_folder_path(&self, dir: &Path) {
        self.invalidate_folder_paths(&[dir.to_path_buf()]);
    }

    /// Re-hydrates modified folders outside `inner.write()` so UI readers never block on disk I/O.
    pub fn invalidate_folder_paths(&self, dirs: &[PathBuf]) {
        let mut jobs = Vec::with_capacity(dirs.len());
        let mut mark_stale = false;
        if let Ok(g) = self.inner.read() {
            for dir in dirs {
                let cid_opt = g.crate_id_by_norm_path.get(&norm_cmp_key(dir)).cloned();
                let Some(cid) = cid_opt.filter(|_| dir.is_dir()) else {
                    mark_stale = true;
                    continue;
                };
                if let Some(old) = g.folders_by_id.get(&cid) {
                    jobs.push((
                        cid,
                        old.dir.clone(),
                        old.summary.parent_crate_id.clone(),
                        old.summary.rel_path.clone(),
                        old.summary.depth,
                        old.child_ids.len(),
                    ));
                } else {
                    mark_stale = true;
                }
            }
        }
        let hydrated: Vec<_> = jobs
            .into_iter()
            .map(|(cid, dir, pid, rel, depth, subs)| {
                let stamp = dir_omkf_stamp(&dir);
                let hyd = hydrate_directory(&dir, &cid, pid, rel, depth, subs);
                (cid, stamp, hyd)
            })
            .collect();
        let Ok(mut g) = self.inner.write() else {
            return;
        };
        if mark_stale {
            g.stale = true;
        }
        let mut any = false;
        for (cid, stamp, hyd) in hydrated {
            if let Some(old_tids) = g.folders_by_id.get(&cid).map(|n| n.track_ids.clone()) {
                for tid in old_tids {
                    g.tracks_by_id.remove(&tid);
                }
            }
            let mut tids = Vec::with_capacity(hyd.records.len());
            for r in hyd.records {
                tids.push(r.dto.id.clone());
                g.tracks_by_id.insert(r.dto.id.clone(), r);
            }
            if let Some(n) = g.folders_by_id.get_mut(&cid) {
                n.summary = hyd.summary;
                n.rules_md = hyd.rules_md;
                n.ledger = hyd.ledger;
                n.from_omkf = hyd.from_omkf;
                n.stamp = stamp;
                n.track_ids = tids;
            }
            any = true;
        }
        if any {
            assign_global_copy_counts(&mut g.tracks_by_id);
        }
    }

    pub fn list_folders(&self, roots: &[PathBuf]) -> Vec<FolderCrateSummary> {
        self.ensure_roots(roots);
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        g.folders_order
            .iter()
            .filter_map(|cid| g.folders_by_id.get(cid).map(|n| n.summary.clone()))
            .collect()
    }

    pub fn read_folder(
        &self,
        query_or_crate_id: &str,
        roots: &[PathBuf],
    ) -> (Option<FolderCrateDetail>, Vec<(String, String)>) {
        self.ensure_roots(roots);
        if let Some(q) = query_or_crate_id.strip_prefix("__search__:") {
            return self.inner.read().map_or((None, Vec::new()), |g| {
                (Some(search_catalog_deduplicated(&g, q, 200)), Vec::new())
            });
        }
        if let Some(spec) = query_or_crate_id.strip_prefix("__harmonic__:") {
            return self.inner.read().map_or((None, Vec::new()), |g| {
                (query_harmonic_candidates(&g, spec, 60), Vec::new())
            });
        }
        let Some(node) = self
            .inner
            .read()
            .ok()
            .and_then(|g| g.folders_by_id.get(query_or_crate_id).cloned())
        else {
            return (None, Vec::new());
        };
        let online = node.dir.is_dir();
        let disk_stamp = if online {
            dir_omkf_stamp(&node.dir)
        } else {
            (0, 0, 0)
        };
        if online
            && disk_stamp == node.stamp
            && let Ok(g) = self.inner.read()
        {
            let (detail, unanalyzed) = build_cached_folder_detail(&g, node);
            return (Some(detail), unanalyzed);
        }
        let hyd = hydrate_directory(
            &node.dir,
            query_or_crate_id,
            node.summary.parent_crate_id.clone(),
            node.summary.rel_path.clone(),
            node.summary.depth,
            node.child_ids.len(),
        );
        let Ok(mut g) = self.inner.write() else {
            return (None, Vec::new());
        };
        let (detail, unanalyzed) = commit_hydrated_folder_into_inner(
            &mut g,
            query_or_crate_id,
            &node.track_ids,
            &node.child_ids,
            disk_stamp,
            hyd,
            online,
        );
        (Some(detail), unanalyzed)
    }

    pub fn get_tracks_by_ids(&self, ids: &[String]) -> Vec<Track> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| g.tracks_by_id.get(id).map(CatalogTrackRecord::to_track))
            .collect()
    }

    pub fn lookup_path_and_level(&self, track_id: &str) -> Option<(String, i64, u32)> {
        let g = self.inner.read().ok()?;
        let d = &g.tracks_by_id.get(track_id)?.dto;
        Some((d.path.clone(), i64::from(d.scan_level), d.duration_sec))
    }

    /// Batch lookup under a single `read()` lock so viewport boosting never loops lock acquisitions.
    pub fn lookup_paths_and_levels_batch(
        &self,
        track_ids: &[String],
    ) -> Vec<(String, String, i64, u32)> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        track_ids
            .iter()
            .filter_map(|id| {
                let d = &g.tracks_by_id.get(id)?.dto;
                Some((
                    id.clone(),
                    d.path.clone(),
                    i64::from(d.scan_level),
                    d.duration_sec,
                ))
            })
            .collect()
    }

    pub fn pending_tracks_in_folder(&self, crate_id: &str) -> Vec<(String, String, i64, u32)> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        g.folders_by_id
            .get(crate_id)
            .into_iter()
            .flat_map(|n| &n.track_ids)
            .filter_map(|id| g.tracks_by_id.get(id))
            .filter(|r| (0..2).contains(&r.dto.scan_level))
            .map(|r| {
                let d = &r.dto;
                (
                    d.id.clone(),
                    d.path.clone(),
                    i64::from(d.scan_level),
                    d.duration_sec,
                )
            })
            .collect()
    }

    pub(crate) fn folder_path_for_crate_id(
        &self,
        crate_id: &str,
        roots: &[PathBuf],
    ) -> Option<PathBuf> {
        self.ensure_roots(roots);
        self.inner
            .read()
            .ok()?
            .folders_by_id
            .get(crate_id)
            .map(|n| n.dir.clone())
    }
}
