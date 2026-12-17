# Core RPC reference

The Ruby RPC tests (`tests/corpus/rpc.rb`) and Rust client tests
(`tui-rust/tests/documented_protocol.rs`) check the method and parameter names
in these tables against both sides of the wire. For design rationale, see the
[frontend decoupling notes](README.md).

## Framing

LSP-style framing (`Content-Length: <bytes>\r\n\r\n<body>`) with JSON-RPC 2.0.
**Stdout is the protocol stream** — library diagnostics go to stderr via the
`g_mm_stdio` redirect in `main.cpp`.

Objects carry stable string IDs minted by the core (such as `"f3"` and
`"t17"`), distinct from the serialized pointer values in `.mtxcfg` files. An ID
survives field and order edits for the length of a session, and is replaced
when objects are rebuilt (`merge.open`, `merge.new`, or removing and re-adding a
file; see `session.h`).

Parameters are decoded before execution. Malformed values, missing required
fields, and conflicting alternatives return `-32602` without modifying state.
Optional parameters fall back to defaults when omitted; unknown parameter names
are ignored for forward compatibility.

## Handshake

| method | answers |
|---|---|
| `core.hello {checkMkvmerge?}` | `{protocol, version, capabilities}`. With `checkMkvmerge` enabled, fails if the resolved `mkvmerge` cannot report the core’s version. |
| `core.shutdown` | ends the session |

Capabilities are strings, and additive features are announced rather than implied
by the protocol number, so a partial implementation can say what it supports:
`merge`, `identify`, `structure`, `options`, `jobs`, `notifications`,
`trackEditing`, `undo`, `languages`, `encodedTrack`, `trackEditBatch`,
`moveOutcome`, `moveCheckpoint`, `coverArt`, `addFilesAttachments`, `extractSubtitle`, `extract`.

## Identification

| method | answers |
|---|---|
| `identify.file {path}` | one file’s tracks, without adding it to the configuration |

The fork’s [mkvmerge identification schema v21](../json-schema/mkvmerge-identification-output-schema-v21.json)
adds optional name/value `entries` arrays on global and track tag groups.
(This schema version belongs to `mkvmerge -J`; the RPC protocol has its own
version.) Tag values survive cache hits and project reloads. For older MP4,
FLAC, or OGM projects that saved only a count, the core tries to recover the
values from the source file while keeping the saved row’s selection and
settings.

## The configuration

| method | answers |
|---|---|
| `merge.new {paths?}` | discards it and starts over, optionally from these files (returns state plus optional `notices` when importing external chapter XML) |
| `merge.open {path}` | loads a `.mtxcfg` after checking its structure |
| `merge.save {path, persistMetadata?}` | atomically writes one, or answers an error without replacing the previous file. Refuses paths that point to an open source file and is refused while a mux or extraction is running |
| `merge.state` | the whole state, display-shaped |
| `merge.buildOptions` | the mkvmerge command line it would run |
| `merge.validate` | wraps `findErrorInStructure`, never `verifyStructure` |
| `merge.run {overwrite?, allowIncomplete?}` | validates inputs and standalone `chapters`, starts a mux, and returns `{started, state}` |
| `merge.abort` | asks the running mux to stop and returns `{stopping, state}` |
| `merge.extract {track, path, overwrite?}` | extracts a text subtitle, embedded attachment, or embedded chapters XML to disk and returns `{started, state}` |
| `merge.extractSubtitle {track, path, overwrite?}` | extracts a text subtitle track to disk and returns `{started, state}` |
| `merge.abortExtract` | asks the running extraction to stop and returns `{stopping, state}` |

With `persistMetadata: true`, saving copies edited chapter and tag files used
by metadata rows — plus scratch-edited standalone chapters installed through
`merge.replaceMetadata` — into a directory beside the project and writes those
paths into the `.mtxcfg` file so saved projects do not rely on a temporary
directory. Untouched external chapter XMLs imported via `merge.addFiles` or
`merge.new` stay referenced by their original disk path.
Reused managed assets already living in a metadata directory beside the target
are verified readable before overwriting the target, and previously published
project metadata directories are retained on ordinary saves so overwriting one
`.mtxcfg` never invalidates another open project session (whereas `jobs.remove`
still prunes queue-owned metadata directories once no remaining job references
them). Keep that metadata directory beside the project file when reopening it.
Other metadata paths remain external references.

