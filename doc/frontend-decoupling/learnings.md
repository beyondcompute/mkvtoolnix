# Learnings

Lessons from the frontend split, paired with the incident that motivated each
one. See the [architecture notes](README.md) and [testing strategy](testing.md).

## 1. Reading the code is not knowing the behavior

Every function involved here is open source and was read before being
reimplemented, yet six defects still slipped past inspection:

| What was read | What was missed |
|---|---|
| `Settings::load()`, grepped for `qApp\|QApplication\|QFont` | Zero hits, yet three GUI dependencies sat one indirection away (`defaultUiFont()` → `App::font()`) |
| `SourceFileModel::addFilesAndTracks()` | Mirrored faithfully, missing that `Tab` sets `m_firstInputFileName` three lines *after* calling it |
| `setDefaultsColor()` | Code says `color_matrix_coefficients`; fixture was written `colour_` |
| `Track::m_hearingImpairedFlagWasSet` | Holds the *container’s* value for change detection, not whether the user set the flag |
| `enableMuxingTracksByTheseTypes` | Read via `toList()`, so a single INI value parses as a string and yields an empty list |
| `MainWindow::get()` usage in models | Assumed null was safe because `connect()` short-circuits; it is also dereferenced for the palette |

Beyond transcription slips, three structural patterns stand out:

- **Nothing tells you where to stop reading.** The `firstInputFileName` bug sat
  in the model’s caller, not the model itself.
- **Grep cannot establish a closure.** Searching for direct symbol references
  misses indirect calls; `nm` symbol closure and an actual link answered the
  question in minutes.
- **Untyped carriers hide wrong names.** In `QVariantMap` bags and `QSettings`
  INI files, misspelled or misused keys fail silently without compile errors.

## 2. Measure before prioritizing

Three measurements reversed initial risk estimates within minutes:

- **Upstream churn.** Over two years, upstream made 60 commits to
  `src/common` and 28 to `src/merge`, compared to only 16 in `gui/merge` and
  5 in `gui/jobs`. The parts needing edits were the quietest.
- **Test coverage.** Measuring coverage showed `Attachment::buildMkvmergeOptions`
  and `setDefaultsNonRegular` had never executed at all — revealing a whole
  untested feature cheaply.
- **Link closure.** Measuring with `nm` showed the headless binary needed 22
  objects and 5 stubs with no `MainWindow`, resolving the main architectural
  unknown before code was written.

## 3. Establish a known-good reference early

Asking for a real `.mtxcfg` saved from MKVToolNix GUI after adding two files
(`Show.eng.wav` and `Show.ger.srt` — different track types with
language-bearing names) immediately exposed `firstInputFileName`, which static
reading and the initial corpus had missed. The automated Qt model differential
harness was worth building, but establishing one real GUI ground-truth sample
came first and guided what to automate.

## 4. Build the oracle before the product

Building `mkvtoolnix-core` first as a CLI test oracle (`rake tests:corpus`)
rather than starting with RPC or UI code made every subsequent refactor
verifiable, added standalone rebase value after upstream merges, and captured
behavioral expectations in a form independent of any frontend.

## 5. Duplication is safe when drift is detected

