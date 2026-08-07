# Testing strategy

Companion to [README.md](README.md) (findings) and [plan.md](plan.md) (sequencing).
`tests/corpus/README.md` covers the operational side — how to run things, the
file layout, how to add a case. This document is about what the tests are *for*,
what each can and cannot establish, and where they have already misled.

---

## 1. Why there are seven mechanisms

| Mechanism | What it establishes | What it cannot |
|---|---|---|
| gtest unit suites (290) | `src/common`, `src/merge`, `src/propedit` still work | **Nothing about this effort** — covers none of the code written here |
| Corpus seam A / A′ | The mkvmerge command line and the serialisation round-trip have not changed | Whether they were ever *right* |
| Corpus seam B | The defaults engine has not changed | Whether the canned identification JSON resembles reality |
| Corpus seam C | Our tree operations have not changed | Whether they match the models — by construction |
| Differential check | Our tree operations **do** match the real Qt models | Anything `Tab` does above the models |
| Manual GUI comparison | The whole `Tab` path, for one input pair, once | Anything not exercised that once |
| Interop check (`rake tests:interop`) | The core and the real GUI share a job queue and agree on what it means | Anything outside the queue |

Seven, not five: the corpus is three separate things wearing one name, and
conflating them is how seam C's weaker guarantee gets overlooked.

The last row is the only one that is not a comparison against a recording.
Everything else asks "does this still do what it did"; the interop check asks
"do the two implementations actually work together", and answers it by having
one queue a job and the other run it. A recording cannot go stale in a way that
hides a real incompatibility; this can only pass if both halves genuinely agree.

The gtest row is worth stating plainly because it is easy to mistake for
coverage: 290 passing tests sound reassuring and are entirely orthogonal to
everything built here.

## 2. The distinction that organises everything

The question to ask of any golden here is **who computed it**. Some record the
behaviour of upstream code we did not write; others record the behaviour of our
own reimplementation. Only the first kind is characterisation, and only the
second can be wrong in a way the corpus cannot see.

| Seam | Cases | The golden is produced by | So a green run means |
|---|---|---|---|
| A — argv | 35 | upstream `MuxConfig::load` + the four `buildMkvmergeOptions` | upstream's command line has not moved |
| A′ — round-trip | 7 | upstream serialiser + `fixOldVersion*` | upstream's on-disk format has not moved |
| B — defaults | 18 | upstream `FileIdentifier` + the defaults engine, **plus ours**: `addFilesAndTracks` ordering, `applyTitleFromFiles`, `computeDestination` | mixed — see below |
| C — structure | 6 | **entirely ours**: `file_remover`, `tab_policy` | our mirror has not moved |
| D — jobs | 3 | ours (`job_queue`) + upstream's `#GUI#` parsing and exit-code map | mixed |

**Characterisation** pins behaviour that already exists. Seam A and A′ are pure
characterisation: the code was there, we recorded what it did, and a change to
the recording means upstream behaviour moved. That is exactly the tripwire a
rebase needs — but note what it does *not* claim. It does not say the behaviour
is correct, only that it is unchanged. If upstream emits a wrong option today,
the corpus will defend that option.

**Seam C is not characterisation**, and this is the single most important caveat
in the suite. There was no headless implementation of the tree operations to
characterise — the behaviour had to be *written*, from reading
`SourceFileModel`/`TrackModel` and `Tab`. Its goldens record what our mirror
does. **If the mirror misread the original, seam C faithfully enshrines the
misreading.** The same applies to the parts of seam B's golden that our code
produces: file ordering, title, destination.

### 2.1 Which of our reimplementations actually have an oracle

For our own code, only an independent source of truth breaks the circularity.
Three exist, and they do not cover everything:

| Our code | Lines | Independent check |
|---|---|---|
| `file_adder`, `file_mover`, `file_remover`, `drop_rules`, `track_mover` | 745 | **`differential.rb`** — 51 scenarios against the real `SourceFileModel`/`TrackModel` via `src/model-harness` |
| `job_queue` (on-disk format) | 245 | **`interop.sh`** plus a `loadjob` scenario running the real `Jobs::Job::loadJob` |
| `file_adder` + `applyTitleFromFiles` + `destination` | — | **two configurations saved by hand from mkvtoolnix-gui v98.0.6**, byte-identical for both drag orderings (README §finding 16-17) |
| `tab_policy` — all of it but one function | 230 | **`GUI-CHECK.md`** — a manual procedure against the running GUI. Five saved-state checks agree byte for byte; the sixth, a modal question, matches the GUI's dialog word for word |
| `tab_policy`: `findExistingDestination` | — | not yet — needs the destination to already exist on disk |
| `destination` beyond those two inputs — the other policies, the uniqueness suffix, pending-job collision avoidance | 140 | **none** |
| `state` (display shaping) | 102 | none, and none is possible — it has no upstream counterpart |