Muxes, extractions, and size scans run off the dispatch thread (reporting
`muxing`, `extracting`, or `measuring` in state) so other requests remain responsive.
On Unix, aborting interrupts `mkvmerge`/`mkvextract` and kills it if it does not exit;
on Windows, the core terminates the child process. Muxing and extraction
are mutually exclusive within a session.

`merge.extract` extracts a text subtitle stream (the same tracks accepted by
`merge.extractSubtitle`), an embedded container attachment (`type: "attachment"`
with `file`), or embedded container chapters (`type: "chapters"` with `file`).
Embedded attachments write raw container bytes with user-writable permissions
and without preview MIME filtering (bridging non-Matroska containers and
Vorbis-comment pictures via `mkvmerge`). Embedded chapters always extract from
the source container (ignoring any active `merge.replaceMetadata` override)
and write Matroska XML via `mkvextract chapters`: Matroska sources preserve
the full chapter tree and metadata, while non-Matroska inputs are bridged via
`mkvmerge` (preserving what `mkvmerge` imports, e.g. start times and titles
for MP4 without explicit end times). Standalone external chapters
(`"chapters"`), external attachments, and generated cover thumbnails
(`small-cover-*`) are refused with `-32602`.

`merge.extractSubtitle` extracts a non-appended text subtitle stream (`SubRip/SRT`,
`Timed Text`, `SubStationAlpha`, `WebVTT`, `UniversalSubtitleFormat`; excluding standalone
subtitle files and bitmap subtitles). Extractable subtitle tracks carry `extractableExtension`
(`"srt"`, `"ass"`, `"ssa"`, `"vtt"`, `"usf"`) in `merge.state` (omitted for non-extractable,
appended, bitmap, or standalone subtitle tracks), derived by the same check
`merge.extractSubtitle` enforces. Single Matroska inputs invoke `mkvextract`
directly; non-Matroska, multi-part, and playlist inputs remux the stream into a
scratch Matroska file via `mkvmerge` and extract it from there. Both extraction
methods stage output beside `path`, refuse to overwrite existing files unless
`overwrite: true`, never overwrite open source files, and refuse `short`/`sparse`
sources (and additional parts).

The core stages mux output beside the destination and refuses to replace an
existing output unless `overwrite: true` is passed. Source files remain
protected even with `overwrite: true`. State reports `destinationExists` and,
when present, `existingDestination` (which may name an existing split file).
Mux diagnostics arrive via protocol notifications; `--redirect-output` and `-r`
in additional options are rejected.

When starting a mux, the core checks input extents. If a source is `missing`,
`merge.run` fails before launching `mkvmerge`. If a source is `short` or
`sparse`, `merge.run` fails with `IncompleteInput` (`-32005`) unless
`allowIncomplete: true` is set. An approved recovery reports the incomplete
inputs as warnings; if output is published, `merge.finished` reports
`status: "warnings"` and `recoveredIncompleteInput: true`, even when
`mkvmerge` exits with code 0. Staged output is discarded if an incomplete
input changes during the run. The CLI equivalent is `run --allow-incomplete`.

Files report `completeness` as `"complete"`, `"missing"`, `"short"`, `"sparse"`,
or `"unknown"`, along with optional `multiPart` and `playlist` booleans when
a source spans linked parts or a playlist. Files also carry both display
`container` (localized) and stable untranslated `containerId` (also returned
by `identify.file`) so frontends never branch on translated container names.
Files and tracks report both `appended` (whether they are appended) and
`appendedTo` (the parent ID, since removing a parent file removes everything
appended to it).

`tracks` holds every selectable row — streams, chapters, global tags, track
tags, and attachments — distinguished by `type`. Frontends should tolerate
unknown `type` values so they stay compatible with newer cores.

Attachments carry `bytes` (size, omitted when a separately added attachment
file is missing on disk), whereas chapters and tags carry `entries`
(count). Attachment bytes are included in projected output size when `copy` is
enabled (`--attachments`). Attachments appear after streams because they have
no position in mux track order.

Embedded and separately added attachments report `name` (output filename) and
`originalName` (restored when cleared). Passing `name` to `merge.setTrack` or
`merge.editTracks` renames either kind, including attachments from appended
sources; an empty string restores `originalName`, and `applied` returns the
effective name. Renames are undoable and persisted in the project, preserving
embedded bytes and UIDs.

