# Cross-front-end behavioural corpus

Characterisation tests for the application logic that currently lives in the
MKVToolNix GUI. See `doc/frontend-decoupling/` for why this exists.

Two audiences:

1. **Regression detection.** Nothing in this repository tested
   `src/mkvtoolnix-gui` before this corpus. After a rebase onto upstream,
   `rake apps:core && rake tests:corpus` says in seconds whether merge
   behaviour moved.
2. **A specification for other front-ends.** The corpus is protocol-level, not
   API-level, so a Rust or Go re-implementation is checked against exactly the
   same cases as the C++ reference.

## Running

```sh
rake apps:core          # build the reference implementation
rake tests:corpus       # run every case
rake tests:coverage     # how much of the logic under test that actually exercises
```

Against another implementation:

```sh
MTXCORE_BIN=../mtx-tui/target/debug/mtxcore ./tests/corpus/run.rb
```

Useful flags: `--only PATTERN`, `--verbose`, `--create` (record missing
goldens), `--update` (overwrite existing ones — always review the diff).
`--only` is a plain substring match, not a regex, and a pattern matching nothing
reports success rather than complaining.

## What a green run does and does not mean

Goldens differ in **who computed them**, and that decides what a pass is worth:

- **Seam A and A′** record upstream's own `MuxConfig`/`Track`/`SourceFile` code.
  A pass means upstream behaviour has not moved. It does not mean the behaviour
  is right — if upstream emits a wrong option today, these cases defend it.
- **Seam C** records *our* reimplementation of rules that live in the Qt models
  and in `Tab`. A pass means our mirror has not moved. If the mirror misread the
  original, these cases enshrine the misreading.
- **Seam B** is a mixture: track fields come from upstream's defaults engine,
  while file ordering, title and destination come from our code.

The circularity in the second and third is broken from outside the corpus, and
not everywhere. `differential.rb` checks add/remove/move/drop against the real
item models; `interop.sh` checks the job format against the real GUI; and two
hand-saved GUI configurations check the add path end to end. **The `Tab` policy
rules in `tab_policy.cpp` — mux-this propagation, the pre-flight checks,
attachment preparation — have no automated check at all**, and four seam C cases
depend on them. See §2 of `doc/frontend-decoupling/testing.md`.

Those rules can be checked by hand against the running GUI, and that procedure
is written down: `GUI-CHECK.md` next to this file, driven by
`./tests/corpus/gui_check.rb`. It cannot be automated — the rules live above the
item models, so reaching them needs a real GUI and a human to drag files into
it — but it is repeatable, and each check replays the core's operation on the
same input configuration the GUI started from, so it isolates one rule instead
of re-testing the add path.

## The contract

This is the specification a re-implementation has to satisfy: the suites drive a
binary through these commands and compare what comes back. Diagnostics go to
stderr and are ignored.

| command | does | checked by |
|---|---|---|
| `argv <cfg>` | print the mkvmerge command line, one option per line, in order, unquoted | seam A |
| `build <out> <input>...` | identify, apply the defaults engine, write a configuration | seams B, D; differential |
| `roundtrip <cfg>` | load → save → load → save; print both paths | seam A′ |
| `remove <in> <out> <file>...` | remove files, cascading to what is appended to them | seam C; differential |
| `move <in> <out> up\|down <file>...` | reorder | differential |
| `candrop <cfg> <target> <track>...` | print `allowed`/`denied` for a proposed rearrangement | differential |
| `muxthis <in> <out> <track> yes\|no` | set "copy this track", maintaining the appended-track invariant | seam C |
| `preflight <in> [<out>]` | report the pre-mux checks and enable a track per type if needed | seam C |
| `attach <in> <out> <file> [force]` | admit or refuse an attachment | seam C |
| `run <cfg>` | execute the mux, reporting progress and output | seam D |
| `queue-add <cfg> [start]` · `queue-list` · `queue-run` | the on-disk job queue | interop |

Two requirements that are easy to miss and that the suites depend on:

**Identification must go through an executable named `mkvmerge`**, resolved from
the working directory or `PATH`, so the corpus can substitute its own. Muxing
must invoke it with `--gui-mode` and honour the `#GUI#` line protocol.