**`tab_policy` was the weak point.** Four of the six seam C cases
(`0202`-`0205`) drive it, and every one of their goldens is our own output. The
differential harness cannot reach it: the harness drives the item models, and
these rules live in `Tab` *above* the models, so there is nothing to compare
against without a real GUI. That is what §2.2 addresses — not by automating the
unautomatable, but by writing the manual comparison down so it can be repeated.

### 2.2 What the manual GUI check established, and what it did not

`tests/corpus/GUI-CHECK.md` is that procedure, run once. A human drags four
generated files into mkvtoolnix-gui and saves a handful of configurations; the
script replays the equivalent core operation **on the same input configuration
the GUI started from** and diffs, so each check isolates one rule rather than
re-testing the add path.

Six rules checked, all agreeing:

| Rule | How it agrees |
|---|---|
| `setTitleMaybe` | title becomes `The Movie`, and the destination follows from the *title*, not the file name — `The Movie.mka` |
| `setMuxThis`, downward | unticking a parent track unticks its appended child |
| `setMuxThis`, upward | ticking the child while the parent is off is refused; the saved file is unchanged |
| `prepareFileForAttaching` | `.ttf` guessed as `application/x-truetype-font` |
| `ensureAtLeastOneTrackEnabledMaybe` | fires on *add to job queue*, not on save, and enables the first audio and first subtitle track |
| `checkIfMissingAudioTrackIsOK` | the GUI's dialog reads word for word what `preflight` prints |

The first five are diffs of saved configurations. The sixth cannot be — its
result is a modal question, not state — so it was compared against a screenshot
of the dialog.

**Sabotage then found a hole in the procedure rather than in the code.**
Breaking the guard that stops an appended track being included while its parent
is excluded left every check green: the procedure only ever unticked a *parent*
and watched the child follow, and the reverse direction was never performed. The
step above marked "upward" was added for it, and the guard is now covered.

That is worth generalising: **a manual procedure needs the sabotage protocol
exactly as much as an automated one**, and it is more expensive to discover a
hole in one, because closing it means asking a human to go back to the GUI.

One step was also inert by construction. The missing-audio question was to be
observed by adding a subtitles-only file — but the default policy is
`IfAudioTrackPresent`, which deliberately does not warn when the source never
had audio, so that step could not have raised the dialog it was written to
observe. It now uses a file with an audio track that is then excluded. Same
failure as the inert fixtures in §3.1, in a procedure rather than a file.

**One observation from the GUI that the diffs could not show.** With a parent
track excluded, the GUI *disables the child's checkbox* — the invariant is
enforced in the widget as well as in the policy. Our port has only the policy
half, which is the right half: a front-end that neglects to grey out the control
still cannot produce an illegal configuration, because `setMuxThis` refuses and
returns the flag it actually applied. Belt and braces upstream, braces here.

The honest summary: **seams A and A′ tell you about upstream, the differential
tells you about our tree operations, and the manual GUI check now covers every
`Tab` rule we ported except one.** The exception is `findExistingDestination`,
which only speaks when the destination already exists on disk, so triggering it
means arranging that first.

## 3. Four ways a green test lied

Every one of these looked like passing coverage at the time.

### 3.1 Inert fixtures

This is the most common failure mode by a wide margin — six instances so far,
every one caught by reading the recorded golden rather than by anything going
red. A fixture that configures nothing produces a golden that looks plausible
and a test that can never fail.

- `colour_matrix_coefficients` instead of `color_matrix_coefficients` — every
  colour field silently came back empty.
- `<flag>` and `<flag>WasSet` both set to `true`. `WasSet` is not a boolean
  "was it set"; it holds the value the *container* reported, and the emission
  test `WasSet != flag` is a change detector. Setting both to true means
  "unchanged", so all five accessibility flags emitted nothing.

