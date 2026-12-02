# Genre-Pure Playlist Curation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate cross-genre playlist/recommendation collisions (such as Salsa mixed with Reggaetón solely by BPM) across HERA's classifier, 2-Opt set sequencer, "Ordenar mezcla", `Modo Mini`, `Gemelos Sónicos`, and `/agent` curation.

**Architecture:** Fix root-cause genre mislabeling in `hera-rs/src/genre_intelligence/` (leaf-folder-first parsing, primary-artist lexicon priority, honest Tier-3 acoustic prior, strict `Unknown` isolation), add contiguous genre-block sequencing to `hera-rs/src/synergy.rs`, repair the `build_dj_set_spine` Rust↔TS payload/response contract, and enforce genre-compatible filtering in OMKF `__harmonic__`, `compute_sonic_twins`, and `/agent` queries.

**Tech Stack:** Rust (`hera-node-rs`, `hera-ipc`, `hera-desktop` Tauri v2, `sqlx`), TypeScript/React (`Bun 1.4.4`, `Vite+`, `Vitest`), `beast` remote Rust build/test runner.

**Spec:** `docs/superpowers/specs/2026-12-01-genre-pure-playlist-curation-design.md`

## Global Constraints

- Zero new Cargo or npm dependencies.
- Keep all files under `hera-rs/src/genre_intelligence/**` and `hera-desktop/src-tauri/src/plugins/hera_dj/**` at `<= 349` LOC after `cargo fmt`.
- Zero OS-specific absolute paths in any docs, specs, or plans.
- Preserve all `insta` Golden Masters (`golden_masters.rs`) bit-identical and preserve the `99/102` real-gig BPM benchmark.
- Run all Cargo builds/tests on `beast`; run frontend check/test/build cleanly with `bun`.

## Review Focus

- **Remix/Edit override:** `Bailalo Rocky (Afro Version)` or a Salsa remix of a Pop song must classify by the explicit version/folder cue, not the original artist alone.
- **Dual-artist collab:** `Aventura, Don Omar - Ella y Yo` must classify by primary artist (`Bachata`), not featured artist (`ReggaetonOldSchool`).
- **Parent vs leaf folder:** `05_Salsa_y_Bachata/Bachata/Song.mp3` must classify as `Bachata`, never `Salsa`.
- **Untagged `80–112 BPM` Reggaetón/Ballad:** Must NEVER be stamped `SalsaBaulRomantica` by `acoustic_classifier.rs`; when truly `Unknown`, it must be excluded from a strict Salsa playlist and counted in `isolated_out_of_genre`.
- **Stale poisoned DB row self-healing:** A track previously saved with `inferred_genre_family = "SalsaBaulRomantica"` whose artist/folder clearly identifies Reggaetón (`Callaita`, `Amor Lunatico`) must self-heal during curation without requiring a full disk rescan.

---

### Task 1: Honest Genre Classifier & Strict `Unknown` Isolation (`hera-rs/src/genre_intelligence/`)

**Files:**
- Modify: `hera-rs/src/genre_intelligence/taxonomy.rs`
- Modify: `hera-rs/src/genre_intelligence/acoustic_classifier.rs`
- Modify: `hera-rs/src/genre_intelligence/era_detector.rs`
- Modify: `hera-rs/src/genre_intelligence/mod.rs`
- Create: `hera-rs/tests/genre_curation_isolation.rs`

**Interfaces:**
- Produces: `classify_track_genre_and_era`, `classify_by_tags_or_folder`, `classify_by_curated_lexicon`, `classify_by_acoustic_prior`, `compute_genre_era_compatibility`, `BoothGenreFamily::macro_block_key(&self) -> u8`

- [x] **Step 1: Write failing regression tests in `hera-rs/tests/genre_curation_isolation.rs`** covering leaf-folder priority (`05_Salsa_y_Bachata/Bachata/`), remix override (`Afro Version`), dual-artist collab (`Aventura, Don Omar`), honest Tier-3 acoustic prior (no false Salsa on mastered `sub_kick_ratio = 0.07` `95 BPM` audio), and strict `Unknown` isolation (`compat <= 0.35` when `allow_crossover = false`).
- [x] **Step 2: Run new test on `beast` and confirm RED failure.**
- [x] **Step 3: Implement minimal fixes in `taxonomy.rs`, `acoustic_classifier.rs`, `era_detector.rs`, and `mod.rs`** keeping every file `<= 349` LOC.
- [x] **Step 4: Run `cargo test -p hera-node-rs --test genre_curation_isolation --test architectural_ratchets` and `cargo test -p hera-node-rs --lib` on `beast` and verify GREEN.**

---

### Task 2: Pure Genre Blocks in `synergy.rs` & Fix `build_dj_set_spine` Contract

**Files:**
- Modify: `hera-rs/src/synergy.rs`
- Modify: `hera-desktop/src-tauri/src/plugins/hera_dj/mod.rs`
- Modify: `hera-desktop/src/lib/bridge-hera.ts`
- Modify: `hera-desktop/src/lib/hera-offline-fallbacks.ts`
- Test: `hera-rs/tests/genre_curation_isolation.rs` + `hera-desktop/src/lib/__tests__/omkf-file-manager.test.ts` (or dedicated TS test)