**Files are addressed positionally, and appended ones need two components.**
`N` is the Nth top-level file (or track); `N.M` is the Mth file appended to it.
Appended files are not in `MuxConfig::m_files`, so without that syntax the
cross-parent paths cannot be reached at all — which is how they went untested
for a while.

## Layout

```
tests/corpus/
  profiles/default.ini            preferences; an input, version-pinned
  fake-mkvmerge                   stand-in used by seam B
  cases/a-argv/<nnnn-name>/
    case.json                     {"seam", "profile", "description"}
    input.mtxcfg                  the fixture
    expected.argv                 the golden
    expected.error                instead, when case.json sets "rejects": true
    *.srt                         referenced media, if any
  cases/b-defaults/<nnnn-name>/
    case.json                     ... plus "inputs": [file names]
    identify/<basename>.json      canned identification, one per input
    expected.mtxcfg               the golden
```

## Placeholders and normalisation

Goldens must not depend on where the repository lives or which temporary
directory a run gets. The driver substitutes on the way in and reverses on the
way out:

| placeholder | meaning |
|---|---|
| `${CASE_DIR}` | the case's own directory |
| `${TMP}` | a fresh temporary directory, unique per case |

Path separators are normalised to `/`.

Seam B compares `.mtxcfg` content, where two further things need handling:

- **Object identity.** `objectID` and `trackOrder` hold raw pointer values cast
  to `qulonglong` (`merge/mux_config.cpp:519-521`) and differ between runs of
  the same binary on the same input. Each distinct pointer is replaced by a
  token assigned in document order (`<obj0>`, `<obj1>`, …) and `trackOrder` is
  rewritten through the same table. Using one shared placeholder would be
  wrong: `trackOrder` would read as `["<id>", "<id>", …]` and a reordering —
  exactly the regression worth catching — would compare equal.
- **Readability.** A `.mtxcfg` is a single line of JSON, so any difference would
  render as one unreadable multi-kilobyte line. Goldens are pretty-printed so
  diffs are line-oriented and reviewable.

Both are done structurally, on the parsed document, not with regexes over the
serialised text — a text normaliser stops matching the moment the formatting
changes, and would then silently let real differences through.

## Hermeticity

Each case runs with `MKVTOOLNIX_GUI_CONFIG_FILE` pointed at its profile,
`HOME` pointed at a per-case temporary directory, and `MTXCORE_TEST_MODE=1`,
which makes the core call `QStandardPaths::setTestModeEnabled(true)`.

Three separate mechanisms are needed, and each covers only part of the state:

| variable | relocates | does not cover |
|---|---|---|
| `MKVTOOLNIX_GUI_CONFIG_FILE` | the settings file | anything derived from `iniFileLocation()` |
| `MKVTOOLNIX_GUI_STATE_DIR` | `iniFileLocation()`, hence the **job queue directory** | the identification cache |
| `MTXCORE_TEST_MODE` | every `QStandardPaths` location, including the cache | — |

The settings file is also **written** to, not merely read — `jobQueue/order`
lands in whatever `MKVTOOLNIX_GUI_CONFIG_FILE` names. Each run therefore gets a
*copy* of its profile, because pointing that variable at the checked-in file
lets a run mutate its own input. That had already happened: a queue ordering
from a development run was committed into `profiles/default.ini`.

**Do not override `HOME`.** It looks like belt and braces and is the opposite:
Qt builds its test-mode paths from the home directory, so pointing `HOME` at a
scratch directory puts the identification cache back in the user's real one.
Every suite here did override it, and had been writing into
`~/Library/Caches/bunkus.org/mkvtoolnix-gui` for as long as they existed --
silently, because nothing reports where a cache went. The core now refuses to
start when `MTXCORE_TEST_MODE` is set and the relocation did not take, so this
mistake fails loudly instead.

Each was added after the corresponding leak was observed. The job queue one is
the sharpest lesson: with only `CONFIG_FILE` set, queueing a job writes into
`~/Library/Preferences/bunkus.org/mkvtoolnix-gui/jobQueue` — the directory the
real GUI manages. That happened during development, and the files had to be
removed by hand. Setting one isolation variable is not evidence that a test is
isolated.