- `splitMode=8`, one past the last valid value, so the split branch never ran.
- A chapter title number set on a fixture whose chapter file was `chapters.xml`.
  The option is only appended for `.ifo` files.
- `bcp47NormalizationMode=1`, which **is** the default (`canonical`). The
  option is emitted only when the mode differs from the default, so it never
  appeared.
- `whenToSetDefaultLanguage` and `defaultAudioTrackLanguage` written into the
  profile's `[settings]` section. They are read from `[defaults]`. A key in the
  wrong section is not an error — it is silently absent, and the profile behaves
  exactly like the default one.

The last of these is worth generalising: **preference keys are section-scoped,
and the section is not guessable from the key name.** `enableMuxingForcedSubtitleTracks`
lives in `[settings]`; `whenToSetDefaultLanguage` lives in `[defaults]`. Both
are "merge defaults" conceptually. Check `settings.cpp` for the enclosing
`beginGroup` before adding a key to a profile.

The general defence is the same each time: after recording a golden, read it
and confirm the option the case exists to test is actually present. A case whose
golden is indistinguishable from the default profile's is not testing anything.

### 3.2 A case description that contradicted its own golden

`b-defaults/0108` carried the note that `enableMuxingTracksByTheseTypes=0, 1`
"parses as a string and yields an empty list, disabling every type". Its own
recorded golden showed audio and video muxed and only subtitles disabled — the
value parses as `[audio, video]`, exactly as written. The note had been wrong
since the case was committed, and was propagated into a new case before the
golden was checked against it.

Descriptions are unverified prose sitting next to verified data. They drift,
and nothing catches it. When a description makes a factual claim about parsing
or defaults, confirm it against the golden in the same directory.

### 3.3 Normalisation that destroyed the signal

Pointer-valued fields must be tokenised before comparison. The first attempt
mapped every pointer to the same placeholder, which made `trackOrder` read
`["<id>", "<id>", "<id>"]` — so **a track reordering compared equal**. A test
that cannot fail is worse than no test, because it is counted.

Fixed by assigning identity-preserving tokens in document order. Then a
*second* gap appeared: the tokeniser knew about `objectID` and `trackOrder` but
not `appendedTo` or `appendedTracks`, the latter being pointers encoded as
strings. Enumerating the four `reinterpret_cast<qulonglong>` sites in `merge/`
found them all; discovering them one failure at a time would not have.

### 3.4 Scenarios with no discriminating power

Six deliberate sabotages of `Core::`, of which **four initially passed**:

| Sabotage | Caught? | Why not |
|---|---|---|
| `removeTrack()` leaves the track in `m_tracks` | yes | — |
| Drop-legality type check removed | yes | — |
| Sort-by-type disabled | **no** | Sequence reconstruction natural-sorts by file name first, so most inputs are ordered the same either way. Needed a case where alphabetical and type order disagree |
| Selection sort before moving removed | **no** | Every scenario listed indices ascending, making the sort a no-op. Needed a descending selection |
| Cross-parent arrival position forced to 0 | **no**, twice | The migration scenarios moved onto a parent with no appended files, where 0 is correct anyway. Needed a target that already has appends |
| Append cascade removed from `removeFiles()` | **no** | Genuinely unobservable — see §4 |

## 4. One sabotage that revealed the code, not the test

Deleting the append cascade from `Core::removeFiles()` changed no output at
all. That is not a weak scenario: `m_appendedFiles` is *owned* by the parent, so
destroying the parent takes the subtree with it regardless of whether the
cascade collected it.

The cascade is therefore defensive rather than load-bearing for anything the
core can currently reach. It would matter for appended files carrying
non-regular tracks, which land in the top-level track list — a state no current
operation produces. It is kept for fidelity with the model, and marked as
unexercised rather than quietly assumed correct.

## 5. The protocol this produced

**When adding a check, break the implementation on purpose, and keep breaking it
until something fails.** If nothing fails, either the scenario is not
discriminating or the code is not load-bearing — and those are very different
conclusions that look identical from a green run.

## 6. What coverage numbers do and do not mean

Measured by `rake tests:coverage`, over 84 corpus cases. Two metrics. **Lines**
asks whether a line ran at all. **Regions** counts each conditional
sub-expression, so `if (a || b)` is not covered until both operands have decided
the branch.

| Area | Lines | Regions | Gate | |
|---|---|---|---|---|
| Option builder | 100.0% | 98.2% | 95% | ok |
| Defaults engine | 99.2% | 97.9% | 95% | ok |
| `MuxConfig::load`/`save`/`fixOlderVersions` | 99.5% | 97.2% | 90% | ok |

