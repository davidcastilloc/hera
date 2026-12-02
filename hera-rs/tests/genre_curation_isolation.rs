use hera_node_rs::curation_rules::DjCurationRuleSet;
use hera_node_rs::genre_intelligence::{
    classify_by_acoustic_prior, classify_track_genre_and_era, compute_genre_era_compatibility,
    AcousticRhythmSignature, BoothGenreFamily,
};
use hera_node_rs::synergy::{optimize_crate_with_dj_rules, CrateTrackCandidate, SetSpineConfig};

fn make_cand(
    id: &str,
    artist: &str,
    title: &str,
    path: &str,
    bpm: f32,
    camelot: &str,
    subgenre: &str,
) -> CrateTrackCandidate {
    CrateTrackCandidate {
        track_id: id.to_string(),
        title: title.to_string(),
        artist: artist.to_string(),
        file_path: path.to_string(),
        duration_seconds: 210.0,
        bpm,
        camelot_key: camelot.to_string(),
        energy_score: 0.78,
        punch_index: 0.65,
        groove_type: "GeneralGroove".to_string(),
        top_subgenre: subgenre.to_string(),
        has_intro_vocals: false,
        has_outro_vocals: false,
        embedding_64d: Vec::new(),
        hot_cues: Vec::new(),
    }
}

#[test]
fn leaf_folder_overrides_parent_folder_and_remix_overrides_artist() {
    // Parent says 05_Salsa_y_Bachata, leaf says Bachata -> must be Bachata, NEVER Salsa!
    let bachata = classify_track_genre_and_era(
        "Artista Nuevo",
        "Tu Recuerdo",
        &[],
        "Music/05_Salsa_y_Bachata/Bachata/Artista Nuevo - Tu Recuerdo.mp3",
        None,
        None,
    );
    assert_eq!(
        bachata.family,
        BoothGenreFamily::Bachata,
        "Leaf folder Bachata must override parent folder 05_Salsa_y_Bachata"
    );

    // Explicit remix tag in title overrides generic/base artist
    let afro_remix = classify_track_genre_and_era(
        "Manuel Santos",
        "Bailalo Rocky (Afro Version)",
        &[],
        "Music/01_Afro_House_y_Afrobeats/Bailalo Rocky (Afro Version).mp3",
        None,
        None,
    );
    assert_eq!(afro_remix.family, BoothGenreFamily::AfroHouse);

    // Dual-artist collab: primary artist Aventura (Bachata) must beat featured Don Omar (Reggaeton)
    let ella_y_yo = classify_track_genre_and_era(
        "Aventura, Don Omar",
        "Ella y Yo",
        &[],
        "Videos/Aventura, Don Omar - Ella y Yo.mp4",
        None,
        None,
    );
    assert_eq!(
        ella_y_yo.family,
        BoothGenreFamily::Bachata,
        "Primary artist Aventura must classify Ella y Yo as Bachata, not Reggaeton"
    );

    // Real Latin booth artists from Saturday gig lexicon
    let mickey = classify_track_genre_and_era(
        "Mickey Taveras",
        "Cuando El Amor Se Acaba",
        &[],
        "Videos/Mickey Taveras - Cuando El Amor Se Acaba.mp4",
        None,
        None,
    );
    assert_eq!(mickey.family, BoothGenreFamily::SalsaBaulRomantica);

    let randy =
        classify_track_genre_and_era("Randy", "23", &[], "Videos/Randy - 23.webm", None, None);
    assert!(randy.family.is_perreo_urbano());

    // Word-boundary guard: "Noches De Aventuras" (Ozuna) must NOT substring-match "aventura"
    let ozuna = classify_track_genre_and_era(
        "Noches De Aventuras",
        "Ozuna ( Audio Oficial ) - Odisea",
        &[],
        "Music/05_Salsa_y_Bachata/Bachata/Noches De Aventuras - Ozuna.mp3",
        None,
        None,
    );
    assert_eq!(ozuna.family, BoothGenreFamily::ReggaetonActualPerreo);

    // Explicit modern merengue crossover hit overrides artist's default Reggaeton family
    let karol_mer = classify_track_genre_and_era(
        "KAROL G",
        "Si Antes Te Hubiera Conocido (Extended Mix)",
        &[],
        "Downloads/KAROL G - Si Antes Te Hubiera Conocido.mp4",
        None,
        None,
    );
    assert_eq!(karol_mer.family, BoothGenreFamily::MerenguetonModerno);

    // Venezuelan Tecnomerengue icons (Grupo Karu) must classify as Tecnomerengue
    let karu = classify_track_genre_and_era(
        "Grupo Karu",
        "Que Hubiera Sido De Mi",
        &[],
        "Music/04_Merengue_y_Tecnomerengue/Grupo Karu - Que Hubiera Sido De Mi.mp3",
        None,
        None,
    );
    assert_eq!(karu.family, BoothGenreFamily::Tecnomerengue);
}

