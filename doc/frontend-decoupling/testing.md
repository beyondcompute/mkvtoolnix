# Testing strategy

Choose each check based on the claim being verified. See the
[corpus guide](../../tests/corpus/README.md) for case layout and commands, and
the [scan lifecycle notes](../../tests/model-checking/README.md) for TLA+ model
checking.

## Run the checks

Most checks have matching `just` recipes (run `just` to list all tasks) and
underlying `rake` targets:

- `just test-fork` (`rake tests:fork`) — builds the native tools and harness,
  then runs source, identification, RPC, corpus, Qt differential, and frontend
  checks. (Building prerequisites first avoids Rake concurrency races.)
- `just test-tui` — runs fast TUI Clippy checks and unit, snapshot, protocol, and
  parser/framing property tests.
- `just test-fuzz` — builds `mkvtoolnix-core` and the Qt model differential
  harness, then runs the slow `#[ignore]`d stateful fuzzers & stress suites
  with `-- --include-ignored` and `MTX_STRICT_TESTS=1` (`tui_fuzzer`,
  `core_fuzzer`, `qt_differential_fuzzer`, `core_measure_stress`), plus
  `parser_properties`, `ffmpeg::proptests`, and `server_lifecycle`. Fuzzer
  seeds are printed on each run and replayable via `PROPTEST_RNG_SEED`; failing
  inputs persist to `*.proptest-regressions` (disable with
  `PROPTEST_DISABLE_FAILURE_PERSISTENCE=1`). Set `PROPTEST_CASES` to scale case
  counts for longer runs.
- `just test-rust` (`rake tests:tui`) — runs Clippy and fast tests across all four
  Rust crates (slow fuzzers remain `#[ignore]`d so `just test-rust` stays fast).
- `just kani` (`rake tests:kani`, requires `cargo-kani`) — model-checks
  `rpc-framing` (length cap for every `usize`, and body reader for every byte
  value and short-read pattern up to 4 bytes, ~10 s) and the cover selector
  transitions (unique image assignment, generation only with a parent, and
  preserving explicit small-slot choices across full-size replacements).
  `read_frame` and `write_frame` stay covered by unit tests because CBMC does
  not terminate quickly on `read_line`, `str` parsing, or `format!`;
  `encode-protocol` is serde-only and has no proofs.
- `just test-interop` (`rake tests:interop`) — exercises the real Qt GUI job
  handoff. Run this when changing queue persistence, ownership, or output
  publication.
- `just asan` (`rake tests:asan`) — builds and runs `tests:fork` under ASan +
  UBSan (with `-fno-sanitize=vptr` so headless targets do not need
  `ProgramRunner` RTTI) in a cached detached git worktree at
  `.cache/sanitizers/asan`, then runs the C++-driving Rust fuzzers
  (`core_fuzzer`, `qt_differential_fuzzer`, `core_measure_stress`, and
  `tui_stage_live_core_invariants`) against those sanitizer binaries with
  `MTXCORE_BIN`, `MTXHARNESS_BIN`, `MKVMERGE_BIN`, and `MTX_STRICT_TESTS=1`.
- `just tsan` (`rake tests:tsan`) — runs `tests:fork` and the C++-driving Rust
  fuzzers under TSan in `.cache/sanitizers/tsan`.
- `just sanitizers` (`rake tests:sanitizers`) — runs ASan/UBSan followed by
  TSan; `just sanitizers-clean` (`rake tests:sanitizers:clean`) removes both
  worktrees. Both copy `build-config` and `config.h` from the main checkout,
  sync uncommitted edits without disturbing the main `.o` files, and accept
  `SANITIZER_TASKS` (default `tests:fork`), `SANITIZER_JOBS`, `SANITIZER_FUZZ`
  (`0|1`), and `SANITIZER_FUZZ_CASES` (or `PROPTEST_CASES`).
- `just tla` — runs the TLC scan lifecycle model check (requires
  `TLA2TOOLS_JAR`).

On macOS, the RPC suite needs a writable Qt identification cache. In a
restricted workspace, use a disposable Foundation test home (`.qttest` satisfies
the core’s test-mode path check):

```sh
qt_test_home=$(mktemp -d /tmp/.qttest-mkvtoolnix.XXXXXX)
CFFIXED_USER_HOME="$qt_test_home" ruby tests/corpus/rpc.rb
```

## What each check establishes

| Check | Establishes |
|---|---|
| Golden corpus | Whether generated options, saved configurations, or selected outcomes changed (regression check on the core) |
| Qt model differential | Whether mirrored tree operations match real Qt item models; use the [manual GUI check](../../tests/corpus/GUI-CHECK.md) for rules above the models, such as automatic destination naming |
| Identification and real-core RPC | Whether real media and the public RPC surface produce the expected state and replies |
| Rust client and encoder integration | Whether client requests work across the process boundary, including full encodes and installation |
| Qt job handoff | Whether the GUI can execute a job written by the core and honor its output protections |
| Scan lifecycle model and replays | Whether a bounded model admits unsafe schedules, and whether key schedules reproduce against the C++ core |
| Stateful fuzzers & stress suites | Randomized core RPC + `mkvmerge` invariants, lockstep Qt model parity, TUI `Stage` render/input/hit-geometry invariants, parser/framing/ffmpeg properties, and `merge.measure` + `mtx-encode` worker lifecycle concurrency |

Note that `rake tests:interop` terminates the GUI via timeout rather than a
clean close, so checks that depend on `MainWindow` shutdown hooks need a
different procedure.

## Ensure failures are visible

- **Use discriminating inputs.** Title and naming fixtures need input order and
  visible row order to differ; track-replacement fixtures should combine a move
  with adding a file.
- **Preserve meaning during normalization.** Replacing every serialized object
  ID with a single constant placeholder made distinct track orders compare
  equal.
- **Pair canned fixtures with real outputs.** Handwritten identification JSON
  once misspelled a property name that `mkvmerge` never emits, and synthetic
  legacy projects test migrations while real saved projects check serializer
  output.
- **Verify tests fail when broken.** Coverage shows which branches executed,
  not whether assertions check their effect; temporarily reintroduce a defect
  to confirm a test catches it.

Apply the same scrutiny to test runners: bound I/O and teardown, fail on
unsuccessful eligible comparisons instead of skipping failed child processes,
and report optional skips (such as missing `ffmpeg`) separately.

For live terminal resize regressions, drive resize events with a dialog or
inline edit already open and verify that focus and pending edits survive the
transition.

## Tests across a process boundary

Fake child processes help control timing and error injection, but can share
the same wrong assumptions as the client. Both the TUI and encoder unit suites
once passed while disagreeing on field names. Always pair scripted fakes (for
silence aborts and late failures) with end-to-end tests running the real
client, sidecars, and `ffmpeg` together. See
[protocol validation lessons](learnings.md#10-validate-messages-at-both-ends-of-a-process-boundary).

## Upstream sync evidence

For an upstream merge, run the corpus and Qt differential first, review golden
diffs against upstream behavior before updating them, and run the Qt job
handoff if queue logic changed.

- **v98.0 → v100.0.** The trial replay had one textual conflict; building
  exposed a new headless settings dependency, and the GUI comparison flagged
  upstream’s deliberate MIME change from `application/x-truetype-font` to
  `font/ttf` on macOS.
- **v104.0.** Six textual conflicts (the sixth from both sides editing the Qt
  info tab). The merge (`27162cfa5`) kept the fork’s bit-depth reporting and
  upstream’s stereo-mode reporting, adopted upstream library pins, and updated
  one attachment preview fixture (`d351ba783`) for basename reporting.
