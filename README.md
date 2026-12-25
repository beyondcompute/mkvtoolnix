# AI-assisted [MKVToolNix](https://codeberg.org/mbunkus/mkvtoolnix) fork (C++ core & Rust TUI)

> [!warning]
> Neither affiliated with the MKVToolNix project nor endorsed by its maintainers.
>
> Early-stage release, not curated by a C++ specialist. Be careful and keep a backup of irreplaceable data.

<img src="doc/frontend-decoupling/screenshot.webp" alt="mkvtui screenshot" width="840">

Extracted muxing, merge configuration, defaults and undo functionality
from the Qt GUI codebase into a C++ JSON-RPC core (`mkvtoolnix-core`).
Did not rewrite the core, seeking to maintain the ability to stay up to date with upstream.
Implemented a TUI (`mkvtui`, Rust) and an `ffmpeg` audio re-encoding sidecar (`mtx-encode`, Rust).

  * For now, a muxing workflow is supported. Also adding, viewing and extracting attachments,
managing cover art, plus chapter/tag editing in `$EDITOR`.
  * No job queue in the UI (but the core supports it).
  * UI is synchronous to keep it simple.

#### Extra features of the TUI:
  * Re-encoding audio tracks (optional, available when `ffmpeg` is installed).
  * Extracting text subtitles.
  * Scanning and displaying file/track sizes (even when there are no tags).
  * Editing a single track’s parameters or a whole column (all *track names*, for example) in `$EDITOR`.

[TUI manual here](tui-rust/README.md).

## Installation

**Homebrew** (macOS & Linux):

```sh
brew install beyondcompute/tap/mkvtui
```

**Linux prebuilt tarball** (`x86_64` and `arm64`, from [Releases](https://github.com/beyondcompute/mkvtoolnix/releases)):

```sh
mkdir -p ~/.local
tar -xzf mkvtui-*-linux-<arch>.tar.gz -C ~/.local --strip-components=1
```

Keep the extracted `bin/` and `libexec/mkvtui/` layout together (`~/.local/bin/mkvtui` symlinks into `libexec/mkvtui/`). Install `ffmpeg` separately if you want audio re-encoding inside `mkvtui`.

<details>
<summary><strong>Fun code stats</strong></summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="doc/frontend-decoupling/code-stats-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="doc/frontend-decoupling/code-stats-light.svg">
  <img alt="MKVToolNix Fork — Codebase Anatomy" src="doc/frontend-decoupling/code-stats-light.svg">
</picture>

> Generated via `just code-stats`, may be out-of-date with the `HEAD`.

</details>

## More details

- **Headless C++ core (`mkvtoolnix-core`):** Exposes project
  state, defaults, undo, validation and muxing over JSON-RPC 2.0 by reusing
  upstream’s option builder and `.mtxcfg` serializer (running `mkvmerge` as a
  subprocess) rather than re-implementing them in Rust. Keeps upstream Qt item
  models untouched and `src/mkvtoolnix-gui/` changes minimal for clean rebases
  (currently synced to upstream `v104.0`, verified against real Qt models via
  differential tests and fuzzing).
- **Thin, synchronous terminal frontend (`mkvtui`, Rust):** Holds no merge logic
  of its own (dark/light/plain themes, mouse and keyboard) and serves as a
  behavioral reference for future graphical or web frontends. Long-running work
  (muxing, re-encoding, size scans, extraction) runs off-thread with
  streaming progress; keeping the UI loop synchronous (`std::thread` + channels,
  no `async`/Tokio) keeps `$EDITOR` handoffs clean, avoids out-of-order state
  bugs and keeps tests deterministic — at the cost of blocking renders during
  short probe/disk RPCs on slow storage (see
  [synchronous client rationale](doc/frontend-decoupling/decisions.md#synchronous-client-and-event-loop)).
- **Multiplexer-only scope, no queue UI:** `mkvtui` covers the Merge workflow
  and edits chapters and tags as flat text or XML in `$EDITOR`. It omits a job
  queue screen for lack of an everyday need, though `mkvtoolnix-core` supports
  the shared on-disk queue (CLI/RPC and Qt GUI handoff); batching can use saved
  `.mtxcfg` files or the core CLI. Use `mkvpropedit` or the preserved Qt GUI for
  in-place header edits or nested chapter trees.
- **Optional, strict audio re-encoding sidecar (`mtx-encode`, Rust + `ffmpeg`):**
  Lives in a separate process so `mkvtoolnix-core` keeps strictly upstream
  MKVToolNix semantics, frontends share one `ffmpeg` layer and saved `.mtxcfg`
  files remain compatible with MKVToolNix GUI. Requires `ffmpeg` on `PATH`,
  handles standalone audio tracks only (no video transcoding,
  multi-part/playlist sources or custom timestamp files) and fails on incomplete
  or corrupt streams rather than silently dropping frames.
- **Safety and workflow additions — and their limits:** Staged mux publication
  beside the destination with overwrite protection (shared with GUI job
  handoff), explicit foreground recovery for incomplete inputs, background
  per-track size measurement (skipping unnecessary Adler-32 hashing), cover-art
  management and subtitle/attachment/chapter extraction. Stopping a mux discards
  staged output (no pause/resume across exit), staging needs space on the destination’s
  filesystem and completeness checks (`▲`) detect truncated files and sparse
  holes, not downloads preallocated with real zeros.
- **Upstream tools preserved:** `mkvmerge`, `mkvextract`, `mkvinfo`,
  `mkvpropedit` and the Qt GUI remain intact, with minimal additive hooks (such
  as identification schema v21 for video bit depth and tag entries).


## Quick start (`just`)

The [justfile](justfile) holds the fork’s common build, run and verification
commands. Run `just` (or `just --list`) to list every recipe:

- `just build-all` — build `mkvtoolnix-core`, `mkvmerge`, `mkvextract` and the
  Rust workspace (`mkvtui`, `mtx-encode`).
- `just install` / `just uninstall` — build and install `mkvtui` and its
  sidecars into `~/.local/libexec/mkvtui`, symlinked at `~/.local/bin/mkvtui`
  (override with `prefix=…`).
- `just clean` / `just clean-rust` / `just clean-cpp` — remove compiled Rust,
  C++ and sanitizer build artifacts (leaves `build-config` intact).
- `just tui [args]` — launch `mkvtui` directly from the workspace.
- `just test-tui` — run Rust TUI Clippy checks and fast unit, snapshot and
  protocol tests.
- `just test-rust` — run Clippy and tests across all four Rust crates.
- `just test-fork` — build and run all C++ core and frontend integration
  suites.

Upstream C++ build prerequisites, `configure` / `rake` instructions and
third-party license notices remain in
[README.upstream.md](README.upstream.md) (on macOS with Homebrew, run
`just configure-mac` before `just build-all`).

## Documentation

- [TUI user guide](tui-rust/README.md) — running and using `mkvtui`
- [TUI theme gallery (html)](https://beyondcompute.github.io/mkvtoolnix/theme-gallery/) —
  interactive Dark, Light and Plain theme previews (or generate locally with
  `just tui-gallery --open`)
- [Frontend decoupling and engineering docs](doc/frontend-decoupling/README.md) —
  architecture, TUI boundaries, RPC contracts, design decisions, encoder sidecar,
  testing strategy and learnings
- [Potential upstream fixes](doc/frontend-decoupling/upstream-fixes.md) —
  self-contained upstream fixes and seams
- [Copy of the original README](README.upstream.md) — upstream build
  prerequisites and license notices

## Original project and README are here:
https://codeberg.org/mbunkus/mkvtoolnix ❤️