## Profiles

Six, each a full settings file rather than a delta, so a case's behaviour never
depends on what a previous profile happened to set:

| Profile | Differs by |
|---|---|
| `default.ini` | — the baseline, generated from a default-constructed `Settings` |
| `only-english.ini` | muxing restricted by language |
| `no-subtitles.ini` | `enableMuxingTracksByTheseTypes` limited to audio and video |
| `bcp47-and-legacy-fonts.ini` | BCP 47 normalisation to `extlang`, legacy font MIME types on |
| `forced-subtitles.ini` | as `no-subtitles.ini`, plus `enableMuxingForcedSubtitleTracks` |
| `always-set-default-language.ini` | `whenToSetDefaultLanguage=Always`, default audio language `de` |

**Keys are section-scoped and the section is not guessable from the name.**
`enableMuxingForcedSubtitleTracks` is read from `[settings]`;
`whenToSetDefaultLanguage` and `defaultAudioTrackLanguage` are read from
`[defaults]`. A key in the wrong section is not rejected — it is silently
absent, and the profile behaves identically to `default.ini`, which makes every
case using it inert. Find the enclosing `beginGroup` in
`src/mkvtoolnix-gui/util/settings.cpp` before adding a key.

Enum-valued keys are stored as integers, and the integer is not always the
obvious one: `SetDefaultLanguagePolicy::Always` is **2**, not 0 — 0 is
`OnlyIfAbsent`. Check the enum rather than assuming declaration order matches
intuition.

## Coverage

```
./tests/corpus/coverage.sh
```

Builds instrumented, replays the corpus, reports per-group figures, and restores
an uninstrumented build on the way out — including on Ctrl-C, because a
leftover instrumented binary writes `profiling:` lines to stderr and the
rejection cases below compare stderr.

It reports **lines** and **regions**. Regions count each conditional
sub-expression, so `if (a || b)` is not covered until both operands have decided
the branch; that is the number the gates are stated against and the one worth
acting on. Line coverage is the flattering one — the option builder is at 100%
of lines with 151 of 533 regions unexecuted.

Uses clang's source-based coverage, not gcov. `llvm-cov gcov` was found to
mis-attribute counts around exception edges, reporting a guard as never executed
that a sabotage proved was load-bearing. Details in §6 of
`doc/frontend-decoupling/testing.md`.

## What the RPC surface can and cannot reach

23 methods. What a front-end can do today: open/save/create a configuration,
add and remove files, reorder files *and* tracks, edit track properties, ask
whether a rearrangement is legal, set five global fields, validate, mux with
streamed progress, and manage a job queue.

**What it cannot do yet**, audited against the Qt GUI rather than guessed:

| Gap | Where the logic lives | State |
|---|---|---|
| Additional parts | `SourceFile::m_additionalParts` | in the core, no RPC method |
| Attachments: add, remove, rename, set MIME | `Core::prepareAttachment` | partly in the core, no RPC method |
| Job start / stop / acknowledge / output | `Jobs::Model` | not extracted |
| Playlist selection for Blu-ray sources | `Tab::addDataFromIdentifiedBlurayFiles` | not extracted |

Three gaps from the first version of this audit have since been closed:
appending (`merge.appendFiles`), track detail (the identification properties now
travel with every track in `merge.state`), and the output-tab fields —
`merge.set` reached five of them and now reaches twenty-four, published by
`merge.globalSchema`.

That last one is worth the note. It began as a hand-written chain of five keys,
which meant the set of things a front-end could change was decided by whoever
last edited that chain. It is now a table both front doors walk, so the CLI and
the RPC layer cannot drift on which fields exist or what their values mean, and
adding a field is one row rather than an edit in two codebases.

## Negative cases

A case may assert that its input is **refused** rather than loaded, by setting
`"rejects": true` in `case.json`. The driver then expects a non-zero exit and
compares the diagnostic on stderr, stored as `expected.error` instead of the
usual golden.

These are part of the cross-frontend contract, not just coverage. Positive cases
only ask what an implementation produces from valid input; nothing there catches
a reimplementation that accepts a configuration with a dangling `trackOrder`
entry and silently drops the track.

