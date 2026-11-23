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

## What a green run establishes

Goldens for options and serialization record upstream behavior. Goldens
produced by the core's tree operations record the mirror's behavior. Use the
Qt differential or the [manual GUI check](GUI-CHECK.md) to establish
agreement with the real GUI. [Testing strategy](../../doc/frontend-decoupling/testing.md)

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

The driver gives each case a copy of its settings profile, a scratch state
directory for the job queue, and Qt test mode for the identification cache.
The settings file is writable during a run, which is why the driver copies
the profile. Isolate all three locations. Setting only the profile path once
let tests write jobs into the real GUI's queue.

Leave `HOME` alone. Overriding it previously caused Qt to use the real
identification cache even with test mode enabled. For a restricted macOS
workspace, see the [disposable Qt cache setup](../../doc/frontend-decoupling/testing.md#run-the-checks).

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
that a deliberate regression proved was load-bearing. [Coverage evidence](../../doc/frontend-decoupling/testing.md)

## RPC reference

See the [core RPC reference](../../doc/frontend-decoupling/protocol.md) for
available methods and parameters. The corpus commands above are its CLI
test interface.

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
   fixtures have been caught the same way since. [Fixture checks](../../doc/frontend-decoupling/testing.md#check-that-a-failure-would-be-visible)

   Specifically: confirm the option or field the case exists to test actually
   appears, and that the golden differs from what the baseline profile would
   produce. A golden identical to `default.ini`'s is the signature of a
   preference that never took effect.
5. **Break the thing the case tests** and confirm this case, and ideally only
   this case, goes red. `--only <substring>` re-runs a subset — note it is a
   plain substring match, not a regex, and a pattern that matches nothing
   reports success rather than complaining.

## The differential check

`rake tests:differential` compares the core with the real Qt item models.
Most scenarios compare the resulting configuration. Drop-legality scenarios
compare the verdict. Automatic destination fields are excluded because the
Qt tab computes them above the models.

For a meaningful case, choose inputs on which the implementations could
disagree. Disabling sort-by-type went undetected until a case made name
order oppose type order. Reorder cases also need reversed selection order
and a destination that already has appended files, so position zero cannot
hide a wrong calculation. [Testing strategy](../../doc/frontend-decoupling/testing.md)

## The interoperability check

`rake tests:interop` needs an offscreen-capable Qt GUI build. The core queues
a job, the GUI runs it, and the core reads its saved status. If a launch exits
without doing work, check for a leftover GUI process that intercepted the
single-instance handoff.

## Seams

| Cases | Input and comparison |
|---|---|
| A. Options | Project and profile to `expected.argv` |
| A′. Project round trip | Project to `expected.mtxcfg`, including old-format fixtures |
| B. Defaults | Canned identification and profile to `expected.mtxcfg` |
| C. Structure | Tree operations to `expected.mtxcfg` |
| D. Jobs | Scripted mux progress or failure to the expected log and process exit |

For defaults and jobs, the harness puts `fake-mkvmerge` in the run directory
and on its `PATH`. This drives the usual identification and launch paths
with controlled responses. Include real-identification coverage when a
fixture depends on fields mkvmerge emits. Review the golden for the specific
option or change the case is intended to exercise.

## The RPC seam

`rake tests:rpc` checks the driver before running the core scenarios. These
tests assert behavior directly and report skips for missing optional tools.
Use focused cases for malformed requests, notifications, and changes that
must preserve the current project after a failure. The
[core RPC reference](../../doc/frontend-decoupling/protocol.md) defines the
interface.
