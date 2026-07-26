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

**Characterisation** tests pin down behaviour that already exists. Seams A, A′
and B are characterisation: the code was there, we recorded what it did, and a
change to the recording means behaviour moved.

**Seam C is not**, and this is the single most important caveat in the test
suite. There was no headless implementation of the tree operations to
characterise — the behaviour had to be *written*, from reading
`SourceFileModel`/`TrackModel`. Its goldens therefore record what our mirror
does. **If the mirror misread the models, seam C faithfully enshrines the
misreading.**

That gap is why `tests/corpus/differential.rb` exists. It runs the real models
via `src/model-harness` and compares. Seam C is regression detection; the
differential is the correctness check.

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

Last measured over 60 corpus cases plus 37 differential scenarios:

| Area | Covered | Gate |
|---|---|---|
| Defaults engine (`Track::setDefaults*`) | 99.0% | 95% |
| Option builder (all four `buildMkvmergeOptions`) | 99.6% | 95% |
| `MuxConfig::load`/`save`/`fixOlderVersions` | 95.7% | 90% |
| `destination.cpp` | 92.3% | — |
| `file_adder.cpp` | 89.3% | — |
| `tab_policy.cpp` | 82.1% | — |
| `file_mover.cpp` | 81.7% (**0% from the corpus alone**) | — |
| `drop_rules.cpp` | 80.0% | — |
| `file_remover.cpp` | 77.1% | — |

The first three rows are per-function and were re-measured after the fix in
§6.2. The `*.cpp` rows below them are whole-file figures produced by a different
path in the same script and have **not** been re-verified; treat them as
indicative only.

All three gates are met. The `load/save` figure includes nine negative cases
(§9) that assert malformed configurations are *refused*. What is left uncovered
is, in order: six
`throw InvalidSettingsX` error paths, one defensive `Q("PROGRAM ERROR")` that no
valid enum value can reach, playlist handling, and the version-3 compatibility
branch that moves attached files out of `trackOrder`.

Coverage says a line *ran*. It does not say anything would notice if that line
changed — four of the six sabotages above were on lines already counted as
covered. Treat these as an upper bound on confidence, not a measure of it.

### 6.1 Where coverage and sabotage disagree, believe the sabotage

Case `a-argv/0034` feeds a source file whose container type is out of range. Its
guard is `source_file.cpp:220-221`. Disabling **only** that guard fails
**only** that case, which is as direct a demonstration of dependence as this
project has. `gcov` nevertheless reports line 221 as never executed — at `-O3`
and, after rebuilding the translation unit without the precompiled header, at
`-O0` too, so it is not an optimisation artefact.

At `-O0` the lines around it read: 101 executions arriving at the loop above the
check, 100 at the `if`, 100 continuing past it. The single invocation that threw
contributes no increment anywhere, and the `throw` line reads `#####`. Two other
`throw InvalidSettingsX` sites in the same file do record their hits, so
"exceptional exits lose their counters" does not survive as an explanation
either. **The mechanism is unresolved.**

What is resolved is which evidence to trust. Coverage is a hint about what was
*reached*; a sabotage is a measurement of what the tests actually *hold*. Only
the second is evidence, and this is the second time in this branch's history
that acting on a coverage number without a behavioural check would have produced
a wrong conclusion — the first being §6.2 below.

### 6.2 The measurement was wrong for several weeks

These numbers previously read 81.9% and 91.7%, and a plan was written around
closing "64 remaining lines" in the option builder. Those lines did not exist.
The script extracting per-function coverage from `gcov` output took a **fixed
200-line window** from each function's opening line, which ran past the end of
the shorter functions and counted whatever came next — `debugDumpFileList`,
`debugDumpTrackList`, `nameForType` — as uncovered option-builder lines. Those
neighbours are debug and translation helpers the corpus has no reason to touch,
so they were pure denominator.

Matching braces instead of counting lines gave 95.7% for the same corpus, on the
same binary, in the same run. The gate had already been met.

**A measurement that drives prioritisation deserves the same scepticism as the
code it measures.** The tell was available and ignored: the "uncovered lines"
listing named functions that were not the function being measured. That was
visible in the output every time it ran.

The `file_mover.cpp` row is a reminder of a different trap: the corpus alone
never invokes `move`, so a green `rake tests:corpus` says nothing about
reordering. The two suites are complementary and both are required.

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

**`fixOldVersion1` and `fixOldVersion2` are now fully covered**, by three
`a-roundtrip` cases that load a version 1, a version 2 and a group-less
(pre-8.0.0) configuration and record the upgraded result.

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

**There is still no front-end.** The whole premise — that this seam is a good
one to build against — remains untested by the only thing that could test it.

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