Deduplicating code across an ownership boundary is counterproductive: keeping
deliberate mirror copies — each citing the upstream model function it mirrors
and checked by `tests/corpus/differential.rb` — prevents merge conflicts on
rebases while catching drift automatically. See
[ownership decisions](README.md#ownership-and-shared-policy).

## 6. A green test is a claim that needs testing

Four of six deliberate sabotages initially passed because two fixtures tested
nothing and one normalizer erased track ordering. Break the implementation
intentionally to confirm a test notices; see
[ensure failures are visible](testing.md#ensure-failures-are-visible).

## 7. Ownership decides what is observable

Deleting the append cascade from `removeFiles()` changed no output — not
because the test was weak, but because the parent owns `m_appendedFiles` and
destroying the parent destroys the subtree regardless. Distinguish weak
scenarios (which should be strengthened) from structurally unobservable paths
(which should be documented as such).

## 8. Build-system constraints shape architecture

`Rakefile` compiles every `.o` beside its source without per-target object
directories, so no `.cpp` file can be compiled twice with different flags. That
eliminates `#ifdef HEADLESS` compile-time seams and dictates link-time seams
(omitting objects and supplying stubs) and runtime flags instead. Checking
build constraints early avoids designing around seams the build cannot express.

## 9. Call the code directly rather than inferring from side effects

The job queue was briefly documented as incompatible with the GUI because after
pointing the GUI at core-written job files, `settings` contained
`jobQueue/order=@Invalid()`. In reality, `Model::saveJobs()` only runs on a
clean `MainWindow::aboutToClose`, and the test harness had killed the GUI with
`SIGTERM`. Calling `Jobs::Job::loadJob` directly from the test harness settled
the question immediately — the files loaded cleanly with the right UUID,
status, and description. Treat inconvenient negative results with the same
scrutiny as positive ones, and invoke the target function directly whenever
possible.

## 10. Validate messages at both ends of a process boundary

A renamed encoder reply field, a misspelled request parameter defaulting to
stream zero, and an empty file list treated as a no-op all passed isolated
unit tests. Decode required fields strictly before mutating state (while
ignoring unknown fields for forward compatibility), give distinct failure
states distinct representations instead of collapsing them into `null` or empty
lists, share wire types where both sides share a language, and test the real
client against the real server and documented contract. See
[core RPC](protocol.md) and [testing strategy](testing.md).

When changing a protocol, audit transport/shutdown paths as well as normal
application requests — shutdown once kept sending an undeclared message after
application requests had been typed.

## 11. Test which files an operation creates or changes

During extraction, `--redirect-output` could truncate an existing destination
before the publish check, and adding a job under the queue writer lock rewrote
completed jobs and reset GUI warning acknowledgments. When moving file
operations behind a core, seed unrelated files with known contents, check that
they stay byte-identical, and verify what remains on failure. Use the real child
process for option parsing and filename collisions, and a fake child when you
need deterministic timing. See [RPC tests](../../tests/corpus/rpc.rb).

## 12. Check the media as well as the reported result

An audio tag row disappeared after a language edit because the only original
tag (`DURATION`) became a generated statistic, which identification excludes
from editable tag counts (a custom `COMMENT` tag survived). Similarly, a sparse
input produced audio spanning 1:47:42 with 47 minutes of gaps, and a truncated
input exited with code 0. Inspect extracted metadata, packet coverage, and
process exit status together rather than trusting exit code alone. See
[recovery decisions](decisions.md#incomplete-inputs).

## 13. Test interleavings between lock boundaries

The TLA+ scan model initially combined decrementing the worker count and
signaling the waiter into one atomic step, hiding a shutdown race where
shutdown observed zero workers while the last worker still needed the session.
Separating count updates, lifetime, and wake-ups exposed both premature exit
and a missed wake-up. Similarly, Undo move-grouping tests initially skipped
intervening edits and blocked steps, missing a case where a blocked move
preceded an unrelated edit and absorbed it into the drag’s Undo group. Model
atomic steps at actual lock boundaries, test blocked/intervening steps in
gestures, and replay counterexamples against the real core under TSan. See
[move checkpoints](protocol.md#files-and-tracks) and
[testing strategy](testing.md).

## 14. Enforce path, identity, and lifecycle invariants at boundaries

A cross-layer audit of `mkvtoolnix-core`, `mtx-encode`, and `mkvtui` exposed
three recurring failure modes where both halves looked right locally and broke
at the seam:

- **Child-process working directory (`scratch`).** `mtx-encode` still runs inside
  a disposable per-session `scratch` directory removed on exit, while
  `mkvtui` stays in the user’s working directory (and `mkvtoolnix-core` runs in
  the caller’s working directory so relative paths in `.mtxcfg` files resolve,
  falling back to `scratch` only if reading the current directory fails).
  Relative paths passed to Open/Save/Destination prompts, cover art, encoded
  `.mka` outputs, or empty/relative `ToPreviousDirectory`/`ToFixedDirectory`
  settings previously resolved inside `scratch` or diverged across processes.
  Absolutize user paths on the frontend
  ([`paths::absolutize`](../../tui-rust/src/paths.rs)) and reject non-absolute
  output directories in
  [`computeDestination`](../../src/mkvtoolnix-core/destination.cpp).
- **Immutable identity over presentation order.** `merge.moveTracks` reorders
  `state.tracks` without changing source container stream indices; deriving
  `audioIndex` from `state.tracks` position caused `mtx-encode` to transcode and
  replace the wrong audio stream. Compute container stream indices from
  immutable `track_id` order ([`encode_job`](../../tui-rust/src/session.rs)),
  and settle or cancel row-anchored UI modes when state updates move or remove
  their track.
- **Unregister before unlock, single-shot cleanup, shared terminal flags.**
  Clearing `m_scanner` after unlocking `m_scanMutex` ([`rpc.cpp`](../../src/mkvtoolnix-core/rpc.cpp)),
  re-running `WorkerGuard` cleanup in `Drop` after `send_outcome()`
  ([`encode-rust/src/server.rs`](../../encode-rust/src/server.rs)), and pushing
  Kitty keyboard enhancement flags without `REPORT_ALTERNATE_KEYS` in one of two
  call sites ([`keys::push_keyboard_enhancement`](../../tui-rust/src/keys.rs))
  all broke on handoffs. Clear active handles and emit terminal notifications
  before releasing locks or marking idle, guard `Drop` against double reset, and
  keep terminal mode push/pop in one shared helper.
- **Total variant policy over default-false trait checks.** `Rpc::changesConfiguration` previously used `if constexpr (requires { Command::changesConfiguration; }) ... else return false;`, silently allowing `merge.save` (and any newly added request variant) to bypass the busy mux/extraction guard by omission. Replace optional `if constexpr` fallbacks on security/state invariants with a required static member on every variant (`Rpc::BusyPolicy` on every `Rpc::Request` type in [`rpc_request.h`](../../src/mkvtoolnix-core/rpc_request.h)), failing the build whenever a new command leaves its busy behavior undecided.
- **Check `poll(2)` `revents` for `POLLNVAL` on `/dev/tty` (macOS).** On Darwin, `poll(2)` on `/dev/tty` returns `ready = 1` in 0 ms with `revents = POLLNVAL` (`0x20`), whereas `select(2)` honors the timeout (~150 ms). Ignoring `revents` caused `query_background()` ([`theme.rs`](../../tui-rust/src/theme.rs)) to fall into blocking `read(2)` and hang indefinitely on any terminal that does not reply to OSC 11/DA1, while masking broken grace-window timeouts in PTY tests that always supplied a reply. Fall back to `select(2)` on `POLLNVAL` (guarding `fd < FD_SETSIZE`), reject non-`POLLIN` events, and always pair positive-reply PTY probe tests with a silent-PTY timeout check ([`terminal_pty.rs`](../../tui-rust/tests/terminal_pty.rs)).
- **Parse Unix TTY input directly and omit hover tracking.** `crossterm 0.28.1`’s `mio.rs` read loop never breaks on EOF (`Ok(0)`) or non-`WouldBlock` errors and retries `EINTR` internally (pinning `mkvtui` at 100% CPU when a PTY master closes without `SIGHUP`), and its `parse_csi_sgr_mouse` panics with `0u16 - 1` underflow when macOS Terminal.app emits 0-based edge coordinates (`\x1b[<35;0;yM`, `\x1b[<35;x;0M`). Unix TTY input now reads from stdin behind `libc::poll` (falling back to `select(2)` on Darwin `/dev/tty` `POLLNVAL`) into a panic-free VT/SGR/Kitty parser ([`vt_input.rs`](../../tui-rust/src/runtime/vt_input.rs), [`terminal.rs`](../../tui-rust/src/runtime/terminal.rs)) that clamps coordinates, discards unknown private CSI replies cleanly without triggering false empty-poll exits, omits `?1003h` hover tracking, and restores mouse capture before disabling raw mode (flushing stdin on panic). In Qt, `QProcess::waitForReadyRead` spins when a child closes stdout while staying alive — break once stdout reaches `atEnd()` and bound `stopScanning()`.
