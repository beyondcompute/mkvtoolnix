# Decoupling application logic from the Qt GUI

Research notes for supporting alternative MKVToolNix frontends (a TUI first, other GUI
toolkits later) alongside the existing Qt GUI.

Companion documents:

- [plan.md](plan.md) — the phased implementation plan, and the upstream policy it rests on
- [testing.md](testing.md) — what each test mechanism can and cannot establish, and where
  green runs have already misled
- [learnings.md](learnings.md) — the transferable lessons, including several that correct
  a belief stated confidently earlier in this document. Lesson 10 is the one that cost the
  most: a typed language buys nothing at a seam that is not typed, and every process
  boundary here was one
- [measuring-track-sizes.md](measuring-track-sizes.md) — what `merge.measure` costs, the
  profile that made it 6× cheaper, and the sampled estimator that was measured and declined
- [protocol.md](protocol.md) — the RPC surface **as built**, checked against the dispatch
  table by a test. `plan.md`'s sketch of it predates the implementation and is superseded
- [encode-protocol.md](encode-protocol.md) — `mtx-encode`'s surface: the second
  sidecar's methods, and what it deliberately does not do
- [transcoding.md](transcoding.md) — re-encoding a track through ffmpeg: the shape, the
  hazards, and why it is not built
- [interrupting-a-mux.md](interrupting-a-mux.md) — what a stopped mux should leave behind,
  and why "stop" is not "pause". A choice, not yet made

Status: **the merge tool works headlessly, end to end.** `mkvtoolnix-core` identifies
files, applies the defaults engine, builds and edits a configuration, produces a mkvmerge
command line byte-identically to the GUI, runs the mux, and keeps an on-disk job queue the
real GUI will pick up and run (finding 20).

The tree operations are validated against the real Qt item models by a differential check
(51 scenarios); behaviour is pinned by an 84-case corpus, and the RPC seam by 52 more.

**A front-end now exists.** `tui-rust/` is a terminal front-end driving the
protocol — files and tracks rendered from `merge.state`, reordering, copy
toggling, per-track measurement, in-place editing of a language, undo, and a
real mux. It holds no merge logic: which properties apply to which track type is
answered by `merge.setTrack`'s `skipped` rather than decided here, state is
replaced from what a mutating call returns rather than patched, and applied
values are displayed rather than requested ones. See `tui-rust/README.md`,
including the divergences it takes deliberately.

**Not done:** concurrency and a design for two processes sharing one queue
directory; editing anything but a language and the flags; multi-select; and
re-encoding, which is sketched in `transcoding.md` and deliberately not started.

Line references are against `release-98.0` + local commits.

---

## 1. Goal

Make it possible to build frontends other than the Qt GUI — a terminal UI in Rust or Go
first, potentially a non-Qt graphical frontend later — while:

- keeping the existing Qt GUI fully working,
- not reimplementing the accumulated behavioural knowledge that makes the GUI more useful
  than raw `mkvmerge`,
- keeping this fork cheap to rebase onto upstream (`codeberg.org/mbunkus/mkvtoolnix`).

## 2. Considerations

**Multi-language frontends are wanted.** That forces a process boundary with a serialised
protocol rather than a C++ library API. A C++-only frontend could link directly, but it
would close the door on Rust/Go/web frontends without a later redesign.

**The relationship with upstream is one-directional, and that decides more than it
looks.** The requirement is to keep *receiving* upstream's work cheaply. It is **not**
assumed that upstream wants this research, and no part of the plan may depend on their
accepting it.

That asymmetry has a concrete consequence. Where logic must exist both in the GUI and
headlessly, the instinct is to extract a shared unit and have both call it. But consider
what happens when upstream changes such a function: with a shared unit their change lands
in a file that now calls ours — a conflict — *and* the behavioural change still has to be
ported by hand. Keeping a separate copy gets a clean merge and the same hand-port. The
manual work is identical; only the conflicts differ.

So this fork **deliberately duplicates** the logic it needs, keeps upstream's files
untouched, and pays for that with a test that detects drift
(`tests/corpus/differential.rb`). Duplication is only dangerous when nothing notices it
diverging. See §6.13, and `testing.md`.

**The existing Qt GUI is not being replaced.** It stays the reference implementation and
the primary frontend. Anything extracted must keep working from it.

**The behaviour is undocumented and untested** (see finding 11). Any extraction is
therefore a blind refactor unless behaviour is pinned down first. This turned out to be
the dominant constraint on sequencing.

---

## 3. Where the code lives

Orientation for everything below. Lines are `.cpp` + `.h`.

| lines | directory | what |
|---|---|---|
| 65,664 | `src/common` | shared library (`libmtxcommon.a`) — codecs, containers, EBML, languages. Linked into **every** binary |
| 64,211 | `src/mkvtoolnix-gui` | the Qt GUI |
| 27,990 | `src/input` | demuxers/readers |
| 13,474 | `src/merge` | mkvmerge core |
| 6,826 | `src/output` | packetizers/writers |
| 6,191 | `src/extract` | mkvextract |
| 3,526 | `src/tools` | dev tools |
| 3,193 | `src/propedit` | mkvpropedit |
| 1,323 | `src/mpegparser` | |
| 261 | `src/info` | mkvinfo — thin, because its engine lives in `src/common` (finding 5) |
| 155 | `src/mkvtoolnix` | |

Project activity, by author date (16,464 commits total, 2003-02-15 → 2026-04-05):

| 2019 | 2020 | 2021 | 2022 | 2023 | 2024 | 2025 | 2026 |
|---|---|---|---|---|---|---|---|
| 601 | 668 | 1,033 | 707 | 478 | 324 | 308 | 33¹ |

¹ partial — the clone ends 2026-04-05.

Upstream has been decelerating since 2021. Combined with finding 12 (where that activity is
concentrated), this is why the rebase cost of touching the GUI is low.

## 4. Findings

### Summary

| # | Finding | Consequence |
|---|---|---|
| 1 | Qt Core is a hard dependency of *everything*, including `mkvmerge` | Target QtWidgets/QtGui, not Qt |
| 2 | The GUI reuses only `src/common` — nothing from the CLI tools' sources | The subprocess boundary is the real seam, and it already works |
| 3 | Only ~10% of the GUI is application logic | The job is much smaller than 64k lines suggests |
| 4 | The merge domain model is already headless | ~2,400 lines reusable as-is |
| 5 | The info tool is already correctly decoupled | A working in-tree template exists |
| 6 | The file/track tree is owned by Qt item models | Must be rewritten, not extracted |
| 7 | ~800 lines of policy are trapped in one `QWidget` | Must be lifted; duplicating it is dangerous |
| 8 | `Util::Settings` is a QtWidgets-typed global singleton | Blocks headless linking; 194 call sites |
| 9 | `mkvmerge`'s core cannot become a library | Keep shelling out — as the GUI already does |
| 10 | The build system forbids compile-time seams | No `#ifdef`; every seam must be link- or runtime |
| 11 | **Zero tests cover the GUI** | Characterisation tests must come before any extraction |
| 12 | Upstream churn is concentrated where we don't need to touch | Rebase cost is far lower than feared |
| 13 | **The headless link closure is 22 objects and 5 stubs — measured** | The plan's riskiest assumption holds |
| 14 | **Phase 0 done: the headless binary muxes end to end** | Approach proven; found 1 real bug + 2 corpus requirements |
| 15 | Seam A is faithful to the GUI; the add-files path is not | Phase 3 cannot be skipped |
| 16 | **The headless add-files path now matches the real GUI exactly**, bar the destination policy | Seam B is validated, not just self-consistent |
| 17 | The drag-and-drop rules are tree constraints, not view logic | Every front-end needs them; expose as a query |
| 18 | One track-flag invariant is implemented three times in `Tab` | State it once; the applied value may differ from the requested one |
| 19 | A second uninitialised member, silently disabling a feature | Reimplementing untested code reviews it better than editing it |
| 20 | **The core queues a job and the real GUI runs it** | The two halves genuinely interoperate |
| 21 | Building a front-end found three seam gaps nothing else could | The seam exposed transformations but not state |

---

### Finding 1 — Qt Core is unavoidable, and that is good news

`src/common` is not Qt-free. 31–38 of its ~500 files include Qt headers:
`QRegularExpression` (104 uses), `QString` (41), `QDateTime` (22), `QTimeZone` (6),
`QMimeDatabase` (4), `QByteArray` (3), `QFileInfo` (2), `QChar` (2).

This is deliberate, not accidental:

- `Rakefile:1126` puts `:qt_non_gui` in `$common_libs`, which is linked into **every**
  binary — including `mkvmerge`.
