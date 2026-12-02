# Genre-Pure Playlist Curation, Pure Genre Blocks & Booth Suggestion Isolation

**Date:** 2026-12-01  
**Status:** Approved by David Castillo (A1: Pure Genre Blocks + explicit Crossover; A2: Exclude `Unknown` in strict genre playlists with count notice)  
**Scope:** `hera-rs` (`genre_intelligence`, `synergy`) + `hera-desktop` (`src-tauri` curation/search/scanner/agent + `src` bridge/mini-overlay)

---

## 1. Problem Statement

Real booth testing revealed that HERA mixed incompatible genres (e.g., **Salsa Baúl/Romántica** interleaved directly with **Reggaetón / Perreo**) solely because they share the `82–102 BPM` range. Forensic inspection uncovered six compounding defects:

1. **Poisoned Tier-3 acoustic prior (`hera-rs/src/genre_intelligence/acoustic_classifier.rs`):** `sub_kick_ratio <= 0.28 && perc_clave_ratio >= 0.20` matched nearly 100% of real mastered `80–112 BPM` audio (real mastered `sub_kick_ratio` is `0.05–0.12`), labeling untagged Reggaetón, Ballads, and Rancheras as `SalsaBaulRomantica`.
2. **Permissive `Unknown` fallback (`hera-rs/src/genre_intelligence/era_detector.rs`):** `compute_genre_era_compatibility` returned `0.90` whenever either track was `Unknown`, letting unclassified tracks bypass the `>= 0.55` strict genre gate.
3. **Parent-folder override & narrow lexicon (`hera-rs/src/genre_intelligence/taxonomy.rs`, `omkf_fs_hydrate.rs`):** Keyword matching scanned the full path left-to-right so `05_Salsa_y_Bachata/Bachata/...` matched `"salsa"` before `"bachata"`, featured artists overrode primary artists (e.g., `Aventura, Don Omar` matching Reggaetón over Bachata), and unanalyzed OMKF live records left `genre_family: None`.
4. **Silent `build_dj_set_spine` contract mismatch & genre-blind sorting (`hera_dj/mod.rs`, `bridge-hera.ts`, `hera-offline-fallbacks.ts`):** `build_dj_set_spine` invoked `optimize_crate_with_spine` (`apply_genre_era = false`), `prepareSetSpinePayload` omitted `file_path` and hardcoded `top_subgenre = "Afro House / Club"`, and `bridge-hera.ts` read nonexistent `res.ordered_tracks` instead of `res.sequence`, silently falling back to raw `(Camelot, BPM)` sorting.
5. **Genre-blind live recommendations (`omkf_fs_search.rs`, `scanner_v3.rs`, `mini-overlay-derivations.ts`):** `__harmonic__:bpm:camelot` (`Modo Mini` + `/bridge`) and `compute_sonic_twins` scored only BPM + Camelot / 64D cosine with zero genre isolation.
6. **Broken Agent genre query & unguarded fallback (`db_agent_queries.rs`, `smart_intent.rs`, `fast_library_scan.rs`, `tools_library.rs`):** SQL searched `LOWER(genres) LIKE '%salsabaulromantica%'` (never matching real tags/folders), `smart_intent.rs` fell back to returning the entire library mixed, `sort_tracks_harmonically` sorted purely by `(Camelot, BPM)`, and `curate_tracks_with_dj_rules` preferred stale/poisoned DB `inferred_genre_family` over fresh high-confidence lexicon/folder classification.

---

## 2. Target Architecture & Invariants

### 2.1 Honest 3-Tier Genre Classification (`hera-rs/src/genre_intelligence/`)
- **Explicit Remix/Edit Title Override First:** Explicit genre edit cues in title (`afro version`, `afro mix`, `afro house`, `guaracha remix`, `house brasilero`, `salsa baul`, `merengueton`, `bachata version`) override base artist defaults so remixes never land in the wrong booth family.
- **Primary-Artist Lexicon Before Featured Artist:** Evaluate the primary artist segment (before `,`, `ft`, `feat`, `x`, `&`) against the expanded Latin / Open-Format booth lexicon before scanning full `artist + title` (e.g., `Aventura, Don Omar - Ella y Yo` resolves as `Bachata`).
- **Leaf-Folder-First Path Classification:** Walk folder path components from the deepest directory (leaf folder) upward, checking folder-specific keywords before parent folders (`05_Salsa_y_Bachata/Bachata/` resolves as `Bachata`, never `Salsa`).
- **Zero False Salsa Acoustic Tagging:** Remove the broken `sub_kick_ratio <= 0.28` catch-all from `classify_by_acoustic_prior`. Only classify `Salsa` acoustically when `groove` explicitly confirms `salsa_tumbao` / `salsatumbao`; otherwise return `BoothGenreFamily::Unknown` honestly instead of contaminating Reggaetón/Ballads.
- **Strict `Unknown` Isolation (`era_detector.rs`):**
  - `Unknown` vs `Unknown` -> `0.75`
  - Known family vs `Unknown` -> `0.30` when `allow_crossover == false` (excluded by `< 0.55` gate); `0.60` when `allow_crossover == true`.

