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
| How does the audio re-encoding sidecar work? | [mtx-encode](../../encode-rust/README.md) |
| Why do muxing, measurement, and encoding work this way? | [Design decisions](decisions.md) |
| What does each test suite establish? | [Testing strategy](testing.md) |
| Which engineering lessons apply to future work? | [Learnings](learnings.md) |
| What could go upstream? | [Potential upstream fixes](upstream-fixes.md) |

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
those models (insertion, sequence reconstruction, reorder, and drop legality)
and checks parity against the real models in `tests/corpus/differential.rb`.
Extracting those operations into shared code would create merge conflicts on
upstream updates while still requiring manual porting of behavior changes.
Widgets can also enforce rules outside the models — such as `Merge::Tab`
tracking the original first input for automatic naming even after sorting —
which are captured against real GUI runs; see
[GUI evidence](../../tests/corpus/gui-check-evidence/README.md) and
[establishing a known-good reference](learnings.md#3-establish-a-known-good-reference-early).

Share rules when two entry points must enforce the same invariant. Because the
Qt GUI can run jobs queued by the core, both share output staging, overwrite
checks, and Matroska track-binding verification. Keep frontend presentation
choices — such as how warnings are shown or which row has focus — on the
frontend side. See [overwriting decisions](decisions.md#overwriting).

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
