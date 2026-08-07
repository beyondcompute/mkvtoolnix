# Implementation plan — decoupling logic from the Qt GUI

Companion document: [README.md](README.md) — goal, considerations and the full research
findings this plan is built on. See also [testing.md](testing.md) and
[learnings.md](learnings.md).

**Every phase is done.** This is kept for why the phases were ordered as they were,
which is the part that would be lost. Where it sketches methods -- `merge.patch`,
`prefs.get`, `merge.canMove` -- it is superseded: [protocol.md](protocol.md) is the
surface that exists, and a test fails if that file and the dispatch table disagree.

Status, by phase:

| Phase | State |
|---|---|
| 0 — de-risking spike | **done** |
| 1 — core skeleton + seam A corpus | **done**, except the RPC layer, which was deliberately deferred |
| 2 — seam B, identification and defaults | **done**, and validated against the running GUI |
| 3 — structure operations | **done** — add, remove, move and drop-legality, all differentially checked |
| 4 — job queue | **done** — running a mux (`#GUI#` protocol, exit-code mapping, seam D), plus queueing, ordering and persistence. Verified end to end: the core queues a job and the real GUI runs it (`rake tests:interop`). Not done: concurrency, and a design for two processes sharing one queue directory |
| 5 — lift policy out of `Tab` | **done for the rules that operate on a configuration** — destination, title, copy-this-track, the pre-mux checks, overwrite detection and attachment admission. What remains in `Tab` is selection handling and widget wiring, which a front-end supplies itself |
| 6 — front-end | **done** — `tui-rust/` is a terminal front-end over the RPC layer: files and tracks from `merge.state`, editing, reordering, undo, measuring, a real mux, and a second sidecar for re-encoding. `tests/against_the_real_core.rs` drives it against the real core |

The RPC layer of phase 1 was postponed on purpose: the corpus is what makes every later
step verifiable, and its goldens survive a protocol change, so it was built first.

The largest unvalidated assumption -- whether this seam is pleasant to build a
front-end against -- has since been tested by building one. It held. What it cost was
not the boundary but the wire: every defect the front-end suffered at the seam came
from an untyped JSON object, and the write-up is `learnings.md` §10, which is the
longest section in that file for a reason.

Line references are against `release-98.0` + local commits.

## Context

