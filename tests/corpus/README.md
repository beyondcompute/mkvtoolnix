# Cross-frontend behavioral corpus

Characterization tests for the merge configuration, defaults, and job-queue
logic mirrored from MKVToolNix GUI. See [frontend decoupling](../../doc/frontend-decoupling/README.md)
and the [testing strategy](../../doc/frontend-decoupling/testing.md).

Two purposes:

1. **Regression detection.** Nothing in upstream tests `src/mkvtoolnix-gui`’s
   merge logic; after an upstream rebase, `just test-corpus` reports whether
   merge behavior changed.
2. **Cross-frontend specification.** Cases drive the headless binary at the
   CLI/RPC level so any reimplementation is checked against the same expectations
   as the C++ reference.

## Running

```sh
just test-corpus        # build core and run every corpus case
just coverage           # report line/region coverage over core logic
just corpus-create      # record missing goldens
just test-diff          # compare core against real Qt item models
just test-rpc           # run JSON-RPC framing, state, and stable-ID tests
just test-interop       # run core-to-Qt-GUI job handoff check
```

To run the corpus directly against another implementation:

```sh
MTXCORE_BIN=../mtx-tui/target/debug/mtxcore ./tests/corpus/run.rb
```

Useful `run.rb` flags: `--only PATTERN` (plain substring match; matching
nothing succeeds), `--verbose`, `--create` (record missing goldens), and
`--update` (overwrite existing goldens — always review the diff).

## What a green run establishes

Options and serialization goldens record upstream behavior; tree-operation
goldens record the mirror’s behavior. Use `just test-diff` (Qt model
differential) or the [manual GUI check](GUI-CHECK.md) to verify agreement with
MKVToolNix GUI itself. See [testing strategy](../../doc/frontend-decoupling/testing.md).

## CLI contract

Corpus suites drive a core binary through these commands and compare stdout
(diagnostics go to stderr and are ignored):

| Command | Behavior | Checked by |
|---|---|---|
| `argv <cfg>` | print `mkvmerge` options, one per line, unquoted | seam A |
| `build <out> <input>…` | identify inputs, apply defaults, write configuration | seams B, D; differential |
| `roundtrip <cfg>` | load → save → load → save; print both paths | seam A′ |
| `remove <in> <out> <file>…` | remove files, cascading to appended children | seam C; differential |
| `move <in> <out> up\|down <file>…` | reorder files or tracks | differential |
| `candrop <cfg> <target> <track>…` | print `allowed` / `denied` for a proposed move | differential |
| `muxthis <in> <out> <track> yes\|no` | toggle track selection while preserving append invariants | seam C |
| `preflight <in> [<out>]` | run pre-mux checks and enable one track per type if needed | seam C |
| `attach <in> <out> <file> [force]` | admit or refuse an attachment | seam C |
| `run <cfg>` | execute the mux, reporting progress and output | seam D |
| `queue-add <cfg> [start]` · `queue-list` · `queue-run` | manipulate the on-disk job queue | interop |

Two details the suites depend on:

- **Identification runs an `mkvmerge` binary** resolved from the working
  directory or `PATH`, allowing the corpus to substitute `fake-mkvmerge`.
  Muxing invokes it with `--gui-mode` and honors `#GUI#` output lines.
- **Positional addressing.** `N` addresses the Nth top-level file (or track);
  `N.M` addresses the Mth file appended to `N`.

## Case layout

```text
tests/corpus/
  profiles/default.ini            version-pinned preferences input
  fake-mkvmerge                   stand-in used by seams B and D
  cases/a-argv/<nnnn-name>/
    case.json                     {"seam", "profile", "description"}
    input.mtxcfg                  fixture
    expected.argv                 golden (or expected.error when "rejects": true)
    *.srt                         referenced media, if any
  cases/b-defaults/<nnnn-name>/
    case.json                     ... plus "inputs": [file names]
    identify/<basename>.json      canned identification per input
    expected.mtxcfg               golden
```

## Placeholders and normalization

Before comparing or recording goldens, `run.rb` substitutes paths with
`${CASE_DIR}` and `${TMP}` and normalizes separators to `/`.

For `.mtxcfg` comparisons (seam B), `run.rb` parses the JSON structurally to:

- **Normalize object identity.** Raw pointer values in `objectID` and
  `trackOrder` (`merge/mux_config.cpp:519-521`) are mapped in document order to
  distinct tokens (`<obj0>`, `<obj1>`, …) so track reorderings still compare
  unequal.
- **Pretty-print output** so diffs are line-oriented and reviewable.

## Hermeticity

