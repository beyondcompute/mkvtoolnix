# Potential upstream fixes

Small patches and seams isolated during the frontend split. The fork follows
[upstream MKVToolNix](https://codeberg.org/mbunkus/mkvtoolnix) and has merged
v104.0 (the split started from `release-98.0`); see
[ownership decisions](README.md#ownership-and-shared-policy) for how shared
policy is managed across upstream syncs.

## Self-contained bug fixes

### 1. `MuxConfig::m_chapterGenerationMode` is uninitialized

**Commit:** `ce5f436c4` · **File:** `src/mkvtoolnix-gui/merge/mux_config.h`  
**Severity:** undefined behavior

`m_chapterGenerationMode` was the only scalar member of `MuxConfig` with
neither an in-class initializer nor an assignment in the constructor (which
initializes `m_additionalOptions`, `m_chapterGenerationNameTemplate` and
`m_chapterLanguage`). A default-constructed `MuxConfig` therefore left
`ChapterGenerationMode` indeterminate. `Merge::Tab` masks this in GUI use by
assigning it from the UI widget before use, whereas constructing `MuxConfig`
directly triggered a spurious `--generate-chapters interval:` flag from garbage
bytes.

Fix: `{ChapterGenerationMode::None}`.

### 2. `Tab::ensureAtLeastOneTrackEnabledMaybe()` reads an uninitialized array

**Commit:** `3d6a24c63` · **File:** `src/mkvtoolnix-gui/merge/tab.cpp`  
**Severity:** undefined behavior; feature silently becomes a no-op

```cpp
std::array<bool, 3> hasEnabledTrack;      // no initializer
std::array<TrackPtr, 3> firstTrack;       // default-constructs safely
```

Because `std::array` of a trivial type is an aggregate, default-initializing it
leaves its elements indeterminate. Reading `!hasEnabledTrack[idx]` when stack
bytes happen to be non-zero makes `m_mergeEnsureAtLeastOneTrackEnabled` do
nothing (verified in a standalone reproduction by dirtying the stack
beforehand).

Fix: `hasEnabledTrack{}`.

### 3. `PROGRAM EROR` typo

**Commit:** `eb27fbf40` · **File:** `src/mkvtoolnix-gui/merge/mux_config.cpp`  
**Severity:** cosmetic

The fallback branch of the split-mode chain emitted `PROGRAM EROR` (one `R`).
Separately, an out-of-range `m_splitMode` (for example, from a corrupt or
forward-version `.mtxcfg`) passes that marker straight into the `mkvmerge`
command line rather than failing validation.

## Small hooks for headless callers

### 4. Make `MuxConfig::findErrorInStructure()` public

**Commit:** `a8b2033f7` · **File:** `src/mkvtoolnix-gui/merge/mux_config.h`

`findErrorInStructure()` is pure and returns the first structural error string;
`verifyStructure()` wraps it with a `Util::MessageBox` and `mxexit(4)`. Making
it public lets non-GUI callers validate structure without modal dialogs or
process termination, leaving existing GUI behavior unchanged.

### 5. Allow `Util::Settings` to load without a `QApplication`

**Commit:** `4d5fc7af9` · **Files:** `src/mkvtoolnix-gui/util/settings.{h,cpp}`

`Settings::load()` reaches into `App` in three places:

| Call | Reaches |
|---|---|
| `defaultUiFont()` | `App::font()` |
| `CommandLineDialog::platformDependentDefaultMode()` | a `QDialog` with a `.ui` form |
| `addDefaultRunProgramConfigurations()` | `App::programRunner()` (`MainWindow` + QtMultimedia) |

The first two can be omitted at link time; `App::programRunner()` cannot.
Adding `Settings::s_headless` (default `false`) skips only that call when set,
leaving the GUI unaffected.

## Larger identification additions

- **Video bit depth.** The fork reads precision from the video stream when
  available ([bit_depth.cpp](../../tests/unit/common/bit_depth.cpp)). Review and
  update affected upstream identification fixtures if ever proposed upstream.
- **Tag values from other containers.** The fork exposes tag `entries`
  alongside the count when synthesizing tags from source metadata; see the
  [identification contract](protocol.md#identification).

## Not for upstream

Fork-only components:

- `src/mkvtoolnix-core/` — headless core binary and link stubs.
- `tests/corpus/` — behavioral corpus built around `mkvtoolnix-core`’s CLI/RPC
  contract.
- `doc/frontend-decoupling/`, `tui-rust/`, `encode-rust/`, `encode-protocol/`,
  `rpc-framing/`, `justfile` — decoupled frontend workspace and notes.
- `Rakefile` targets for `mkvtoolnix-core` and fork test suites.