Two things to know before adding one:

- **The golden is always `error: invalid settings in file`.** That is the whole
  of `InvalidSettingsX::what()`; the loader does not distinguish causes. So the
  golden asserts only "refused", and a new case is only worth adding if removing
  its guard makes the input *load* — which is what to check, rather than
  matching on the message.
- **They compare stderr**, so anything else written there breaks them all at
  once. A `--coverage` build with stale `.gcda` files emits `profiling:` lines
  and does exactly that; the driver's `NOISE` filter drops them.

## Adding a case

1. Create the directory and a `case.json`.
2. For seam A, produce an `input.mtxcfg` — either save one from the GUI, or
   build one with `mkvtoolnix-core build`, then replace absolute paths with
   `${CASE_DIR}` / `${TMP}`. For seam B, list `inputs` in `case.json` and drop
   the canned `mkvmerge -J` output into `identify/`.

   Editing an existing `input.mtxcfg` into a new one is usually quickest, but
   three things must be fixed up or the load throws `InvalidSettingsX` with no
   indication of which one is wrong:

   - **`input.trackOrder` must list this case's own `objectID`s**, in mux
     order. Copying a fixture and adding tracks leaves it pointing at the
     original's ids, and every id in it must resolve.
   - **Every group needs `numberOfEntries`** — `files`, `tracks`,
     `attachments`, `attachedFiles`, `additionalParts`, `appendedFiles`.
     A group without it is read as empty.
   - **A source file's `type` must be a valid `mtx::file_type_e`** (17 is
     Matroska, 27 SRT). It is range-checked on load.

   Attachment tracks are the exception to the first rule: they live in
   `attachedFiles` and are *not* listed in `trackOrder`, because the loader
   skips them there for compatibility with pre-v3 files that did list them.
3. `./tests/corpus/run.rb --create`.
4. **Read the generated golden.** A recorded golden is only as good as the
   review it got; an unreviewed one just enshrines whatever happened. The
   corpus caught an invalid `splitMode` in its own first fixture batch this
   way — the value was out of range and the command line silently contained
   the marker string `PROGRAM EROR` instead of failing. Five more inert
   fixtures have been caught the same way since; see §3.1 of
   `doc/frontend-decoupling/testing.md`.

   Specifically: confirm the option or field the case exists to test actually
   appears, and that the golden differs from what the baseline profile would
   produce. A golden identical to `default.ini`'s is the signature of a
   preference that never took effect.
5. **Break the thing the case tests** and confirm this case, and ideally only
   this case, goes red. `--only <substring>` re-runs a subset — note it is a
   plain substring match, not a regex, and a pattern that matches nothing
   reports success rather than complaining.

## The differential check

`differential.rb` compares mkvtoolnix-core against the **real Qt item models**,
via `src/model-harness`. Run `rake tests:differential`.

Seams A and B characterise behaviour that already existed. Seam C could not:
`Core::addFilesAndTracks()` and `Core::removeFiles()` are hand-written mirrors
of logic inside `SourceFileModel`/`TrackModel`, so their goldens record what the
mirror does. If the mirror misread the models, the corpus enshrines the
misreading. This check is what closes that gap.

It is also what makes the duplication deliberate rather than accidental. This
fork keeps its own copy of the models' logic **on purpose**, so upstream's files
stay untouched and rebases stay cheap; the price is a test that notices when the
two drift. **Run it after every rebase.** A failure means upstream changed
behaviour inside the models, and the change needs porting into `Core::`.

The harness needs no changes to any file upstream owns. It links the real
`source_file_model.o` and `track_model.o` and supplies the handful of
`MainWindow` symbols they reference itself.

Two shapes of scenario: most compare the resulting configuration; the
drop-legality ones compare a verdict. For those the core prints
`allowed: <reason>` and the harness a bare `allowed`/`denied`, so only the first
word is compared — the reason is the core's own addition, for a front-end to
show a user.

Expected difference, filtered out: `destination`, `destinationAuto` and
`destinationUniquenessSuffix` come from `Tab::setOutputFileNameMaybe()`, which
belongs to `Tab`, not the models.