We want alternative frontends for MKVToolNix — a TUI first (Rust or Go), possibly other GUIs
later — without abandoning the existing Qt GUI and without making future rebases against
upstream (`codeberg.org/mbunkus/mkvtoolnix`, we're 6 commits ahead of `release-98.0`) painful.

Three findings reframe the problem:

**1. The GUI packs far less logic than its size suggests — roughly 10%.**

| What | Lines | State |
|---|---|---|
| Domain model + mkvmerge option builder | 2,372 | **Already headless** — plain classes, QtCore only, no `QObject` |
| ↳ of which the *defaults engine* (`track.cpp:147-342`) | ~200 | The single highest-value logic in the product |
| Identification + parsing | ~750 | Frontend-neutral; shells out to `mkvmerge -J` |
| Structure rules trapped in Qt item models | ~1,200 | Must be rewritten — the `QStandardItem` tree is authoritative |
| Policy trapped in the `Tab` QWidget | ~800 | Must be lifted |
| Job queue domain half | ~1,200 | Mostly liftable |
| **Total actual logic** | **~6,300** | of 64,211 GUI lines |

The other ~90% is Qt Designer forms (28,634 lines in `forms/`), widget helpers, tooltips and
translation — a new frontend simply discards it.

**2. That logic has never been tested.** 781 regression tests and 36 gtest unit files exist;
**zero** touch `src/mkvtoolnix-gui/`. So the plan's first deliverable is not the TUI — it's a
characterization test corpus that pins current behavior. That corpus is what makes both
"reimplement in Rust" and "rebase onto upstream" safe instead of hopeful.

**3. Upstream churn is inverted in our favor.** Over the last 2 years (499 upstream commits):
`src/common` 60, `src/merge` 28 — but `gui/merge` 16, `gui/util` 15, `gui/jobs` 5. The parts
upstream actively develops are exactly the parts we don't touch.

**Explicitly out of scope:** making `src/merge` (mkvmerge core) usable as a library. ~64 mutable
globals (`src/merge/output_control.h:122-186`), ~130 file-scope statics, `mxerror()` → `exit()`
(`src/common/common.cpp:102-115`), globals leaking into 28 files of `src/input`/`src/output`.
Keep the subprocess boundary — the GUI already uses it and it's a fine contract.

## The upstream relationship

The requirement is to keep **receiving** upstream's work cheaply. It is not assumed that
upstream wants any of this back, and nothing here depends on their accepting it.

That rules out the tidy-looking move of extracting shared units from files upstream
maintains: it buys conflicts without reducing the hand-porting that an upstream behaviour
change requires either way. This fork therefore duplicates the logic it needs, leaves
upstream's files alone, and detects drift with a test instead
(`tests/corpus/differential.rb`).

**After every rebase onto upstream, run both `rake tests:corpus` and
`rake tests:differential`.** The first says whether characterised behaviour moved; the
second says whether the Qt item models diverged from the headless mirrors of them.

Rationale in `README.md` §2 and §6.13; the testing side in `testing.md`.

## Approach

A **headless sidecar binary**, `src/mkvtoolnix-core/`, that links the *existing* GUI domain
classes and speaks JSON-RPC over stdio. Additive: one new directory, ~15 changed lines in
existing files, ~20 Rakefile lines. The Qt GUI keeps working untouched.

Its first job is to be a **test oracle**, not to serve the TUI.

```
tests/corpus/  ──replay──>  $MTXCORE_BIN  (C++ oracle │ Rust impl │ Go impl)
                                 │
                           QProcess → mkvmerge (unchanged, upstream)
```

### Two hard constraints discovered during research

- **No `#ifdef` seams are possible.** `Rakefile:104` (`$all_objects = $all_sources.collect { |f| f.ext('o') }`)
  places each `.o` next to its source; there is no per-target object dir, so a file cannot be
  compiled twice with different flags. **Every seam must be link-time or runtime.**
- **`Settings::load()` is not headless-safe.** It calls `defaultUiFont()` (`settings.cpp:526`
  → `App::font()`), `CommandLineDialog::platformDependentDefaultMode()` (`:573`), and
  `addDefaultRunProgramConfigurations` (`:663` → `App::programRunner()` at `:891,914,946`).
  Handled by link stubs + one guard, but this is why Phase 0 exists.

## Phase 0 — De-risking spike · ✅ DONE

**Complete and passing.** See finding 14 in `doc/frontend-decoupling/README.md`.

`src/mkvtoolnix-core/` contains `main.cpp`, `gui_link_stubs.cpp` and `spike-build.sh`. The
binary links 22 GUI objects + 2 of its own, runs under `QCoreApplication` with no QPA plugin
and no `DISPLAY`, and completes: identify (`mkvmerge -J`) → `setDefaults()` → `MuxConfig` →
`.mtxcfg` → `buildMkvmergeOptions()` → real `mkvmerge` → valid `.mks`.

Verified with `Some.Movie.2019.ger.srt` / `.fre.srt`: the defaults engine derived `ger`/`fre`
from the file names and normalised them to BCP 47 `de`/`fr`; the muxed output reports
`lang=ger ietf=de` / `lang=fre ietf=fr`. Full `rake` build stays clean and the Qt GUI links.

**GUI patches applied so far — 4 changes, ~8 lines:**

| file | change |
|---|---|
| `util/settings.h` + `util/settings.cpp` | `static bool s_headless`; guard `addDefaultRunProgramConfigurations` |
| `merge/mux_config.h` | `findErrorInStructure()` protected → public (needed by `merge.validate`) |
| `merge/mux_config.h` | initialise `m_chapterGenerationMode` — **bug fix, see below** |

`App::settingsBaseGroupName` and `Util::dirPath` are currently *copied* into
`gui_link_stubs.cpp`. Phase 1 must move the originals (to `util/settings_names.cpp` and
`util/file.cpp`) so there is exactly one implementation of each.

**Three things the spike surfaced that static analysis had not:**

1. `main()` must call `mtx_common_init()` like every other mkvtoolnix binary
   (`mkvtoolnix_gui.cpp:79`); without it `translatable_string_c::get_translated()` segfaults.
2. **`MuxConfig::m_chapterGenerationMode` was uninitialised** (`mux_config.h:85`) — the only
   scalar member with neither an in-class initialiser nor a constructor assignment. A
   default-constructed `MuxConfig` produced a garbage mode and a spurious
   `--generate-chapters interval:`. The GUI masks it because `Tab` always assigns from the UI.
   Fixed; worth sending upstream.
3. **Seam A′ cannot be a raw byte comparison.** `objectID` and `trackOrder` are raw pointers
   cast to `qulonglong` (`mux_config.cpp:519-521`) and differ run to run; everything else is
   byte-identical. The normaliser must tokenise both — this was missing from the corpus design
   below, which listed only job ids and version strings.

Also confirmed live: `MKVTOOLNIX_GUI_STATE_DIR` does **not** isolate the identification cache
(it went to `~/Library/Caches/bunkus.org/mkvtoolnix-gui/`), exactly as predicted.

**Remaining for Phase 0:** confirm the same build on Linux. Everything above is macOS/arm64.

## Phase 1 — Core skeleton + Seam A corpus · ✅ DONE (RPC layer deferred)

**Seam A: `.mtxcfg` + preferences INI → exact mkvmerge argv.** The best seam in the project —
pure, hermetic, needs no media files. Input format already exists (a `.mtxcfg` *is* a serialized
`MuxConfig`); output is an ordered `QStringList` from `CommandLineOptions::effectiveOptions()`,
a perfect golden artifact. Transitively covers `SourceFile`/`Track`/`Attachment::buildMkvmergeOptions`,
`buildTrackOrder`, `buildAppendToMapping`.

**Seam A′ rides along free:** `load → save → load → save` must be byte-identical, and loading
`.mtxcfg` v1-v6 must be stable — characterizes `fixOlderVersions` (`mux_config.cpp:302-390`) and
the pointer-identity serialization at `mux_config.cpp:519-521` at zero extra fixture cost.

Deliverables: RPC framing (LSP-style `Content-Length` headers — *not* newline-JSON; mkvmerge
output contains arbitrary bytes), `core.hello`, `prefs.load`, `merge.open/save/state/buildOptions/validate`;
Rakefile target; `tests/corpus/run.rb` + `rake tests:corpus`.

**Value even with no TUI:** `git rebase upstream/main && rake && rake tests:corpus` tells you in
under a minute whether upstream moved merge behavior. Worth the phase on its own.

## Phase 2 — Seam B: identification + defaults engine · ✅ DONE

**Seam B: canned `mkvmerge -J` JSON + preferences → post-`setDefaults()` state.** Widen the
boundary past `Track::setDefaults` to `FileIdentifier::parseOutput()` → whole `SourceFile` tree →
`SourceFile::setDefaults()`, dumped via `MuxConfig::save()` (one serializer, already covered by A′).
Covers all 11 `setDefaults*` functions plus `parseContainer/parseTrack/parseAttachment/parseChapters/
parseGlobalTags/parseTrackTags`.

Needs `util/file_identifier_p.h` extracted so a `CannedFileIdentifier` subclass can inject output
(`identify()`, `parseOutput()`, `output()` are already `virtual`).

**Now the highest-value logic in the GUI is pinned.**

## Phase 3 — Seam C: structure operations · ✅ DONE

The Qt tree is authoritative today: `SourceFileModel::updateSourceFileLists()`
(`source_file_model.cpp:543-575`) and `TrackModel::updateTrackLists()` (`track_model.cpp:510-540`)
*clear* `MuxConfig::m_files`/`m_tracks` and rebuild them by walking `QStandardItem` rows, deriving
`m_appendedTo`/`m_appendedFiles`/`m_additionalParts`/`m_appendedTracks`.

This cannot be a characterization test — there's no headless implementation to characterize, so
it must be **written**. Reimplement from the models: the derivation above, the cascade in
`removeFile` (`source_file_model.cpp:392+`) and `reDistributeAppendedTracksForFileRemoval`, the
legality predicate in `canDropMimeData`, and sequence detection via
`mtx::sequenced_file_names::analyzeFileNameForSequenceData` (`source_file_model.cpp:342-390`).

Validate differentially: after any structure op, `merge.buildOptions` must match a hand-built
equivalent `.mtxcfg` — **Seam A is the oracle**, no assertions on tree shape needed.
Recommended (+2 days): a throwaway harness driving the real Qt models under
`QT_QPA_PLATFORM=offscreen`, diffing `MuxConfig` against the new implementation for identical op
sequences. Converts "I think I got it right" into evidence.

**What was done.** `Core::addFilesAndTracks()`, `removeFiles()`, `moveFilesUpOrDown()` and
`canDropTracks()` in `src/mkvtoolnix-core/`, mirroring the model functions above and each
naming the one it mirrors.

The harness turned out to be worth more than "recommended, +2 days" suggested, and it is not
throwaway. Built as `src/model-harness`, it links the real `source_file_model.o` and
`track_model.o` and needs **no changes to any file upstream owns** — the models reference only
a handful of `MainWindow` symbols, which it supplies itself. It reaches operations the GUI's
command line cannot: `--multiplex` covers adding files, while removal and reordering have no
CLI surface at all. `tests/corpus/differential.rb` drives both implementations over 37
scenarios and is the standing rebase gate.

That harness also removed the argument for restructuring upstream's files: with drift
detectable, the mirrors can stay duplicated. See README §6.13.

## Phase 4 — Job queue · ✅ DONE (single-writer)

Link `jobs/job.o` + `jobs/mux_job.o`. Build `Core::JobQueue` replacing the domain half of
`Jobs::Model` (952 lines): scheduling (`model.cpp:517`), persistence (`job.cpp:295-303,312-351,396-413`),
ordering (`model.cpp:682-760`). This *is* real duplication against `Jobs::Model` — accept it here,
revisit extracting a shared queue once Seam D makes it safe.

**Seam D: fake mkvmerge → job lifecycle.** A scripted binary emitting `#GUI#progress N%` /
`#GUI#warning` / `#GUI#error` and exiting with a chosen code; assert the ordered notification
stream and final on-disk queue state. Characterizes `MuxJob::processLine` (`mux_job.cpp:102-136`)
and the exit-code map (`:147-165`). Hooks in with **zero patches** — just set
`Settings::get().m_mkvmergeExe`.

**Decision required:** the queue dir (`Settings::iniFileLocation()/jobQueue`) will be shared with
a running Qt GUI. For v1, single-writer with an advisory lock; second instance refuses to manage
the queue. Do not attempt concurrent multi-writer.

## Phase 5 — Lift policy out of `Tab` · ✅ DONE (for config-level rules)

~800 lines of real rules live in `Tab : QWidget` (one class across `tab.cpp` 673, `input.cpp` 2374,
`output.cpp` 848, `attachments.cpp` 638).

**Lift the ~350 genuinely pure lines into `src/mkvtoolnix-gui/merge/policy.{h,cpp}`** — shared, so
both `Tab` and the core call it. Placement in `gui/merge/` (not `mkvtoolnix-core/`) is deliberate:
the diff reads to a maintainer as an ordinary "extract pure functions from a fat widget" refactor,
`git blame`/`--follow` survive rebases, and upstream might even take it.

Rejected alternatives: *duplicate in the sidecar* — the drift would be silent and this policy
**is** the product (`setOutputFileNameMaybe` encodes 5 destination policies plus a
"don't override manual edit" heuristic; `generateUniqueOutputFileName` encodes `" (N)"` collision
avoidance that also consults pending job destinations — if the frontends disagree, users lose
files). *Leave it to each frontend* — same problem, worse. Note the smell that settles it:
mux-this propagation is **already implemented three times inside `Tab`** (`input.cpp:985-1023`,
`:1024-1050`, `:1135-1167`). A fourth copy is not a plan.

Three rules make the lift work:
1. **Callbacks, not calls** — inject `fileExists` and `pendingJobTargets` instead of reaching into
   `MainWindow::jobTool()->model()` (`input.cpp:1980`).
2. **Return decisions, don't perform them** — `computeDestination()` returns a result; `Tab` does
   the `setText`. This line is exactly the RPC boundary.
3. **Don't lift `withSelectedTracks`** (`input.cpp:928`) — "apply to selection" is genuinely a UI
   concept; the core's equivalent is `merge.patch` with an explicit id list.

Functions to lift: `suggestOutputFileNameExtension` (`input.cpp:1880-1906`), `setTitleMaybe`
(`:1853-1877`), `setOutputFileNameMaybe` (`:1908-1955`), `generateUniqueOutputFileName`
(`:1957-1996`), `propagateMuxThisToAppended` (×3 above), `checkIfMissingAudioTrackIsOK`
(`tab.cpp:489-521`), `ensureAtLeastOneTrackEnabledMaybe` (`:523-563`), `findExistingDestination`
(`:445-474`), `prepareFileForAttaching` (`attachments.cpp:234-280`).

**Sequencing matters:** do this *after* Seams A and B exist. Then each extraction is verifiable —
extract, `rake tests:corpus`, expect zero diffs. Lifting first is how you silently break the GUI.

## Phase 6 — Rust/Go TUI (parallel track, starts after Phase 1)

Written against the corpus from day one: implement `core.hello` + Seam A, run
`MTXCORE_BIN=… rake corpus`, watch it go green case by case.

**Total to a TUI that builds merge configs and runs a job queue: ~35-55 days**, of which ~12-18 is
the test corpus. That ratio is correct and should not be compressed.

## Test corpus design

Protocol-level, not API-level — that's what survives the jump to Rust/Go.

```
tests/corpus/
  VERSION, README.md          # normalization rules are normative
  profiles/                   # default.ini + 5 branch-exercising preference profiles
  cases/<seam>/<nnnn-name>/
    case.json                 # {"seam":…, "profile":…}
    input.mtxcfg | identify/*.json
    request.jsonl             # literal JSON-RPC frames
    expected.jsonl
```

Driver `tests/corpus/run.rb` (matching the existing `tests/run.rb` convention) spawns
`$MTXCORE_BIN`, replays requests, normalizes, diffs. It knows nothing about C++:

```
MTXCORE_BIN=src/mkvtoolnix-core/mtxcore         rake tests:corpus   # C++ oracle
MTXCORE_BIN=../mtx-tui/target/debug/mtxcore-rs  rake tests:corpus   # Rust impl
```

**Normalizer** (implemented once, in the driver): absolute paths → `${CASE_DIR}`/`${TMP}`, native
separators → `/`, version strings and job ids → stable tokens, floats → fixed precision (matters
for `setDefaultsColor`, `track.cpp:317-321`), and — **required, confirmed in Phase 0** —
`objectID` and `trackOrder` → stable tokens, since both are raw pointers cast to `qulonglong`
(`mux_config.cpp:519-521`) and differ between runs of the same binary on the same input. Exclude font/geometry/splitter prefs explicitly —
they legitimately differ headless because `defaultUiFont()` is stubbed; discovering that as a
flaky diff wastes a day.

**Capability manifest:** `core.hello` returns `{"protocol":1, "capabilities":[…]}`. A Rust impl
that has only Seam A declares so and the driver *skips* rather than fails the rest — this is what
lets the port proceed incrementally.

**Bootstrapping**, in order:
1. ~25 **hand-written** Seam A cases from `doc/man/mkvmerge.xml` — assertions of intent, not
   snapshots. All 8 `SplitMode` values, `ChapterGenerationMode`, track order, `--append-to`,
   attachments, `--webm`. These are the regression tripwire; review by hand.
2. ~400 **generated** Seam A cases (permuting fields pairwise), golden
   recorded from the oracle. Honest characterization: "whatever it does today is the spec." Flat
   argv lists are diff-readable in bulk.
3. Seam B inputs **harvested free**: run `mkvmerge -J` over the existing regression test media,
   check in the JSON only (no media in repo). ~200 shapes × 5 profiles ≈ 1000 cases at zero
   authoring cost. Highest-yield step.
4. Profiles generated from `Settings::save()` on a default-constructed `Settings`, then
   version-pinned — never regenerate silently.

**Completion gate** (objective, not a feeling) — `./tests/corpus/coverage.sh`:
`Track::setDefaults*` ≥ 95% · `*::buildMkvmergeOptions` ≥ 95% · `MuxConfig::load/save/fixOlderVersions` ≥ 90% ·
`FileIdentifier::parse*` ≥ 90%. Below these, the seam is not characterized and extraction must not
proceed past it.

**Stated against region coverage, not line coverage** — each conditional
sub-expression counts separately, and only regions the platform can actually
execute are counted. **All three gates are met**: 98.2% / 97.9% / 97.2%, with
twelve reachable regions uncovered in total, most of them defensive defaults or
paths no fixture can construct. They were briefly reported as missed by 11 to 30
points, which turned out to be `#if defined(SYS_WINDOWS)` blocks counted as
untested on macOS — see §6 and §6.0 of `testing.md`.

**Known hermeticity hole:** `Settings::cacheDirLocation()` (`settings.cpp:406-421`) uses
`QStandardPaths::CacheLocation` and is **not** env-overridable, unlike the INI path
(`MKVTOOLNIX_GUI_STATE_DIR`/`MKVTOOLNIX_GUI_CONFIG_FILE`, `settings.cpp:388-393,432-439`). The
identification cache will leak across corpus runs. Decide isolation in Phase 2 (blunt fallback:
`FileIdentifier::cleanAllCacheFiles()` at session start), not after the first flake.

## JSON-RPC surface (v1)

> **Superseded.** This was written before any of it existed and is no longer what
> the core answers to: it names `merge.patch`, `prefs.get` and `merge.canMove`,
> none of which were built, and omits fifteen methods that were. See
> `protocol.md`, which is checked against the dispatch table by a test.
>
> Kept because the *reasoning* below is still live -- why ids are minted rather
> than exposed, why `identify.fromJson` was dropped, what is out of v1.

One integer `protocol`, bumped only on breaking change; capability strings for additive features.
Objects get **stable string ids** (`"f3"`, `"t17"`) minted by the core — never expose the raw
pointers `mux_config.cpp:519-521` serializes; that's an on-disk detail and leaking it would be
permanent.

- **prefs**: `prefs.load {path}` · `prefs.get` · `prefs.set`
- **merge**: `merge.new/open/save/close/state` · `merge.patch {ops:[…]}` (batched — one RPC per
  keystroke is not a design) · `merge.buildOptions` · `merge.validate` (wraps
  `findErrorInStructure`, never `verifyStructure`)
- **identify**: `identify.file` · `merge.addFiles`. **`identify.fromJson` was
  dropped.** It was designed as seam B's hermetic door, but reaching it means
  moving `FileIdentifierPrivate` into a `_p.h` so a subclass can inject canned
  output — an upstream-owned file, and a permanent patch. The corpus already
  identifies hermetically by putting a fake mkvmerge on `PATH`, at no patch
  cost, so the door would have bought a second route to a property we have.
- **structure** (Phase 3): `merge.removeFiles/moveFiles/moveTracks/setAppendTarget/reconstructSequences`
  · `merge.canMove` **as a query**, so the TUI can grey out illegal moves and `canDropMimeData`
  can share the predicate
- **jobs** (Phase 4): `jobs.list/addMerge/start/stop/remove/acknowledge/output` + notifications
  `jobs.changed`, `jobs.line`

**Out of v1:** chapter/header editors, info tool, `RunProgramConfig` execution, and the
`Result::Wait` interactive prompts in `merge/file_identification_thread.cpp` — resolve those from
preferences and return the decision point so the frontend can re-call with an override. A
bidirectional `core.ask` is v2; don't build it yet.

## Documentation

Research is written up in the repo at `doc/frontend-decoupling/`:

- `README.md` — 760 lines, 19 tables / 154 rows. §1 goal · §2 considerations · §3 where the
  code lives · §4 the 12 findings · §5 per-tool state · **§6 rejected approaches and dead
  ends** · §7 open risks · §8 conclusion.
- `plan.md` — a copy of this plan.

Both are **untracked; nothing committed yet.**

All measurements gathered during research are now in tables. The only deliberate omission is
the full 64-symbol `g_*` list in finding 9 (count + representative examples only) — add it if
anyone seriously revisits §6.2 (linking mkvmerge in-process).

## Critical files

- `src/mkvtoolnix-gui/util/settings.cpp` — the singleton; three headless blockers (`:526`, `:573`,
  `:663`); env config override (`:388-393`, `:432-439`); `actualMkvmergeExe()` (`:957-961`)
- `src/mkvtoolnix-gui/merge/mux_config.cpp` — Seam A/A′; `app.h` include (`:7`) and 3
  `settingsBaseGroupName()` sites (`:295,304,308`); `verifyStructure` (`:271-290`);
  `buildMkvmergeOptions` (`:665-793`)
- `src/mkvtoolnix-gui/merge/track.cpp:147-342` — the defaults engine, Seam B's target
- `src/mkvtoolnix-gui/merge/{source_file_model,track_model}.cpp` — Phase 3's source material
- `src/mkvtoolnix-gui/merge/input.cpp` — densest trapped policy (`:1853-1996`, `:985-1167`)
- `src/mkvtoolnix-gui/jobs/{job,mux_job,model}.cpp` — Phase 4
- `Rakefile` — `$source_directories` (`:101`), `$programs` (`:80-95`), GUI target to mirror
  (`:1243-1259`), `$common_libs` (`:1114-1140`); gtest wiring in `rake.d/gtest.rb`

Reuse rather than rebuild: `Util::ConfigFile` (`util/config_file.h:12`, INI + JSON backends),
`Util::CommandLineOptions` (`util/command_line_options.h:34`), `Util::OptionFile`, `Util::Process`,
`Util::Cache`, and everything in `src/common` (65k lines, already shared with the CLI tools).

## Verification

- **Phase 0:** the spike binary links and prints correct argv for a hand-made `.mtxcfg` on macOS
  and Linux. Diff its output against the Qt GUI's "Show command line" dialog (`merge/tool.cpp:663`)
  for the same config — they must match exactly.
- **Every phase after:** `rake && rake tests:corpus` green. Each Phase 5 extraction is a separate
  commit with zero corpus diff.
- **Qt GUI unbroken:** build and launch it after each phase; run a real merge end-to-end. The
  existing 781 `tests/test-*.rb` must stay green (they exercise the CLI binaries the sidecar
  drives).
- **Rebase drill — done.** Replayed onto upstream 100.0 (200 commits): one
  three-line conflict, one new guarded condition, corpus and differential green,
  one real behaviour change found and pinned. See §10 of `testing.md`. The
  branch is kept as `rebase-drill`.
- **Cross-frontend:** the Rust/Go binary passes the same corpus at increasing capability levels.
