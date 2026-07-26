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

## 3. Three ways a green test lied

Every one of these looked like passing coverage at the time.

### 3.1 Inert fixtures

Two seam B fixtures tested nothing while appearing to:

- `colour_matrix_coefficients` instead of `color_matrix_coefficients` — every
  colour field silently came back empty.
- `<flag>` and `<flag>WasSet` both set to `true`. `WasSet` is not a boolean
  "was it set"; it holds the value the *container* reported, and the emission
  test `WasSet != flag` is a change detector. Setting both to true means
  "unchanged", so all five accessibility flags emitted nothing.

Both were caught only by reading the recorded golden and noticing an expected
option was missing. Neither would ever have failed.

### 3.2 Normalisation that destroyed the signal

Pointer-valued fields must be tokenised before comparison. The first attempt
mapped every pointer to the same placeholder, which made `trackOrder` read
`["<id>", "<id>", "<id>"]` — so **a track reordering compared equal**. A test
that cannot fail is worse than no test, because it is counted.

Fixed by assigning identity-preserving tokens in document order. Then a
*second* gap appeared: the tokeniser knew about `objectID` and `trackOrder` but
not `appendedTo` or `appendedTracks`, the latter being pointers encoded as
strings. Enumerating the four `reinterpret_cast<qulonglong>` sites in `merge/`
found them all; discovering them one failure at a time would not have.

### 3.3 Scenarios with no discriminating power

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

Last measured over 49 corpus cases plus 37 differential scenarios:

| Area | Covered | Gate |
|---|---|---|
| Defaults engine (`Track::setDefaults*`) | 91.7% | 95% |
| Option builder (all four `buildMkvmergeOptions`) | 81.9% | 95% |
| `destination.cpp` | 92.3% | — |
| `file_adder.cpp` | 89.3% | — |
| `tab_policy.cpp` | 82.1% | — |
| `file_mover.cpp` | 81.7% (**0% from the corpus alone**) | — |
| `drop_rules.cpp` | 80.0% | — |
| `file_remover.cpp` | 77.1% | — |

Coverage says a line *ran*. It does not say anything would notice if that line
changed — four of the six sabotages above were on lines already counted as
covered. Treat these as an upper bound on confidence, not a measure of it.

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

**`fixOldVersion1` and `fixOldVersion2` sit at 0% and 20%.** They need `.mtxcfg`
files written by older MKVToolNix releases. Fabricating them would test our
reading of the migration code, not the migrations, so this is blocked on real
files from upstream's history rather than on effort.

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
