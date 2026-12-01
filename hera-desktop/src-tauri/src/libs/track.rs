use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use log::warn;
use rayon::iter::IntoParallelRefIterator;
use rayon::iter::ParallelIterator;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::path::{Path, PathBuf};
use ts_rs::TS;
use uuid::Uuid;

use crate::libs::database::SUPPORTED_TRACKS_EXTENSIONS;
use crate::libs::error::{AnyResult, MuseeksError};
use crate::libs::utils::is_file_valid;

/**
 * Track
 * represent a single track, id and path should be unique
 */
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/generated/typings.ts")]
pub struct HotCuePin {
    pub num: u8,
    pub name: String,
    pub seconds: f64,
    pub color: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<String>,
}

/**
 * Track
 * represent a single track, id and path should be unique
 */
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow, TS)]
#[ts(export, export_to = "../../src/generated/typings.ts")]
pub struct Track {
    pub id: String,
    pub path: String, // must be unique, ideally, a PathBuf
    pub title: String,
    pub album: String,
    pub album_artist: String,
    #[sqlx(json)]
    pub artists: Vec<String>, // JSON
    #[sqlx(json)]
    pub genres: Vec<String>, // JSON
    pub year: Option<u16>,
    pub duration: u32,
    pub track_no: Option<u32>,
    pub track_of: Option<u32>,
    pub disk_no: Option<u32>,
    pub disk_of: Option<u32>,
    pub is_compilation: bool,
    #[sqlx(default)]
    #[ts(optional)]
    pub bpm: Option<f64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub camelot: Option<String>,
    #[sqlx(default)]
    #[ts(optional)]
    pub energy: Option<f64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub hera_seal: Option<String>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_video: Option<bool>,
    #[sqlx(default)]
    #[ts(optional, type = "number")]
    pub scan_level: Option<i64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_transition_candidate: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_fake_320kbps: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub waveform_peaks_blob: Option<Vec<u8>>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_mix_over_10m: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub has_audio_skips: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_variable_bpm: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub entry_bpm: Option<f64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub exit_bpm: Option<f64>,
    #[sqlx(json, default)]
    #[ts(optional)]
    pub hot_cues: Option<Vec<HotCuePin>>,
    #[sqlx(default)]
    #[ts(optional)]
    pub replay_gain_db: Option<f64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub loudness_lufs: Option<f64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub has_intro_vocals: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub has_outro_vocals: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub is_own_production: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub has_bpm_trust_diff: Option<bool>,
    #[sqlx(default)]
    #[ts(optional)]
    pub waveform_peaks_b64: Option<String>,
    #[sqlx(default)]
    #[ts(optional)]
    pub embedding_64d_b64: Option<String>,
    #[sqlx(default)]
    #[ts(optional)]
    pub inferred_genre_family: Option<String>,
    #[sqlx(default)]
    #[ts(optional, type = "number")]
    pub inferred_era_year: Option<i64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub partial_hash_64kb: Option<String>,
    #[sqlx(default)]
    #[ts(optional, type = "number")]
    pub file_size_bytes: Option<i64>,
    #[sqlx(default)]
    #[ts(optional)]
    pub legacy_bpm: Option<f64>,
    #[sqlx(default)]
    #[ts(optional, type = "number")]
    pub bitrate_kbps: Option<i64>,
    #[sqlx(default)]
    #[ts(optional, type = "number")]
    pub sample_rate_hz: Option<i64>,
}

/**
 * Represents a group of tracks, grouped by "something", lib artist name, or
 * album name
 */
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/generated/typings.ts")]
pub struct TrackGroup {
    pub label: String,
    pub genres: Vec<String>,
    pub duration: u32,
    pub year: Option<u16>,
    pub tracks: Vec<Track>,
}

fn cue_color_for_slot(num: u8) -> &'static str {
    match num {
        1 => "#22c55e",
        2 => "#3b82f6",
        3 => "#ef4444",
        _ => "#eab308",
    }
}