Each case receives a temporary copy of its settings profile (settings files are
writable during a run), an isolated job-queue state directory, and Qt test mode
for the identification cache. Leave `HOME` unmodified — overriding it causes
Qt to ignore test mode and use the real identification cache. On restricted
macOS sandboxes, see the
[disposable Qt cache setup](../../doc/frontend-decoupling/testing.md#run-the-checks).

## Profiles

Six full settings files (no deltas, so cases are independent):

| Profile | Differs by |
|---|---|
| `default.ini` | baseline from default-constructed `Settings` |
| `only-english.ini` | muxing restricted by language |
| `no-subtitles.ini` | `enableMuxingTracksByTheseTypes` limited to audio and video |
| `bcp47-and-legacy-fonts.ini` | BCP 47 normalization to `extlang`, legacy font MIME types on |
| `forced-subtitles.ini` | as `no-subtitles.ini`, plus `enableMuxingForcedSubtitleTracks` |
| `always-set-default-language.ini` | `whenToSetDefaultLanguage=Always`, default audio language `de` |

Keys in `.ini` profiles are section-scoped (`enableMuxingForcedSubtitleTracks`
is in `[settings]`, while `whenToSetDefaultLanguage` and
`defaultAudioTrackLanguage` are in `[defaults]`), and enum values are integers
(`SetDefaultLanguagePolicy::Always` is `2`; `OnlyIfAbsent` is `0`). A key in
the wrong section is silently ignored, so check
`src/mkvtoolnix-gui/util/settings.cpp` before adding one.

## Coverage

`just coverage` (`./tests/corpus/coverage.sh`) builds an instrumented binary
with Clang’s source-based coverage (not `llvm-cov gcov`, which misattributed
counts around exception edges), runs the corpus, reports line and **region**
coverage (used for gates because it tracks short-circuit sub-expressions), and
restores an uninstrumented build on exit (including Ctrl-C).

## RPC reference

See the [core RPC reference](../../doc/frontend-decoupling/protocol.md) for the
method and parameter contract exercised by `just test-rpc`.

## Negative cases

Setting `"rejects": true` in `case.json` expects a non-zero exit and compares
stderr against `expected.error` (`error: invalid settings in file` from
`InvalidSettingsX::what()`). Negative cases ensure invalid inputs — such as a
dangling `trackOrder` entry — are rejected rather than silently dropped. Because
they compare stderr, `run.rb` filters `profiling:` noise lines.

## Adding a case

1. Create the case directory and `case.json`.
2. For seam A, save an `input.mtxcfg` from the GUI or generate one with
   `mkvtoolnix-core build`, replacing absolute paths with `${CASE_DIR}` /
   `${TMP}`. For seam B, list `inputs` in `case.json` and place canned
   `mkvmerge -J` JSON under `identify/`. When editing an existing `.mtxcfg` by
   hand, keep `input.trackOrder` aligned with the case’s own `objectID`s
   (attachments live in `attachedFiles` and are omitted from `trackOrder`),
   set `numberOfEntries` on every group, and keep `type` within
   `mtx::file_type_e` (`17` = Matroska, `27` = SRT).
3. Run `just corpus-create` (or `./tests/corpus/run.rb --create`).
4. Review the generated golden to confirm the tested option or field actually
   changed compared to `default.ini`.
5. Temporarily break the tested guard or behavior and verify the case fails
   (`./tests/corpus/run.rb --only <substring>`).

## Differential and interoperability checks

- `just test-diff` (`rake tests:differential`) compares `mkvtoolnix-core`
  against real Qt item models on configuration edits and drop legality
  (excluding automatic destination fields computed by `Merge::Tab` above the
  models). Use inputs where sorting order differs from input order and
  selections are reversed or already have appended children.
- `just test-interop` (`rake tests:interop`) requires an offscreen-capable Qt
  GUI build; the core queues a job, the GUI runs it, and the core checks the
  saved status. If a launch exits without running, check for an already-running
  GUI instance intercepting single-instance handoff.

## Seams

| Cases | Input and comparison |
|---|---|
| A. Options | Project and profile to `expected.argv` |
| A′. Project round trip | Project to `expected.mtxcfg`, including legacy project fixtures |
| B. Defaults | Canned identification and profile to `expected.mtxcfg` |
| C. Structure | Tree operations to `expected.mtxcfg` |
| D. Jobs | Scripted mux progress or failure to expected log and exit status |

## The RPC seam

`just test-rpc` (`rake tests:rpc`) checks the driver, protocol documentation
parity, malformed requests, notifications, and error atomicity, reporting
optional tool skips explicitly. See the
[core RPC reference](../../doc/frontend-decoupling/protocol.md).