When an edited chapters or tags file supersedes an embedded row, that row
reports `overridden: true`, `replacement`, and the edited file’s `entries`
count; tags rows also report `metadataValues` (or `metadataUnread` if the
replacement cannot be read). Embedded global and track tags carry
`metadataValues` when the container provides tag entries; embedded Matroska
global tags are read once per source file. `copy` stays `true` while an edit is
active even though the core suppresses the embedded content underneath. Closing
the last row owning a shared chapters or global-tags edit clears that edit from
the configuration; paths set directly through `merge.set` remain independent of
source rows. When `global.chapters` is set without an active embedded owner,
`tracks` emits a standalone row (`id: "chapters"`, `type: "chapters"`,
`copy: true`, `path`, `name`, `entries` omitted beside `metadataUnread` when
missing or invalid, and no `file`). Closing one source file keeps standalone
chapters; closing the last source clears `chapters` alongside `attachments`
(undoable).

Structural edits return `merge.state` (either directly or as `state`).
Frontends should replace their local snapshot from it rather than patching
fields locally, because edits can cascade to parent/child selection, title,
and destination.

### Files and tracks

| method | answers |
|---|---|
| `merge.addFiles {paths, select?, attachments?}` | identifies and adds (`select` defaults to `true`), validating optional `attachments` and external chapter XML upfront in one undo step; returns state plus optional `notices` |
| `merge.verifyTrack {track}` | verifies a regular Matroska track still matches its saved container binding (`track_id`, type, codec, UID) on disk; returns `{ok}` |
| `merge.installEncodedTrack {track, path}` | validates a replacement file that is new to the project, installs it for a standalone audio track (refusing `short`/`sparse` sources), and returns `{track, state}` with the replacement’s ID |
| `merge.appendFiles {paths?, files?, target, continues?}` | appends rather than muxing beside |
| `merge.unappendFiles {files}` | an appended file becomes one of its own |
| `merge.chaptersOf {file}` | the chapters inside a source file, flattened |
| `merge.viewAttachment {track, into}` | writes one attachment out; `{path, kind, bytes}` |
| `merge.addAttachments {paths}` | attaches the paths as files in one undoable edit and returns the state |
| `merge.removeAttachments {attachments, continues?}` | removes added file attachments in one undoable edit and returns the state |
| `merge.coverArt` | `{images, slots}` for the current Matroska project |
| `merge.previewCoverArt {choices}` | `{names, renames}` for the draft, without changing the project |
| `merge.applyCoverArt {choices, preview}` | applies the reviewed draft as one undoable edit and returns the state |
| `merge.editTags {track, into}` | writes one tags row out as XML, to be edited and handed back; `{path}` |
| `merge.removeFiles {files, continues?}` | |
| `merge.moveFiles {files, direction, continues?, afterMove?}` | one position per call, with `moved` and an optional `moveCheckpoint` beside the state fields |
| `merge.moveTracks {tracks, direction, continues?, afterMove?}` | one position per call, with `moved` and an optional `moveCheckpoint` beside the state fields |
| `merge.canDrop {tracks, target?}` | a query, so a frontend can refuse before trying |

Cover slots are ordered poster, small poster, landscape, small landscape. The
catalog provides `{id, name, path?}` for each selectable image (`path` is
present for disk-backed attachments, as on `state.tracks`). Each choice is
`null`, `{image: id}`, `{path: path}`, or `{generate: true}` (for a small slot
with a corresponding full-size image). Preview returns target names and
`{from, to}` renames for displaced covers; Apply recomputes the preview before
mutating state. Embedded attachments are renamed in the mux so their bytes and
UIDs stay intact. Generated thumbnails follow their parent’s `copy` state, are
saved with the project, appear in `state.tracks` with
`properties.generatedCover`, and derive their names from the parent’s output
name.

For multi-step drag gestures, pass the `moveCheckpoint` returned by a
successful move as `afterMove` on the next step to group the drag into one Undo
entry. If another edit, Undo, or Redo occurs between steps, the next move
starts a new Undo entry; blocked moves do not touch history. `continues` is
retained for legacy clients when `afterMove` is omitted (the first call’s label
wins).

Adding and removing files are undoable: removed files are held in the Undo
record with their original IDs, flags, and measured sizes, though they are not
reachable by ID while closed.