**Interfaces:**
- Consumes: `BoothGenreFamily::macro_block_key`, `compute_genre_era_compatibility`
- Produces: contiguous genre-block sequencing in `optimize_crate_with_dj_rules` (`crossover_mode = true`), fixed `build_dj_set_spine` + `buildSetSpineForLibrary` (`sequence`, `mean_synergy_score`, `pinned_slots`, real `file_path` & `top_subgenre`)

- [x] **Step 1: Add failing tests** in `hera-rs/tests/genre_curation_isolation.rs` proving:
  1. Strict `optimize_crate_with_dj_rules` (`crossover_mode: false`) with 94 BPM Salsa + 94 BPM Reggaetón + 94 BPM `Unknown` keeps ONLY Salsa and lists both Reggaetón and `Unknown` in `isolated_out_of_genre_tracks`.
  2. Crossover/Block `optimize_crate_with_dj_rules` (`crossover_mode: true`) with interleaved 92–95 BPM Salsa + 92–95 BPM Reggaetón + 125–128 BPM Bachata produces contiguous pure genre blocks (at most 1 transition between each macro-genre, zero Salsa → Reggaetón → Salsa ping-pong).
- [x] **Step 2: Run test on `beast` and verify RED.**
- [x] **Step 3: Implement contiguous genre-block sequencing in `synergy.rs` (`optimize_crate_with_dj_rules`), wire `build_dj_set_spine` in `hera_dj/mod.rs` to use `optimize_crate_with_dj_rules` in block mode, and fix `bridge-hera.ts` + `hera-offline-fallbacks.ts`.**
- [x] **Step 4: Run `cargo test -p hera-node-rs --test genre_curation_isolation --test golden_masters --test curation_rules_qa` on `beast` and verify GREEN (zero Golden Master regressions).**

---

### Task 3: Genre-Isolated OMKF Hydration, `__harmonic__`, `Modo Mini`, `Gemelos Sónicos` & `/agent`

**Files:**
- Modify: `hera-desktop/src-tauri/src/libs/omkf_fs_hydrate.rs`
- Modify: `hera-desktop/src-tauri/src/libs/omkf_fs_search.rs`
- Modify: `hera-desktop/src-tauri/src/plugins/hera_dj/scanner_v3.rs`
- Modify: `hera-desktop/src-tauri/src/libs/db_agent_queries.rs`
- Modify: `hera-desktop/src-tauri/src/libs/fast_library_scan.rs`
- Modify: `hera-desktop/src-tauri/src/plugins/hera_agent/tools_library.rs`
- Modify: `hera-desktop/src-tauri/src/plugins/hera_agent/smart_intent.rs`
- Modify: `hera-desktop/src/lib/omkf-bridge.ts`
- Modify: `hera-desktop/src/components/mini-overlay/useMiniOverlayController.ts`
- Modify: `hera-desktop/src/components/mini-overlay/mini-overlay-derivations.ts`
- Modify: `hera-desktop/src/components/transition/useTransitionStudio.ts`
- Test: `hera-desktop/src-tauri/src/libs/tests/omkf_fs_catalog_tests.rs`, `hera-desktop/src-tauri/src/libs/tests/zero_io_and_discovery_tests.rs`, `hera-desktop/src-tauri/src/plugins/hera_dj/scanner_v3.rs`

- [x] **Step 1: Add failing Rust & TS unit tests** proving:
  1. `query_harmonic_candidates` with `__harmonic__:94:8A:SalsaBaulRomantica` (or source track ID) returns 94 BPM Salsa and excludes 94 BPM Reggaetón and `Unknown`.
  2. `compute_sonic_twins` isolates 94 BPM Salsa from 94 BPM Reggaetón.
  3. `query_agent_tracks_filtered` with `genre_family = "SalsaBaulRomantica"` finds Salsa tracks by folder/lexicon even when `inferred_genre_family IS NULL`, and excludes Reggaetón at the same BPM.
  4. `curate_tracks_with_dj_rules` self-heals a Reggaetón track poisoned with stale `inferred_genre_family = "SalsaBaulRomantica"` and excludes it from a Salsa playlist.
- [x] **Step 2: Run new desktop tests on `beast` and confirm RED.**
- [x] **Step 3: Implement minimal changes across the OMKF, scanner, agent, and TS mini-overlay/bridge modules.**
- [x] **Step 4: Verify all Rust (`hera-ipc`, `hera-node-rs`, `hera-desktop`, `clippy`, `fmt`, `cloudflare`, `architectural_ratchets`) on `beast` AND `bun run check && bun run test && bun run build` on `qa`.**

---

### Task 4: Real 193-Track Saturday Gig Genre-Purity Audit, `ADR-042`, Commit & Binary Delivery

- [x] **Step 1: Run a live genre-classification & playlist-creation audit against all 193 real tracks from David's Saturday gig (`2026-11-28.m3u`)** verifying 0 Salsa↔Reggaetón cross-contamination in strict Salsa, strict Reggaetón, and pure-block Variado playlists.
- [x] **Step 2: Record `ADR-042` in `docs/superpowers/DECISIONS.md`** (zero OS absolute paths) and check off all tasks in this plan.
- [x] **Step 3: Commit atomically on `qa` (`main`), fast-forward `beast`, and rebuild/deliver `--release` `hera-node.exe` and `hera-desktop.exe` to `qa`.**