**All three gates are met.** Twelve reachable regions remain uncovered in total,
and most of them are not worth chasing:

| Where | Why it is unreached |
|---|---|
| `mux_config.cpp:688` | the `canonical` arm of the BCP 47 expression — **dead**: `normalization_mode_e::default_mode` *is* `canonical`, so the guard that skips the default already excludes it |
| `mux_config.cpp:732` | `PROGRAM ERROR`, the defensive default of a `SplitMode` chain no valid enum reaches |
| `mux_config.cpp:404`, `:407`, `:570` | empty-configuration-file-name paths, not reachable from a fixture because the driver always passes a path |
| `mux_config.cpp:637`, `:655` | one operand each of a compound append condition |
| `source_file.cpp:30`, `:342` | association fixups for appended files at identification time; no command creates that shape |
| `track.cpp:168`, `:221`, `:723` | one operand each of a language-derivation and a duration-suffix condition |

Coverage of either kind still only says a line or branch *ran*. It does not say
anything would notice if it changed — four of the sabotages in §3 and §4 were on
lines already counted as covered. Treat these as an upper bound on confidence.

### 6.0 The third measurement error, and the biggest

These gates were reported as **missed by 11 to 30 points**, with a
recommendation that extraction should not proceed past them. That was wrong.

`llvm-cov` emits a region for every span it knows about, including *kind 2* for
blocks the preprocessor excluded and *kind 3* for formatting gaps. Counting
those as uncovered meant counting `#if defined(SYS_WINDOWS)` code as a testing
failure on macOS, where nothing can ever execute it. Of the option builder's 105
"uncovered" regions, **97 were preprocessor-excluded and 2 were gaps**. Six were
real.

| Group | reported uncovered | preprocessor-excluded | gaps | actually reachable |
|---|---|---|---|---|
| Option builder | 105 | 97 | 2 | **6** |
| Defaults engine | 27 | 22 | 2 | **3** |
| load/save | 76 | 71 | 2 | **3** |

The denominator now counts only regions that can execute on the platform under
test. The fixture work done before finding this was still worth doing — the
eleven ternaries and the three compatibility paths in §6.4 were genuine
unexecuted *code* regions — but the verdict attached to the numbers was not.

**A metric that a platform can never satisfy is not a gate, it is a bug.** The
tell was there: a 100% line figure sitting next to a 76% region figure should
prompt the question of what the extra regions are, and the answer was one field
in the exported JSON away.

### 6.1 Why this is measured with llvm-cov and not gcov

`llvm-cov gcov` mis-attributes counts. It reported the guard at
`source_file.cpp:221` as never executed, while disabling that single guard
failed exactly one corpus case and no other — as direct a demonstration of
dependence as this project has. Reproduced at `-O3` and, after rebuilding the
translation unit without the precompiled header, at `-O0`, so it was never an
optimisation artefact.

Source-based coverage settles it, on the same corpus and the same binary:

| line | gcov | llvm-cov | correct |
|---|---|---|---|
| 218 — loop body over an empty list | 1 | 0 | 0 |
| 220 — the `if` | 100 | 101 | 101 |
| 221 — the `throw` | never | 1 | 1 |

gcov shifted the throwing block's count onto the loop body above it. The
sabotage was right and the tool was wrong.

On like-for-like line coverage the two tools agree within about a point, so the
earlier figures were not fabricated — but a tool that silently misplaces counts
is not one to gate on, and its numbers are no longer quoted anywhere.

### 6.2 The extraction script was wrong before that

Earlier still, these numbers read 81.9% and 91.7%, and a plan was written around
closing "64 remaining lines" in the option builder. Those lines did not exist.
The script pulling per-function figures out of `gcov` took a **fixed 200-line
window** from each function's opening line, ran past the end of the shorter
ones, and counted `debugDumpFileList`, `debugDumpTrackList` and `nameForType` —
debug and translation helpers the corpus has no reason to touch — as uncovered
option-builder lines. Pure denominator.

### 6.4 What to take from four wrong measurements in a row

The reported coverage of this corpus has now been wrong four times: a
hand-rolled extractor with a broken function boundary; a tool that misplaces
counts around exception edges; a gate stated against the more flattering of two
metrics; and then, correcting that, a gate stated against a metric inflated with
code the platform cannot run. Each was found by a different means, and none by
re-reading the number.