#[test]
fn acoustic_prior_never_mislables_mastered_95_bpm_reggaeton_as_salsa() {
    // Mastered 95 BPM audio has sub_kick_ratio=0.068 and perc_clave_ratio=0.31 across ALL genres.
    // Generic GeneralGroove must return Unknown honestly instead of stamping SalsaBaulRomantica!
    let mastered_95 = AcousticRhythmSignature {
        bpm: 95.0,
        groove_type: "GeneralGroove".to_string(),
        sub_kick_ratio: 0.068,
        low_body_ratio: 0.29,
        perc_clave_ratio: 0.31,
        hi_guiro_ratio: 0.33,
        energy_score: 0.72,
        ..Default::default()
    };
    let (fam, _conf) = classify_by_acoustic_prior(&mastered_95);
    assert_ne!(
        fam,
        BoothGenreFamily::SalsaBaulRomantica,
        "Mastered 95 BPM GeneralGroove must NOT be misclassified as SalsaBaulRomantica"
    );
    assert_ne!(fam, BoothGenreFamily::SalsaBravaChoque);

    // Explicit SalsaTumbao groove still classifies cleanly as Salsa
    let true_salsa = AcousticRhythmSignature {
        bpm: 92.0,
        groove_type: "SalsaTumbao".to_string(),
        sub_kick_ratio: 0.06,
        low_body_ratio: 0.29,
        perc_clave_ratio: 0.34,
        hi_guiro_ratio: 0.31,
        energy_score: 0.70,
        ..Default::default()
    };
    let (salsa_fam, _) = classify_by_acoustic_prior(&true_salsa);
    assert!(salsa_fam.is_salsa());
}

#[test]
fn strict_genre_playlist_excludes_cross_genre_and_unknown_at_same_bpm() {
    let salsa =
        classify_track_genre_and_era("Jerry Rivera", "Desnudate Mujer", &[], "", None, None);
    let unknown = classify_track_genre_and_era(
        "Indie XYZ",
        "Track 01",
        &[],
        "Descargas/Track 01.mp3",
        None,
        None,
    );
    assert_eq!(unknown.family, BoothGenreFamily::Unknown);
    assert!(
        compute_genre_era_compatibility(&salsa, &unknown, false) < 0.55,
        "Unknown track must NOT pass strict genre compatibility (>= 0.55) against Salsa"
    );

    let candidates = vec![
        make_cand(
            "s1",
            "Jerry Rivera",
            "Amores Como El Nuestro",
            "Music/Salsa/s1.mp3",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "s2",
            "Eddie Santiago",
            "Lluvia",
            "Music/Salsa/s2.mp3",
            92.0,
            "8A",
            "",
        ),
        make_cand(
            "s3",
            "Maelo Ruiz",
            "Te Va A Doler",
            "Music/Salsa/s3.mp3",
            93.0,
            "9A",
            "",
        ),
        make_cand(
            "r1",
            "Don Omar",
            "Dile",
            "Music/Reggaeton/r1.mp4",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "r2",
            "Bad Bunny",
            "Callaita",
            "Music/Reggaeton/r2.mp4",
            95.0,
            "8A",
            "",
        ),
        make_cand(
            "u1",
            "Artista Desconocido",
            "Sin Tag 94",
            "Descargas/u1.mp3",
            94.0,
            "8A",
            "",
        ),
    ];
    let rules = DjCurationRuleSet {
        crossover_mode: false,
        target_genre_family: Some("SalsaBaulRomantica".to_string()),
        ..Default::default()
    };
    let res = optimize_crate_with_dj_rules(
        "Set Salsa Baul 90-96 BPM",
        "steady_climb",
        candidates,
        Some(10),
        &SetSpineConfig::default(),
        &rules,
    );
    let ids: Vec<&str> = res
        .base_result
        .sequence
        .iter()
        .map(|t| t.track_id.as_str())
        .collect();
    assert_eq!(
        ids.len(),
        3,
        "Only the 3 confirmed Salsa tracks should remain: got {ids:?}"
    );
    assert!(ids.contains(&"s1") && ids.contains(&"s2") && ids.contains(&"s3"));
    assert!(
        res.isolated_out_of_genre_tracks.iter().any(|x| x == "r1")
            && res.isolated_out_of_genre_tracks.iter().any(|x| x == "r2")
            && res.isolated_out_of_genre_tracks.iter().any(|x| x == "u1"),
        "Both Reggaeton and Unknown tracks must be reported in isolated_out_of_genre_tracks: {:?}",
        res.isolated_out_of_genre_tracks
    );
}

