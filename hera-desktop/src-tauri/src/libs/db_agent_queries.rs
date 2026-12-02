use hera_node_rs::genre_intelligence::{
    BoothGenreFamily, GenreEraProfile, classify_track_genre_and_era,
    compute_genre_era_compatibility,
};
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use super::error::AnyResult;
use super::track::Track;

/// Resolves a track's effective `GenreEraProfile`, preferring fresh high-confidence
/// remix/lexicon/leaf-folder classification (`>= 0.80`) over stale stored DB/OMKF values
/// so previously poisoned acoustic rows self-heal without a full disk rescan.
pub(crate) fn resolve_effective_genre_profile(
    artist: &str,
    title: &str,
    genres: &[String],
    path: &str,
    stored_family: Option<&str>,
    era_hint: Option<u16>,
) -> GenreEraProfile {
    let fresh = classify_track_genre_and_era(artist, title, genres, path, era_hint, None);
    if fresh.family != BoothGenreFamily::Unknown && fresh.confidence >= 0.80 {
        return fresh;
    }
    if let Some(fam) = stored_family.and_then(BoothGenreFamily::from_str_name) {
        let era = era_hint
            .filter(|&y| (1955..=2030).contains(&y))
            .unwrap_or_else(|| fam.default_era_midpoint());
        return GenreEraProfile::from_family(fam, 0.78, era, false, "stored_db");
    }
    fresh
}

pub(crate) fn is_genre_pair_compatible_strict(
    src: &GenreEraProfile,
    artist: &str,
    title: &str,
    path: &str,
    stored_family: Option<&str>,
    era_hint: Option<u16>,
) -> bool {
    if src.family == BoothGenreFamily::Unknown {
        return true;
    }
    let cand = resolve_effective_genre_profile(artist, title, &[], path, stored_family, era_hint);
    compute_genre_era_compatibility(src, &cand, false) >= 0.55
}

pub(crate) type HarmonicSourceTrack<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, Option<u16>);

pub(crate) fn parse_harmonic_source_genre(
    hint: &str,
    lookup_track: Option<HarmonicSourceTrack<'_>>,
) -> Option<GenreEraProfile> {
    if hint.is_empty() {
        return None;
    }
    if let Some((art, tit, path, stored, era)) = lookup_track {
        let p = resolve_effective_genre_profile(art, tit, &[], path, stored, era);
        return (p.family != BoothGenreFamily::Unknown).then_some(p);
    }
    BoothGenreFamily::from_str_name(hint).map(|fam| {
        GenreEraProfile::from_family(fam, 1.0, fam.default_era_midpoint(), false, "spec")
    })
}

pub(crate) fn sort_tracks_by_genre_block_and_camelot(tracks: &mut [Track]) {
    let camelot_tuple = |cam: &str| -> (i32, u8) {
        let t = cam.trim().to_ascii_uppercase();
        let mode = match t.chars().last() {
            Some('A') => 0,
            Some('B') => 1,
            _ => 2,
        };
        let num = t.trim_end_matches(['A', 'B']).parse::<i32>().unwrap_or(99);
        (num, mode)
    };
    let block_of = |t: &Track| -> u8 {
        let artist = if t.album_artist.is_empty() {
            t.artists.first().map(String::as_str).unwrap_or("")
        } else {
            t.album_artist.as_str()
        };
        let b = resolve_effective_genre_profile(
            artist,
            &t.title,
            &t.genres,
            &t.path,
            t.inferred_genre_family.as_deref(),
            t.inferred_era_year.map(|y| y as u16).or(t.year),
        )
        .family
        .macro_block_key();
        if b == 0 { u8::MAX } else { b }
    };
    tracks.sort_by(|a, b| {
        block_of(a)
            .cmp(&block_of(b))
            .then_with(|| {
                camelot_tuple(a.camelot.as_deref().unwrap_or("8A"))
                    .cmp(&camelot_tuple(b.camelot.as_deref().unwrap_or("8A")))
            })
            .then_with(|| {
                let ba = a.bpm.unwrap_or(124.0);
                let bb = b.bpm.unwrap_or(124.0);
                ba.partial_cmp(&bb).unwrap_or(std::cmp::Ordering::Equal)
            })
    });
}