The last pair is the instructive one. Moving from lines to regions was right in
principle and produced a *worse* answer in practice, because the stricter metric
brought unreachable code into the denominator with it. Tightening a measurement
is not automatically an improvement.

- **A measurement that drives prioritisation deserves the scepticism given to
  the code it measures.** Every one of these had a tell that was visible in the
  output and went unread: uncovered-line listings naming the wrong function,
  a `profiling: ... corrupt arc tag` warning on a stream nothing was reading,
  a 100% line figure sitting next to 151 unexecuted regions.
- **Prefer the measurement that can be checked against behaviour.** Where
  coverage and a sabotage disagree, the sabotage is evidence and the coverage is
  a hint.
- **Make the measurement reproducible before believing it.**
  `tests/corpus/coverage.sh` exists because the first errors happened while
  retyping ad-hoc shell, and two of them left instrumented objects behind. The
  script restores the build on any exit and verifies the restore.
- **Check what a denominator contains before gating on it.** `--kinds` prints
  the breakdown; had it existed earlier it would have shown 97 of 105 regions
  were `#if` blocks.

## 7. Approaches tried and abandoned

**An env-var dump hook inside `Tool::updateFileIdentificationProgress()`.**
The first plan for driving the real GUI: run it with `QT_QPA_PLATFORM=offscreen
--multiplex`, and on identification completion save the config and quit.
Workable — the GUI does run headless, confirmed — but it needs ~10 lines inside
a file upstream owns, and `--multiplex` only reaches *adding* files. Removal and
reordering have no CLI surface at all. The standalone harness supersedes it on
both counts: zero upstream changes, and it drives the models directly so it can
reach every operation.