- `Rakefile:1160` applies `qt_dependencies_and_sources("common")` to `libmtxcommon`, so it
  has moc'd classes.
- `build-config.in:123-124` distinguishes `QT_LIBS` from `QT_LIBS_NON_GUI`.
- `src/common/qt.h` (`:33-50`) is the `Q()` / `to_qs()` / `to_utf8()` bridge, included by
  129 GUI files.

Grep for `<QWidget|<QApplication|<QIcon|<QColor|<QPixmap` in `src/common/` returns **zero
hits**. So the split is clean at exactly the useful boundary.

> **Consequence.** "Remove Qt" is a different and much larger project than "remove the Qt
> GUI", and only the latter is realistic. A C++ frontend keeps `QString`,
> `QRegularExpression`, `QProcess`, `QSettings`, signals/slots and the event loop for free.

### Finding 2 — the GUI already uses a process boundary, and reuses nothing from the CLI tools

Confirmed by grep across all GUI `.cpp`/`.h`: **zero includes** from `src/merge`,
`src/propedit`, `src/extract`, `src/info`, `src/input`, `src/output`. Only `src/common`.
Consistent with `Rakefile:1252`, where the GUI links `$common_libs - [:qt_non_gui]` + Qt,
but not `mtxmerge`/`mtxinput`/`mtxoutput`/`mtxpropedit`/`mtxextract`.

Most-included shared headers (292 GUI files include something from `common/`):

| count | header |
|---|---|
| 292 | `common/common_pch.h` |
| 129 | `common/qt.h` |
| 23 | `common/list_utils.h` |
| 18 | `common/strings/formatting.h` |
| 16 | `common/bcp47.h` |
| 12 | `common/ebml.h` |

How each tool is actually invoked:

| Site | What | Mechanism |
|---|---|---|
| `jobs/mux_job.cpp:77` | mkvmerge mux | async `QProcess` + `#GUI#` line protocol |
| `util/file_identifier.cpp:65-99` | `mkvmerge -J` | sync `Util::Process::execute` → JSON |
| `util/installation_checker.cpp:50-60` | `mkvmerge --version` | sync + regex |
| `jobs/info_job.cpp:64-89` | mkvinfo | **no process** — `mtx::kax_info_c` on a QThread |
| header/chapter editor | mkvpropedit equivalent | **no process** — `kax_analyzer_c` in-process |
| `jobs/program_runner.cpp:207` | post-job program | `QProcess::startDetached` |

Note `mkvextract` is **never invoked by the GUI at all**.

> **Consequence.** The `mkvmerge --identification-format json` / `@options.json` /
> `#GUI#progress` triad is a de-facto IPC contract that upstream maintains and that is
> already language-agnostic. A new frontend should adopt it rather than route around it.

### Finding 3 — only ~10% of the GUI is application logic

`src/mkvtoolnix-gui` is 64,211 lines. By subdirectory:

| lines | dir |
|---|---|
| 28,634 | `forms/` (Qt Designer) |
| 14,086 | `util/` |
| 13,649 | `merge/` |
| 4,923 | `main_window/` |
| 4,749 | `header_editor/` |
| 4,532 | `chapter_editor/` |
| 3,848 | `jobs/` |
| 2,371 | `info/` |
| 876 | `watch_jobs/` |
| 163 | `app/` |

Of that, the logic a non-Qt frontend actually needs:

| What | Lines | State |
|---|---|---|
| Domain model + option builder | 2,372 | already headless |
| ↳ of which the *defaults engine* | ~200 | the highest-value logic in the product |
| Identification + parsing | ~750 | frontend-neutral |
| Structure rules in Qt item models | ~1,200 | must be rewritten |
| Policy in the `Tab` widget | ~800 | must be lifted |
| Job queue domain half | ~1,200 | mostly liftable |
| **Total** | **~6,300** | of 64,211 |

`util/` (13,776 lines of `.h` + `.cpp`) splits three ways. Figures are approximate — the
categorisation is a judgement call at the margins:

| share | lines | category | examples |
|---|---|---|---|
| ~57% | ~7,839 | pure widget helpers — **discarded** by a new frontend | `language_dialog` 1,020 · `qgs_collapsible_group_box` 877 · `fancy_tab_widget` 753 · `style_helper` 618 · `waiting_spinner_widget` 409 |
| ~24% | ~3,237 | generic non-UI — **reused ~verbatim** | `string` 332 · `kax_info` 327 · `cache` 215 · `json_config_file` 212 · `command_line_options` 170 · `process` 153 · `config_file` 133 |
| ~19% | ~2,700 | mixed — **needs surgery** | `settings.*` 2,007 (finding 8) · `file_identifier` 525 · `installation_checker` 168 |

The two directories the plan actually touches, per file.

`merge/` (`.cpp` only, top 11 of 30):

| lines | file | note |
|---|---|---|
| 2,374 | `input.cpp` | ─┐ |
| 1,421 | `tool.cpp` | │ |
| 935 | `source_file_model.cpp` | │ Phase 3 rewrites this |
| 903 | `mux_config.cpp` | │ Seam A — already headless |
| 848 | `output.cpp` | ├─ these four are **one class**, `Tab` (finding 7) |
| 804 | `track.cpp` | │ the defaults engine — Seam B |
| 742 | `track_model.cpp` | │ Phase 3 rewrites this |
| 673 | `tab.cpp` | ┤ |
| 638 | `attachments.cpp` | ─┘ |
| 463 | `source_file.cpp` | already headless |
| 421 | `file_identification_thread.cpp` | |

`jobs/`:

| .h | .cpp | file | note |
|---|---|---|---|
| 141 | 952 | `model` | mixes queue domain state with the Qt item model — Phase 4 splits it |
| 97 | 653 | `tool` | pure GUI |
| 143 | 512 | `job` | QObject, no widgets — ~90% reusable |
| 65 | 273 | `program_runner` | out of v1 |
| 68 | 263 | `mux_job` | the `QProcess` + `#GUI#` parser |
| 61 | 202 | `info_job` | runs `kax_info_c` in-process on a QThread |

### Finding 4 — the merge domain model is already headless

No `QObject` anywhere in the domain layer. All plain C++ classes with public data members:

- `merge/mux_config.h:36` — `class MuxConfig {`, no base, no `Q_OBJECT`
- `merge/source_file.h:22`, `merge/track.h:22`, `merge/attachment.h:23` — same
- `merge/track.h:109` has `Q_DECLARE_METATYPE(Track *)` only so pointers can ride in
  `QVariant` for the item models

Qt types in their interfaces are all QtCore: `QString`, `QStringList`, `QList`, `QVector`,
`QHash`, `QVariant`, `QVariantMap`, `QFileInfo`. Non-Qt core types are used where it
matters: `mtx::bcp47::language_c`, `mtx::file_type_e`, `audio_emphasis_c`,
`mtx::bluray::disc_library::info_t`.

`source_file.cpp`, `track.cpp` and `attachment.cpp` include **no** widget or dialog headers.

**The command-line builder is fully headless.** `MuxConfig::buildMkvmergeOptions() const`
(`mux_config.cpp:665-793`) returns `Util::CommandLineOptions`
(`util/command_line_options.h:34`, a plain class) and recurses:

```
MuxConfig::buildMkvmergeOptions          mux_config.cpp:665-793
  ├─ helpers buildFileNumbers/buildTrackOrder/buildAppendToMapping   :616-663
  ├─ SourceFile::buildMkvmergeOptions    source_file.cpp:290-329
  │    └─ Track::buildMkvmergeOptions    track.cpp:565+
  └─ Attachment::buildMkvmergeOptions    attachment.cpp:53-61
```

Consumers: `jobs/mux_job.cpp:72`, `merge/tab.cpp:218`, `merge/tool.cpp:663`.

**The defaults engine** — 11 functions at `merge/track.cpp:147-342`, all driven by
`Util::Settings::get()`:

| line | function |
|---|---|
| 147 | `setDefaultsNonRegular` |
| 155 | `setDefaultsLanguage` |
| 188 | `setDefaultsDisplayDimensions` |
| 199 | `setDefaultsMuxThis` |
| 226 | `setDefaultsCommentaryFlag` |
| 241 | `setDefaultsHearingImpairedFlag` |
| 254 | `setDefaultsForcedDisplayFlag` |
| 267 | `setDefaultsOriginalLanguageFlag` |
| 278 | `setDefaultsBasics` |
| 313 | `setDefaultsColor` |
| 342 | `setDefaults` |