Open files can also switch between top-level and appended via
`merge.unappendFiles` and `merge.appendFiles {files}` in one undoable step,
keeping their IDs, properties, and measured sizes. `merge.appendFiles` accepts
either `paths` or `files`, not both. It refuses un-appending a top-level file
or appending a file that already has children (only one append level exists).
Appending copies `copy` from the matched target track (and excludes surplus
tracks appended to the last target); un-appending preserves selections.

`merge.chaptersOf` returns chapters in timestamp order — including nested,
hidden, and disabled entries — with `at` (`00:00:00.000` simple format),
`name`, `edition`, and optional `nestedUnder`, `hidden`, `disabled`, and
`alsoCalled`. Strip editor notes and pass only `CHAPTERxx=` and
`CHAPTERxxNAME=` lines to `merge.replaceMetadata`.

When `select` is `true`, `merge.addFiles` and `merge.new` inspect `.xml` inputs
upfront: `USFSubtitles` remains an ordinary subtitle source, one Matroska
`<Chapters>` XML (requiring an `<?xml ...?>` declaration and at least one atom)
sets `global.chapters`, `<Tags>` or segment `<Info>` XMLs are refused with `-32602`,
and two or more chapter XMLs, invalid chapters, chapters-only on an empty
project, or a competing `--chapters` token in `additional-options` abort
atomically without changing state or Undo history. `select: false` uses the
plain media identification path. The `addFilesAttachments` capability announces
that `merge.addFiles` accepts optional `attachments` (for mixed media + attachment
opens in one Undo step; older cores with `coverArt` alone accept attachments only via
`merge.addAttachments`).

Importing chapters deselects selected embedded chapters. `merge.addFiles`
groups both changes into one Undo step. `merge.new` establishes the initial
state with no Undo history. Adding media to active standalone chapters keeps
the new embedded chapters selected and returns a notice. Reopening the exact
same active chapters file alone returns a notice without adding an Undo entry.