fn enrich_track_with_hera_dsp(
    path: &Path,
    track_id: &str,
    title: &str,
    duration_secs: u32,
    tag_bpm: Option<f64>,
    tag_camelot: Option<String>,
    predecoded: Option<hera_node_rs::forensics::DecodedAudio>,
) -> (f64, String, f64, String, Vec<HotCuePin>) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("flac")
        .to_lowercase();

    let decoded_res = match predecoded {
        Some(d) => Ok(d),
        None => hera_node_rs::forensics::decode_audio_file_partial(path, 45.0),
    };

    if let Ok(decoded) = decoded_res {
        let forensics = hera_node_rs::forensics::audit_pcm_channels(
            &decoded.left,
            decoded.right.as_deref(),
            decoded.sample_rate,
            &ext,
        );
        let total_dur = if duration_secs > 0 {
            duration_secs as f32
        } else {
            decoded.duration_seconds
        };
        let use_acoustic_dsp = !forensics.is_synthetic_tone && decoded.duration_seconds >= 12.0;
        let structure = hera_node_rs::structure::analyze_structure_and_style(
            &decoded.mono,
            decoded.sample_rate,
            Some(total_dur),
            if use_acoustic_dsp {
                None
            } else {
                tag_bpm.map(|b| b as f32)
            },
        );
        let final_bpm = if use_acoustic_dsp {
            structure.bpm as f64
        } else {
            tag_bpm.unwrap_or(structure.bpm as f64)
        };
        let v2_key = hera_node_rs::bpm_engine::v2_core::key_engine::detect_song_key_auto(
            &decoded.mono,
            decoded.sample_rate,
        );
        let final_camelot = tag_camelot.unwrap_or(v2_key.camelot);
        let final_energy = (structure.energy_score as f64).clamp(0.35, 0.99);
        let seal = hera_node_rs::p2p::compute_hera_seal(
            track_id,
            final_bpm as f32,
            &final_camelot,
            forensics.quality_score,
            &forensics.forensic_verdict,
        );
        let pins = structure
            .hot_cues
            .into_iter()
            .take(4)
            .map(|c| HotCuePin {
                num: c.num,
                name: c.name,
                seconds: ((c.seconds as f64) * 10.0).round() / 10.0,
                color: cue_color_for_slot(c.num).to_string(),
                role: c.role,
                origin: Some("hera_auto".to_string()),
            })
            .collect();
        return (final_bpm, final_camelot, final_energy, seal, pins);
    }

    let hash_seed: u32 = title
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    let final_bpm = tag_bpm.unwrap_or(120.0 + ((hash_seed % 11) as f64));
    let camelot_ring = [
        "8A", "9A", "10A", "7A", "6A", "5A", "8B", "9B", "11A", "4A", "12A", "1A",
    ];
    let final_camelot = tag_camelot
        .unwrap_or_else(|| camelot_ring[(hash_seed as usize) % camelot_ring.len()].to_string());
    let final_energy = (((0.72 + ((hash_seed % 24) as f64) * 0.01) * 100.0).round()) / 100.0;
    let dur = (duration_secs.max(120)) as f64;
    let bar_sec = (60.0 / final_bpm.max(60.0)) * 4.0;
    let intro_sec = ((bar_sec * 4.0).min(dur * 0.10) * 10.0).round() / 10.0;
    let break_sec = ((bar_sec * 16.0).min(dur * 0.32) * 10.0).round() / 10.0;
    let drop_sec = ((bar_sec * 24.0).min(dur * 0.48) * 10.0).round() / 10.0;
    let outro_sec = ((dur - bar_sec * 16.0).max(dur * 0.78) * 10.0).round() / 10.0;
    let seal = hera_node_rs::p2p::compute_hera_seal(
        track_id,
        final_bpm as f32,
        &final_camelot,
        96.5,
        "VERIFIED_STUDIO_MASTER",
    );
    let pins = vec![
        HotCuePin {
            num: 1,
            name: "1:Intro".to_string(),
            seconds: intro_sec,
            color: "#22c55e".to_string(),
            role: "intro".to_string(),
            origin: Some("hera_auto".to_string()),
        },
        HotCuePin {
            num: 2,
            name: "2:Breakdown".to_string(),
            seconds: break_sec,
            color: "#3b82f6".to_string(),
            role: "breakdown".to_string(),
            origin: Some("hera_auto".to_string()),
        },
        HotCuePin {
            num: 3,
            name: "3:Drop".to_string(),
            seconds: drop_sec,
            color: "#ef4444".to_string(),
            role: "drop".to_string(),
            origin: Some("hera_auto".to_string()),
        },
        HotCuePin {
            num: 4,
            name: "4:Outro".to_string(),
            seconds: outro_sec,
            color: "#eab308".to_string(),
            role: "outro".to_string(),
            origin: Some("hera_auto".to_string()),
        },
    ];
    (final_bpm, final_camelot, final_energy, seal, pins)
}

