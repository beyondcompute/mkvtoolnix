# Testing strategy

Choose a check based on the claim being made. Use the [corpus guide](../../tests/corpus/README.md)
for case layout and commands, and the [scan lifecycle notes](../../tests/model-checking/README.md)
for model checking.

## Run the checks

- `rake tests:fork` builds the native tools and harness before running
  source, identification, RPC, corpus, Qt comparison, and frontend checks.
  Building first matters because Rake can run prerequisites concurrently.
- `rake tests:tui` runs the Rust tests and Clippy.
- `rake tests:kani` (optional, needs `cargo install --locked kani-verifier &&
  cargo kani setup`) model-checks `rpc-framing`: the length cap for every
  `usize`, and the body reader for every byte value and every short-read
  pattern up to 4 bytes (~10 s). `read_frame` and `write_frame` are not
  proved end to end: CBMC does not finish on `read_line`, `str` parsing or
  `format!`, even for one concrete frame (minutes), so those stay covered by
  the unit tests. `encode-protocol` is serde-only and has no proofs. Kani
  found no bugs here. The same task proves the cover selector transition
  preserves unique image assignment, allows generation only with a parent,
  and retains explicit small choices across a full-size replacement.
- `rake tests:interop` exercises the real Qt job handoff. Run it when changing
  queue persistence, ownership, or output publication.
- `rake tests:asan` builds and runs `tests:fork` with ASan + UBSan (with
  `-fno-sanitize=vptr` so headless targets do not need `ProgramRunner` RTTI) in
  a cached detached git worktree at `.cache/sanitizers/asan`.
- `rake tests:tsan` does the same with TSan in `.cache/sanitizers/tsan`.
- `rake tests:sanitizers` runs `tests:asan` followed by `tests:tsan`;
  `rake tests:sanitizers:clean` removes both worktrees. Both tasks copy
  `build-config` and `config.h` from the main checkout, sync uncommitted
  working-tree edits without disturbing the main build's `.o` files, and accept
  `SANITIZER_TASKS` (default `tests:fork`) and `SANITIZER_JOBS`.

On macOS, the RPC suite needs a writable Qt identification cache. In a
restricted workspace, use a disposable Foundation test home. The
`.qttest` path component passes the core's test-mode path check.

```sh
qt_test_home=$(mktemp -d /tmp/.qttest-mkvtoolnix.XXXXXX)
CFFIXED_USER_HOME="$qt_test_home" ruby tests/corpus/rpc.rb
```

## What each check establishes

| Check | Use it to establish |
|---|---|
| Golden corpus | Whether generated options, saved configurations, or selected outcomes changed. A golden produced by the core is a regression check on that core. |
| Qt model differential | Whether mirrored tree operations agree with the actual Qt item models. Use the [manual GUI comparison](../../tests/corpus/GUI-CHECK.md) for rules that live above the models, such as automatic destination naming. |
| Identification and real-core RPC | Whether actual media and the public core interface produce the intended result. |
| Rust client and encoder integration | Whether requests from the real client work across the process boundary, including a complete encode and installation. |
| Qt job handoff | Whether the GUI can run a job written by the core and respect its output protections. |
| Scan lifecycle model and replays | Whether a bounded model admits unsafe schedules, and whether selected schedules reproduce against the C++ implementation. |

The real GUI comparison added audio and subtitles in both orders. The file
list sorted the same way both times, but the first input still determined
automatic naming. The model differential could not detect that missing step
because the Qt tab owned it.
[Evidence](README.md#the-real-gui-comparison)

The GUI handoff check can observe on-disk job status after execution. Its
timeout stops the GUI without a normal close, so checks that require a
clean Qt shutdown need a different procedure.

## Check that a failure would be visible

- **Use discriminating inputs.** A fixture for title and naming policy needs
  input order and visible row order to differ. A fixture for track replacement
  should exercise a move as well as adding a file.
- **Keep meaning during normalisation.** Replacing every serialized object ID
  with the same placeholder made different track orders compare equal.
- **Pair canned fixtures with real outputs.** Handwritten identification
  used a property name mkvmerge never emitted. Generated examples catch that
  error. A synthetic old project checks migration rules, while an actual
  project saved by that release checks what its serializer emitted.
- **Separate execution from correctness.** Coverage identifies unvisited
  branches. Reintroduce the defect and expect the test to fail before treating
  the branch as protected.

The test runner needs the same scrutiny. A partial RPC reply once outlasted
the reader's deadline, and a notification could be returned twice. The
CLI/RPC comparison could report success after checking only 21 of 36 eligible
cases because failed child processes were skipped. Bound I/O and teardown,
fail on unsuccessful eligible comparisons, and count optional skips
separately. Injected child failures and a run without ffmpeg verified the
distinction.

When frame snapshots already differ, compare the failing output before and
after the change. The Rust edition migration produced identical diffs for
the seven existing mismatches across the tested toolchains.

Rendering isolated frames at different sizes checks geometry. For a live
resize regression, drive the resize event with a dialog or edit already open
and check that focus and the pending edit survive the transition.

## Tests on one side of a boundary

A fake process is useful for controlling timing and failures. A fake can
also agree with the assumption that caused the bug. For re-encoding, the
TUI and encoder tests both passed while their request and reply shapes
disagreed. Test the real client, sidecar, and ffmpeg together for stream
selection, metadata, and installation. Use a scripted child to verify
cancellation during silence and cleanup after a late failure.
[Protocol lessons](learnings.md#10-validate-messages-at-both-ends-of-a-process-boundary)

## Upstream sync evidence

For an upstream merge, start with the corpus and Qt differential. Review
changes to goldens against upstream behavior before recording them. Run
the real GUI handoff for queue changes.

- **v98.0 to v100.0.** The trial replay had one textual conflict. Running
  the build exposed a separate headless settings dependency. A GUI
  comparison also flagged a deliberate upstream MIME change from
  `application/x-truetype-font` to `font/ttf` on macOS.
- **v104.0.** The dry merge went from five conflicting paths to six after
  hardening. The extra conflict was where both sides changed the Qt info
  tab. The actual merge (`27162cfa5`) kept the fork's bit-depth and upstream
  stereo-mode reporting and adopted the upstream library pins. The tested
  fixture adjustment (`d351ba783`) used the basename now reported by
  identification while still checking preview against the stored
  attachment and the requested output directory.

A dry merge measures textual conflicts. Building and running the workflows
after resolving them checks behavior.

The original coverage investigation and trial results are available in Git at
`git show f0c77784e:doc/frontend-decoupling/testing.md`.