When [effective WebM mode](#properties) would drop an authored field in a
standalone chapter XML, `state.global.webmChapterWarning` names the first such
field. The string is absent otherwise. The core checks the original XML because
conversion generates edition IDs and language tags even for simple chapters.
Import also includes the warning in `notices`. The core checks again at mux
time, including queued jobs. A successful mux with this warning reports
`status: "warnings"` even when mkvmerge exits with code 0.

`merge.viewAttachment` writes a read-only preview into `into`, choosing a safe
filename and deriving type/extension from the file bytes rather than untrusted
source metadata (supports fonts, common raster images, PDF, and plain text; see
[the preview implementation](../../src/mkvtoolnix-core/attachments.cpp)). Keep
the preview file alive until the external viewer finishes reading it.

`merge.editTags` writes editable Matroska XML into `into` (global tags without
track targets, or tags targeting that track), stripping track UID targets and
generated statistics that muxing regenerates while preserving other targets and
authored tags. Different rows exported into the same `into` directory within a
session receive distinct paths. Passing the edited XML back to
`merge.replaceMetadata` installs the replacement and suppresses the embedded
metadata in one Undo step while keeping the row selected. Shared tags target
every listed track (UID `0` applies to all source segments); during muxing,
selected tracks receive copies targeting their output UIDs (see the
[Matroska specification](https://www.rfc-editor.org/rfc/rfc9559.html#section-5.1.8.1.1.3)).

`tracks[].properties` preserves the naming and semantics of container
identification metadata while the RPC owns its lossless wire representation. As
an exception, `properties.uid` (`TrackUID` on regular streams and `FileUID` on
embedded attachments) is always serialized as an exact decimal string (even for
small values) and omitted when absent or `0`, following
[I-JSON (RFC 7493 §2.2)](https://www.rfc-editor.org/rfc/rfc7493.html#section-2.2)
so unsigned 64-bit UIDs cannot be rounded by Qt 6's `QJsonValue::fromVariant`
(above `INT64_MAX`) or IEEE-754 JSON readers (above 2⁵³). `mkvmerge -J` and
`.mtxcfg` project files keep their existing representations unchanged.

### Properties

| method | answers |
|---|---|
| `merge.replaceMetadata {track, path}` | atomically replaces that chapters/tags row (or edits/removes standalone `track: "chapters"` when `path` is empty); returns state |
| `merge.setCopy {track?, tracks?, copy, continues?}` | `{applied, state}` with final effective values in request order, or one value for a single row |
| `merge.setTrack {tracks, props, continues?}` | `{applied, skipped, state}` |
| `merge.editTracks {edits}` | applies a document of track edits as one undo step and returns `{applied, skipped, state}` |
| `merge.set {key, value, continues?}` | one global, with `{key, value, state}` containing the stored value |
| `merge.trackSchema` | the 16 track properties, their kinds and what they apply to |
| `merge.globalSchema` | the globals, their kinds, and their current values |

`merge.replaceMetadata` also accepts `track: "chapters"` when standalone
external chapters are active, validating the edited file and marking it managed
for `persistMetadata: true` saves and queued jobs, or clearing `global.chapters`
when `path` is `""`. While standalone external chapters occupy `global.chapters`,
`merge.replaceMetadata` (non-empty) on embedded chapters rows and
`merge.setCopy`/`merge.editTracks` reactivating `copy` on parked edited embedded
chapters are refused (`-32602`), and `merge.setCopy`/`merge.editTracks` cannot
toggle or batch-edit `"chapters"` directly.

`merge.set` accepts JSON strings for `string`, `path`, `enum`, and `language`
properties; booleans or `"yes"`/`"no"`/`"true"`/`"false"` for booleans; and
whole numbers `0`–`2,147,483,647` (JSON number or decimal string) for unsigned
properties. Invalid values return `-32602` without altering project state or
Undo history.

Property `kind` is `string`, `bool`, `enum`, `language`, `unsigned`, or `path`
(`path` denotes an existing file reference — track `tags`, global `globalTags`,
and `chapters` — rather than free text). `string` properties with custom syntax
(`delay`, `stretchBy`, `defaultDuration`) include a user-facing `hint` derived
from `doc/man/mkvmerge.xml`; `hint` is omitted when no syntax guidance applies.

`setCopy` can update the derived destination extension (`.mkv` with video,
`.mka` without video, `.mks` for subtitles only, `.mk3d` for stereoscopy,
`.webm` in WebM mode) unless the destination was set explicitly with
`merge.set`, and adding, reordering (`merge.moveFiles`), or removing files
keeps the automatic destination anchored on the top file in `files` under the
same guard. While `mkvmerge` writes Matroska regardless of `.mkv`/`.mka`/`.mks`
labeling, naming the destination `.webm`/`.webma`/`.webmv` automatically enables
WebM compliance mode (`mkvmerge.cpp:2307`) and rejects codecs disallowed in
WebM; passing `-w` or `--webm` in `additional-options` has the same effect.
`state.global.effectiveWebm` reports this derived mode (keeping
`state.global.webm` for the explicit `webm` flag) and governs attachment and
cover-art admission (`merge.addAttachments`, `merge.coverArt`,
`merge.previewCoverArt`, `merge.applyCoverArt`, enabling attachments via
`merge.setCopy`/`merge.editTracks`, and `merge.validate`/`merge.run`
readiness). Likewise, `state.global.discardsFootage` reports whether mux settings
can discard part of the selected inputs (`split-mode` of `parts` or
`parts-frames`, `stop-after-video-ends`, or global/track `additional-options`
passing `--stop-after-video-ends` or raw `--split`).

`setCopy` accepts either `track` or `tracks` (not both), allowing batch
operations such as toggling all tag rows as a single Undo step. `setTrack`
applies one property map across multiple tracks; `editTracks` applies
per-track `{kind: "property", track, key, value}` and
`{kind: "copy", track, copy}` entries (at most once per track/property) in one
Undo step. Unknown
tracks or invalid values reject the whole batch before changing state, while
inapplicable properties are reported in `skipped` (`appended`, `type-mismatch`,
`nothing-applicable`).

`merge.state` reports all 16 writable track properties on every track (including
empty and false values, with `compression` as schema strings rather than
numbers). Responses follow three guarantees:
- **Effective values:** replies report what was actually applied (for instance,
  `setCopy` on an excluded parent’s child returns `false`; `ger` normalizes to
  `de`).
- **Explicit skips:** inapplicable updates are returned in `skipped` with a
  reason rather than silently dropped.
- **Atomic validation:** an invalid key or value rejects the entire call before
  mutating state.

### Undo

| method | answers |
|---|---|
| `merge.undo` | the state, plus `moved` |
| `merge.redo` | the same |

`merge.state` reports `undo` and `redo` as `{can, label}`; no-op edits are not
pushed onto the stack. History covers track/file order, all `setTrack`
properties, open/appended files, attachments, metadata overrides, and all
`merge.globalSchema` globals. `merge.open` and `merge.new` clear the Undo stack.

`merge.new {paths}` clears the stack and adds the initial files as a baseline,
whereas `merge.addFiles` pushes an undoable edit onto history.

### Measuring

| method | answers |
|---|---|
| `merge.measure` | `started` — which files a scan began on |

Measurement runs off the dispatch thread. The core skips files with active or
cached measurements, files with statistics tags, and `short`/`sparse` inputs.
`started` returns newly scheduled file IDs, and `state.measuring` lists queued
and active scans.

Closing a file abandons its pending scan; its completion notification may
report `error: "the file was closed"` and its ID can briefly remain in
`measuring` until cleanup finishes. If Undo restores the file and
`merge.measure` schedules a new worker, the superseded worker leaves state and
notifications to the replacement. Match scan results by file ID. See
[measurement trade-offs](decisions.md#measuring-per-track-sizes).

## Preferences

| method | answers |
|---|---|
| `prefs.languages {query?, limit?}` | `languages` — `[{tag, name, common}]` |
| `prefs.fileTypes` | `types` — `[{title, extensions}]`, what this build can read |

`prefs.languages` searches the 8,783 languages (returning the shortlist on an
empty query), round-tripped through `language_c` so offered tags match stored
tags. `prefs.fileTypes` exposes `mkvmerge`’s supported media extensions for the
current build as bare lowercase extensions (`mkv`, not `*.mkv`), excluding
`.mtxcfg` and attachment image formats.

## Jobs

| method | answers |
|---|---|
| `jobs.list` | `jobs` — each as `{uuid, status, description, progress, exitCode, warnings, errors}` |
| `jobs.add {description?, startNow?}` | the queued job, described as above |
| `jobs.remove {uuid}` | `removed` — the uuid it took off the queue |
| `jobs.runPending` | runs them, streaming `jobs.progress` and `jobs.line` |

`jobs.add` snapshots the open configuration and copies edited metadata beside
the queue file (`startNow` defaults to `false`).

Queue files use MKVToolNix GUI’s on-disk format (`differential.rb` checks that
`Jobs::Job::loadJob` loads them). Each core mutation holds the GUI’s queue
writer lock, preserves unrelated job files and GUI ordering, and updates job
files atomically (preserving the last valid state if a checkpoint fails).
`jobs.list` can read the queue while a run is active; stale running checkpoints
with no active writer are reported as aborted and updated on the next writable
mutation. Duplicate copies without a canonical file prefer a non-pending state;
damaged canonical job files are left on disk and skipped with their aliases.

`jobs.runPending` runs synchronously and refuses to start while a foreground mux
is active in the session. Both frontends stage queued outputs and require prior
per-file overwrite approval (older path-only records require fresh approval;
`jobs.add` starts with no overwrite approval). If a job’s temporary options file
cannot be created, it is marked failed and remaining jobs continue. Queued jobs
with incomplete inputs fail at execution time; recovery requires an explicit
foreground run.

## Notifications

Notifications have no ID and expect no reply.

| notification | when |
|---|---|
| `merge.progress` | during a mux |
| `merge.line` | a mux diagnostic, with `text` and `kind` (`info`, `warning`, or `error`) |
| `merge.measured` | a scan finished |
| `merge.finished` | a mux finished, with `status` and either `exitCode`, `warnings`, and `errors`, or an `error` string if running the mux threw an exception |
| `merge.extractProgress` | during extraction |
| `merge.extractLine` | an extraction diagnostic, with `text` and `kind` (`info`, `warning`, or `error`) |
| `merge.extractFinished` | extraction finished, with `status`, `path`, and either `exitCode`, `warnings`, and `errors`, or an `error` string |
| `jobs.progress` | |
| `jobs.line` | |

Frontends must not depend solely on notifications to clear in-progress UI:
treat `merge.measured` as a refresh trigger and read `state.measuring` as the
source of truth.

## Errors

Standard JSON-RPC codes, plus:

| code | meaning |
|---|---|
| `-32001` | `UnknownObject` — an ID naming no live object |
| `-32002` | `IdentifyFailed` |
| `-32004` | `QueueUnavailable` — the queue could not be locked for writing |
| `-32005` | `IncompleteInput` — starting the mux requires approval to recover incomplete input |

Closed or removed IDs return `UnknownObject` (`-32001`); no stale pointers are
retained.
