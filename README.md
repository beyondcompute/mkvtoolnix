<!-- TODO: Add fork overview / rewrite introduction -->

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
  interactive Dark, Light and Plain theme previews (or generate locally with
  `just tui-gallery --open`)
- [TUI architecture and UI design](tui-rust/ARCHITECTURE.md) — frontend
  boundaries, UI design principles, and deliberate divergences from
  MKVToolNix GUI
- [Encoder sidecar](encode-rust/README.md) — `mtx-encode` (`ffmpeg` wrapper)
- [Frontend decoupling overview](doc/frontend-decoupling/README.md) —
  architecture and implementation sequence
- [Design decisions](doc/frontend-decoupling/decisions.md) — mux output
  staging, per-track size measurement, and audio re-encoding
- [Core RPC reference](doc/frontend-decoupling/protocol.md) and
  [Encoder RPC reference](doc/frontend-decoupling/encode-protocol.md) —
  JSON-RPC wire contracts
- [Testing strategy](doc/frontend-decoupling/testing.md) and
  [Learnings](doc/frontend-decoupling/learnings.md)
- [Candidate upstream patches](UPSTREAM.md)
- [Original MKVToolNix README](README.upstream.md)