**Verify the scenarios, not just the code.** Each of these was checked by
deliberately breaking `Core::` and confirming the check fails. Two results from
doing that are worth recording, because both look like passes:

*Sequence reconstruction natural-sorts the batch by file name first*, so for
most inputs the ordering is identical whether or not sorting by type also runs.
Disabling sort-by-type outright left five of six scenarios passing. Only
`name order opposes type order` — where alphabetical and type order disagree —
notices.

*Removing a parent file drops its appended files regardless of the cascade*,
because `m_appendedFiles` is owned by the parent: destroy the parent and the
subtree goes with it. Deleting the cascade from `removeFiles()` outright changed
no output at all. The cascade is therefore defensive rather than load-bearing
for anything the core can currently reach — it would matter for appended files
carrying non-regular tracks, which land in the top-level track list. Removal
*is* covered: breaking `removeTrack()` so it leaves tracks in `m_tracks` fails
all four removal scenarios.

*Moving needed four attempts to become discriminating.* Three plausible
sabotages passed against the first scenario list: omitting the selection sort
(every scenario listed its indices in ascending order already, so sorting was a
no-op), and mis-computing the cross-parent arrival position — twice, because the
first migration scenarios moved a file onto a parent with no appended files,
where the correct answer is zero anyway. The scenarios that notice are
`listed high-to-low` and
`appended file migrates onto a parent that has appends`.

Reaching those at all required addressing appended files, which are not in
`MuxConfig::m_files`. Hence the `N.M` index syntax: `N` is a top-level file,
`N.M` the Mth file appended to it. Without it the entire cross-parent migration
path — the most intricate code in `file_mover.cpp` — cannot be exercised.

A differential test is only as good as the scenario that would notice. Break the
implementation on purpose when adding one, and keep breaking it until something
fails.

## The interoperability check

`interop.sh` is the only check here that is not a comparison against a
recording. Run `rake tests:interop`.

The core queues a mux as pending-automatic; the real Qt GUI is started against
that queue directory, loads it, runs the job, writes the destination file and
updates the job's status; the core then reads that file back. It needs a GUI
build and the offscreen platform, so it is not part of `rake tests:corpus`.

Two hazards it has to work around, both of which produce convincing false
results:

- **Single-instance detection.** A GUI left running by an earlier `timeout`
  absorbs the next launch, which exits having done nothing. An empty log and no
  work looks exactly like the failure of whatever is being tested. The script
  cleans up after itself; if it ever reports nothing at all, check for a stray
  process first.
- **How the GUI is stopped.** There is no "run the queue and quit" mode, so a
  `timeout` ends it. Job status survives that, because it is written on status
  transitions rather than at close — but nothing that happens during
  `MainWindow::aboutToClose`, `Model::saveJobs()` included, can be observed this
  way.

## Seams

**A — `.mtxcfg` + preferences → mkvmerge argv.** 35 cases, nine of them
negative (see below). Golden is
`expected.argv`.

**A′ — serialisation round-trip.** 7 cases, three of which load an
older-version configuration and record the upgrade, sharing seam A's richest fixtures.
Golden is `expected.mtxcfg`.

**B — canned identification + preferences → post-`setDefaults()` state.**
18 cases. Golden is `expected.mtxcfg`. This pins the defaults engine
(`merge/track.cpp:147-342`): language derivation from file names, BCP 47
normalisation, the commentary and hearing-impaired name heuristics, colour
metadata, and the per-type enable policy.

Identification is hermetic — no media files are needed. `case.json` lists
`inputs`, and `identify/<basename>.json` holds the canned response, so a case
is a JSON document plus a profile. That makes cases cheap to write and cheap to
harvest in bulk from `mkvmerge -J` output.

`fake-mkvmerge` stands in for the real binary. There is no preference for the
executable's path — `Settings::actualMkvmergeExe()` is hardcoded to
`exeWithPath("mkvmerge")` — so the driver wins the search another way: the
first thing `exeWithPath` checks is `"mkvmerge"` relative to the working
directory, ahead of `<applicationDirPath>/../mkvmerge`, which is the real
binary. It then returns that bare relative name, which QProcess resolves
through `PATH`. The driver therefore sets **both** the working directory and
`PATH` to the run's temporary directory. No C++ changes were needed.