### 2.2 Pure Genre Blocks & Genre-Aware Set Ordering (`synergy.rs`, `hera_dj/mod.rs`, `bridge-hera.ts`)
- **Strict Genre Playlists (`crossover_mode == false`):** Retain only candidates with `compat >= 0.55` (same family or compatible sibling/era, plus explicit pinned anchors and DJ-marked transition bridges). Report every isolated/unclassified track in `isolated_out_of_genre_tracks`.
- **Contiguous Genre Blocks (`crossover_mode == true` / "Ordenar mezcla"):** Partition tracks by booth macro-genre block (`Salsa`, `Reggaeton/Urbano`, `Dembow`, `Bachata`, `Merengue Clásico/Tecno`, `Merenguetón`, `Afro/Guaracha`, `Cumbia/Vallenato`, `Despecho/Llanera`, `Hora Loca`, `Unknown`), order blocks cleanly along the BPM/energy progression, and run harmonic 2-Opt TSP inside each block. Never ping-pong Salsa → Reggaetón → Salsa.
- **Fix `build_dj_set_spine` End-to-End:** Pass real `file_path`, real `inferred_genre_family`/`genres[0]` (empty string if missing, never hardcoded `"Afro House / Club"`), correct `SpineAnchor.position`, invoke `optimize_crate_with_dj_rules` in contiguous genre-block mode (`crossover_mode: true`) in `build_dj_set_spine`, and parse `res.sequence`, `res.mean_synergy_score`, and `res.pinned_slots` in `bridge-hera.ts`.
- **Golden Master Preservation:** Legacy `optimize_crate_with_spine` remains bit-identical for existing `insta` snapshots.

### 2.3 Genre-Isolated Live Suggestions, Sonic Twins & Agent Queries (`hera-desktop`)
- **OMKF Live Hydration (`omkf_fs_hydrate.rs`):** Populate `genre_family` on unanalyzed files using `classify_track_genre_and_era` from filename + leaf folder immediately on startup.
- **Harmonic Candidates (`omkf_fs_search.rs`, `omkf-bridge.ts`, `useMiniOverlayController.ts`, `mini-overlay-derivations.ts`):** Extend `__harmonic__:<bpm>:<camelot>[:<source_genre_or_track_id>]` (100% backwards-compatible with 2-part spec). When source genre is known, filter candidates to `compute_genre_era_compatibility(&src, &cand, false) >= 0.55` and isolate `Modo Mini` suggestions to compatible genres by default.
- **Sonic Twins (`scanner_v3.rs`):** Classify source and candidate tracks; when source genre is known, filter out cross-genre collisions (`compat < 0.55`).
- **Agent Search & Curation (`db_agent_queries.rs`, `fast_library_scan.rs`, `smart_intent.rs`, `tools_library.rs`):**
  - Expand `genre_family` SQL matching to include sibling families and real folder/tag keywords (`salsa`, `reggaeton`, `bachata`, `merengue`, etc.) plus Rust-side `classify_track_genre_and_era` verification.
  - Self-heal poisoned DB rows in `curate_tracks_with_dj_rules`: prefer fresh high-confidence (`>= 0.80`) lexicon/folder classification over stale stored `inferred_genre_family`.
  - Group `sort_tracks_harmonically` by genre block first, then `(Camelot, BPM)`.
  - Never fall back to dumping the whole library mixed when a specific genre was requested; report excluded/unclassified (`isolated_out_of_genre`) counts clearly in the agent reply.

---

## 3. Global Constraints
- Pure Rust (`hera-rs` + `hera-desktop/src-tauri`) + TypeScript (`hera-desktop/src`); zero new external crates or npm packages.
- All sliced submodules in `hera-rs/src/bpm_engine/**`, `hera-rs/src/genre_intelligence/**`, and `hera-desktop/src-tauri/src/plugins/hera_dj/**` MUST stay `<= 349` LOC after `cargo fmt`.
- Zero OS-specific absolute paths in tracked docs/plans (`ratchet_zero_os_absolute_paths_in_docs_and_plans`).
- Existing `insta` Golden Masters (`golden_masters.rs`) and `193`-track BPM benchmark (`99/102`) MUST have zero regressions.
- Offload all Rust compilation/testing to `beast` via SSH/Herdr; run `bun run check && bun run test && bun run build` cleanly.