#[derive(Debug, Clone)]
pub struct AgentTrackFilter {
    pub query: Option<String>,
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    pub camelots: Vec<String>,
    pub genre_family: Option<String>,
    pub era_min: Option<i64>,
    pub era_max: Option<i64>,
    pub include_mixes_over_10m: bool,
    pub limit: usize,
}

impl Default for AgentTrackFilter {
    fn default() -> Self {
        Self {
            query: None,
            bpm_min: None,
            bpm_max: None,
            camelots: Vec::new(),
            genre_family: None,
            era_min: None,
            era_max: None,
            include_mixes_over_10m: false,
            limit: 200,
        }
    }
}

fn normalize_agent_track(mut track: Track) -> Track {
    if track.bpm.is_some_and(|b| b <= 0.0) {
        track.bpm = None;
    }
    if track.camelot.as_deref() == Some("") {
        track.camelot = None;
    }
    track
}

/// Counts workable library tracks (`scan_level >= 0`, `has_audio_skips = 0`, and `< 10m` unless
/// `include_mixes_over_10m` is requested) in `< 1 ms`.
pub async fn count_agent_workable_tracks(
    conn: &mut SqliteConnection,
    include_mixes_over_10m: bool,
) -> AnyResult<usize> {
    let sql = if include_mixes_over_10m {
        "SELECT COUNT(*) FROM tracks WHERE scan_level >= 0 AND has_audio_skips = 0"
    } else {
        "SELECT COUNT(*) FROM tracks WHERE scan_level >= 0 AND has_audio_skips = 0 AND is_mix_over_10m = 0 AND (duration = 0 OR duration <= 600)"
    };
    let (cnt,): (i64,) = sqlx::query_as(sql).fetch_one(conn).await?;
    Ok(cnt.max(0) as usize)
}

