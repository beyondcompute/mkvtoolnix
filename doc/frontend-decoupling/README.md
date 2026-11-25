# Why the frontend is split

MKVToolNix keeps its Qt GUI and its existing muxer. The headless C++ core
(`mkvtoolnix-core`) lets the TUI and future frontends reuse the same merge
behavior — configuration, identification, defaults, Undo, and job management —
without depending on a Qt window. The TUI displays the state returned by the
core and sends edits back over JSON-RPC.

## Where to look

| Question | Document |
|---|---|
| How do I use the TUI? | [TUI guide](../../tui-rust/README.md) |
| What are the UI design rules and frontend boundaries? | [TUI architecture and design](../../tui-rust/ARCHITECTURE.md) |
| What can a client rely on? | [Core RPC](protocol.md) and [encoder RPC](encode-protocol.md) |
| Why do muxing, measurement, and encoding work this way? | [Design decisions](decisions.md) |
| What does each test suite establish? | [Testing strategy](testing.md) and [scan lifecycle model](../../tests/model-checking/README.md) |
| Which engineering lessons apply to future work? | [Learnings](learnings.md) |

## Ownership and shared policy

Reuse upstream components that already work outside a window, especially the
merge defaults, option builder, and project serialization. Keep `mkvmerge` as a
subprocess: the Qt GUI already uses that interface, and a subprocess isolates
the muxer’s process-wide state and process exits.

The core can link Qt libraries and run with `QCoreApplication`; the useful
boundary is between application rules and a live window. Because settings
helpers can reach GUI objects indirectly, verify the actual headless link
closure rather than relying on grep alone.

Upstream owns the Qt item models. The core mirrors the tree rules embedded in
those models and checks parity against the real models in the differential
suite. Extracting those operations into shared code would create merge
conflicts on upstream updates while still requiring manual porting of behavior
changes.

Share rules when two entry points must enforce the same invariant. Because the
Qt GUI can run jobs queued by the core, both share output staging and overwrite
checks. Keep frontend presentation choices — such as how warnings are shown or
which row has focus — on the frontend side. See
[overwriting decisions](decisions.md#overwriting).

## Evidence for the boundary

The original investigation numbered its findings. The cases that explain the
core’s shape are:

| Finding | Result |
|---|---|
| 6 and 15 | Qt item models own insertion, sequence reconstruction, and reorder rules. Sharing the option builder gives parity once a configuration exists; producing the same configuration from inputs needs its own test. |
| 7 and 16 | A widget can own a rule that its item model does not know about. The real GUI comparison below exposed automatic naming outside the model. |
| 17 | Drop legality is a tree rule. A frontend needs to query it before moving a track, independent of how the user initiates the move. |
| 20 | A real Qt process ran a job written by the core, establishing stronger compatibility than testing each runner only on its own files. |
| 21 | Building the TUI exposed gaps in returned state and applied outcomes: identical mux arguments alone cannot tell a client what to display after an edit. |

### The real GUI comparison

In v98.0.6, adding `Show.eng.wav` and `Show.ger.srt` in both orders produced
the same type-sorted rows, but different first inputs for automatic naming.
The model sorted the rows while `Merge::Tab` retained the original input order
for naming. After the core reproduced that step, saved configurations matched
in both orders. Use mixed track types and input orders when testing rules that
sorting can hide. See [GUI evidence](../../tests/corpus/gui-check-evidence/README.md).

## How the split was built

| Step | Purpose |
|---|---|
| 0. Link and run a minimal core | Prove the headless dependency boundary before refactoring (identify media, generate options, run a real mux). |
| 1. Capture configuration and option behavior | Build a regression corpus around the existing serializer and option builder before changing internals. |
| 2. Exercise identification and defaults | Drive the real add path with `fake-mkvmerge`, avoiding an upstream hook solely to inject identification JSON. |
| 3. Compare tree operations with Qt | Check the headless tree mirror directly against real Qt item models. |
| 4. Verify the job handoff | Test both queue directions with controlled child processes and the real Qt GUI. |
| 5. Move configuration policy behind the boundary | Return decisions to the caller and pass external facts (such as existing destinations) while keeping prompts and selection in the frontend. |
| 6. Build a real client | Exercise state snapshots, Undo, and notifications through the public protocol. |

## Further extraction

Start where an engine already exists independently of a window. The info reader
is shared by the CLI and Qt, which made it practical for background size
measurement. By contrast, the chapter editor stores edits in Qt models and the
header editor stores them in widgets, so standalone editors would first need
independent edit models. The TUI’s chapter and tag workflows reuse existing
metadata formats instead.

## Identification schema versioning

Upstream `release-104.0` defines `ID_JSON_FORMAT_VERSION = 20`. Because the
upstream JSON schemas set `"additionalProperties": false`, the fork consolidates
its additive identification fields (`video_bit_depth` and tag `entries`) into
a single fork schema `21` in [id_result.h](../../src/merge/id_result.h) and
[v21 schema](../json-schema/mkvmerge-identification-output-schema-v21.json)
(rebasing to `upstream + 1` whenever upstream advances past `20`). To
invalidate stale caches from upstream builds or earlier fork v21 revisions even
if version numbers overlap, `FileIdentifier::cacheProperties()` records both
`identificationFormatVersion` and `forkIdentificationSchemaVersion` (`2`) in
the cache metadata so mismatched entries miss automatically.
