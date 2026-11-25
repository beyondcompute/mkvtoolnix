# Why the frontend is split

MKVToolNix keeps its Qt GUI and its existing muxer. The C++ core lets the TUI
and future frontends reuse the same merge rules without depending on a Qt
window. The headless core handles configuration, identification, Undo, and
jobs. The TUI presents the state the core returns.

## Where to look

| Question | Document |
|---|---|
| How do I use the TUI? | [TUI guide](../../tui-rust/README.md) |
| What should a second frontend reuse? | [Frontend architecture](../../tui-rust/ARCHITECTURE.md) |
| What can a client rely on? | [Core RPC](protocol.md) and [encoder RPC](encode-protocol.md) |
| Why do muxing, measurement, and encoding work this way? | [Mux output decisions](interrupting-a-mux.md), [measurement evidence](measuring-track-sizes.md), and [encoding decisions](transcoding.md) |
| What does a test result establish? | [Testing strategy](testing.md) and [scan lifecycle model](../../tests/model-checking/README.md) |
| Which lessons apply to future work? | [Learnings](learnings.md) and [implementation sequence](plan.md) |

## Ownership and shared policy

Reuse upstream components that already work outside a window, especially the
merge defaults, option builder, and project serialization. Keep mkvmerge as
a subprocess. The Qt GUI already uses that interface, and a subprocess
isolates the muxer's process-wide state and process exits.

The core can link Qt libraries and run with `QCoreApplication`. The useful
boundary is between application rules and a live window. The original link
experiment also showed why a grep for GUI classes was insufficient. Settings
could reach GUI objects through helpers. Test the actual executable before
committing to a larger refactor.

Upstream owns the Qt item models. The core mirrors the tree rules that are
embedded in those models and checks them against the real models in the
differential suite. Extracting those operations into shared code would
create more merge conflicts while still requiring us to port upstream
behavior changes.

Share rules when two entry points must enforce the same invariant. The Qt
GUI can execute a job created by the core, so both use the same staging
and publication checks. A difference there can overwrite a file. Keep
frontend choices, such as how a warning is presented or which row has focus,
on the frontend side. [Mux decisions](interrupting-a-mux.md#overwriting)

## Evidence for the boundary

The original investigation numbered its findings. The cases that still
explain the core's shape are:

| Finding | Result |
|---|---|
| 6 and 15 | Qt item models own insertion, sequence reconstruction, and reorder rules. Sharing the option builder gives parity once a configuration exists. Getting the same configuration from the same inputs needs its own test. |
| 7 and 16 | A widget can own a rule that its item model knows nothing about. The real GUI comparison below exposed automatic naming outside the model. |
| 17 | Drop legality is a tree rule. A frontend needs to query it before moving a track, independent of how the user signals the move. |
| 20 | A real Qt process ran a job written by the core. That handoff is stronger evidence than proving each runner can read its own job files. |
| 21 | Building the TUI exposed gaps in state and applied outcomes. Identical mux arguments alone cannot tell a client what to display after an edit. |

### The real GUI comparison

In v98.0.6, adding `Show.eng.wav` and `Show.ger.srt` in both orders produced the
same type-sorted rows but a different first input for automatic naming.
The model sorted the rows and the Qt tab retained the original input order
for naming. The core initially missed that second step. After it reproduced
the naming decision, the saved configurations matched in both orders.
Use mixed track types and input orders when testing a rule that may be
hidden by sorting. [GUI evidence](../../tests/corpus/gui-check-evidence/README.md)

## Further extraction

Start where an engine already exists independently of a window. The info
reader is shared by the CLI and Qt, which made it a practical basis for
measurement. The chapter editor stores edits in Qt models and the header
editor stores them in widgets. A standalone editor would first need an
independent edit model. The current TUI chapter and tag workflow uses the
existing metadata formats.

The original source inventory, rejected designs, and experimental details
are available in Git at
`git show d933a1f3e:doc/frontend-decoupling/README.md`.

## Identification schema versioning

`ID_JSON_FORMAT_VERSION` in [id_result.h](../../src/merge/id_result.h) remains
at upstream `21`. Fork additions to `mkvmerge -J` such as `simple_tags` on
tags entries are purely additive JSON properties: bumping the upstream version
number to `22` would collide with a future upstream v22 schema. To invalidate
stale pre-fork identification caches without bumping the upstream version
number, `FileIdentifier::cacheProperties()` records
`identificationFormatVersion` in the cache metadata so entries created before
that key existed miss automatically.