/// Executes `< 1 ms` indexed SQLite retrieval over `tracks` using `idx_tracks_harmonic (camelot, bpm)`
/// while strictly excluding quarantined (`scan_level < 0`) and scratched (`has_audio_skips = 1`) files.
pub async fn query_agent_tracks_filtered(
    conn: &mut SqliteConnection,
    filter: &AgentTrackFilter,
) -> AnyResult<Vec<Track>> {
    let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT
            id, path, title, album, album_artist, artists, genres, year, duration,
            track_no, track_of, disk_no, disk_of, is_compilation, bpm, camelot,
            energy, hera_seal, is_video, scan_level, is_transition_candidate,
            is_fake_320kbps, NULL AS waveform_peaks_blob, is_mix_over_10m,
            has_audio_skips, is_variable_bpm, entry_bpm, exit_bpm, hot_cues,
            replay_gain_db, loudness_lufs, has_intro_vocals, has_outro_vocals,
            is_own_production, has_bpm_trust_diff, waveform_peaks_b64,
            embedding_64d_b64, inferred_genre_family, inferred_era_year,
            partial_hash_64kb, file_size_bytes, legacy_bpm, bitrate_kbps, sample_rate_hz
         FROM tracks
         WHERE scan_level >= 0 AND has_audio_skips = 0",
    );

    if !filter.include_mixes_over_10m {
        qb.push(" AND is_mix_over_10m = 0 AND (duration = 0 OR duration <= 600)");
    }

    let clean_camelots: Vec<String> = filter
        .camelots
        .iter()
        .map(|c| c.trim().to_ascii_uppercase())
        .filter(|c| !c.is_empty())
        .collect();
    if clean_camelots.len() == 1 {
        qb.push(" AND camelot = ");
        qb.push_bind(clean_camelots[0].clone());
    } else if clean_camelots.len() > 1 {
        qb.push(" AND camelot IN (");
        let mut sep = qb.separated(", ");
        for cam in clean_camelots {
            sep.push_bind(cam);
        }
        sep.push_unseparated(")");
    }

    if let Some(min_bpm) = filter.bpm_min {
        qb.push(" AND bpm >= ");
        qb.push_bind(min_bpm);
    }
    if let Some(max_bpm) = filter.bpm_max {
        qb.push(" AND bpm <= ");
        qb.push_bind(max_bpm);
    }

    let target_genre_prof = filter
        .genre_family
        .as_deref()
        .and_then(BoothGenreFamily::from_str_name)
        .map(|fam| {
            let era = filter
                .era_max
                .or(filter.era_min)
                .map(|y| y as u16)
                .unwrap_or_else(|| fam.default_era_midpoint());
            GenreEraProfile::from_family(fam, 1.0, era, false, "query_filter")
        });
    if target_genre_prof.is_none()
        && let Some(ref gf) = filter.genre_family
    {
        let trimmed = gf.trim().to_lowercase();
        if !trimmed.is_empty() {
            let like_pat = format!("%{trimmed}%");
            qb.push(" AND (LOWER(COALESCE(inferred_genre_family, '')) LIKE ");
            qb.push_bind(like_pat.clone());
            qb.push(" OR LOWER(genres) LIKE ");
            qb.push_bind(like_pat.clone());
            qb.push(" OR LOWER(path) LIKE ");
            qb.push_bind(like_pat);
            qb.push(")");
        }
    }

    if let Some(era_min) = filter.era_min {
        qb.push(" AND COALESCE(inferred_era_year, year) >= ");
        qb.push_bind(era_min);
    }
    if let Some(era_max) = filter.era_max {
        qb.push(" AND COALESCE(inferred_era_year, year) <= ");
        qb.push_bind(era_max);
    }

    if let Some(ref raw_q) = filter.query {
        let q = raw_q.trim().to_lowercase();
        if !q.is_empty() {
            let pat = format!("%{q}%");
            qb.push(" AND (LOWER(title) LIKE ");
            qb.push_bind(pat.clone());
            qb.push(" OR LOWER(album_artist) LIKE ");
            qb.push_bind(pat.clone());
            qb.push(" OR LOWER(artists) LIKE ");
            qb.push_bind(pat.clone());
            qb.push(" OR LOWER(album) LIKE ");
            qb.push_bind(pat.clone());
            qb.push(" OR LOWER(genres) LIKE ");
            qb.push_bind(pat);
            qb.push(")");
        }
    }

    let effective_limit = if filter.limit == 0 {
        200
    } else {
        filter.limit.clamp(1, 1000)
    };
    let sql_limit = if target_genre_prof.is_some() {
        (effective_limit.saturating_mul(6)).clamp(200, 2000) as i64
    } else {
        effective_limit as i64
    };
    qb.push(" ORDER BY camelot ASC, bpm ASC LIMIT ");
    qb.push_bind(sql_limit);

    let rows: Vec<Track> = qb.build_query_as::<Track>().fetch_all(conn).await?;
    let mut normalized: Vec<Track> = rows.into_iter().map(normalize_agent_track).collect();
    if let Some(ref target) = target_genre_prof {
        normalized.retain(|t| {
            let artist = if t.album_artist.is_empty() {
                t.artists.first().map(String::as_str).unwrap_or("")
            } else {
                t.album_artist.as_str()
            };
            let era_hint = t.inferred_era_year.map(|y| y as u16).or(t.year);
            let prof = resolve_effective_genre_profile(
                artist,
                &t.title,
                &t.genres,
                &t.path,
                t.inferred_genre_family.as_deref(),
                era_hint,
            );
            compute_genre_era_compatibility(target, &prof, false) >= 0.55
        });
        normalized.truncate(effective_limit);
    }
    Ok(normalized)
}
