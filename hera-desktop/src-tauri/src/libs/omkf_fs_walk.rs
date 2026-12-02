//! Tree walking, RAM fast-path folder detail builder, and atomic folder commit helpers
//! for `OmkfFsCatalog` (keeping `omkf_fs_catalog.rs` lean and lock-free during disk I/O).

use std::path::{Path, PathBuf};

use hera_ipc::dj_types::{FolderCrateDetail, OmkfFsTrackDto};

use super::omkf_fs_capsule_upsert::{dir_omkf_stamp, norm_cmp_key};
use super::omkf_fs_catalog::{CatalogFolderNode, CatalogInner};
use super::omkf_fs_hydrate::{HydratedDir, hydrate_directory};
use super::omkf_fs_search::assign_global_copy_counts;
use super::omkf_sync::compute_folder_crate_id;
use crate::plugins::hera_dj::workability::is_junk_system_directory;

fn should_skip_dir_name(name: &str, full_path: &Path) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("__macosx")
        || name.eq_ignore_ascii_case("$recycle.bin")
        || name.eq_ignore_ascii_case("system volume information")
        || name.eq_ignore_ascii_case("node_modules")
        || is_junk_system_directory(full_path)
}

pub(crate) fn walk_folder_tree(
    dir: &Path,
    parent_id: Option<String>,
    rel_path: String,
    depth: usize,
    inner: &mut CatalogInner,
) -> Option<String> {
    let cid = compute_folder_crate_id(dir);
    let slot_idx = inner.folders_order.len();
    inner.folders_order.push(cid.clone());

    let mut subdirs: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_dir() {
                return None;
            }
            let nm = e.file_name().to_string_lossy().into_owned();
            (!should_skip_dir_name(&nm, &p)).then_some((nm, p))
        })
        .collect();
    subdirs.sort_by_key(|a| a.0.to_ascii_lowercase());

    let mut child_ids = Vec::new();
    for (nm, sub_p) in subdirs {
        let child_rel = format!("{rel_path}/{nm}");
        if let Some(sub_cid) =
            walk_folder_tree(&sub_p, Some(cid.clone()), child_rel, depth + 1, inner)
        {
            child_ids.push(sub_cid);
        }
    }

    let stamp = dir_omkf_stamp(dir);
    let hyd = hydrate_directory(dir, &cid, parent_id, rel_path, depth, child_ids.len());
    if depth > 0 && hyd.records.is_empty() && child_ids.is_empty() {
        inner.folders_order.truncate(slot_idx);
        return None;
    }

    let mut track_ids = Vec::with_capacity(hyd.records.len());
    for r in hyd.records {
        track_ids.push(r.dto.id.clone());
        inner.tracks_by_id.insert(r.dto.id.clone(), r);
    }
    inner
        .crate_id_by_norm_path
        .insert(norm_cmp_key(dir), cid.clone());
    inner.folders_by_id.insert(
        cid.clone(),
        CatalogFolderNode {
            dir: dir.to_path_buf(),
            summary: hyd.summary,
            rules_md: hyd.rules_md,
            ledger: hyd.ledger,
            from_omkf: hyd.from_omkf,
            stamp,
            child_ids,
            track_ids,
        },
    );
    Some(cid)
}

/// Serves `FolderCrateDetail` purely from RAM under a shared `read()` lock (`< 0.2 ms`).
pub(crate) fn build_cached_folder_detail(
    g: &CatalogInner,
    node: CatalogFolderNode,
) -> (FolderCrateDetail, Vec<(String, String)>) {
    let mut tracks = Vec::with_capacity(node.track_ids.len());
    let mut unanalyzed = Vec::new();
    for tid in &node.track_ids {
        if let Some(rec) = g.tracks_by_id.get(tid) {
            if rec.dto.scan_level == 0 {
                unanalyzed.push((rec.dto.id.clone(), rec.dto.path.clone()));
            }
            tracks.push(rec.dto.clone());
        }
    }
    let subfolders = node
        .child_ids
        .iter()
        .filter_map(|cid| g.folders_by_id.get(cid).map(|cn| cn.summary.clone()))
        .collect();
    let detail = FolderCrateDetail {
        summary: node.summary,
        rules_markdown: node.rules_md,
        ledger_entries: node.ledger,
        track_ids: node.track_ids,
        hydrated_from_omkf: node.from_omkf,
        disk_online: true,
        subfolders,
        tracks,
    };
    (detail, unanalyzed)
}

/// Swaps a pre-hydrated folder into `CatalogInner` under a short `write()` lock (`< 0.1 ms`).
pub(crate) fn commit_hydrated_folder_into_inner(
    g: &mut CatalogInner,
    crate_id: &str,
    old_track_ids: &[String],
    child_ids: &[String],
    disk_stamp: (i64, i64, i64),
    hyd: HydratedDir,
    online: bool,
) -> (FolderCrateDetail, Vec<(String, String)>) {
    for old_tid in old_track_ids {
        g.tracks_by_id.remove(old_tid);
    }
    let mut track_ids = Vec::with_capacity(hyd.records.len());
    for r in hyd.records {
        track_ids.push(r.dto.id.clone());
        g.tracks_by_id.insert(r.dto.id.clone(), r);
    }
    assign_global_copy_counts(&mut g.tracks_by_id);

    let mut tracks: Vec<OmkfFsTrackDto> = Vec::with_capacity(track_ids.len());
    for tid in &track_ids {
        if let Some(rec) = g.tracks_by_id.get(tid) {
            tracks.push(rec.dto.clone());
        }
    }
    let subfolders = child_ids
        .iter()
        .filter_map(|cid| g.folders_by_id.get(cid).map(|cn| cn.summary.clone()))
        .collect();
    if let Some(n) = g.folders_by_id.get_mut(crate_id) {
        n.summary = hyd.summary.clone();
        n.rules_md = hyd.rules_md.clone();
        n.ledger = hyd.ledger.clone();
        n.from_omkf = hyd.from_omkf;
        n.stamp = disk_stamp;
        n.track_ids = track_ids.clone();
    }
    let detail = FolderCrateDetail {
        summary: hyd.summary,
        rules_markdown: hyd.rules_md,
        ledger_entries: hyd.ledger,
        track_ids,
        hydrated_from_omkf: hyd.from_omkf,
        disk_online: online,
        subfolders,
        tracks,
    };
    (detail, hyd.unanalyzed)
}
