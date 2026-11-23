# Changes worth sending upstream

Candidate patches from the frontend split. The fork follows
[upstream MKVToolNix](https://codeberg.org/mbunkus/mkvtoolnix) and has merged
v104.0. The original split started from `release-98.0`.

These notes collect changes that could be reviewed independently of the
frontend split. See the [ownership decisions](doc/frontend-decoupling/README.md#ownership-and-shared-policy)
for how the fork handles shared policy and upstream syncs.

## Ready to send

### 1. `MuxConfig::m_chapterGenerationMode` is uninitialised

**Commit:** `ce5f436c4` · **File:** `src/mkvtoolnix-gui/merge/mux_config.h:85`
**Severity:** real bug, undefined behaviour

It is the only scalar member of `MuxConfig` with neither an in-class initialiser
nor an assignment in the constructor — which does set `m_additionalOptions`,
`m_chapterGenerationNameTemplate` and `m_chapterLanguage`. A default-constructed
`MuxConfig` therefore has an indeterminate `ChapterGenerationMode`.

The GUI masks this because `Merge::Tab` always assigns the value from the UI
before the configuration is used, so it is not reachable through normal use.
Constructing a `MuxConfig` directly does reach it: an observed garbage value
produced a spurious `--generate-chapters interval:` in the generated command
line.

One-line fix: `{ChapterGenerationMode::None}`.

### 2. `Tab::ensureAtLeastOneTrackEnabledMaybe()` reads an uninitialised array

**File:** `src/mkvtoolnix-gui/merge/tab.cpp:529`
**Severity:** real bug, undefined behaviour, and the feature silently stops working

```cpp
std::array<bool, 3> hasEnabledTrack;      // no initialiser
std::array<TrackPtr, 3> firstTrack;       // fine: shared_ptr default-constructs
```

`std::array` of a trivial type is an aggregate; default-initialising it leaves
the elements indeterminate. The function then reads them:

```cpp
if (!hasEnabledTrack[idx] && firstTrack[idx])
  firstTrack[idx]->m_trackEnabledFlag = true;
```

If the bytes happen to be non-zero, the function concludes every track type
already has an enabled track and enables nothing. Demonstrated by dirtying the
stack before the call in a standalone reproduction: the array reads `1 1 1`, so
`m_mergeEnsureAtLeastOneTrackEnabled` becomes a no-op.

One-word fix: `hasEnabledTrack{}`.

Same class as item 1, and found the same way — reading GUI-only logic closely
enough to reimplement it.

### 3. `PROGRAM EROR` typo

**File:** `src/mkvtoolnix-gui/merge/mux_config.cpp:731`
**Severity:** cosmetic

The fallback branch of the split-mode chain emits the marker string
`PROGRAM EROR` (one R). Trivial, but user-visible if it ever fires.

Worth noting separately: it *can* fire. An out-of-range `m_splitMode` — from a
corrupt or forward-version `.mtxcfg` — silently puts the marker into the
mkvmerge command line rather than failing. Whether that deserves a real error is
a maintainer's call; this note only fixes the spelling.

---

## Plausible, but a maintainer's judgement

### 4. `MuxConfig::findErrorInStructure()` made public

**Commit:** `a8b2033f7` · **File:** `src/mkvtoolnix-gui/merge/mux_config.h`

`findErrorInStructure()` is pure: it returns a description of the first
structural inconsistency, or an empty string. `verifyStructure()` wraps it with
a `Util::MessageBox` and `mxexit(4)`.

Any caller that cannot show a modal dialog, or must not terminate the process,
needs the underlying check. Making it public costs nothing and does not change
existing behaviour. Upstream may reasonably prefer it stay protected, since
today nothing outside the class needs it.

### 5. Allow `Util::Settings` to load without a `QApplication`

**Commit:** `4d5fc7af9` · **Files:** `src/mkvtoolnix-gui/util/settings.{h,cpp}`

`Settings::load()` reaches into the GUI application object in three places:

| line | call | reaches |
|---|---|---|
| `settings.cpp:526` | `defaultUiFont()` | `App::font()` |
| `settings.cpp:573` | `CommandLineDialog::platformDependentDefaultMode()` | a `QDialog` with a `.ui` form |
| `settings.cpp:663` | `addDefaultRunProgramConfigurations()` | `App::programRunner()` |

The first two can be resolved at link time by not linking `unix_font.o` and
`command_line_dialog.o`. The third cannot: `App::programRunner()` reaches
`MainWindow` and QtMultimedia.

Adds `Settings::s_headless` and skips only that call when set. Default is
`false`, so the GUI is unaffected. This one is clearly motivated by our use
case, so it is the least likely of the four to be wanted; it is listed because
it is small and self-contained rather than because it is obviously upstream's
problem.

---

## Identification changes to prepare for submission

- **Video bit depth.** The fork reads precision from the video stream when
  available. The parser tests are in [bit_depth.cpp](tests/unit/common/bit_depth.cpp).
  Review and update the affected upstream identification fixtures before
  sending the change.
- **Tag values from other containers.** The fork exposes the values alongside
  the count when the reader synthesizes tags from the source metadata.
  Coordinate the published schema with upstream and validate generated
  examples. [Identification contract](doc/frontend-decoupling/protocol.md#identification)

## Not for upstream

Fork-only, listed so the boundary is clear:

- `src/mkvtoolnix-core/` — the headless binary and its link stubs.
- `tests/corpus/` — the behavioural corpus. Arguably upstream would benefit,
  since it is the only test coverage `src/mkvtoolnix-gui` has ever had, but it
  is built around our binary's command-line contract and would need rethinking
  as a standalone contribution.
- `doc/frontend-decoupling/` — research notes specific to this effort.
- The `Rakefile` target for `mkvtoolnix-core`.

---

## Status

| # | Change | Sent | Outcome |
|---|---|---|---|
| 1 | `m_chapterGenerationMode` initialiser | no | — |
| 2 | `hasEnabledTrack` initialiser | no | — |
| 3 | `PROGRAM EROR` typo | no | — |
| 4 | `findErrorInStructure()` public | no | — |
| 5 | `Settings::s_headless` | no | — |

Suggested order: send 1, 2 and 3 first, on their own. They need no context about
this fork; 1 and 2 are undefined behaviour and 2 additionally makes a user-facing
preference stop working.

Both uninitialised-member bugs were found by reimplementing GUI-only logic
closely enough to have to understand it. That is worth noting as a pattern: this
code is not covered by any test, and reading it with intent to copy is a more
thorough review than reading it to change it.
