use indexmap::IndexMap;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, SqliteConnection};
use std::path::PathBuf;

use super::error::AnyResult;
use super::playlist::Playlist;
use super::track::{Track, TrackGroup};

// Single source of truth for supported audio formats (extension, MIME type).
// KEEP IN SYNC with Tauri's file associations in tauri.conf.json
pub const SUPPORTED_AUDIO_FORMATS: [(&str, &str); 16] = [
    ("mp3", "audio/mpeg"), /* mp3 / mp4 */
    ("aac", "audio/aac"),
    ("m4a", "audio/mp4"),
    ("3gp", "audio/3gpp"),
    ("wav", "audio/wav"),
    ("aiff", "audio/aiff"),
    ("aif", "audio/aiff"),
    ("ogg", "audio/ogg"), /* Opus */
    ("opus", "audio/opus"),
    ("flac", "audio/flac"), /* Flac */
    ("weba", "audio/webm"), /* Web media */
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
];

// Derived at compile time from SUPPORTED_AUDIO_FORMATS
pub const SUPPORTED_TRACKS_EXTENSIONS: [&str; 16] = {
    let mut exts = [""; 16];
    let mut i = 0;
    while i < 16 {
        exts[i] = SUPPORTED_AUDIO_FORMATS[i].0;
        i += 1;
    }
    exts
};

pub const SUPPORTED_PLAYLISTS_EXTENSIONS: [&str; 2] = ["m3u", "m3u8"];

/// Get the MIME content type for a supported audio file extension.
pub fn content_type_for_extension(ext: &str) -> Option<&'static str> {
    SUPPORTED_AUDIO_FORMATS
        .iter()
        .find(|(e, _)| e.eq_ignore_ascii_case(ext))
        .map(|(_, ct)| *ct)
}

/* -----------------------------------------------------------------------------
 * Databases
 * exposes databases for tracks and playlists
 * -------------------------------------------------------------------------- */

fn normalize_track(mut track: Track) -> Track {
    if track.bpm.is_some_and(|b| b <= 0.0) {
        track.bpm = None;
    }
    if track.camelot.as_deref() == Some("") {
        track.camelot = None;
    }
    track
}

pub struct DB {
    pub connection: SqliteConnection,
}

impl DB {
    /**
     * Get only the file paths of all tracks in the database (cheaper than get_all_tracks)
     */
    pub async fn read_all_track_paths(conn: &mut SqliteConnection) -> AnyResult<Vec<String>> {
        super::db_offline_queries::fetch_all_track_paths(conn).await
    }

    pub async fn get_all_track_paths(&mut self) -> AnyResult<Vec<String>> {
        Self::read_all_track_paths(&mut self.connection).await
    }

    /**
     * Get all the tracks (and their content) from the database
     */
    pub async fn read_all_tracks(conn: &mut SqliteConnection) -> AnyResult<Vec<Track>> {
        let tracks = sqlx::query_as::<_, Track>(
            r#"
            SELECT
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
            "#,
        )
        .fetch_all(conn)
        .await?;

        Ok(tracks.into_iter().map(normalize_track).collect())
    }

    pub async fn get_all_tracks(&mut self) -> AnyResult<Vec<Track>> {
        Self::read_all_tracks(&mut self.connection).await
    }

    /**
     * Get tracks (and their content) given a set of document IDs
     */
    pub async fn read_tracks(
        conn: &mut SqliteConnection,
        track_ids: &[String],
    ) -> AnyResult<Vec<Track>> {
        if track_ids.is_empty() {
            return Ok(vec![]);
        }

        let omkf_hits = super::omkf_fs_catalog::global_omkf_catalog().get_tracks_by_ids(track_ids);
        let mut by_id: IndexMap<String, Track> =
            omkf_hits.into_iter().map(|t| (t.id.clone(), t)).collect();

        let missing: Vec<String> = track_ids
            .iter()
            .filter(|id| !by_id.contains_key(id.as_str()))
            .cloned()
            .collect();

        if !missing.is_empty() {
            let in_placeholders = missing.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
            let sql = format!("SELECT * FROM tracks WHERE id IN ({in_placeholders})");
            let mut query = sqlx::query_as::<_, Track>(&sql);
            for id in &missing {
                query = query.bind(id);
            }
            let db_tracks = query.fetch_all(conn).await?;
            for t in db_tracks.into_iter().map(normalize_track) {
                by_id.insert(t.id.clone(), t);
            }
        }

        Ok(track_ids
            .iter()
            .filter_map(|id| by_id.shift_remove(id))
            .collect())
    }