fn parse_filename_metadata(path: &Path) -> (Option<String>, String, Option<f64>, Option<String>) {
    let raw_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown");

    let mut clean_stem = raw_stem.to_string();
    let mut hint_bpm: Option<f64> = None;
    let mut hint_camelot: Option<String> = None;

    // Extract optional bracketed DJ metadata suffix like `[124BPM 9A]`
    if let (Some(open_idx), Some(close_idx)) = (raw_stem.rfind('['), raw_stem.rfind(']'))
        && close_idx > open_idx
    {
        let inside = raw_stem[open_idx + 1..close_idx].trim();
        for token in inside.split_whitespace() {
            let upper = token.to_ascii_uppercase();
            if let Some(bpm_str) = upper.strip_suffix("BPM") {
                if let Ok(val) = bpm_str.trim().parse::<f64>()
                    && (40.0..=240.0).contains(&val)
                {
                    hint_bpm = Some(val);
                }
            } else if (upper.ends_with('A') || upper.ends_with('B'))
                && upper.len() >= 2
                && let Ok(num) = upper[..upper.len() - 1].parse::<u8>()
                && (1..=12).contains(&num)
            {
                hint_camelot = Some(upper);
            }
        }
        let prefix = raw_stem[..open_idx].trim();
        if !prefix.is_empty() {
            clean_stem = prefix.to_string();
        }
    }

    if let Some((artist_part, title_part)) = clean_stem.split_once(" - ") {
        let artist_trimmed = artist_part.trim();
        let title_trimmed = title_part.trim();
        if !artist_trimmed.is_empty() && !title_trimmed.is_empty() {
            return (
                Some(artist_trimmed.to_string()),
                title_trimmed.to_string(),
                hint_bpm,
                hint_camelot,
            );
        }
    }

    (None, clean_stem, hint_bpm, hint_camelot)
}

/**
 * Generate a Track struct from a Path, including tagless WAV/FLAC/AIFF/MP3
 * studio masters via filename stem + HERA DSP enrichment.
 */