This is language derivation from filenames, forced/commentary/hearing-impaired regex
policies, which track types are enabled by default — i.e. the reason the GUI is nicer than
typing `mkvmerge` by hand.

**Serialisation is already format-abstracted.** `Util::ConfigFile`
(`util/config_file.h:12`) is a `QSettings`-shaped abstract interface with INI
(`util/ini_config_file.h`) and JSON (`util/json_config_file.h`) backends, sniffed by
`ConfigFile::determineType()`. `MuxConfig::save/load` at `mux_config.cpp:518-563` /
`430-503`, with per-object `saveSettings`/`loadSettings`.

Two warts worth knowing:

- Object graph identity is serialised as **raw pointer values cast to `qulonglong`**
  (`mux_config.cpp:519-521`), re-resolved by `MuxConfig::Loader`'s hashes
  (`mux_config.h:38-51`) and `fixAssociations()`. Frontend-independent, but must never leak
  into a wire protocol.
- Version migrations live in `fixOlderVersions` / `fixOldVersion1` / `fixOldVersion2`
  (`mux_config.cpp:302-390`).

Only three GUI dependencies exist in the whole layer:

1. `MuxConfig::verifyStructure()` (`mux_config.cpp:271-290`) shows a `MessageBox` and calls
   `mxexit(4)` — but it delegates to `findErrorInStructure()` (`:164-268`), which is already
   pure and returns a `QString`.
2. `mux_config.cpp:7` includes `app.h` solely for `App::settingsBaseGroupName()`
   (`app.cpp:570`), used at `:295,304,308`.
3. `Track::nameForType()` uses `QY(...)` for translation (`track.cpp:740-748`).

Also: `IdentificationPack` leaks GUI types — `QModelIndex m_sourceFileIdx` and
`Qt::MouseButtons m_mouseButtons` (`merge/file_identification_pack.h:27-28`).

### Finding 5 — the info tool is already decoupled correctly

This is the one place the project got it right, and it is the template for everything else.

The engine is `mtx::kax_info_c` in `src/common/kax_info.h` / `.cpp` (1,381 lines) — not in
`src/info/`. Output goes through four virtual hooks (`kax_info.h:107-110`):
`ui_show_error`, `ui_show_element_info`, `ui_show_element`, `ui_show_progress`. Default
implementations write to `g_mm_stdio` (`kax_info.cpp:178-215`); every internal call site
routes through them (`:221, 600, 1121, 1137, 1195, 1257, 1321, 1337, 1350`).

Two frontends already exist over that one engine:

- **CLI**: `src/info/mkvinfo.cpp` is **67 lines** — parse args into a plain `options_c`
  struct (`src/info/options.h:16-20`, no globals), call setters, `open_and_process_file()`.
- **Qt**: `src/mkvtoolnix-gui/util/kax_info.h:27` — `class KaxInfo : public QObject, public
  ::mtx::kax_info_c`, overriding the same four hooks (`:43-46`) and re-emitting them as
  signals (`:63-66`). 248 lines of glue. The Qt model
  (`src/mkvtoolnix-gui/info/model.h:38`) merely consumes those signals.

Batch mode reuses the same object on a thread (`jobs/info_job.cpp:53-71`) rather than
shelling out.

Only real duplication: `info/element_highlighter.cpp` (247 lines) re-parses block structure
for the hex viewer, overlapping `kax_info_c::format_block`.

> A TUI info viewer is a few days' work today, with no refactoring at all.

### Finding 6 — the file/track tree is owned by Qt item models

This is the structural problem in the merge tool.

`SourceFileModel` holds `QList<SourceFilePtr> *m_sourceFiles` (`source_file_model.h:24`) —
a **pointer to `MuxConfig::m_files`**, installed by `Tab::setControlValuesFromConfig()`
(`tab.cpp:376-377`). Same for `TrackModel::m_tracks` → `MuxConfig::m_tracks`
(`track_model.h:39`).

Then `SourceFileModel::updateSourceFileLists()` (`source_file_model.cpp:544-575`) and
`TrackModel::updateTrackLists()` (`track_model.cpp:511-536`) **clear the domain lists and
rebuild them by walking the `QStandardItem` tree**, re-deriving `m_appendedTo`,
`m_appendedFiles`, `m_additionalParts`, `m_appendedTracks` from parent/child rows. They are
wired to `rowsInserted`/`rowsRemoved`/`rowsMoved` (`track_model.cpp:61-63`).

So: **the Qt tree owns file/track ordering and the append hierarchy; the domain objects own
only per-item attributes.**

More logic living in models:

- `SourceFileModel::addFilesAndTracks` (`:342-390`) — sequence reconstruction via
  `mtx::sequenced_file_names::analyzeFileNameForSequenceData` + natural sort (auto-appending
  `file.001`/`file.002`), and sort-by-type insertion.
- `TrackModel::canDropMimeData` — encodes *legal* append relationships (appended tracks only
  onto same-type non-appended tracks, no nesting, no mixed selections). A domain constraint
  expressed as drag-and-drop policy.
- `SourceFileModel::removeFile` (`:392+`) and
  `TrackModel::reDistributeAppendedTracksForFileRemoval` — cascade-removal semantics.
- Colour assignment (`assignColorIndex`) writes persisted domain fields.

`AttachmentModel` is closest to authoritative: it owns
`QHash<quint64, AttachmentPtr> m_attachmentMap` (`attachment_model.h:20`), and
`MuxConfig::m_attachments` is only refreshed on demand at `tab.cpp:400`.

Models also reach into GUI singletons — `MainWindow::yesIcon()/noIcon()` at
`track_model.cpp:50-51,64` and `source_file_model.cpp:80`.

> **Consequence.** This cannot be characterised by tests, because there is no headless
> implementation to characterise. It has to be *written*, then validated differentially.

### Finding 7 — ~800 lines of policy are trapped in one `QWidget`

`Tab` is a single class (`merge/tab.h:31`, pimpl `tab_p.h:22`) whose methods are split
across four files:

| file | `Tab::` methods | lines |
|---|---|---|
| `tab.cpp` | 31 | 673 |
| `input.cpp` | 132 | 2,374 |
| `output.cpp` | 57 | 848 |
| `attachments.cpp` | 38 | 638 |

`tab_p.h:26` holds the single `MuxConfig config;`, commented `// non-UI stuff:` above and
`// UI stuff:` below. That comment is the entire architectural boundary in the merge tool.

Rough composition of `input.cpp`: ~55% widget wiring/layout/i18n (`setupInputControls`
`:287-547` is ~260 lines of `connect()` calls; `setupInputToolTips` `:547-660`), ~25%
mechanical glue (~45 `onXxxChanged` handlers at `:1291-1550`, each a 5-line
`withSelectedTracks(...)`), ~20% genuine logic. `output.cpp` is ~45% UI, ~40% one-line
setters, ~15% logic.

The logic that must not be lost:

| Function | Location | What it encodes |
|---|---|---|
| `setOutputFileNameMaybe` | `input.cpp:1909-1956` | 5 destination policies + "don't override a manual edit" heuristic |
| `generateUniqueOutputFileName` | `input.cpp:1958-1996` | `" (N)"` collision avoidance; also consults pending job destinations |
| `suggestOutputFileNameExtension` | `input.cpp:1880-1907` | webm > mk3d (stereoscopy ≥ 2) > mkv > mka > mks |
| `setTitleMaybe` | `input.cpp:1853-1877` | title derivation, incl. the OGM special case |
| mux-this propagation | `input.cpp:985-1023`, `:1024-1050`, `:1135-1167` | appended track's mux flag follows its parent |
| `checkIfMissingAudioTrackIsOK` | `tab.cpp:489-521` | `MergeMissingAudioTrackPolicy` evaluation |
| `ensureAtLeastOneTrackEnabledMaybe` | `tab.cpp:523-563` | silently force-enables first video/audio/subtitle track |
| `findExistingDestination` | `tab.cpp:445-474` | regex scan for files splitting *will* produce |
| `prepareFileForAttaching` | `attachments.cpp:234-280` | 2 GiB limit, duplicate names, MIME guessing |

Note the smell that settles the "duplicate vs. lift" question: **mux-this propagation is
already implemented three times inside `Tab` itself.** The invariant exists nowhere in
`Track`.

Two of these reach outside the widget: `generateUniqueOutputFileName` calls
`MainWindow::jobTool()->model()->getPendingMergeJobDestinationFileNames()`
(`input.cpp:1980`), and `prepareFileForAttaching` writes a dialog answer back into global
settings.

### Finding 8 — `Util::Settings` is the ambient dependency that blocks everything