    #[allow(clippy::ptr_arg)]
    pub async fn get_tracks(&mut self, track_ids: &Vec<String>) -> AnyResult<Vec<Track>> {
        Self::read_tracks(&mut self.connection, track_ids).await
    }

    /**
     * Get a single track by ID
     */
    pub async fn read_track(
        conn: &mut SqliteConnection,
        track_id: &str,
    ) -> AnyResult<Option<Track>> {
        let single = [track_id.to_string()];
        if let Some(hit) = super::omkf_fs_catalog::global_omkf_catalog()
            .get_tracks_by_ids(&single)
            .pop()
        {
            return Ok(Some(hit));
        }

        let track = sqlx::query_as::<_, Track>("SELECT * FROM tracks WHERE id = ?")
            .bind(track_id)
            .fetch_optional(conn)
            .await?;

        Ok(track.map(normalize_track))
    }

    pub async fn get_track(&mut self, track_id: &str) -> AnyResult<Option<Track>> {
        Self::read_track(&mut self.connection, track_id).await
    }

    /**
     * Get tracks (and their content) given a set of document IDs
     */
    pub async fn update_track(&mut self, track: Track) -> AnyResult<Track> {
        sqlx::query(
            r#"
            UPDATE tracks SET
                path = ?,
                title = ?,
                album = ?,
                album_artist = ?,
                artists = ?,
                genres = ?,
                year = ?,
                duration = ?,
                track_no = ?,
                track_of = ?,
                disk_no = ?,
                disk_of = ?,
                is_compilation = ?,
                bpm = ?,
                camelot = ?,
                energy = ?,
                hera_seal = ?,
                is_video = ?,
                is_mix_over_10m = ?,
                has_audio_skips = ?,
                is_variable_bpm = ?,
                entry_bpm = ?,
                exit_bpm = ?,
                hot_cues = ?
            WHERE id = ?
            "#,
        )
        .bind(&track.path)
        .bind(&track.title)
        .bind(&track.album)
        .bind(&track.album_artist)
        .bind(json!(&track.artists))
        .bind(json!(&track.genres))
        .bind(track.year)
        .bind(track.duration)
        .bind(track.track_no)
        .bind(track.track_of)
        .bind(track.disk_no)
        .bind(track.disk_of)
        .bind(track.is_compilation)
        .bind(track.bpm.unwrap_or(124.0))
        .bind(track.camelot.as_deref().unwrap_or("8A"))
        .bind(track.energy.unwrap_or(0.80))
        .bind(&track.hera_seal)
        .bind(track.is_video.unwrap_or(false))
        .bind(track.is_mix_over_10m.unwrap_or(false))
        .bind(track.has_audio_skips.unwrap_or(false))
        .bind(track.is_variable_bpm.unwrap_or(false))
        .bind(track.entry_bpm)
        .bind(track.exit_bpm)
        .bind(json!(track.hot_cues.as_deref().unwrap_or(&[])))
        .bind(&track.id)
        .execute(&mut self.connection)
        .await?;

        Ok(track)
    }

    /** Delete multiple tracks by ID */
    pub async fn remove_tracks(&mut self, track_ids: &Vec<String>) -> AnyResult<()> {
        let placeholders = track_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
        let query = format!("DELETE FROM tracks WHERE id IN ({})", placeholders);

        let mut query_builder = sqlx::query(&query);

        for id in track_ids {
            query_builder = query_builder.bind(id);
        }

        query_builder.execute(&mut self.connection).await?;

        Ok(())
    }