### No media files, and what that costs

Neither seam reads a media file, because the GUI never does either: `mkvmerge`
identifies files and returns JSON, and everything downstream operates on that
JSON. The honest boundary is therefore JSON, not bytes.

Seam A does no file access at all — a `.mtxcfg` is already-identified state and
the input paths are only ever strings. (The `.srt` files kept next to those
cases are referenced by path but never opened; they exist so the argv can be
handed to a real mkvmerge by hand if anyone wants to check it.) Seam B replaces
mkvmerge with `fake-mkvmerge`, and its inputs are empty placeholder files.

**The cost: nothing here verifies that the canned JSON resembles what real
mkvmerge emits.** A fixture with a misspelled or misunderstood property is
inert — it tests nothing while appearing to test something. That has already
happened twice in this corpus: `colour_matrix_coefficients` instead of
`color_matrix_coefficients`, and setting `<flag>` and `<flag>WasSet` to the
same value, which suppresses the option because `WasSet` holds the *original*
value and the emission test is a change detector.

Both were caught only by reading the recorded golden and noticing the expected
option was missing. Until canned JSON is harvested from real `mkvmerge -J`
runs rather than hand-written, that review step is the only thing standing
between a fixture and a comfortable illusion.

### The add-files path

The GUI's add-files path is `Tab::addOrAppendIdentifiedFiles()`
(`merge/input.cpp:1574`) followed by `SourceFileModel::addFilesAndTracks()`
(`merge/source_file_model.cpp:342`). Two steps of it lived in the Qt item
models rather than in the domain layer; both are now reproduced headlessly by
`Core::addFilesAndTracks()`:

| step | preference | default |
|---|---|---|
| sort files and tracks by type on insertion | `m_mergeSortFilesTracksByTypeWhenAdding` | `true` |
| reconstruct `file.001`/`file.002` sequences into appended files | `m_mergeReconstructSequencesWhenAdding` | `true` |

Two cases recorded the old behaviour and flipped when each landed, which is
exactly what a characterisation corpus is for:

- `0105-track-order-as-identified` recorded plain identification order and
  became video/audio/subtitles when sorting arrived.
- `0104-multiple-files-appended-order` recorded two independent files and
  became one file with the other appended when reconstruction arrived.

`0110-not-a-sequence` is the control: two unrelated names must stay separate,
so detection cannot quietly become too eager.

The logic now exists twice — once in the models for the GUI, once in the core.
Unifying them is outstanding.

A third step, `Tab::setDefaultsFromSettingsForAddedFiles()`, *is* reproduced
(`applyAddedFileSettings()` in the core). Note it must run after
identification, not before: `FileIdentifier::identify()` already invokes the
defaults engine (`util/file_identifier.cpp:97`), so re-running `setDefaults()`
afterwards silently undoes it.

**C — structure operations.** 6 cases. Golden is `expected.mtxcfg`.

Unlike A and B these are **not** characterisation tests. There was no headless
implementation to characterise: the behaviour had to be written first, from
`SourceFileModel`/`TrackModel`. The goldens record what the new code does, so
their value is regression detection rather than proof of fidelity. Read them
against the models, not just for internal consistency.

Removal is the operation covered so far: it cascades to appended files, takes
every track of a removed file with it, and must leave no dangling reference in
`trackOrder` — which is the specific way a naive implementation corrupts a
configuration.

### Still to come

- **Seam A′ old versions against real files.** Cases 0027–0029 cover
  `fixOldVersion1` and `fixOldVersion2` with constructed version 1, version 2
  and group-less configurations, which pins every transformation those functions
  perform. What they do not establish is that a `.mtxcfg` written by a 2016
  release loads at all — only that our migrations do the documented thing to the
  keys they touch. Real files from upstream's history would close that.
- **Seam D** — job lifecycle. `fake-mkvmerge` is the right place to add a
  scripted `#GUI#progress` / `#GUI#warning` stream. Nothing covers the job
  queue, because none exists yet.
