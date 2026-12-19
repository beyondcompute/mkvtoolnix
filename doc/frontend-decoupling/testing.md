# Testing strategy

Choose each check based on the claim being verified. See the
[corpus guide](../../tests/corpus/README.md) for case layout and commands.

## Run the checks

Most checks have `just` recipes (run `just` or see [the justfile](../../justfile)
for the full list and underlying `rake` targets):

- **Core & corpus (`just test-fork`):** Builds prerequisites first to avoid Rake
  concurrency races, then runs source, identification, RPC, corpus, and Qt
  differential checks.
- **Fast Rust suites (`just test-tui`, `just test-rust`):** Runs Clippy and
  non-ignored unit, snapshot, protocol, and property tests (keeping slow
  fuzzers `#[ignore]`d).
- **Stateful fuzzers & stress suites (`just test-fuzz`):** Runs the `#[ignore]`d
  stateful fuzzers (`tui_fuzzer`, `core_fuzzer` including
  `core_underlying_file_swap_fuzzer`, `qt_differential_fuzzer`) plus
  property and worker-lifecycle suites under `MTX_STRICT_TESTS=1`. Re-run any
  printed seed with `PROPTEST_RNG_SEED`, adjust cases with `PROPTEST_CASES`, or
  disable regression-file writes with `PROPTEST_DISABLE_FAILURE_PERSISTENCE=1`.
  `MuxOutput::publish` also supports `MTXCORE_TEST_MODE`-gated fault injection
  via `MTXCORE_TEST_FAIL_PUBLISH_INDEX` and `MTXCORE_TEST_FAIL_RESTORE_INDEX`
  for split-output rollback testing in `rpc.rb`.
- **GUI job handoff (`just test-interop`):** Exercises real Qt GUI queue
  execution; requires an offscreen-capable GUI build (check for an
  already-running GUI instance intercepting single-instance handoff if launches
  exit immediately). Note that it terminates the GUI via timeout rather than a
  clean close, so checks depending on `MainWindow` shutdown hooks need a
  different procedure.
- **Sanitizers (`just asan`, `just tsan`, `just sanitizers`):** Run in cached
  detached worktrees under `.cache/sanitizers/` (cleaned by
  `just sanitizers-clean`), copying `build-config` and `config.h` and syncing
  uncommitted edits without disturbing main `.o` files. `asan` passes
  `-fno-sanitize=vptr` so headless targets do not need `ProgramRunner` RTTI;
  both honor `SANITIZER_TASKS` (default `tests:fork`), `SANITIZER_JOBS`,
  `SANITIZER_FUZZ` (`0|1`), and `SANITIZER_FUZZ_CASES` / `PROPTEST_CASES`.

On macOS, the RPC suite needs a writable Qt identification cache. In a
restricted workspace, use a disposable Foundation test home (`.qttest` satisfies
the core’s test-mode path check):

```sh
qt_test_home=$(mktemp -d /tmp/.qttest-mkvtoolnix.XXXXXX)
CFFIXED_USER_HOME="$qt_test_home" ruby tests/corpus/rpc.rb
```

## Process lifetimes in tests

The test runners enforce explicit timeouts and process-group cleanup so a stuck
run cannot hang a session:

- **Ruby corpus drivers:** [`process_helper.rb`](../../tests/corpus/process_helper.rb)
  (`MtxTestProcess.capture_bounded`) drains stdout/stderr concurrently, enforces
  a timeout and tears down the child process group on timeout or unwind. Used by
  `run.rb`, `differential.rb` and `identification.rb`.
- **Rust PTY and fuzzer suites:**
  [`terminal_pty.rs`](../../tui-rust/tests/terminal_pty.rs) kills the PTY
  process group on drop and breaks its reader on `POLLERR`/`POLLNVAL`;
  [`qt_differential_fuzzer.rs`](../../tui-rust/tests/qt_differential_fuzzer.rs)
  runs `model-harness` in its own process group with a 30s `recv_timeout` reader
  thread and bounded drop.
- **Qt GUI interop:** [`interop.sh`](../../tests/corpus/interop.sh) leaves
  upstream `src/mkvtoolnix-gui/` untouched and instead wraps `mkvtoolnix-gui` in
  a detached pipe-EOF watchdog (120s cap) plus `SIGTERM`/`SIGHUP` handlers so
  parent exit or `SIGKILL` reaps the GUI process group.

## What each check establishes

| Check | Establishes |
|---|---|
| Golden corpus | Whether generated options, saved configurations, or selected outcomes changed (regression check on the core) |
| Qt model differential | Whether mirrored tree operations match real Qt item models; use the [manual GUI check](../../tests/corpus/GUI-CHECK.md) for rules above the models, such as automatic destination naming |
| Identification and real-core RPC | Whether real media and the public RPC surface produce the expected state, replies, EOF orphan cleanup, and atomic save failure recovery |
| Rust client, PTY & 3-way fault suites | Cross-process RPC/encoder integration, full encodes, 3-way `Stage`+core+sidecar fault injection, and real PTY raw/cooked, Ctrl+C/signal/`SIGKILL`, delayed SSH/grace OSC 11, `$EDITOR` save/reopen, and end-to-end interactive journeys (reorder/rename/exclude, overwrite decline, subtitle extract & add, real-sidecar re-encode to inspected media) |
| Qt job handoff | Whether the GUI can execute a job written by the core and honor its output and track-binding protections |
| Scan lifecycle schedule replays | Deterministic `MTXCORE_TEST_SCAN_PAUSE` schedule replays and rapid measure churn against the C++ core (and under TSan) |
| Stateful fuzzers & stress suites | Randomized core RPC + `mkvmerge` invariants, lockstep Qt model parity, TUI `Stage` render/input/hit-geometry invariants, parser/framing/ffmpeg properties, and `merge.measure` + `mtx-encode` worker lifecycle concurrency |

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