    /**
     * Insert multiple tracks in the DB, will fail in case there is a duplicate
     * unique key (like track.path)
     */
    pub async fn insert_tracks(&mut self, tracks: Vec<Track>) -> AnyResult<()> {
        for chunk in tracks.chunks(1000) {
            let mut tx = self.connection.begin_with("BEGIN IMMEDIATE").await?;

            for track in chunk {
                sqlx::query(
                    r#"
                    INSERT INTO tracks (
                        id, path, title, album, album_artist, artists, genres, year,
                        duration, track_no, track_of, disk_no, disk_of, is_compilation,
                        bpm, camelot, energy, hera_seal, is_video, is_mix_over_10m,
                        has_audio_skips, is_variable_bpm, entry_bpm, exit_bpm, hot_cues,
                        scan_level, is_transition_candidate, is_fake_320kbps, waveform_peaks_blob
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#,
                )
                .bind(&track.id)
                .bind(&track.path)
                .bind(&track.title)
                .bind(&track.album)
                .bind(&track.album_artist)
                .bind(json!(&track.artists))
                .bind(json!(&track.genres))
                .bind(track.year)
                .bind(track.duration)
                .bind(track.track_no)
                .bind(track.track_of)
                .bind(track.disk_no)
                .bind(track.disk_of)
                .bind(track.is_compilation)
                .bind(track.bpm.unwrap_or(0.0))
                .bind(track.camelot.as_deref().unwrap_or(""))
                .bind(track.energy.unwrap_or(0.80))
                .bind(&track.hera_seal)
                .bind(track.is_video.unwrap_or(false))
                .bind(track.is_mix_over_10m.unwrap_or(false))
                .bind(track.has_audio_skips.unwrap_or(false))
                .bind(track.is_variable_bpm.unwrap_or(false))
                .bind(track.entry_bpm)
                .bind(track.exit_bpm)
                .bind(json!(track.hot_cues.as_deref().unwrap_or(&[])))
                .bind(track.scan_level.unwrap_or(0))
                .bind(track.is_transition_candidate.unwrap_or(false))
                .bind(track.is_fake_320kbps.unwrap_or(false))
                .bind(&track.waveform_peaks_blob)
                .execute(&mut *tx)
                .await?;
            }

            tx.commit().await?;
        }
        Ok(())
    }

    pub async fn upsert_scanned_tracks_batch(
        &mut self,
        tracks: &[Track],
        _refresh: bool,
    ) -> AnyResult<()> {
        if tracks.is_empty() {
            return Ok(());
        }
        let mut tx = self.connection.begin_with("BEGIN IMMEDIATE").await?;
        for track in tracks {
            let healed_id = if let (Some(hash), Some(size)) =
                (track.partial_hash_64kb.as_deref(), track.file_size_bytes)
            {
                super::db_scanner_queries::try_heal_moved_track_path(
                    &mut tx,
                    hash,
                    size,
                    &track.path,
                )
                .await?
            } else {
                None
            };
            let effective_id = healed_id.as_deref().unwrap_or(&track.id);

            sqlx::query(
                r#"
                INSERT INTO tracks (
                    id, path, title, album, album_artist, artists, genres, year,
                    duration, track_no, track_of, disk_no, disk_of, is_compilation,
                    bpm, camelot, energy, hera_seal, is_video, is_mix_over_10m,
                    has_audio_skips, is_variable_bpm, entry_bpm, exit_bpm, hot_cues,
                    scan_level, is_transition_candidate, is_fake_320kbps,
                    partial_hash_64kb, file_size_bytes, legacy_bpm, bitrate_kbps, sample_rate_hz
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(path) DO UPDATE SET
                    title = excluded.title,
                    album = excluded.album,
                    album_artist = excluded.album_artist,
                    artists = excluded.artists,
                    genres = excluded.genres,
                    year = COALESCE(excluded.year, tracks.year),
                    duration = CASE WHEN excluded.duration > 0 THEN excluded.duration ELSE tracks.duration END,
                    is_video = excluded.is_video,
                    is_mix_over_10m = CASE WHEN excluded.duration > 600 THEN 1 ELSE tracks.is_mix_over_10m END,
                    bpm = CASE WHEN excluded.bpm > 0.0 AND (tracks.user_locked_bpm_key = 0) THEN excluded.bpm ELSE tracks.bpm END,
                    camelot = CASE WHEN excluded.camelot != '' AND (tracks.user_locked_bpm_key = 0) THEN excluded.camelot ELSE tracks.camelot END,
                    hot_cues = CASE WHEN excluded.hot_cues != '[]' AND (tracks.user_locked_bpm_key = 0) AND (tracks.user_locked_cues = 0) THEN excluded.hot_cues ELSE tracks.hot_cues END,
                    scan_level = MAX(tracks.scan_level, excluded.scan_level),
                    partial_hash_64kb = COALESCE(excluded.partial_hash_64kb, tracks.partial_hash_64kb),
                    file_size_bytes = COALESCE(excluded.file_size_bytes, tracks.file_size_bytes),
                    legacy_bpm = COALESCE(excluded.legacy_bpm, tracks.legacy_bpm),
                    bitrate_kbps = COALESCE(excluded.bitrate_kbps, tracks.bitrate_kbps),
                    sample_rate_hz = COALESCE(excluded.sample_rate_hz, tracks.sample_rate_hz)
                "#,
            )
            .bind(effective_id)
            .bind(&track.path)
            .bind(&track.title)
            .bind(&track.album)
            .bind(&track.album_artist)
            .bind(json!(&track.artists))
            .bind(json!(&track.genres))
            .bind(track.year)
            .bind(track.duration)
            .bind(track.track_no)
            .bind(track.track_of)
            .bind(track.disk_no)
            .bind(track.disk_of)
            .bind(track.is_compilation)
            .bind(track.bpm.unwrap_or(0.0))
            .bind(track.camelot.as_deref().unwrap_or(""))
            .bind(track.energy.unwrap_or(0.80))
            .bind(&track.hera_seal)
            .bind(track.is_video.unwrap_or(false))
            .bind(track.is_mix_over_10m.unwrap_or(false))
            .bind(track.has_audio_skips.unwrap_or(false))
            .bind(track.is_variable_bpm.unwrap_or(false))
            .bind(track.entry_bpm)
            .bind(track.exit_bpm)
            .bind(json!(track.hot_cues.as_deref().unwrap_or(&[])))
            .bind(track.scan_level.unwrap_or(0))
            .bind(track.is_transition_candidate.unwrap_or(false))
            .bind(track.is_fake_320kbps.unwrap_or(false))
            .bind(&track.partial_hash_64kb)
            .bind(track.file_size_bytes)
            .bind(track.legacy_bpm)
            .bind(track.bitrate_kbps)
            .bind(track.sample_rate_hz)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /**
     * Update a list of tracks in the database by just overriding everything
     */
    #[allow(dead_code)]
    pub async fn update_tracks(&mut self, tracks: Vec<Track>) -> AnyResult<()> {
        let mut tx = self.connection.begin_with("BEGIN IMMEDIATE").await?;

        for track in tracks {
            sqlx::query(
                r#"
                UPDATE tracks SET
                    path = ?,
                    title = ?,
                    album = ?,
                    album_artist = ?,
                    artists = ?,
                    genres = ?,
                    year = ?,
                    duration = ?,
                    track_no = ?,
                    track_of = ?,
                    disk_no = ?,
                    disk_of = ?,
                    is_compilation = ?,
                    bpm = ?,
                    camelot = ?,
                    energy = ?,
                    hera_seal = ?,
                    is_video = ?,
                    is_mix_over_10m = ?,
                    has_audio_skips = ?,
                    is_variable_bpm = ?,
                    entry_bpm = ?,
                    exit_bpm = ?,
                    hot_cues = ?
                WHERE id = ?
                "#,
            )
            .bind(&track.path)
            .bind(&track.title)
            .bind(&track.album)
            .bind(&track.album_artist)
            .bind(json!(&track.artists))
            .bind(json!(&track.genres))
            .bind(track.year)
            .bind(track.duration)
            .bind(track.track_no)
            .bind(track.track_of)
            .bind(track.disk_no)
            .bind(track.disk_of)
            .bind(track.is_compilation)
            .bind(track.bpm.unwrap_or(124.0))
            .bind(track.camelot.as_deref().unwrap_or("8A"))
            .bind(track.energy.unwrap_or(0.80))
            .bind(&track.hera_seal)
            .bind(track.is_video.unwrap_or(false))
            .bind(track.is_mix_over_10m.unwrap_or(false))
            .bind(track.has_audio_skips.unwrap_or(false))
            .bind(track.is_variable_bpm.unwrap_or(false))
            .bind(track.entry_bpm)
            .bind(track.exit_bpm)
            .bind(json!(track.hot_cues.as_deref().unwrap_or(&[])))
            .bind(&track.id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    fn group_tracks_by_album(tracks: Vec<Track>) -> Vec<TrackGroup> {
        let mut groups: IndexMap<String, Vec<Track>> = IndexMap::new();
        for item in tracks {
            groups
                .entry(item.album.clone())
                .or_default()
                .push(normalize_track(item));
        }

        let mut track_groups = groups
            .into_iter()
            .map(|(album, tracks)| TrackGroup {
                label: album,
                genres: tracks
                    .iter()
                    .flat_map(|s| &s.genres)
                    .cloned()
                    .unique()
                    .collect(),
                duration: tracks.iter().map(|t| t.duration).sum(),
                year: tracks.first().and_then(|t| t.year),
                tracks,
            })
            .collect::<Vec<TrackGroup>>();

        // Sort by first track's year (missing year placed last to keep discography clean).
        track_groups.sort_by_key(|group| group.year.unwrap_or(u16::MAX));
        track_groups
    }

    /**
     * Get the list of artists registered in the database, excluding compilation tracks.
     */
    pub async fn read_artists(conn: &mut SqliteConnection) -> AnyResult<Vec<String>> {
        let result: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT album_artist
             FROM tracks
             WHERE is_compilation = 0
             ORDER BY
               CASE WHEN upper(substr(album_artist, 1, 1)) BETWEEN 'A' AND 'Z' THEN 0 ELSE 1 END,
               album_artist COLLATE NOCASE;",
        )
        .fetch_all(conn)
        .await?;

        Ok(result)
    }

    #[allow(dead_code)]
    pub async fn get_artists(&mut self) -> AnyResult<Vec<String>> {
        Self::read_artists(&mut self.connection).await
    }

    /**
     * Returns true if any tracks are flagged as compilations.
     */
    pub async fn read_has_compilations(conn: &mut SqliteConnection) -> AnyResult<bool> {
        super::db_offline_queries::has_compilation_tracks(conn).await
    }

    #[allow(dead_code)]
    pub async fn has_compilations(&mut self) -> AnyResult<bool> {
        Self::read_has_compilations(&mut self.connection).await
    }

    /**
     * Get all tracks for a given artist, excluding compilation tracks.
     */
    pub async fn read_artist_tracks(
        conn: &mut SqliteConnection,
        artist: String,
    ) -> AnyResult<Vec<TrackGroup>> {
        let tracks = sqlx::query_as::<_, Track>(
            "SELECT * FROM tracks WHERE album_artist = ? AND is_compilation = 0 ORDER BY album, disk_no, track_no",
        )
        .bind(&artist)
        .fetch_all(conn)
        .await?;

        Ok(Self::group_tracks_by_album(tracks))
    }

    #[allow(dead_code)]
    pub async fn get_artist_tracks(&mut self, artist: String) -> AnyResult<Vec<TrackGroup>> {
        Self::read_artist_tracks(&mut self.connection, artist).await
    }

    /**
     * Get all compilation albums, grouped by album name, sorted by year.
     */
    pub async fn read_compilation_albums(
        conn: &mut SqliteConnection,
    ) -> AnyResult<Vec<TrackGroup>> {
        let tracks = sqlx::query_as::<_, Track>(
            "SELECT * FROM tracks WHERE is_compilation = 1 ORDER BY album, disk_no, track_no",
        )
        .fetch_all(conn)
        .await?;

        Ok(Self::group_tracks_by_album(tracks))
    }

    #[allow(dead_code)]
    pub async fn get_compilation_albums(&mut self) -> AnyResult<Vec<TrackGroup>> {
        Self::read_compilation_albums(&mut self.connection).await
    }

    /** Get all the playlists (and their content) from the database */
    pub async fn read_all_playlists(conn: &mut SqliteConnection) -> AnyResult<Vec<Playlist>> {
        let mut playlists = sqlx::query_as::<_, Playlist>("SELECT * FROM playlists ORDER BY name")
            .fetch_all(conn)
            .await?;

        // Ensure the playlists are sorted alphabetically (case-insensitive) for better UX
        playlists.sort_by_key(|a| a.name.to_lowercase());

        Ok(playlists)
    }

    pub async fn get_all_playlists(&mut self) -> AnyResult<Vec<Playlist>> {
        Self::read_all_playlists(&mut self.connection).await
    }

    /** Get a single playlist by ID */
    pub async fn read_playlist(
        conn: &mut SqliteConnection,
        playlist_id: &str,
    ) -> AnyResult<Option<Playlist>> {
        let playlist = sqlx::query_as::<_, Playlist>("SELECT * FROM playlists WHERE id = ?")
            .bind(playlist_id)
            .fetch_optional(conn)
            .await?;

        Ok(playlist)
    }

    #[allow(clippy::ptr_arg)]
    pub async fn get_playlist(&mut self, playlist_id: &String) -> AnyResult<Option<Playlist>> {
        Self::read_playlist(&mut self.connection, playlist_id).await
    }

    /** Create a playlist given a name and a set of track IDs */
    pub async fn create_playlist(
        &mut self,
        name: String,
        tracks_ids: Vec<String>,
        import_path: Option<PathBuf>,
    ) -> AnyResult<Playlist> {
        let playlist_path: Option<String> =
            import_path.map(|path| path.to_str().unwrap().to_string());

        let playlist = Playlist {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            tracks: tracks_ids,
            import_path: playlist_path,
        };

        sqlx::query(
            r#"
            INSERT INTO playlists (id, name, tracks, import_path)
            VALUES (?, ?, ?, ?)
            "#,
        )
        .bind(&playlist.id)
        .bind(&playlist.name)
        .bind(json!(&playlist.tracks))
        .bind(&playlist.import_path)
        .execute(&mut self.connection)
        .await?;

        Ok(playlist)
    }

    /** Set the tracks of a playlist given its ID and tracks IDs */
    pub async fn set_playlist_tracks(
        &mut self,
        id: &String,
        tracks: Vec<String>,
    ) -> AnyResult<Playlist> {
        let tracks_json = json!(&tracks).to_string();
        super::db_offline_queries::update_playlist_tracks_raw(
            &mut self.connection,
            id,
            &tracks_json,
        )
        .await?;

        let playlist = sqlx::query_as::<_, Playlist>("SELECT * FROM playlists WHERE id = ?")
            .bind(id)
            .fetch_one(&mut self.connection)
            .await?;

        Ok(playlist)
    }

    /** Update a playlist name by ID */
    pub async fn rename_playlist(&mut self, id: &String, name: String) -> AnyResult<Playlist> {
        super::db_offline_queries::rename_playlist_raw(&mut self.connection, id, &name).await?;

        let playlist = sqlx::query_as::<_, Playlist>("SELECT * FROM playlists WHERE id = ?")
            .bind(id)
            .fetch_one(&mut self.connection)
            .await?;

        Ok(playlist)
    }

    /** Delete a playlist by ID */
    pub async fn delete_playlist(&mut self, id: &str) -> AnyResult<()> {
        super::db_offline_queries::delete_playlist_by_id(&mut self.connection, id).await
    }

    /** List all persisted agent chat sessions ordered by most recently updated */
    pub async fn list_agent_sessions(&mut self) -> AnyResult<Vec<AgentSessionSummary>> {
        let rows = sqlx::query_as::<_, AgentSessionRow>(
            r#"
            SELECT
                id,
                title,
                backend_id,
                execution_policy,
                agy_conversation_id,
                created_at,
                updated_at,
                (SELECT COUNT(*) FROM agent_messages m WHERE m.session_id = agent_sessions.id) AS message_count
            FROM agent_sessions
            ORDER BY updated_at DESC, created_at DESC
            "#,
        )
        .fetch_all(&mut self.connection)
        .await?;
        Ok(rows.into_iter().map(map_agent_session_row).collect())
    }

    /** Get a single agent chat session by ID */
    pub async fn get_agent_session(&mut self, id: &str) -> AnyResult<Option<AgentSessionSummary>> {
        let row = sqlx::query_as::<_, AgentSessionRow>(
            r#"
            SELECT
                id,
                title,
                backend_id,
                execution_policy,
                agy_conversation_id,
                created_at,
                updated_at,
                (SELECT COUNT(*) FROM agent_messages m WHERE m.session_id = agent_sessions.id) AS message_count
            FROM agent_sessions
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(&mut self.connection)
        .await?;
        Ok(row.map(map_agent_session_row))
    }

    /** Create a new persisted agent chat session */
    pub async fn create_agent_session(
        &mut self,
        title: String,
        backend_id: String,
        execution_policy: String,
    ) -> AnyResult<AgentSessionSummary> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let session = AgentSessionSummary {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            backend_id,
            execution_policy,
            agy_conversation_id: None,
            created_at: now_ms,
            updated_at: now_ms,
            message_count: 0,
        };
        sqlx::query(
            r#"
            INSERT INTO agent_sessions (id, title, backend_id, execution_policy, agy_conversation_id, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&session.id)
        .bind(&session.title)
        .bind(&session.backend_id)
        .bind(&session.execution_policy)
        .bind(&session.agy_conversation_id)
        .bind(session.created_at)
        .bind(session.updated_at)
        .execute(&mut self.connection)
        .await?;
        Ok(session)
    }

    /** Update agent session metadata (title, agy_conversation_id, backend, or policy) */
    pub async fn update_agent_session_meta(
        &mut self,
        id: &str,
        title: Option<&str>,
        agy_conversation_id: Option<&str>,
        backend_id: Option<&str>,
        execution_policy: Option<&str>,
    ) -> AnyResult<Option<AgentSessionSummary>> {
        let Some(existing) = self.get_agent_session(id).await? else {
            return Ok(None);
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(existing.updated_at + 1)
            .max(existing.updated_at + 1);
        let next_title = title.unwrap_or(&existing.title);
        let next_agy_id = agy_conversation_id.or(existing.agy_conversation_id.as_deref());
        let next_backend = backend_id.unwrap_or(&existing.backend_id);
        let next_policy = execution_policy.unwrap_or(&existing.execution_policy);

        sqlx::query(
            r#"
            UPDATE agent_sessions
            SET title = ?, agy_conversation_id = ?, backend_id = ?, execution_policy = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(next_title)
        .bind(next_agy_id)
        .bind(next_backend)
        .bind(next_policy)
        .bind(now_ms)
        .bind(id)
        .execute(&mut self.connection)
        .await?;

        self.get_agent_session(id).await
    }

    /** Delete an agent session (cascades to agent_messages when foreign keys are enabled, plus explicit cleanup) */
    pub async fn delete_agent_session(&mut self, id: &str) -> AnyResult<()> {
        super::db_offline_queries::delete_agent_session_and_messages(&mut self.connection, id).await
    }

    /** Fetch all messages for a given agent session in chronological order */
    pub async fn get_agent_messages(
        &mut self,
        session_id: &str,
    ) -> AnyResult<Vec<AgentStoredMessage>> {
        let msgs = sqlx::query_as::<_, AgentStoredMessage>(
            r#"
            SELECT id, session_id, role, content, attachments_json, tool_steps_json, status, created_at
            FROM agent_messages
            WHERE session_id = ?
            ORDER BY created_at ASC, rowid ASC
            "#,
        )
        .bind(session_id)
        .fetch_all(&mut self.connection)
        .await?;
        Ok(msgs)
    }

    /** Insert or update an agent message and bump parent session's updated_at */
    pub async fn upsert_agent_message(&mut self, msg: &AgentStoredMessage) -> AnyResult<()> {
        sqlx::query(
            r#"
            INSERT INTO agent_messages (id, session_id, role, content, attachments_json, tool_steps_json, status, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                content = excluded.content,
                attachments_json = excluded.attachments_json,
                tool_steps_json = excluded.tool_steps_json,
                status = excluded.status
            "#,
        )
        .bind(&msg.id)
        .bind(&msg.session_id)
        .bind(&msg.role)
        .bind(&msg.content)
        .bind(&msg.attachments_json)
        .bind(&msg.tool_steps_json)
        .bind(&msg.status)
        .bind(msg.created_at)
        .execute(&mut self.connection)
        .await?;

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(msg.created_at);
        super::db_offline_queries::touch_agent_session_updated_at(
            &mut self.connection,
            &msg.session_id,
            now_ms,
        )
        .await?;

        Ok(())
    }
}

pub use hera_ipc::agent_types::AgentSessionSummary;

type AgentSessionRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    i64,
    i64,
);

fn map_agent_session_row(row: AgentSessionRow) -> AgentSessionSummary {
    let (
        id,
        title,
        backend_id,
        execution_policy,
        agy_conversation_id,
        created_at,
        updated_at,
        message_count,
    ) = row;
    AgentSessionSummary {
        id,
        title,
        backend_id,
        execution_policy,
        agy_conversation_id,
        created_at,
        updated_at,
        message_count,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, sqlx::FromRow)]
pub struct AgentStoredMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub attachments_json: String,
    pub tool_steps_json: String,
    pub status: String,
    pub created_at: i64,
}