- **The two remaining unreached guards.** `MuxConfig::load` throwing on an
  empty configuration file name is not reachable from a fixture, since the
  driver always passes a path; and `Track::fixAssociations` rejecting a dangling
  `appendedTracks` entry needs a track-level append relationship that no command
  currently creates.
- **`Tab` rules still in the GUI** — the pre-flight checks
  (`checkIfMissingAudioTrackIsOK`, `ensureAtLeastOneTrackEnabledMaybe`,
  `findExistingDestination`) and attachment admission.

Moving, reordering and the `canDropMimeData` legality predicate are **done**;
they live in the differential rather than here, since seam C's goldens record
only what our mirror does.

## The RPC seam

`rake tests:fork` builds the tools and runs the fork's source, identification,
RPC, corpus, Qt differential, and front-end smoke tests together.

```sh
rake tests:rpc
```

The RPC task checks its driver with local subprocesses before running the core
scenarios. Missing optional fixture tools are reported as skips. The mux cases
in `d-jobs` record the expected core process exit in `case.json` alongside the
expected mux log.

`mkvtoolnix-core serve` speaks JSON-RPC 2.0 over stdin and stdout. Everything
else in this directory drives the CLI, one process per operation; this suite
covers what only the protocol has.

**Framing is LSP-style** — a `Content-Length` header, a blank line, then exactly
that many bytes — and not newline-delimited JSON. Mux output is forwarded
through the same channel and mkvmerge emits arbitrary bytes, newlines included,
so a line-based protocol would corrupt precisely the payload a front-end most
needs intact. A length prefix also lets a reader in any language consume a
message before it can parse one.

**Objects get stable ids**, `f3` and `t17`, not positions. The CLI addresses
files positionally, which is fine for a one-shot command and wrong for a
front-end holding a reference across edits: removing a file renumbers
everything after it, and a front-end still holding `2` is now pointing at a
different file with no way to know. Ids are minted on first sight, survive
every operation that does not delete the object, and are never reused. They are
also not the `objectID` values the `.mtxcfg` stores — those are raw pointers
cast to integers, an on-disk detail that would become permanent the moment a
front-end saw one.

**Notifications are the reason the framing matters.** A mux streams
`merge.progress` and `merge.line` while the request that started it is still in
flight, so a client cannot assume the next message is its answer -- it reads
until it sees a reply carrying its own id and keeps the notifications it passes.
mkvmerge output lands in those messages verbatim, newlines and all, which is
what a line-delimited protocol would have mangled.

Scenarios are written inline rather than as case directories, because they
assert named properties rather than compare recorded output — there is nothing
to review or re-record, and a regression should read as a failed claim.

Two of them are worth knowing about because sabotage found them wanting:

- *a refused open leaves the previous configuration untouched* originally
  asserted that the session was left **empty**, which passed whether or not the
  code was correct, because the reset happened before the load either way. It
  also described worse behaviour than it should: losing an open configuration
  to a mistyped path is a bad trade. The server now loads into a temporary and
  adopts it only on success.
- *buildOptions returns an unescaped argv array* first checked for shell quotes
  on a fixture whose paths contained nothing worth quoting. It now sets a
  destination with spaces — but see the note in the scenario: `effectiveOptions()`
  never shell-quotes at all, so what it really pins is that the destination
  reaches argv verbatim.

### Why there is no `identify.fromJson`

The plan sketched one as seam B's hermetic door: hand the core canned
`mkvmerge -J` output instead of letting it run the real binary. It was dropped
after measuring the price. `FileIdentifierPrivate` lives in
`util/file_identifier.cpp`, so a subclass cannot set the output it parses;
reaching it means moving that class into a `_p.h`, which is an upstream-owned
file and a patch carried across every future rebase.

The corpus already identifies hermetically, by copying `fake-mkvmerge` into the
working directory and putting that directory first on `PATH` — `Settings::exeWithPath()`
finds it there. No patch, and it exercises the real identification path
including the cache. A second route to a property we already have is not worth
a permanent change to a file upstream owns.

`identify.file` exists instead, and answers a question a front-end actually has:
what is in this file, without committing to adding it.