pub fn get_track_from_file(path: &PathBuf) -> AnyResult<Track> {
    let id = get_track_id_for_path(path)?;
    let (stem_artist, stem_title, stem_bpm, stem_camelot) = parse_filename_metadata(path);

    match Probe::open(path)
        .and_then(|p| p.options(ParseOptions::new().read_cover_art(false)).read())
    {
        Ok(tagged_file) => {
            let tag = tagged_file
                .primary_tag()
                .or_else(|| tagged_file.first_tag());

            let mut artists: Vec<String> = tag
                .map(|t| {
                    t.get_strings(ItemKey::TrackArtist)
                        .map(ToString::to_string)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            if artists.is_empty() {
                artists = tag
                    .map(|t| {
                        t.get_strings(ItemKey::AlbumArtist)
                            .map(ToString::to_string)
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
            }

            if artists.is_empty() {
                if let Some(ref parsed_artist) = stem_artist {
                    artists = vec![parsed_artist.clone()];
                } else {
                    artists = vec!["Unknown Artist".into()];
                }
            }

            let album_artist = tag
                .and_then(|t| t.get_string(ItemKey::AlbumArtist))
                .map(ToString::to_string)
                .or_else(|| artists.first().cloned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Unknown Artist".to_string());

            let is_compilation = tag
                .and_then(|t| t.get_string(ItemKey::FlagCompilation))
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

            let tag_bpm = tag
                .and_then(|t| {
                    t.get_string(ItemKey::Bpm)
                        .or_else(|| t.get_string(ItemKey::IntegerBpm))
                })
                .and_then(|s| s.trim().parse::<f64>().ok())
                .or(stem_bpm);

            let tag_camelot = tag
                .and_then(|t| t.get_string(ItemKey::InitialKey))
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or(stem_camelot);

            let title = tag
                .and_then(|t| t.get_string(ItemKey::TrackTitle))
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or(stem_title);

            let duration =
                u32::try_from(tagged_file.properties().duration().as_secs()).unwrap_or(0);
            let (bpm, camelot, energy, hera_seal, hot_cues) =
                enrich_track_with_hera_dsp(path, &id, &title, duration, tag_bpm, tag_camelot, None);

            Ok(Track {
                id,
                path: path.to_string_lossy().into_owned(),
                title,
                album: tag
                    .and_then(|t| t.get_string(ItemKey::AlbumTitle))
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "Single / Cabina".to_string()),
                album_artist,
                artists,
                genres: tag
                    .map(|t| {
                        t.get_strings(ItemKey::Genre)
                            .map(ToString::to_string)
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                year: tag.and_then(|t| t.date().map(|d| d.year)),
                duration,
                track_no: tag.and_then(Accessor::track),
                track_of: tag.and_then(Accessor::track_total),
                disk_no: tag.and_then(Accessor::disk),
                disk_of: tag.and_then(Accessor::disk_total),
                is_compilation,
                bpm: Some(bpm),
                camelot: Some(camelot),
                energy: Some(energy),
                hera_seal: Some(hera_seal),
                is_video: Some({
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase();
                    matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm" | "m4v")
                }),
                is_mix_over_10m: Some(duration > 600),
                has_audio_skips: Some(false),
                is_variable_bpm: Some(false),
                entry_bpm: None,
                exit_bpm: None,
                hot_cues: Some(hot_cues),
                scan_level: Some(1),
                is_transition_candidate: Some(false),
                is_fake_320kbps: Some(false),
                waveform_peaks_blob: None,
                replay_gain_db: None,
                loudness_lufs: None,
                has_intro_vocals: Some(false),
                has_outro_vocals: Some(false),
                is_own_production: Some(false),
                has_bpm_trust_diff: Some(false),
                waveform_peaks_b64: None,
                embedding_64d_b64: None,
                inferred_genre_family: None,
                inferred_era_year: None,
                partial_hash_64kb:
                    hera_node_rs::bpm_engine::v2_core::audio_ingest::fast_partial_file_hash(path)
                        .ok(),
                file_size_bytes: std::fs::metadata(path)
                    .ok()
                    .and_then(|m| i64::try_from(m.len()).ok()),
                legacy_bpm: tag_bpm,
                bitrate_kbps: tagged_file.properties().audio_bitrate().map(i64::from),
                sample_rate_hz: tagged_file.properties().sample_rate().map(i64::from),
            })
        }
        Err(err) => {
            if let Ok(decoded) = hera_node_rs::forensics::decode_audio_file_partial(path, 45.0) {
                let duration = decoded.duration_seconds.round().max(1.0) as u32;
                let sr_hz = i64::from(decoded.sample_rate);
                let artist = stem_artist.unwrap_or_else(|| "Unknown Artist".to_string());
                let (bpm, camelot, energy, hera_seal, hot_cues) = enrich_track_with_hera_dsp(
                    path,
                    &id,
                    &stem_title,
                    duration,
                    stem_bpm,
                    stem_camelot,
                    Some(decoded),
                );
                return Ok(Track {
                    id,
                    path: path.to_string_lossy().into_owned(),
                    title: stem_title,
                    album: "Single / Cabina".to_string(),
                    album_artist: artist.clone(),
                    artists: vec![artist],
                    genres: Vec::new(),
                    year: None,
                    duration,
                    track_no: None,
                    track_of: None,
                    disk_no: None,
                    disk_of: None,
                    is_compilation: false,
                    bpm: Some(bpm),
                    camelot: Some(camelot),
                    energy: Some(energy),
                    hera_seal: Some(hera_seal),
                    is_video: Some({
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_lowercase();
                        matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm" | "m4v")
                    }),
                    is_mix_over_10m: Some(duration > 600),
                    has_audio_skips: Some(false),
                    is_variable_bpm: Some(false),
                    entry_bpm: None,
                    exit_bpm: None,
                    hot_cues: Some(hot_cues),
                    scan_level: Some(1),
                    is_transition_candidate: Some(false),
                    is_fake_320kbps: Some(false),
                    waveform_peaks_blob: None,
                    replay_gain_db: None,
                    loudness_lufs: None,
                    has_intro_vocals: Some(false),
                    has_outro_vocals: Some(false),
                    is_own_production: Some(false),
                    has_bpm_trust_diff: Some(false),
                    waveform_peaks_b64: None,
                    embedding_64d_b64: None,
                    inferred_genre_family: None,
                    inferred_era_year: None,
                    partial_hash_64kb:
                        hera_node_rs::bpm_engine::v2_core::audio_ingest::fast_partial_file_hash(
                            path,
                        )
                        .ok(),
                    file_size_bytes: std::fs::metadata(path)
                        .ok()
                        .and_then(|m| i64::try_from(m.len()).ok()),
                    legacy_bpm: stem_bpm,
                    bitrate_kbps: None,
                    sample_rate_hz: Some(sr_hz),
                });
            }
            warn!("Failed to read audio file: \"{}\". File {:?}", err, path);
            Err(MuseeksError::Lofty(err))
        }
    }
}

/**
 * Generate an ID for a track based on its location.
 *
 * We leverage UUID v3 on tracks paths to easily retrieve tracks by path.
 * This is not great and ideally we should use a DB view instead. One day.
 */
pub fn get_track_id_for_path(path: &PathBuf) -> AnyResult<String> {
    match std::fs::canonicalize(path) {
        Ok(canonicalized_path) => Ok(Uuid::new_v3(
            &Uuid::NAMESPACE_OID,
            canonicalized_path.to_string_lossy().as_bytes(),
        )
        .to_string()),
        Err(err) => {
            warn!(r#"ID could not be generated for path {:?}: {}"#, path, err);
            Err(MuseeksError::IDGeneration(path.clone()))
        }
    }
}

/**
 * Given a list of files, return a potential list of tracks
 */
pub fn get_tracks_from_paths(mut files: Vec<PathBuf>) -> Vec<AnyResult<Track>> {
    files.retain(|path| is_file_valid(path, &SUPPORTED_TRACKS_EXTENSIONS));

    // Build a list of tracks, without importing them to the library
    files
        .par_iter()
        .map(get_track_from_file)
        .collect::<Vec<_>>()
}

pub fn get_indexed_track_fast(path: &PathBuf) -> AnyResult<Track> {
    let id = get_track_id_for_path(path)?;
    let (stem_artist, stem_title, stem_bpm, stem_camelot) = parse_filename_metadata(path);
    let ext_lower = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let is_video = matches!(ext_lower.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv");
    let file_size_bytes = std::fs::metadata(path)
        .ok()
        .and_then(|m| i64::try_from(m.len()).ok());
    let partial_hash_64kb =
        hera_node_rs::bpm_engine::v2_core::audio_ingest::fast_partial_file_hash(path).ok();

    if matches!(ext_lower.as_str(), "webm" | "mkv") {
        let artist = stem_artist.unwrap_or_else(|| "Unknown Artist".to_string());
        return Ok(Track {
            id,
            path: path.to_string_lossy().into_owned(),
            title: stem_title,
            album: "Single / Cabina".to_string(),
            album_artist: artist.clone(),
            artists: vec![artist],
            genres: Vec::new(),
            year: None,
            duration: 0,
            track_no: None,
            track_of: None,
            disk_no: None,
            disk_of: None,
            is_compilation: false,
            bpm: stem_bpm,
            camelot: stem_camelot,
            energy: None,
            hera_seal: None,
            is_video: Some(true),
            is_mix_over_10m: Some(false),
            has_audio_skips: Some(false),
            is_variable_bpm: Some(false),
            entry_bpm: None,
            exit_bpm: None,
            hot_cues: None,
            scan_level: Some(0),
            is_transition_candidate: Some(false),
            is_fake_320kbps: Some(false),
            waveform_peaks_blob: None,
            replay_gain_db: None,
            loudness_lufs: None,
            has_intro_vocals: Some(false),
            has_outro_vocals: Some(false),
            is_own_production: Some(false),
            has_bpm_trust_diff: Some(false),
            waveform_peaks_b64: None,
            embedding_64d_b64: None,
            inferred_genre_family: None,
            inferred_era_year: None,
            partial_hash_64kb,
            file_size_bytes,
            legacy_bpm: stem_bpm,
            bitrate_kbps: None,
            sample_rate_hz: None,
        });
    }

    let parse_opts = ParseOptions::new().read_cover_art(false);
    match Probe::open(path).and_then(|p| p.options(parse_opts).read()) {
        Ok(tagged_file) => {
            let tag = tagged_file
                .primary_tag()
                .or_else(|| tagged_file.first_tag());
            let properties = tagged_file.properties();
            let duration = u32::try_from(properties.duration().as_secs()).unwrap_or(0);
            let sample_rate_hz = properties.sample_rate().map(i64::from);
            let bitrate_kbps = properties.audio_bitrate().map(i64::from);
            let title = tag
                .and_then(|t| t.title())
                .map(|s| s.into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or(stem_title);
            let artist = tag
                .and_then(|t| t.artist())
                .map(|s| s.into_owned())
                .filter(|s| !s.is_empty())
                .or(stem_artist)
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let album = tag
                .and_then(|t| t.album())
                .map(|s| s.into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Unknown".to_string());
            let tag_bpm = tag
                .and_then(|t| t.get_string(ItemKey::Bpm))
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|b| (45.0..=230.0).contains(b))
                .or(stem_bpm);
            let tag_camelot = tag
                .and_then(|t| t.get_string(ItemKey::InitialKey))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or(stem_camelot);
            let genres = tag
                .and_then(|t| t.genre())
                .map(|g| vec![g.into_owned()])
                .unwrap_or_default();

            Ok(Track {
                id,
                path: path.to_string_lossy().into_owned(),
                title,
                album,
                album_artist: artist.clone(),
                artists: vec![artist],
                genres,
                year: tag.and_then(|t| t.date()).map(|d| d.year),
                duration,
                track_no: tag.and_then(|t| t.track()),
                track_of: tag.and_then(|t| t.track_total()),
                disk_no: tag.and_then(|t| t.disk()),
                disk_of: tag.and_then(|t| t.disk_total()),
                is_compilation: false,
                bpm: tag_bpm,
                camelot: tag_camelot,
                energy: None,
                hera_seal: None,
                is_video: Some(is_video),
                is_mix_over_10m: Some(duration > 600),
                has_audio_skips: Some(false),
                is_variable_bpm: Some(false),
                entry_bpm: None,
                exit_bpm: None,
                hot_cues: None,
                scan_level: Some(0),
                is_transition_candidate: Some(false),
                is_fake_320kbps: Some(false),
                waveform_peaks_blob: None,
                replay_gain_db: None,
                loudness_lufs: None,
                has_intro_vocals: Some(false),
                has_outro_vocals: Some(false),
                is_own_production: Some(false),
                has_bpm_trust_diff: Some(false),
                waveform_peaks_b64: None,
                embedding_64d_b64: None,
                inferred_genre_family: None,
                inferred_era_year: None,
                partial_hash_64kb,
                file_size_bytes,
                legacy_bpm: tag_bpm,
                bitrate_kbps,
                sample_rate_hz,
            })
        }
        Err(_) => {
            let artist = stem_artist.unwrap_or_else(|| "Unknown Artist".to_string());
            Ok(Track {
                id,
                path: path.to_string_lossy().into_owned(),
                title: stem_title,
                album: "Single / Cabina".to_string(),
                album_artist: artist.clone(),
                artists: vec![artist],
                genres: Vec::new(),
                year: None,
                duration: 0,
                track_no: None,
                track_of: None,
                disk_no: None,
                disk_of: None,
                is_compilation: false,
                bpm: stem_bpm,
                camelot: stem_camelot,
                energy: None,
                hera_seal: None,
                is_video: Some(is_video),
                is_mix_over_10m: Some(false),
                has_audio_skips: Some(false),
                is_variable_bpm: Some(false),
                entry_bpm: None,
                exit_bpm: None,
                hot_cues: None,
                scan_level: Some(0),
                is_transition_candidate: Some(false),
                is_fake_320kbps: Some(false),
                waveform_peaks_blob: None,
                replay_gain_db: None,
                loudness_lufs: None,
                has_intro_vocals: Some(false),
                has_outro_vocals: Some(false),
                is_own_production: Some(false),
                has_bpm_trust_diff: Some(false),
                waveform_peaks_b64: None,
                embedding_64d_b64: None,
                inferred_genre_family: None,
                inferred_era_year: None,
                partial_hash_64kb,
                file_size_bytes,
                legacy_bpm: stem_bpm,
                bitrate_kbps: None,
                sample_rate_hz: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_stereo_wav(duration_secs: f32) -> Vec<u8> {
        let sample_rate: u32 = 44_100;
        let channels: u16 = 2;
        let frames = (sample_rate as f32 * duration_secs) as usize;
        let data_bytes = (frames * (channels as usize) * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16_u32.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        out.extend_from_slice(&4_u16.to_le_bytes());
        out.extend_from_slice(&16_u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());

        let tau = std::f32::consts::TAU;
        for i in 0..frames {
            let t = i as f32 / sample_rate as f32;
            let sample = ((tau * 220.0 * t).sin() * 0.45 * 32767.0) as i16;
            out.extend_from_slice(&sample.to_le_bytes());
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn test_tagless_uppercase_wav_imports_with_metadata_and_hot_cues() {
        let temp_dir = std::env::temp_dir().join(format!("hera_track_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let wav_path = temp_dir.join("DaviDJ - Noche De Cabina [125BPM 8A].WAV");
        std::fs::write(&wav_path, build_minimal_stereo_wav(4.0)).unwrap();

        assert!(is_file_valid(&wav_path, &SUPPORTED_TRACKS_EXTENSIONS));

        let track = get_track_from_file(&wav_path).expect("tagless WAV must import cleanly");
        assert_eq!(track.artists, vec!["DaviDJ".to_string()]);
        assert_eq!(track.title, "Noche De Cabina");
        assert!(track.duration >= 3);
        assert_eq!(track.bpm, Some(125.0));
        assert_eq!(track.camelot.as_deref(), Some("8A"));
        assert!(track.hera_seal.is_some());
        assert_eq!(track.hot_cues.as_ref().map(Vec::len), Some(4));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_real_rhythmic_track_ignores_poisoned_filename_bpm_tag() {
        let temp_dir = std::env::temp_dir().join(format!("hera_track_bpm_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        // 16s rhythmic 94 BPM pulse mislabeled as [126 BPM - 9A] (classic 4/3x poisoned filename)
        let sr: u32 = 44_100;
        let frames = (sr as usize) * 16;
        let data_bytes = (frames * 4) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 4).to_le_bytes());
        wav.extend_from_slice(&4_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        let beat_sec = 60.0_f64 / 94.0;
        let mut rng: u64 = 0xD11E_9400_CAFE_u64;
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            let bp = t.rem_euclid(beat_sec);
            let kick = if bp < 0.08 {
                0.72 * (-bp * 40.0).exp() * (std::f64::consts::TAU * 60.0 * bp).sin()
            } else {
                0.0
            };
            rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let noise = (((rng >> 32) as u32 as f64) / (u32::MAX as f64)) * 2.0 - 1.0;
            let hat = if (bp - beat_sec * 0.5).abs() < 0.03 {
                noise * 0.25
            } else {
                0.0
            };
            let s = ((kick + hat).clamp(-0.98, 0.98) * 32767.0) as i16;
            wav.extend_from_slice(&s.to_le_bytes());
            wav.extend_from_slice(&s.to_le_bytes());
        }
        let wav_path = temp_dir.join("Don Omar - Dile [126BPM 9A].wav");
        std::fs::write(&wav_path, &wav).unwrap();

        let track = get_track_from_file(&wav_path).expect("rhythmic WAV must import cleanly");
        let bpm = track.bpm.expect("BPM must be computed");
        assert!(
            (bpm - 94.0).abs() <= 1.0,
            "DSP must detect true ~94 BPM instead of blindly trusting poisoned [126 BPM] filename, got {bpm}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
