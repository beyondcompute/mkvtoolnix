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
```

Against another implementation:

```sh
MTXCORE_BIN=../mtx-tui/target/debug/mtxcore ./tests/corpus/run.rb
```

Useful flags: `--only PATTERN`, `--verbose`, `--create` (record missing
goldens), `--update` (overwrite existing ones — always review the diff).

## The contract

An implementation under test must accept:

```
<bin> argv <file.mtxcfg>
```

and print, to stdout, one mkvmerge option per line, in order, with no
shell quoting applied. Diagnostics go to stderr and are ignored. A non-zero
exit status fails the case.

## Layout

```
tests/corpus/
  profiles/default.ini            preferences; an input, version-pinned
  cases/<seam>/<nnnn-name>/
    case.json                     {"seam", "profile", "description"}
    input.mtxcfg                  the fixture
    expected.argv                 the golden
    *.srt                         referenced media, if any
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

**Not yet needed, but required as soon as a seam compares `.mtxcfg` content
rather than argv:** `objectID` and `trackOrder` hold raw pointer values cast to
`qulonglong` (`merge/mux_config.cpp:519-521`) and therefore differ between runs
of the same binary on the same input. They must be tokenised before comparison.

## Hermeticity

Each case runs with `MKVTOOLNIX_GUI_CONFIG_FILE` pointed at its profile,
`HOME` pointed at a per-case temporary directory, and `MTXCORE_TEST_MODE=1`,
which makes the core call `QStandardPaths::setTestModeEnabled(true)`.

That last one matters: `MKVTOOLNIX_GUI_STATE_DIR` relocates the configuration
file but **not** the identification cache, which
`Settings::cacheDirLocation()` takes from `QStandardPaths::CacheLocation`.
Without test mode, a run writes into the developer's real cache directory and
cases can contaminate each other.

## Adding a case

1. Create the directory and a `case.json`.
2. Produce an `input.mtxcfg` — either save one from the GUI, or build one with
   `mkvtoolnix-core build`, then replace absolute paths with `${CASE_DIR}` /
   `${TMP}`.
3. `./tests/corpus/run.rb --create`.
4. **Read the generated golden.** A recorded golden is only as good as the
   review it got; an unreviewed one just enshrines whatever happened. The
   corpus caught an invalid `splitMode` in its own first fixture batch this
   way — the value was out of range and the command line silently contained
   the marker string `PROGRAM EROR` instead of failing.

## Status

Seam A (`.mtxcfg` + preferences → mkvmerge argv) only, 8 cases. Still to come:

- **Seam A′** — `load → save → load → save` stability, and loading `.mtxcfg`
  files written by older versions (exercises `fixOlderVersions`).
- **Seam B** — canned `mkvmerge --identification-format json` output plus
  preferences → post-`setDefaults()` state. This is the one that pins the
  defaults engine (`merge/track.cpp:147-342`), the highest-value logic in the
  GUI. It needs no media files, so it can be harvested cheaply and in bulk.
- **Seam C** — structure operations. Cannot be characterised, because no
  headless implementation exists yet; validate differentially against Seam A.
- **Seam D** — job lifecycle, driven by a scripted fake mkvmerge.