**A debugger.** `lldb` can attach to the running GUI and call
`MainWindow::mergeTool()->currentTab()` methods. Fine for a one-off poke,
useless as a repeatable gate, so strictly worse than the harness for the same
effort. (It was still the right tool for diagnosing the harness's own crashes.)

**`QCoreApplication` for the harness.** The item models are GUI classes in the
literal sense: `SourceFileModel::createSourceIndicatorIcon()` builds a `QPixmap`
through a `QPainter`, which segfaults without a platform integration. The
harness uses the offscreen platform.

**Returning `nullptr` from the stub `MainWindow::get()`.** Enough for the
models' `connect()` calls, which short-circuit — but they also dereference it
for the palette when greying out disabled rows. The stand-in has to be
widget-shaped and a real instance.

**`#ifdef` seams.** Impossible: `Rakefile:104` places each `.o` next to its
source with no per-target object directory, so no file can be compiled twice
with different flags. Every seam is link-time or runtime.

**A bare `./configure` to enable gtest.** Failed on Ogg — `mac-build.sh` exports
per-dependency `CPPFLAGS`/`LDFLAGS`/`PKG_CONFIG_PATH` that a plain invocation
does not get. It failed safely, leaving `build-config` untouched.

**Grep to establish a link closure.** Searching `util/settings.cpp` for
`qApp|QApplication|QFont` returned nothing and produced a confident, wrong
conclusion that `Settings::load()` was headless-safe. Its three GUI
dependencies are one level of indirection away. Symbol closure with `nm`, then
an actual link, is what settled it.

## 8. Known gaps and concerns

**No media file is read anywhere in the corpus.** Verified by deleting an `.srt`
and watching seam A still pass. This is legitimate — the GUI never reads media
either; `mkvmerge` does — but it means nothing checks that the canned
identification JSON resembles real `mkvmerge -J` output. Both inert fixtures in
§3.1 came from that. Only `b-defaults/0111` and `0112` use harvested output.
Harvesting the rest in bulk is the mitigation and has not been done.

**`fixOldVersion1` and `fixOldVersion2` are covered by line but not by
region.** Three `a-roundtrip` cases load a version 1, a version 2 and a
group-less (pre-8.0.0) configuration and record the upgraded result, which runs
every line of both functions — but `fixOldVersion2` still has 12 of its 32
regions unexecuted, so a good part of its branching has only ever been taken one
way.

This was previously recorded here as blocked on real `.mtxcfg` files from
upstream's history, on the argument that fabricating them would test our reading
of the migration code rather than the migrations. That argument was half right,
and the half that was wrong cost the coverage. The migrations only read a
handful of named keys, and what they do to those keys is worth pinning
regardless of where the file came from: `defaultTrackFlag` collapsing from
tri-state to boolean, `WasPresent`/`WasSet` merging into one key that defaults
to true, an empty chapter name template acquiring the old default explicitly.
All four flag combinations are covered.

What genuinely does still need historical files is the claim that a real old
file *looks like* our fixture. The fixtures are version-N only in the way the
loader tests for; a real 2016 file may differ in ways the migration code ignores
but the rest of `load()` does not. That residual risk is stated in each case
description.

**`reDistributeAppendedTracksForFileRemoval` has no test.** It needs track-level
and file-level append relationships to disagree, which only drag and drop
produces. Implemented for fidelity; unreachable from the core's own operations.

**Additional-part paths in `file_remover`/`file_mover` are unexercised.** There
is no command to create additional parts.

**The `Tab` path was validated once, by hand, for one input pair.** Findings 16
and 18 rest on two saved configurations. The rules since mirrored from `Tab` —
the destination policy, the title rule and the copy-this-track invariant — sit
*above* the item models, so the differential harness cannot reach them at all;
it drives models. Re-running the manual comparison after adding them confirms
the saved configurations still match, which shows only that the new code does
not fire when it should not. The differential covers the models
thoroughly and `Tab` not at all; `firstInputFileName` was missing precisely
because it is set by `Tab`, not by a model.

**Everything is macOS/arm64.** No Linux or Windows run.

**The interop check stops the GUI by killing it.** There is no "run the queue
and quit" mode, so a `timeout` ends it. That is sound for what is asserted --
job status is written on status transitions, not only on a clean close -- but it
means the check cannot observe anything that happens during `aboutToClose`,
including `Model::saveJobs()` and therefore `jobQueue/order`.

**The premise has since been tested by the thing that can test it.** There is a
front-end -- `tui-rust/` -- and it drives this seam for everything it does, with
`tests/against_the_real_core.rs` and `tests/whole_encode.rs` running the real core,
the real sidecar and real ffmpeg. What that exercise found is in `learnings.md`,
and the short version is that the seam held: what it cost was a handful of untyped
mistakes at the wire, not a boundary in the wrong place.

## 9. Negative cases

Nine `a-argv` cases carry `"rejects": true` in `case.json`. The driver expects a
non-zero exit and compares the diagnostic on stderr instead of a result. They
cover: a settings version newer than this build, a settings file of the wrong
type, a duplicate file object id, a duplicate track object id, an out-of-range
container type, an out-of-range track type, a dangling `trackOrder` entry, a
dangling append target, and a file that is not a settings file at all.

**These exist for the cross-frontend contract more than for coverage.** Every
positive case asks what an implementation produces from valid input. Nothing
there detects a reimplementation that cheerfully accepts a configuration with a
dangling `trackOrder` entry and silently drops the track — which is precisely
the corruption a naive structure edit produces, and precisely what
`mux_config.cpp:460` exists to prevent.

Two properties of these cases are worth knowing before adding more:

**All nine record the same golden**, `error: invalid settings in file`. That is
the entire text of `InvalidSettingsX::what()` (`mux_config.h:22`); the loader
does not distinguish causes. The golden therefore asserts only "this was
refused". Discrimination comes from the other direction — if a guard is removed
the input *loads*, and the case fails with "expected the configuration to be
rejected, but it loaded". Verified for the file-type guard above.

**They compare stderr, so they are sensitive to anything else written there.**
A `--coverage` build whose `.gcda` files predate a recompile emits
`profiling: ... cannot merge previous GCDA file` on every run, which failed all
nine at once for a reason unrelated to the code. `profiling:` joins the driver's
`NOISE` filter. The deeper point is that this noise had been discarded silently
until a case started reading stderr — the corrupt-coverage warning was being
swallowed, and a coverage table was read off that corrupt data and believed.

## 10. The rebase drill

The whole approach rests on one bet: that upstream's future work can be absorbed
cheaply. That had never been tested. It has now, against a real delta —
upstream moved from 98.0 to **100.0**, 200 commits, touching every file the core
links (`mux_config.cpp` +94/−66, `settings.cpp` six commits +128/−81, both item
models, `tab.cpp`, `input.cpp`, `job.cpp`, `mux_job.cpp`).

Replaying our 50 commits onto it produced **one conflict**, three lines: upstream
modernised `Q("…")` to `u"…"_s` across the codebase, which collided with our
`PROGRAM EROR` typo fix. Resolved by applying our fix in their new idiom. The
typo is still present at 100.0, so that patch is still worth sending.

**The build then needed one new line.** `Settings::loadLastProgramRunnerAudioDir()`
is new and calls `App::programRunner()`, which our link stub aborts on. Three
other new or moved `programRunner()` call sites were already covered by the
existing guard. So the upstream patch surface grew by a single condition across
two major releases.

Two better-looking fixes were measured and rejected. Returning a real
`Jobs::ProgramRunner` from the stub needs `program_runner.o`, which pulls in
`MainWindow`, `Jobs::Model`, `Jobs::Tool`, `MediaPlayer` and `MessageBox` — the
entire GUI. Implementing `ProgramRunner` in the stub file means supplying a
`Q_OBJECT` vtable of ten virtuals and re-breaking whenever upstream adds one.
Guarding call sites scales worse in principle and better in practice.

### 10.1 What the suites said

| Suite | Result |
|---|---|
| corpus (69) | **all pass** |
| differential (51) | all agree |
| frontend, interop | pass |
| unit | 303 pass (290 before — upstream added tests) |
| Qt GUI build | clean |
| **gui-check (5)** | **4 agree, 1 differs** |

That the corpus passed unchanged across two major releases is the result worth
keeping: upstream's option builder, defaults engine, serialiser and structure
operations did not move. The characterisation held.

### 10.2 The one difference, and why the corpus missed it

`.ttf` now guesses `font/ttf` instead of `application/x-truetype-font`. Upstream
commit `b07a2babc` fixes a dead guard that had left the legacy-to-current MIME
map unpopulated — their own message notes their test never exercised the
normalisation, because on their platform Qt returns the modern type directly.
On macOS Qt returns the legacy type, so here it mattered.

**This is not a core-versus-GUI divergence.** Our saved evidence came from
mkvtoolnix-gui v98.0.6; a 100.0 GUI would say `font/ttf` too. Which is the
limitation worth recording: **a saved configuration is evidence only for the
upstream version it was saved from.** After a rebase, any GUI-check whose field
upstream deliberately changed will report a difference with nothing wrong. The
check tells you *something moved*; deciding whether it should have moved still
needs reading upstream's commit.

The corpus missed it because its only attachment fixture was a JPEG, whose MIME
type never touches the font tables. `c-structure/0206` now attaches a font. Its
golden deliberately records the *pre-rebase* value, so adopting 100.0 makes it
fail, be reviewed, and be re-recorded — which is what a change detector is for.
Verified: the case passes on the current base and fails on the rebased tree.

### 10.3 Conclusion

One three-line conflict and one guarded condition, for 200 upstream commits.
The sync cost the whole design was betting on is real, and it is small.

## 11. Tests on one side of a boundary

Eleven defects reached a user in one feature while every test passed, and the
tests were not weak -- they were on the wrong side of the seam. `encode-rust`
tested the sidecar against a fake ffmpeg. `tui-rust` tested the front-end against
a fake state. Nothing drove the front-end into the sidecar into ffmpeg, and every
one of the eleven lived exactly there.

A fake agrees with whatever its author assumed. That is what makes it useful for
timing and failure injection, and what makes it worthless for "what does the
other side actually say": the fake said `found` because the code read `found`.

Two harnesses now cross it, and both found things immediately:

* `tui-rust/tests/against_encoder.rs` -- the real startup path against the real
  sidecar. Caught three defects the day it was written.
* `tui-rust/tests/whole_encode.rs` -- real core, real sidecar, real ffmpeg, a
  real two-track file, driven through `App` and `session` as the event loop
  drives them. It presses keys and looks at the table.

Writing them required moving `apply`, `substitute` and the notification drains
out of `main.rs`. That was not tidying: three of the eleven were unreachable from
any test *because they lived in the binary*. Code in `main` is code nothing can
drive.

Both harnesses had a sabotage that did not bite on the first attempt, which is
the argument for running them:

* the skip guard called the function under test, so deleting the real paths made
  the test *skip* rather than fail -- it agreed with the bug because it asked the
  bug;
* the test encoded the last audio track, which the new file is appended directly
  after, so deleting the entire move loop still passed.

See [learnings.md](learnings.md) lesson 10 for the same finding from the type
system's side.