`util/settings.h:22` — `class Settings: public QObject`, with
`static Settings s_settings` (`:315`) returned by `Settings::get()`
(`settings.cpp:381-384`). **194 call sites across 53 files.**

It is one flat struct of ~150 public members mixing three unrelated concerns, and its
*header* pulls in QtWidgets/QtGui types:

- `settings.h:5` `#include <QColor>`, `:9` `#include <QTabWidget>`
- `:204` `QTabWidget::TabPosition m_tabPosition`
- `:219` `QVector<QColor> m_mergeFileColors`
- `:270` `QHash<QString, QList<int>> m_splitterSizes`
- `:276-277` `handleSplitterSizes/restoreSplitterSizes(QSplitter *)`

So anything including `settings.h` transitively needs QtWidgets — including
`jobs/program_runner.h:5`, and hence all of `jobs/`.

Non-UI classes depend on it directly: `jobs/job.cpp:331,378,500`, `jobs/mux_job.cpp:77`
(`actualMkvmergeExe()`, `settings.cpp:957-961`), `jobs/model.cpp:408,471,538,676,688`,
`util/file_identifier.cpp:63,182`, `util/cache.cpp:59,94,129`,
`merge/mux_config.cpp:85,422,670`, `merge/source_file.cpp:361`, `util/file.cpp:134,161`.
The defaults engine reads it at `track.cpp:122,148,156,200,227,242,255,268,279`.

**`Settings::load()` is not headless-safe.** Three dependencies on a live `QApplication`:

| line | call | reaches |
|---|---|---|
| `settings.cpp:526` | `defaultUiFont()` | `util/unix_font.cpp:12` → `App::font()` |
| `settings.cpp:573` | `Merge::CommandLineDialog::platformDependentDefaultMode()` | a `QDialog` with a `.ui` form |
| `settings.cpp:663` | `addDefaultRunProgramConfigurations(reg)` | `App::programRunner()` at `:891,914,946` → null deref |

Storage is an INI file via `registry()` (`settings.cpp:480-483`); Windows-registry storage
was migrated away (`:440-478`). Two useful escape hatches exist:
`MKVTOOLNIX_GUI_STATE_DIR` and `MKVTOOLNIX_GUI_CONFIG_FILE` (`settings.cpp:388-393`,
`:432-439`).

**Hermeticity hole:** `Settings::cacheDirLocation()` (`settings.cpp:406-421`) uses
`QStandardPaths::CacheLocation` and is **not** env-overridable. The identification cache
(`util/cache.*`, called from `file_identifier.cpp:88,98`) will leak state across runs.

### Finding 9 — `mkvmerge`'s core cannot become a library

`src/merge/output_control.h:122-186` declares ~50 `extern` globals; 64 distinct `g_*`
symbols exist in `src/merge` (`g_cluster_helper`, `g_files`, `g_packetizers`,
`g_kax_segment`, `g_kax_tracks`, `g_outfile`, `g_track_order`, `g_video_fps`, …). There is
**no** `g_options` struct — they are loose variables. Definitions at
`output_control.cpp:95-153`, plus ~50 file-scope statics there (`:165-188`) and 81 in
`mkvmerge.cpp`.

Reference density: `output_control.cpp` 383, `mkvmerge.cpp` 306, `cluster_helper.cpp` 73,
`generic_packetizer.cpp` 52. The globals leak outward too: **28 files** in
`src/input`/`src/output` include `merge/output_control.h`, using `g_identifying` (18×),
`g_attachments` (8×), `g_video_fps`, `g_default_language`, `g_use_durations`.

The API is free functions over that state (`output_control.h:188-213`), and `main()` is a
straight sequence (`mkvmerge.cpp:3196-3241`).

Output *is* abstracted — `mxinfo`/`mxwarn`/`mxerror` funnel into `mxmsg`
(`src/common/output.h:47-62`); `g_mm_stdio` is redirectable (`:36-38`) and
`set_mxmsg_handler` (`:31`) already backs JSON output. **But** `mxerror()` calls `mxexit()`
(`output.cpp:181,196`) which calls `exit()` (`common.cpp:102-115`). Any error deep in
`mkvmerge` terminates the process. Progress is emitted as text markers —
`output_control.cpp:329-330,352-353` print `#GUI#progress N%` when
`mtx::cli::g_gui_mode` is set — which is exactly what the GUI parses back out.

By contrast `src/propedit` has only **3** globals (`propedit/globals.h`) and a proper
`options_c` → `vector<target_cptr>` object graph; `src/extract` similar
(`extract/options.h:18-55`).

> **Consequence.** Linking `libmtxmerge.a` into a long-lived process gives shared mutable
> state (no concurrent muxes), no reinitialisation path, and `exit()` on any error.
> Bundling ~64 globals + ~130 statics into a context object would touch hundreds of files
> across three directories. Keep the subprocess boundary — the GUI already treats it that
> way even though it could link.

### Finding 10 — the build system forbids compile-time seams

`Rakefile:104`:

```ruby
$all_objects = $all_sources.collect { |file| file.ext('o') }
```

combined with `rake.d/target.rb:72-82`, places each `.o` **next to its source**. There is no
per-target object directory, so **a file cannot be compiled twice with different `-D`
flags.** Any headless variant must link the *same* `.o` files the GUI links.