#[test]
fn crossover_mode_orders_mixed_94_bpm_genres_in_pure_contiguous_blocks() {
    // 3 Salsa + 3 Reggaeton ALL sharing 94 BPM and 8A/9A Camelot + 2 Bachata at 128 BPM.
    // Even in crossover_mode=true, HERA must NEVER ping-pong Salsa -> Reggaeton -> Salsa!
    let candidates = vec![
        make_cand(
            "s1",
            "Jerry Rivera",
            "Amores Como El Nuestro",
            "Music/Salsa/s1.mp3",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "r1",
            "Don Omar",
            "Dile",
            "Music/Reggaeton/r1.mp4",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "s2",
            "Eddie Santiago",
            "Lluvia",
            "Music/Salsa/s2.mp3",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "r2",
            "Bad Bunny",
            "Callaita",
            "Music/Reggaeton/r2.mp4",
            94.0,
            "9A",
            "",
        ),
        make_cand(
            "s3",
            "Maelo Ruiz",
            "Te Va A Doler",
            "Music/Salsa/s3.mp3",
            94.0,
            "9A",
            "",
        ),
        make_cand(
            "r3",
            "Daddy Yankee",
            "Gasolina",
            "Music/Reggaeton/r3.mp3",
            94.0,
            "8A",
            "",
        ),
        make_cand(
            "b1",
            "Romeo Santos",
            "Propuesta Indecente",
            "Music/Bachata/b1.mp3",
            128.0,
            "8A",
            "",
        ),
        make_cand(
            "b2",
            "Aventura",
            "Obsesion",
            "Music/Bachata/b2.mp3",
            128.0,
            "9A",
            "",
        ),
    ];
    let rules = DjCurationRuleSet {
        crossover_mode: true,
        ..Default::default()
    };
    let res = optimize_crate_with_dj_rules(
        "Fiesta Variada Crossover",
        "steady_climb",
        candidates,
        Some(8),
        &SetSpineConfig::default(),
        &rules,
    );
    assert_eq!(res.base_result.sequence.len(), 8);

    // Count macro-genre transitions across the ordered sequence: with 3 distinct macro-genres
    // (Salsa, Reggaeton, Bachata), pure contiguous blocks have EXACTLY 2 transitions total!
    let blocks: Vec<u8> = res
        .base_result
        .sequence
        .iter()
        .map(|t| {
            classify_track_genre_and_era(&t.artist, &t.title, &[], &t.file_path, None, None)
                .family
                .macro_block_key()
        })
        .collect();
    let transitions = blocks.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(
        transitions, 2,
        "Crossover set with 3 genres must form 3 contiguous blocks (2 transitions), not interleave! blocks={blocks:?} seq={:?}",
        res.base_result
            .sequence
            .iter()
            .map(|t| &t.track_id)
            .collect::<Vec<_>>()
    );
}
