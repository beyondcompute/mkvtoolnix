# MKVToolNix Core & mkvtui

An MKVToolNix fork that decouples merge configuration, defaults, undo, and
muxing from the Qt GUI into a headless JSON-RPC core (`mkvtoolnix-core`, C++)
alongside an `ffmpeg` audio re-encoding sidecar (`mtx-encode`, Rust) and
`mkvtui` as its first terminal frontend (Rust).

Key architectural choices and additions:

- **Headless core (`mkvtoolnix-core`, C++):** Exposes project state, defaults,
  Undo, validation, and muxing over JSON-RPC 2.0 while keeping upstream
  `src/mkvtoolnix-gui/` untouched for clean rebases (currently synced to
  upstream `v104.0`, verified against real Qt models via differential tests and
  fuzzing).
- **Thin terminal frontend (`mkvtui`, Rust):** Synchronous TUI client with no
  merge logic of its own, designed to serve as a behavioral reference for future
  graphical or web frontends (dark/light/plain themes, mouse and keyboard,
  `$EDITOR` chapter/tag/track editing).
- **Audio re-encoding sidecar (`mtx-encode`, Rust + `ffmpeg`):** Separate
  process so `mkvtoolnix-core` keeps strictly upstream MKVToolNix semantics,
  frontends share one `ffmpeg` layer, and saved `.mtxcfg` files remain
  compatible with MKVToolNix GUI.
- **Safety and workflow additions:** Staged mux publication with overwrite
  protection (shared with GUI job handoff), explicit foreground recovery for
  incomplete inputs, background per-track size measurement (skipping unnecessary
  Adler-32 hashing), cover-art management, and text subtitle extraction.
- **Upstream tools preserved:** `mkvmerge`, `mkvextract`, `mkvinfo`,
  `mkvpropedit`, and the Qt GUI remain intact, with minimal additive hooks
  (such as identification schema v21 for video bit depth and tag entries).

## Quick start (`just`)

The [justfile](justfile) holds the fork’s common build, run, and verification
commands. Run `just` (or `just --list`) to list every recipe:

- `just build-all` — build `mkvtoolnix-core`, `mkvmerge`, `mkvextract`, and the
  Rust workspace (`mkvtui`, `mtx-encode`).
- `just install` / `just uninstall` — build and install `mkvtui` and its
  sidecars into `~/.local/libexec/mkvtui`, symlinked at `~/.local/bin/mkvtui`
  (override with `prefix=…`).
- `just clean` / `just clean-rust` / `just clean-cpp` — remove compiled Rust,
  C++, and sanitizer build artifacts (leaves `build-config` intact).
- `just tui [args]` — launch `mkvtui` directly from the workspace.
- `just test-tui` — run Rust TUI Clippy checks and fast unit, snapshot, and
  protocol tests.
- `just test-rust` — run Clippy and tests across all four Rust crates.
- `just test-fork` — build and run all C++ core and frontend integration
  suites.

Upstream C++ build prerequisites, `configure` / `rake` instructions, and
third-party license notices remain in
[README.upstream.md](README.upstream.md) (on macOS with Homebrew, run
`just configure-mac` before `just build-all`).

## Documentation

- [TUI user guide](tui-rust/README.md) — running and using `mkvtui`
- [TUI theme gallery](https://beyondcompute.github.io/mkvtoolnix/theme-gallery/) —
  interactive Dark, Light, and Plain theme previews (or generate locally with
  `just tui-gallery --open`)
- [Frontend decoupling & engineering docs](doc/frontend-decoupling/README.md) —
  architecture, TUI boundaries, RPC contracts, design decisions, encoder sidecar,
  testing strategy, and learnings
- [Candidate upstream patches](UPSTREAM.md) — self-contained upstream fixes and
  seams
- [Original MKVToolNix README](README.upstream.md) — upstream build
  prerequisites and license notices