> **Consequence.** Every seam must be link-time (don't link the GUI object; supply a stub)
> or runtime (a flag checked at execution). `#ifdef` is not available. This single fact
> constrains the whole design.

Otherwise the build is accommodating. Targets are `main.cpp` + a static library
(`Rakefile:1147-1152`): `mtxcommon`, `mtxinput`, `mtxoutput`, `mtxmerge`, `mtxextract`,
`mtxpropedit`. Adding a binary is ~8 lines (`Application.new` at `:1180-1293`, plus
`$programs` `:80-95` and `$source_directories` `:101`). `rake.d/library.rb` already supports
shared libraries, though only exercised on MinGW.

### Finding 11 — the GUI has no tests at all

| Suite | Count | Covers | Covers the GUI? |
|---|---|---|---|
| `tests/test-*.rb` regression | **781** (628-line `results.txt`) | the CLI binaries, end to end | no |
| `tests/unit/common` | 27 files | `src/common` | no |
| `tests/unit/propedit` | 4 files | `src/propedit` | no |
| `tests/unit/merge` | 3 files | `src/merge` | no |
| `tests/unit/{util,init}.cpp` | 2 files | harness | no |
| — | **0** | `src/mkvtoolnix-gui` | — |

gtest is already wired into the build: `rake.d/gtest.rb`, `$have_gtest` (`Rakefile:46`),
`$gtest_apps` (`:47`), tasks `tests:unit` / `tests:run_unit` (`:278-279`). So adding
`tests/unit/gui/` is a well-trodden path — the infrastructure is not the obstacle.

`grep -rl "mkvtoolnix-gui" tests/` returns **nothing**. Not one test covers any of the
~6,300 lines of GUI logic.

> **Consequence — this is the finding that drives the sequencing.** Every behaviour listed
> in findings 4, 6 and 7 is undocumented *and* unverified. Extracting or reimplementing any
> of it without first pinning it down is a blind refactor. A characterisation corpus is
> therefore the first deliverable, not a follow-up.

### Finding 12 — upstream churn is concentrated where we don't need to touch

Full history: 16,464 commits, 2003-02-15 → 2026-04-05. Over the last 2 years, 499 upstream
commits:

| commits | area |
|---|---|
| 60 | `src/common` |
| 28 | `src/merge` (mkvmerge core) |
| **16** | `src/mkvtoolnix-gui/merge` — 537 insertions across 13,649 lines |
| 15 | `src/mkvtoolnix-gui/util` |
| 8 | `src/mkvtoolnix-gui/chapter_editor` |
| **5** | `src/mkvtoolnix-gui/jobs` |
| 4 | `src/mkvtoolnix-gui/header_editor` |

Per file, over the same window — these are the files the plan modifies:

| commits | file | role in the plan |
|---|---|---|
| 8 | `util/settings.cpp` | §6.4 — highest churn in scope, which is why it is *not* split |
| 4 | `merge/track.cpp` | the defaults engine (Seam B) |
| 3 | `jobs/model.cpp` | Phase 4 |
| 2 | `merge/mux_config.cpp` | Seam A |
| 1 | `merge/input.cpp` | Phase 5 policy lift |
| 1 | `merge/tab.cpp` | Phase 5 policy lift |
| 0 | `merge/output.cpp` · `merge/source_file.cpp` · `merge/source_file_model.cpp` · `merge/track_model.cpp` · `jobs/job.cpp` | Phases 3–5 |

`merge/input.cpp` — the single densest concentration of trapped policy, at 2,374 lines —
received **one** upstream commit in two years. `track_model.cpp` and `source_file_model.cpp`,
which Phase 3 must reimplement, received **zero**.

> **Consequence.** The rebase cost of touching the GUI is far lower than intuition suggests
> — roughly 4% churn per two years in the area of interest. The active development is in
> codec/container code, which this work does not touch.

---

### Finding 13 — the headless link closure is small (measured, not estimated)

Findings 1–12 are static reading. This one is measured against the **built object files**
(`src/mkvtoolnix-gui/**/*.o`, current as of `release-98.0` + 6 commits), by computing symbol
closure with `nm`.

Method: seed with the merge domain objects, take undefined-minus-defined, and iterate —
absorbing an object when it is judged headless-safe, otherwise recording the symbol as one
that must be stubbed. (Absorbing *greedily* instead pulls in `util/file_dialog.o` → widgets →
`main_window.o` → effectively the whole GUI. The policy choice is what makes the difference.)

**Result — minimal closure: 22 objects.**

| group | objects |
|---|---|
| merge domain | `mux_config` · `track` · `source_file` · `attachment` |
| serialisation | `config_file`(+moc) · `ini_config_file` · `json_config_file` · `json` |
| identification | `file_identifier`(+moc) · `cache` · `process`(+moc) |
| support | `command_line_options` · `settings`(+moc) · `string` · `recently_used_strings` · `file` · `option_file` · `message_box`¹ |

¹ `message_box.o` links but is never called — see §6.6.

**Result — exactly 5 symbols must be resolved externally:**

| symbol | disposition |
|---|---|
| `App::programRunner` | link stub; never called once `s_headless` guards `settings.cpp:663` |
| `App::settingsBaseGroupName` | move to `util/settings_names.cpp` (already planned) |
| `Merge::CommandLineDialog::platformDependentDefaultMode` | link stub |
| `Util::defaultUiFont` | link stub |
| `Util::dirPath` | **not previously predicted** — move to `util/file.cpp` |

`Util::dirPath` (`util/file_dialog.h:11-12`, `file_dialog.cpp:15-32`) is a ~20-line **pure
QtCore path helper** — `QStandardPaths`, `QDir`, no widgets — that merely happens to live in a
widget file. It is called from `settings.cpp:1377,1383` (`lastConfigDir()`/`lastOpenDir()`).
Moving it to `util/file.cpp`, alongside the already-closured `detectMIMEType` and
`saveTextToFile`, is the same shape of change as the `settingsBaseGroupName` move.

> **Consequence.** Neither `MainWindow` nor a real `ProgramRunner` appears in the closure —
> the two outcomes that would have killed the approach. The four blockers predicted from
> finding 8 are confirmed exactly, plus one benign fifth. The object set grew from a guessed
> 13 to 22, but every addition (`file_identifier`, `process`, `cache`, `option_file`, `json`,
> `file`) is already on the "reuse rather than rebuild" list.
>
> ~~**Caveat: this is symbol analysis, not a link.**~~ **Superseded — the spike was built and
> run; see finding 14.**

### Finding 14 — Phase 0 is done: the headless binary works end to end

`src/mkvtoolnix-core/` now contains a working spike (`main.cpp`, `gui_link_stubs.cpp`,
`spike-build.sh`). It links the 22 objects from finding 13 plus 2 of its own, runs under
`QCoreApplication` with no QPA platform plugin and no `DISPLAY`, and completes the full path:

```
identify (mkvmerge -J)  →  setDefaults()  →  MuxConfig  →  .mtxcfg
                                                             ↓
             real mkvmerge  ←  argv  ←  buildMkvmergeOptions()
```

Verified with two SRT inputs named `Some.Movie.2019.ger.srt` / `.fre.srt`:

| step | result |
|---|---|
| link | 22 GUI objects + 2 core objects; no `app.o`, no `main_window.o` |
| identify | both files, via `mkvmerge --identification-format json` |
| **defaults engine** | derived `ger` / `fre` **from the file names**, normalised to BCP 47 `de` / `fr` |
| save → load | `.mtxcfg` v3 written and re-read |
| argv | 18 options, incl. `--language 0:de`, `(`…`)` file groups, `--track-order 0:0,1:0` |
| mux | real `mkvmerge` consumed the argv and produced a 6,228-byte `.mks` |
| output check | `mkvmerge -J` on the result reports `lang=ger ietf=de` / `lang=fre ietf=fr` |
| round-trip (Seam A′) | identical modulo pointer-derived IDs — see below |
| **Qt GUI** | full `rake` build still clean; GUI links and runs |

**Three things this surfaced that static analysis had not:**

1. **`main()` must call `mtx_common_init()`** — as every mkvtoolnix binary does
   (`mkvtoolnix_gui.cpp:79`, `info/mkvinfo.cpp:24`). Without it the translation machinery is
   uninitialised and `translatable_string_c::get_translated()` segfaults on the first
   translated string. Not a design problem; just mandatory boilerplate.

2. **`MuxConfig::m_chapterGenerationMode` was uninitialised — a real bug, now fixed.**
   `mux_config.h:85` was the only scalar member of the class with neither an in-class
   initialiser nor an assignment in the constructor (which sets three other members). A
   default-constructed `MuxConfig` therefore had an indeterminate `ChapterGenerationMode`;
   the spike observed `18446744073528947576`, which produced a spurious
   `--generate-chapters interval:` in the command line. The Qt GUI masks this because `Tab`
   always assigns the value from the UI — **any headless front-end constructing a `MuxConfig`
   directly hits it.** Fixed by adding `{ChapterGenerationMode::None}`. This is an
   upstream-worthy one-line fix.

3. **The Seam A′ round-trip test cannot be a raw byte comparison.** `objectID` and
   `trackOrder` are raw pointer values cast to `qulonglong` (finding 4,
   `mux_config.cpp:519-521`), so they differ between runs of the same binary on the same
   input. Everything else is byte-identical. **The corpus normaliser must map `objectID` and
   `trackOrder` to stable tokens** — this was missing from the plan's normaliser list, which
   mentioned only job ids and version strings.

Also confirmed live: the identification cache is **not** isolated by
`MKVTOOLNIX_GUI_STATE_DIR` — it went to `~/Library/Caches/bunkus.org/mkvtoolnix-gui/`,
exactly the hermeticity hole predicted in finding 8. It must be handled before the corpus
exists, not after.

**Patches to the GUI required so far — 4 changes, ~8 lines:**

| file | change |
|---|---|
| `util/settings.h`, `util/settings.cpp` | `static bool s_headless`; guard `addDefaultRunProgramConfigurations` |
| `merge/mux_config.h` | make `findErrorInStructure()` public (planned; `merge.validate` needs it) |
| `merge/mux_config.h` | initialise `m_chapterGenerationMode` (bug fix) |

`App::settingsBaseGroupName` and `Util::dirPath` are currently satisfied by copies in
`gui_link_stubs.cpp` rather than by moving the originals; Phase 1 should do the moves so
there is one implementation.

### Finding 15 — the domain layer is faithful; the add-files path is not

A distinction that matters for anything built on the core, found while checking
what the corpus actually characterises.

**Seam A is faithful by construction.** `MuxConfig::buildMkvmergeOptions()` is
the very function the GUI calls, so for a given `.mtxcfg` the core and the GUI
produce identical command lines. Nothing is reimplemented.

**Seam B is not, yet.** Getting *from* identified files *to* a `MuxConfig` runs
through `Tab::addOrAppendIdentifiedFiles()` (`merge/input.cpp:1574`) and
`SourceFileModel::addFilesAndTracks()` (`merge/source_file_model.cpp:342`), and
two of those steps live in the Qt item models — sorting by type on insertion
and sequence reconstruction, both defaulting to **on**.

Both have since been reimplemented headlessly as `Core::addFilesAndTracks()`
(`src/mkvtoolnix-core/file_adder.cpp`), the first slice of Phase 3:

- **Sorting by type** is a stable insertion sort on a type priority — video,
  audio, subtitles, everything else — applied to both the file list and the
  track list.
- **Sequence reconstruction** natural-sorts the batch, then joins each file that
  `follows()` its predecessor onto that predecessor, reproducing
  `appendFilesAndTracks()` and `appendTracks()`: the appended file leaves the
  top-level list, its tracks attach to same-type tracks in the parent via
  `findNthOrLastTrackOfType()`, and `muxThis` is inherited — or forced off when
  there is no track of that type to attach to.

Seam B is now faithful for this path. Verified end to end: three files named
`Clip.001`…`Clip.003` produce `( a ) + ( b ) + ( c )` with
`--append-to 1:0:0:0,2:0:1:0,1:1:0:1,2:1:1:1`.

Note the reimplementation is currently core-only: the GUI still runs its own
copy inside the models. That is duplication, and unifying the two is the
follow-up — but doing it the other way round, changing the GUI first, would
have meant refactoring code the corpus does not yet cover.

This is finding 6 showing up in practice: the item models do not merely display
the tree, they own operations on it, and those operations are part of the
product's behaviour. It is Phase 3 work, and it is the concrete reason Phase 3
cannot be skipped.

Two smaller things fell out of the same check:

- `Tab::setDefaultsFromSettingsForAddedFiles()` (compression off, subtitle
  default-flag off) is portable and now reproduced in the core.
- It must run **after** identification. `FileIdentifier::identify()` already
  calls the defaults engine (`util/file_identifier.cpp:97`), so a second
  `setDefaults()` pass silently undoes it — a trap for any front-end author who
  assumes identification returns raw data.

### Finding 16 — validated against the real GUI

Findings 13 and 14 were measured against the code. This one is measured against
the running application, which is the only thing that settles whether the
headless reimplementation is faithful rather than merely self-consistent.

**Method.** The Qt GUI runs headless: `QT_QPA_PLATFORM=offscreen` plus the
existing `--multiplex` argument drives the genuine path —
`FileIdentificationWorker` → `Tab::addOrAppendIdentifiedFiles()` →
`SourceFileModel`. For this check the GUI was driven by hand instead: a WAV and
an SRT added to MKVToolNix GUI v98.0.6, the configuration saved, and every field
compared against `mkvtoolnix-core build` on the same two files.

Deliberately chosen inputs: two *different* track types, so ordering is
discriminating rather than incidental, and names carrying language codes
(`Show.eng.wav`, `Show.ger.srt`) so derivation is exercised.

**Result — everything matched except one field:**

| | |
|---|---|
| identification parsing | identical |
| the whole defaults engine, every track field | identical |
| BCP 47 normalisation (`eng`→`en`, `ger`→`de`) | identical |
| sort-by-type ordering (audio ahead of subtitles) | identical |
| `firstInputFileName` | identical after being implemented — it was missing |
| the `objectID` graph and serialisation | identical |
| **`destination` / `destinationAuto`** | **GUI `Show.eng.mka`, core empty** |

The one divergence is `Tab::setOutputFileNameMaybe()` — the automatic
destination policy — which is Phase 5 work and known to be GUI-only. The
extension it picks (`.mka`, audio-only) comes from
`suggestOutputFileNameExtension()`, in the same block.

One thing this exposed that reading could not: `firstInputFileName` is set by
`Tab` (`merge/input.cpp:1600`), not by the model, and was simply absent from the
headless path. It feeds the automatic destination name.

**Follow-up.** Dragging the same two files in the opposite order settled a
question reading could not: `firstInputFileName` is order-dependent while the
file list and `trackOrder` are not, because the first reads `identifiedFiles`
and the others read the model's type-sorted list. With that understood, the
destination policy (`Tab::setOutputFileNameMaybe()`,
`suggestOutputFileNameExtension()`, `generateUniqueOutputFileName()`) was
ported as `Core::computeDestination()`, and both configurations are now
**byte-identical to the GUI's** for both orderings.

That port is the first piece of logic taken out of `Merge::Tab` rather than out
of the item models, and it follows the two rules the plan sets for phase 5: it
returns a decision instead of calling `setText()`, and its environment —
`fileExists`, and the pending-job destinations it must not collide with — is
injected rather than reached for through `MainWindow::jobTool()`.

**On whether the test was necessary.** The logic is all visible in the source,
so it is worth being precise about what reading did not provide. Reading found
`SourceFileModel::addFilesAndTracks()` and missed that `Tab` sets
`m_firstInputFileName` three lines after calling it — the level of the stack to
stop at is not something the code tells you. Elsewhere in this effort, a grep
for `qApp|QApplication` wrongly cleared `Settings::load()` (finding 8's
dependencies are one indirection away), `<flag>WasSet` was read as a boolean
when it holds the container's original value, and `color_` was transcribed as
`colour_`. Individual functions were never the difficulty; composition was —
which functions run, in what order, over which state — and behaviour is code
times preferences times input order, of which reading supplies only the first.

**Caveat.** This validates the add-files path for one input pair. Removal,
reordering and the drag-and-drop legality rules have no CLI surface, so they
remain unvalidated against the GUI; the offscreen harness described above is
what would extend this to them.

Corpus case `b-defaults/0111-validated-against-the-gui` pins this scenario, and
is the only case whose canned identification JSON is real `mkvmerge -J` output
rather than hand-written — so it is also the only one that cannot be silently
testing a property name that does not exist.

### Finding 17 — the drag-and-drop rules are not about dragging

`TrackModel::canDropMimeData()` reads as view code — it takes a `QMimeData`, a
`Qt::DropAction` and a `QModelIndex`, and it lives next to `dropMimeData()`.
Strip that away and what remains are the legality constraints on the track
tree, which any front-end needs whether or not it has drag and drop:

- chapters, tags and attachments do not reorder at all;
- appended and top-level tracks cannot move together;
- appended tracks selected across different parents, or of different types,
  cannot move together;
- nothing may be dropped inside an appended track;
- an appended track may only go onto a *top-level* track **of the same type**;
- a top-level track may only go to the root.

The facts those decide on are computed separately, in
`TrackModel::updateSelectionStatus()`, which is a slot that insists on a
`QItemSelectionModel` as its sender — so the rule and its inputs are both
phrased in terms of the view even though neither needs to be.

Reimplemented as `Core::canDropTracks()`, returning a reason rather than a
bare bool so a front-end can explain a refusal instead of silently doing
nothing. Ten scenarios in the differential check it against the model, five
allowed and five denied.

Worth noting for the eventual protocol design: this belongs in the RPC surface
as a **query**, not merely as an error returned from a failed move. The GUI
greys out illegal drops before the user commits to them, and a front-end that
can only discover illegality by attempting the move cannot do that.

### Finding 18 — the same invariant, written three times

`Tab` maintains one rule about the "copy this track" flag: an appended track
cannot be included unless the track it is appended to is, and everything
appended to a track follows that track. It is implemented three times —
`onTrackItemChanged` (`input.cpp:985`, the checkbox path), `onMuxThisChanged`
(`:1024`, the combo box path) and `toggleMuxThisForSelectedTracks` (`:1135`,
the keyboard path) — because each entry point re-derives it rather than calling
a shared one. The rule exists nowhere in `Track`.

`Core::setMuxThis()` states it once. It returns the flag actually applied, which
need not be the one requested: asking to include a track whose parent is
excluded yields `false`. That is the same asymmetry the GUI expresses by writing
the checkbox back after the user clicks it, and a front-end needs it for the
same reason.

The related `Tab::setTitleMaybe()` is also now mirrored
(`Core::applyTitleFromFiles()`): the segment title is taken from the first
identified file that offers one, never overwriting a title already set, with OGM
files additionally offering their first video track's name. That one turned out
to matter beyond itself — with `m_mergeSetDestinationFromTitle` defaulting on,
the destination is derived from the title rather than the file name, a branch of
`computeDestination()` that had never executed until a fixture with a real
segment title existed (`b-defaults/0113`).

**Verification gap.** Both rules sit above the item models, so the differential
harness cannot reach them — it drives models. They rest on the corpus and on the
manual GUI comparison in finding 16. Re-running that comparison after adding
them confirmed both saved configurations still match the GUI byte for byte, but
that only shows the new code does not fire when it should not.

### Finding 19 — a second uninitialised member, found the same way

`Tab::ensureAtLeastOneTrackEnabledMaybe()` (`merge/tab.cpp:529`) declared

```cpp
std::array<bool, 3> hasEnabledTrack;      // no initialiser
std::array<TrackPtr, 3> firstTrack;       // fine: shared_ptr default-constructs
```

`std::array` of a trivial type is an aggregate, so default-initialising it
leaves the elements indeterminate — and the function reads them to decide
whether each track type already has an enabled track. Reproduced by dirtying the
stack before an equivalent call: the array reads `1 1 1`, the function concludes
all three types are covered, and `m_mergeEnsureAtLeastOneTrackEnabled` silently
does nothing.

The neighbouring array is safe because `shared_ptr` default-constructs, which is
probably why the pair never looked suspicious.

This is the second bug of exactly this class here, after
`MuxConfig::m_chapterGenerationMode` (finding 14). Both were found by
reimplementing GUI-only logic closely enough to have to understand it, and
neither is reachable through the GUI's own use — the first because `Tab` always
assigns the value first, the second because it degrades silently rather than
failing.

**The pattern worth extracting:** `src/mkvtoolnix-gui` has no test coverage at
all, and reading it with intent to *copy* turns out to be a more thorough review
than reading it to change it. Copying forces every branch to be understood;
changing lets most of them stay assumptions.

### Finding 20 — the core and the GUI share a job queue, for real

The strongest evidence in this effort, because nothing about it is a recording.

`mkvtoolnix-core` queues a mux with status `PendingAuto` and writes it to
`<state>/jobQueue/<uuid>.mtxcfg`. The real Qt GUI is then started against that
directory and, with no further prompting, loads the queue
(`numPendingAuto 1`), selects the job
(`startNextAutoJob toStart QList(MuxJob(…))`), runs it, writes the destination
file, and updates the job's status on disk. The core then reads that same file
back and reports the job as finished.

Both halves therefore agree on the format *and* on what the format means.
Available as `rake tests:interop`.

Two incidental findings from getting there, both of which cost time:

**MKVToolNix does single-instance detection.** A GUI left running by an earlier
`timeout` silently absorbs the next launch, which then exits having done
nothing — an empty log and no work, looking exactly like a failure of whatever
was being tested. Any harness that stops the GUI by killing it must also make
sure it is gone.

**The job status is written when it changes, not only on a clean close.**
`Model::saveJobs()` runs on `MainWindow::aboutToClose`, but
`Job::saveQueueFile()` runs on status transitions — which is why killing the GUI
still leaves an accurate job file, and why the earlier conclusion drawn from
`jobQueue/order` was wrong twice over.

### Finding 21 — building a front-end found three gaps nothing else had

`tools/mtx-tui` is a walking skeleton: a small Ruby front-end driving
`mkvtoolnix-core` through its command line only, no linking and no shared
headers. It exists to answer the one question every other check avoided —
whether the seam is something a front-end can actually be built against.

It could not, at first, without reaching around the seam three times:

| gap | what the front-end had to do instead |
|---|---|
| No way to read a configuration | Open the `.mtxcfg` and interpret it — track type codes, `trackOrder`'s pointer indirection, which keys mean anything |
| No way to set a global | Edit the JSON in place and write it back |
| `build` always starts fresh | Rebuild from scratch to add a second file, discarding every edit so far |

All three are the same failure: the seam exposed *transformations* but not
*state*, so anything a user would want to see or change had to be reached for
directly. That is precisely the format knowledge the whole effort exists to keep
on the C++ side, and no amount of corpus coverage would have revealed it —
every existing check either fed the core a fixture or compared its output, and
neither requires knowing what is in a configuration.

Fixed by adding `state` (a display-shaped JSON summary: flat, ordered, names
rather than numeric codes, appended tracks following their parent), `add` (to an
existing configuration) and `set` (globals). The skeleton then dropped every
reference to the `.mtxcfg` format — the only one left is a comment recording
what it used to do.

`rake tests:frontend` drives the whole workflow: identify, inspect, edit,
verify, mux, then checks the excluded track really is absent from the output.

**What this does and does not settle.** It settles that the seam supports a
complete merge workflow, which was the largest unvalidated assumption in the
plan. It does not settle that the seam is *pleasant* — every mutating command
still reads one file and writes another, so a session is a chain of temporary
configurations rather than a live object. That is tolerable for a script and
would be tiresome at interactive speed, and it is the strongest argument for
the RPC layer that phase 1 deferred.

## 5. Decoupling state by tool

| Tool | Engine location | Reusable today? |
|---|---|---|
| **Info** | `src/common/kax_info.cpp`, virtual `ui_show_*` hooks | **Yes — exemplary.** CLI + Qt frontends already share it |
| **mkvpropedit** | `src/propedit/`, `options_c` object graph, 3 globals | Mostly |
| **mkvextract** | `src/extract/`, `options_c` object graph | Mostly |
| **Merge** | GUI-side domain model + subprocess to mkvmerge | Domain layer yes; tree and policy no |
| **Jobs** | `jobs/job.*`, `mux_job.*` — QObject, no widgets | ~90%; `Jobs::Model` needs splitting |
| **mkvmerge core** | `src/merge/` — 64 globals, `exit()` on error | **No** — keep the subprocess boundary |
| **Chapter editor** | none — `ChapterModel : QStandardItemModel` holds `QHash<qulonglong, shared_ptr<EbmlMaster>>` (`chapter_model.h:22-27`) | No |
| **Header editor** | none — `ValuePage : QWidget` holds `EbmlMaster &m_master` (`value_page.h:15-42`) | No — the widget tree *is* the model |

Detail on the two editors, since they are the worst cases:

**Chapter editor.** Domain state lives inside a Qt model. `NameModel` holds raw
`KaxChapterDisplay *` in `QVariant`s (`name_model.h:11,24-25`). Domain operations
`fixMandatoryElements()`, `fixEditionAndChapterUIDs()`, `collectUsedEditionAndChapterUIDs()`,
`allChapters()` all hang off the `QStandardItemModel`. `chapter_editor/tab.cpp` is 2,328
lines mixing UI with renumbering and mass-modification. Good news: parsing/conversion is
*not* duplicated — it uses `src/common/chapters/` throughout.

**Header editor.** Worse than "trapped in a model" — trapped in the widget tree.
`PageBase : public QWidget` (`page_base.h:18`) holds `QList<PageBase*> m_children` plus
pure-virtual `hasThisBeenModified()`/`modifyThis()`/`validateThis()`.
`ValuePage : PageBase` (`value_page.h:15`) holds `libebml::EbmlMaster &m_master` (`:30`),
`EbmlCallbacks const &m_callbacks` (`:31`) and `EbmlElement *m_element` (`:42`) as QWidget
members, and `copyValueToElement()` (`:59`, pure virtual) writes edits back into the EBML
tree once per widget subclass.
`tab.cpp` (1,144 lines) does EBML surgery — `determineTrackUIDChanges()`,
`pruneEmptyMastersForTrack()`, `updateTracksElementToMatchTrackOrder()` — and reimplements
what `src/propedit/propedit.cpp:75-105` already does. Element metadata *is* shared with
mkvpropedit via `src/common/property_element.h`.

---

## 6. Rejected approaches and dead ends

Recorded so they are not re-derived. Several of these are the *obvious* first idea, and two
of them were actively believed during this investigation before being disproved.

### 6.1 "Decouple from Qt"

**Rejected: not achievable, and not the actual goal.** Qt Core is a hard dependency of the
entire codebase, `mkvmerge` included (finding 1). Removing it means rewriting ~65k lines of
`src/common` including 104 uses of `QRegularExpression`.

The useful restatement is *"shed QtWidgets and QtGui"* — which is both achievable and
sufficient, because `src/common` already contains zero QtGui/QtWidgets includes. A C++ or
process-boundary frontend keeps `QString`, `QProcess`, `QSettings`, signals/slots and the
event loop for free.

### 6.2 Linking `mkvmerge`'s core in-process

**Rejected: effectively a rewrite of three directories.** See finding 9. Beyond the ~64
globals and ~130 statics, the fatal properties are: no two concurrent muxes in one process,
no reinitialisation path (`cleanup()` is teardown, not reset), and `exit()` from arbitrary
depth on any error.

The tell that this is the right call: **the GUI already shells out even though it could
link.** The subprocess contract (JSON identification + `#GUI#progress` on stdout) is
upstream-maintained and language-agnostic. Adopt it; don't route around it.

### 6.3 Compile-time seams (`#ifdef HEADLESS`)

**Rejected: structurally impossible.** `Rakefile:104` places each `.o` next to its source
with no per-target object directory, so no file can be compiled twice with different flags
(finding 10). This is the first thing anyone will try. Every seam must be link-time (omit
the GUI object, supply a stub) or runtime (a flag checked during execution).

### 6.4 Splitting `Util::Settings` into `CoreSettings` + `GuiSettings`

**Rejected, despite being the initially-recommended "highest-leverage refactor."** The
appeal is real — `settings.h` drags QtWidgets into everything that touches preferences,
including all of `jobs/`. But:

- it is 194 call sites across 53 files — a rewrite, not an extraction;
- `util/settings.cpp` has the highest upstream churn of any file in scope (8 commits / 2y),
  so it maximises rebase pain in exactly the wrong place;
- it is **unnecessary**. Three link-time stubs plus one `static bool s_headless` guard
  achieve the same result in ~3 changed lines, because the GUI types in `settings.h`
  (`QTabWidget::TabPosition`, `QVector<QColor>`) only require *linking* QtWidgets, never
  instantiating a `QApplication`.

Keep the singleton. Own its state explicitly at session start instead.

### 6.5 A shared `mtxguicore` static library used by both the GUI and the sidecar

**Rejected: sounds cleaner, buys nothing, costs a conflict surface.** It forces changes to
`rake.d/library.rb` *and* to the GUI's own link line (`Rakefile:1246-1258`) — a file
upstream edits. An explicit source list in the new target's `Application.new` block is ~8
lines and touches the GUI target not at all.

### 6.6 Patching `MuxConfig::verifyStructure()` to remove its `MessageBox`

**Unnecessary — this was an incorrect assumption.** `util/message_box.cpp` is 182 lines and
depends on nothing but Qt widget classes (no `App::`, no `MainWindow::`). Link
`message_box.o` into a headless binary and simply never call `verifyStructure()`; use the
already-pure `findErrorInStructure()` (`mux_config.cpp:164-268`) instead. Linking QtWidgets
without instantiating `QApplication` is legal.

Related: a `QApplication` with `-platform offscreen` was considered for the headless binary
and is **not needed**. After the link stubs, nothing on the merge/identify/jobs path reaches
QtGui at runtime, so `QCoreApplication` suffices — and is required anyway, since `QProcess`
needs a running event loop.

### 6.7 "`Settings::load()` is headless-safe"

**Believed during this investigation; false.** A grep for
`QFontDatabase|qApp|QApplication|QGuiApplication|palette()` returns nothing from
`util/settings.cpp`, which looks conclusive and is not. The dependencies are one level of
indirection away (finding 8): `defaultUiFont()` → `App::font()`,
`addDefaultRunProgramConfigurations` → `App::programRunner()`, and
`CommandLineDialog::platformDependentDefaultMode()` → a `QDialog` with a `.ui` form.

**Generalisation: grep cannot establish a link closure.** This is why the plan opens with a
mandatory linking spike rather than more static analysis — and why "the core's link closure
stays small" is named as its riskiest assumption.

### 6.8 Full in-tree refactor before building any alternative frontend

**Rejected as the primary sequence, partially revived as Phase 5.** Doing the natural
refactor first — split `Settings`, move tree ownership into `MuxConfig`, extract the `Tab`
rules, build a headless `JobQueue`, then add RPC — is ~2–3 months before a TUI is even
possible, touches ~60 files upstream co-owns, and, decisively, performs all of it **with no
tests** (finding 11).

Inverting the order fixes this: build the sidecar as a *test oracle* first, characterise
behaviour, and only then refactor with a safety net. The policy lift survives as Phase 5,
after Seams A and B exist, where each extraction is verifiable as a zero-diff change.

### 6.9 A pure CLI-driven frontend with zero C++ changes

**Viable, and the honest fallback — but rejected as the primary approach.** A Rust/Go
frontend could drive `mkvmerge -J`, `@options.json` and the `#GUI#` protocol today, with
zero fork divergence and zero build work.

The cost is reimplementing ~2,000–3,000 lines of policy — the defaults engine, destination
naming, append legality, the job queue — in the frontend's language, where it will drift
from upstream silently and forever. Since the defaults engine *is* most of the GUI's value
over raw `mkvmerge`, that trade is bad. It remains the correct answer if the sidecar's
linking spike (Phase 0) fails.

### 6.10 Treating structure operations (Seam C) as a characterisation test

**A false pursuit that nearly reached the plan.** You cannot characterise behaviour that has
no headless implementation, and the file/track tree lives in `QStandardItem` rows (finding
6). Writing tests "for the current behaviour" here would mean writing the implementation
first and then snapshotting it — which proves nothing.

Correct framing: Seam C is a **differential** test. Reimplement, then assert that
`buildOptions` after a sequence of structure ops equals the output of an equivalent
hand-built `.mtxcfg`. Seam A is the oracle, and no assertion on tree shape is needed.

### 6.11 Newline-delimited JSON for the RPC framing

**Rejected.** mkvmerge output lines, file names and track names can carry arbitrary bytes.
Use LSP-style `Content-Length` framing.

### 6.12 Extracting the header editor

**Deferred indefinitely — it is a rewrite, not an extraction.** In every other component the
domain state is *reachable* from the Qt layer; in the header editor the `QWidget` hierarchy
**is** the model (§5). Extraction means replacing the whole `PageBase` /
`ValuePage` tree with a non-widget property tree and reimplementing `copyValueToElement()`
per type. `src/common/property_element.h` already provides the schema, so it is possible —
just comparable in size to everything else on this list combined.

---

### 6.13 Deduplicating the mirrored logic into a shared unit

**Rejected, after initially recommending it.** `Core::addFilesAndTracks()`,
`removeFiles()`, `moveFilesUpOrDown()` and `canDropTracks()` each duplicate logic
that also exists inside `SourceFileModel`/`TrackModel`. The obvious cleanup is a
shared headless unit in `src/mkvtoolnix-gui/merge/` that both call.

The argument against is the asymmetry in §2. When upstream changes
`addFilesAndTracks()`:

- **shared unit:** their change lands in a file that now calls ours → **conflict**,
  and the behavioural change still needs porting into the shared function by hand;
- **duplicate:** their change lands cleanly → **no conflict** — and the change needs
  porting into our copy by hand.

The hand-port is identical. A shared unit buys single-source-of-truth *within our
tree*, which is illusory here: the GUI is upstream's code and the core is ours, so
nothing is genuinely unified unless we rewrite their models outright.

The earlier recommendation assumed we would upstream this work. Once that assumption
is dropped, duplication is correct — **provided drift is detected**, which is what
`tests/corpus/differential.rb` is for. The copies are deliberately kept
mirror-shaped, with each function naming the model function it mirrors, so that
porting an upstream change stays mechanical.

Consequence for rebasing: after `git rebase upstream/main`, run
`rake tests:corpus` **and** `rake tests:differential`. The first says whether
behaviour we characterised moved; the second says whether the models diverged from
our mirrors.

## 7. Open risks and unknowns

| Risk | Impact | How it gets resolved |
|---|---|---|
| ~~**The core's link closure is larger than grepped**~~ — **CLOSED.** Measured (finding 13) and then built and run (finding 14): 22 objects, 5 stubs, no `MainWindow` | ~~Phase 1 grows from ~1 week to ~3~~ | Done. The spike identifies, applies defaults, builds argv, and muxes via real mkvmerge |
| **Identification cache leaks across test runs** — `Settings::cacheDirLocation()` (`settings.cpp:406-421`) is not env-overridable, unlike the INI path. **Confirmed live in finding 14** | Order-dependent, flaky golden files | Decide isolation in Phase 2, not after the first flake. Blunt fallback: `FileIdentifier::cleanAllCacheFiles()` at session start |
| **Headless preference values differ from GUI ones** — font/geometry keys will differ because `defaultUiFont()` is stubbed | `prefs.get` output not byte-identical to the GUI's; wasted debugging | Exclude font/geometry/splitter keys from corpus normalisation explicitly, up front |
| **One preference set per process**, because `Util::Settings` stays a singleton (§6.4) | Corpus cases needing different profiles must run in separate processes; a TUI cannot host two settings contexts | Accepted. The driver spawns per case anyway, and the Qt GUI has the same limitation |
| **Shared job-queue directory** between a running Qt GUI and the sidecar | Corruption if both write | v1: single-writer advisory lock; second instance refuses to manage the queue. Do not attempt multi-writer |
| **Seam C reimplementation may silently diverge** from the Qt models' behaviour | Wrong append/removal semantics reaching users | Optional +2 day harness driving the real models under `QT_QPA_PLATFORM=offscreen`, diffing `MuxConfig` for identical op sequences |
| **Policy drift between frontends** if the `Tab` rules are duplicated rather than lifted | Users lose files — `generateUniqueOutputFileName` and `setOutputFileNameMaybe` decide *what gets overwritten* | Lift to shared code (plan Phase 5), never duplicate. Note mux-this propagation is already implemented 3× inside `Tab` |

---

## 8. Conclusion

Decoupling is tractable, but it is four problems of very different difficulty, and the
project has already solved one of them (info). The merge tool's domain layer is nearly free;
its tree ownership and widget-embedded policy are the real work; the two EBML editors are
effectively rewrites; and `mkvmerge` itself should stay a subprocess.

The binding constraint is not architecture — it is that none of this behaviour is tested.
The plan therefore starts by building a headless binary whose **first job is to be a test
oracle**, and only then uses it to serve a TUI.

See [plan.md](plan.md).
