# The JSON-RPC surface, as built

`plan.md` sketched this before any of it existed, and the sketch is no longer
what the core answers to: it names `merge.patch`, `prefs.get` and `merge.canMove`
which were never built, and omits fifteen methods that were. This file is the
surface itself.

**Kept honest by a test.** `tests/corpus/rpc.rb` has a scenario that reads this
file and the dispatch table in `src/mkvtoolnix-core/rpc.cpp` and fails if either
names a method the other does not. A reference nobody checks becomes a second
sketch within a month; this one cannot drift without a red test.

## Framing

LSP-style: `Content-Length: <bytes>\r\n\r\n<body>`, JSON-RPC 2.0. **Stdout is the
protocol stream** — anything the libraries would otherwise print goes to stderr,
which is why `g_mm_stdio` is redirected in `main.cpp`.

Objects carry stable string ids minted by the core — `"f3"`, `"t17"`. They name
live objects for the length of a session and are not the pointers `mux_config.cpp`
serialises; those are an on-disk detail and leaking them would be permanent.

An id survives every edit that changes a field or an order, and does not survive
anything that rebuilds the objects — `merge.open`, `merge.new`, or removing and
re-adding a file. See `session.h`.

The core decodes named parameters before executing a request. Malformed values,
missing required fields, and conflicting alternatives return `-32602` before
the handler runs. Optional values use their defaults when omitted. Unknown
parameter names are ignored for forward compatibility. Merge property values
follow the types in the property tables below.

## Handshake

| method | answers |
|---|---|
| `core.hello {checkMkvmerge?}` | `{protocol, version, capabilities}`. With `checkMkvmerge` enabled, fails if the resolved mkvmerge cannot report the core's version. |
| `core.shutdown` | ends the session |

Capabilities are strings, and additive features are announced rather than implied
by the protocol number, so a partial implementation can say what it supports:
`merge`, `identify`, `structure`, `options`, `jobs`, `notifications`,
`trackEditing`, `undo`, `languages`, `encodedTrack`, `trackEditBatch`,
`moveOutcome`, `moveCheckpoint`.

## Identification

| method | answers |
|---|---|
| `identify.file {path}` | one file's tracks, without adding it to anything |

`identify.fromJson` was designed and dropped — the reason is in `plan.md`.

## The configuration

| method | answers |
|---|---|
| `merge.new {paths?}` | discards it and starts over, optionally from these files |
| `merge.open {path}` | loads a `.mtxcfg` after checking its structure |
| `merge.save {path, persistMetadata?}` | atomically writes one, or answers an error without replacing the previous file. Refuses paths that point to an open source file |
| `merge.state` | the whole state, display-shaped |
| `merge.buildOptions` | the mkvmerge command line it would run |
| `merge.validate` | wraps `findErrorInStructure`, never `verifyStructure` |
| `merge.run {overwrite?, allowIncomplete?}` | starts a mux and returns `{started, state}` |
| `merge.abort` | asks the running mux to stop and returns `{stopping, state}` |

With `persistMetadata: true`, saving copies edited chapter and tag files used
by metadata rows to a directory beside the project and writes those paths into
the saved configuration. The TUI uses this option so its saved projects survive
removal of its scratch directory. Keep the saved files and their metadata
directory in place when reopening the project. Other metadata paths remain
external references.

A mux runs off the dispatch thread and the state reports `muxing` while it does
-- the same arrangement as `merge.measure`, for the same reason: a reply that
took minutes would stall every other request behind it, and a front-end that
could ask nothing meanwhile could neither draw progress nor stop it. On Unix,
the core interrupts mkvmerge and kills it if it fails to stop. On Windows, the
core kills the child process.

The core stages mux output beside the destination. It refuses to replace an
existing output unless this run sends `overwrite: true`. Source files are
protected even after overwrite is confirmed. State includes `destinationExists`
and, when present, `existingDestination`, which can name an existing split file.
Mux diagnostics arrive through the protocol. Core runs reject `--redirect-output`
and `-r` in additional options.

The core checks input extents when starting a mux. If a source is `short` or
`sparse`, `merge.run` returns `IncompleteInput` unless `allowIncomplete` is true.
An approved recovery reports the incomplete inputs as warnings. If it publishes
output, `merge.finished` reports `status: "warnings"` and
`recoveredIncompleteInput: true`, even when mkvmerge's `exitCode` is zero.
The core discards staged output when it detects that an incomplete input changed
during the run. The same opt-in is available as `run --allow-incomplete` on the
core command line.

A file reports `appended`, and `appendedTo` when it is -- the same pair a track
carries. Both are needed rather than one: the flag says how to draw it, and the
parent says what an operation on it would reach, because **removing a file removes
everything appended to it**. A front-end that knew only the flag had to guess
parentage from the order of the list.

**`tracks` holds every row that can be ticked**, which is more than the streams:
chapters, global tags, a track's tags, and the files carried inside a source file.
Each says which `type` it is, and a front-end that treats an unknown one as a row
it cannot detail — rather than as an error — keeps working against a newer core.

An attachment carries `bytes`, its size, where chapters and tags carry `entries`,
a count. Two fields rather than one because mkvmerge keeps both in one member and
they are not the same kind of number: "3000000 entries" is a sentence a front-end
would have every right to draw. Those bytes go into the output whole, so a
projected output size that leaves them out is short by a font pack — tens of
megabytes, against the 0.24% a container costs. `copy` on an attachment is the
same flag `--attachments` is built from, so excluding one really does take its
bytes out. They come after the streams: `m_tracks` is in mux order, which
interleaves files, and an attachment has no place in that order anyway.

When an edited chapters or tags file supersedes an embedded row, that row also
reports `overridden: true`, `replacement`, and the edited file's effective
`entries` count. Tags rows additionally report `metadataValues` so a table does
not keep showing the source's stale name/value pairs. An unreadable replacement
reports `metadataUnread` instead of a count or values. For containers that
identify tag entries, embedded global and track tags also carry `metadataValues`.
The core reads embedded Matroska global tags once per source file. `copy` stays
true for an active edit even though the core
suppresses the embedded content underneath. `overridden` distinguishes that state
from the embedded source and lets a deselected edit retain its path.
Closing the last row that owns an active shared chapters or global-tags edit
clears that edit from the configuration. Paths set directly through `merge.set`
remain independent of source rows.

`merge.state` is the snapshot returned directly by structural edits and under
`state` when a reply also reports an edit's outcome. A front-end replaces
its state from that snapshot. Patching means knowing the rules — that
excluding a parent excludes its appended tracks, that adding a file recomputes
the title and the destination — and those rules are the reason this seam exists.

### Files and tracks

| method | answers |
|---|---|
| `merge.addFiles {paths}` | identifies and adds; returns the state |
| `merge.installEncodedTrack {track, path}` | validates a replacement file that is new to the project, installs it for a standalone audio track, and returns `{track, state}` with the replacement's ID |
| `merge.appendFiles {paths?, files?, target, continues?}` | appends rather than muxing beside |
| `merge.unappendFiles {files}` | an appended file becomes one of its own |
| `merge.chaptersOf {file}` | the chapters inside a source file, flattened |
| `merge.viewAttachment {track, into}` | writes one attachment out; `{path, kind, bytes}` |
| `merge.editTags {track, into}` | writes one tags row out as XML, to be edited and handed back; `{path}` |
| `merge.removeFiles {files, continues?}` | |
| `merge.moveFiles {files, direction, continues?, afterMove?}` | one position per call, with `moved` and an optional `moveCheckpoint` beside the state fields |
| `merge.moveTracks {tracks, direction, continues?, afterMove?}` | one position per call, with `moved` and an optional `moveCheckpoint` beside the state fields |
| `merge.canDrop {tracks, target?}` | a query, so a front-end can refuse before trying |

`continues` folds an edit into the one before it for undo, and every method that
can form a multi-call gesture takes it. **The first call's label wins**, and the
labels do not have to match. A drag crosses one row at a time — that is what makes
the row move under the pointer — and the front-end is the only thing that knows
where the gesture ends. A successful move returns an opaque `moveCheckpoint`.
Pass it as `afterMove` on the next step of the drag. If another edit, Undo or
Redo has changed the history since that checkpoint, the next successful move
starts a separate Undo entry. A blocked move leaves history alone. For legacy
clients, the core uses `continues` when `afterMove` is absent.

**Adding and removing files is undoable**, and the files come back as themselves:
an undo record owns what it removed, so the object is closed rather than
destroyed, and it keeps its id, its flags and what a scan measured of it. While it
waits there it is not in the configuration and not reachable by that id — closed
is closed.

**A file can move between the two levels**, which the Qt GUI cannot do at all:
there, appending is decided when a file is added and its drag-and-drop refuses to
change it. `merge.unappendFiles` moves one out to the top level and
`merge.appendFiles {files}` moves one in, and both move *the object* — same id,
same properties, same measured sizes, one undo step. A front-end can compose the
same effect out of a close and an open, and one did; what that costs is a second
reading of the file, fresh ids, the properties a newly added file gets, and two
steps to take back.

`appendFiles` takes `paths` or `files`, not both: one reads files off the disk,
the other moves ones already open, and a caller sending both has not decided
which it wanted. Refused, with the request: a file that is not appended has
nothing to un-append from; a file with files appended to it cannot itself be
appended, since only one level exists and its children would have nowhere to go.

Appending changes what is selected and un-appending does not. An appended track
takes the `copy` of the track it joins — mkvmerge concatenates the two, so a track
that disagreed with the one it continues would be half in the output — and a track
with no counterpart in the target is appended to the last one and excluded.

**`merge.chaptersOf` is the one read that opens a file.** Everything else answers
from the configuration; a chapters row reports a count and nothing more, because
a count is all muxing needs — mkvmerge either copies them or does not. Editing
them needs the chapters, so this does what `mkvextract chapters` does, on the file
a `file` id names.

Each answers `{at, name, edition}`, plus `nestedUnder`, `hidden`, `disabled` and
`alsoCalled` where they say something. `at` is spelled as the simple chapter
format spells it — `00:00:00.000` — so what a front-end writes into a file is what
mkvmerge's own writer would have written, including the truncation to
milliseconds.

**Flattened, not filtered**, and that is the difference from `mkvextract`.
`write_simple` skips a hidden or disabled chapter and never descends into a nested
one: on a file with a nested chapter and a hidden one it answers one of three, and
says nothing about the other two. Right for extracting, wrong for offering to
edit. This answers all of them in timestamp order and says what each one is, so a
flat list can hold every chapter and a front-end can say what flattening cost —
the nesting, the second edition, the names in other languages.

Writing them back uses `merge.replaceMetadata`: mkvmerge reads seven chapter
formats, and the core installs the edited file as `--chapters <path>` while it
stops copying the embedded row in the same operation.
Note that its own simple *parser* accepts nothing but `CHAPTERxx=` and
`CHAPTERxxNAME=` lines — a file with a comment in it is not even recognised as
simple — so anything a front-end writes for a person to read has to come back out
before the path is handed over.

**`merge.viewAttachment` is the other one**, and for the same reason: an
attachment's bytes are only in the file. It writes one into the directory `into`
names and answers with the path, so a front-end can hand that to the desktop —
`open`, `xdg-open`, `start`. `track` is an attachment row's id; a stream is
refused by name rather than by failure, so a caller can tell the two apart.

**Nothing the file says about the attachment is used.** Its name and its declared
MIME type are both written by whoever built it, and that is not the person
running the front-end. So:

- The name we write is ours. Only a run of `[A-Za-z0-9_-]` is taken from theirs,
  at most forty characters, and the ordinal is always in it — no separator, no
  dot, nothing that can compose into a traversal or a second extension, and two
  attachments with the same name cannot land on one path. `../../../escaped` is a
  legal attachment name and we would be *writing* to it.
- The declared type is not consulted at all. The bytes are sniffed, and `kind` is
  what they turned out to be — a shell script that calls itself `font/ttf` comes
  back as `text/plain`.

**The extension is the allowlist.** Every desktop picks the handler by extension,
so writing the extension ourselves is what makes the restriction real: it stops
being a filter something might slip past and becomes a construction, since only a
recognised kind has an extension to write. Fonts, PNG/JPEG/GIF/WebP, PDF and
plain text; anything else is refused, and refused is not a claim that it is
dangerous — only that we have nothing to say about it. A script written as `.txt`
is a script the desktop displays instead of running.

**Written read-only**, because nothing reads this copy back. Someone who marks up
an attached PDF and saves would otherwise be writing into a temporary file that is
going to be reaped, with no error anywhere and the work simply gone. That is also
the line between the two handovers: an editor round-trip is writable, and a view
is not.

Where `into` should point is the front-end's business, but note the one thing it
must not be: a directory the front-end deletes on exit. `open` returns as soon as
the desktop accepts the request, and some handlers keep the path and read it again
later — Font Book when the font is actually installed, Preview on save.

**`merge.editTags` is the third read that opens a file**, and the one that filters.
A tags row reports a count because a count is all muxing needs; what the tags *say*
is only in the file. It writes the XML `mkvextract tags` writes, through the same
converter, into the directory `into` names.

**One row, not the whole file.** `mkvextract` puts every tag in one document — the
file's own and each track's, under one `<Tags>` root, told apart only by whether a
`<Targets>` carries a `<TrackUID>`. That is right for extracting and wrong here,
because the table has a row per set: a key pressed on "tags for t0" that showed the
global ones too would be describing something the reader did not point at. So a
track's row keeps the tags targeting its UID, and the global row keeps the ones
targeting no track.

The UID is not the row's id. A tags row is identified by the *track id* it belongs
to, and a tag targets that track's `KaxTrackUID`; identification reports both, so
the core resolves it among the file's own tracks rather than reading the file twice.

**What mkvmerge supplies is left out, and it does not have to be carried through** --
which is what makes the document smaller rather than lossy. Two things go:

- The `<TrackUID>` in `<Targets>`, because the option the file is handed to supplies
  it: `--tags 0:file` attaches the tags to track 0 and writes the UID itself, and
  `--global-tags` targets nothing by definition. Measured with a document carrying no
  `<Targets>` at all.
- The statistics — `BPS`, `DURATION`, `NUMBER_OF_FRAMES`, `_STATISTICS_*` — because
  mkvmerge writes those into everything it produces and recomputes them for the
  output. Which names count is read from the file's own `_STATISTICS_TAGS` rather
  than listed anywhere, so a file that names different ones is still handled;
  `mtx::tags::remove_track_statistics` works on `<Simple>` elements, so an authored
  tag sharing a `<Tag>` with statistics survives.

**The rest of `<Targets>` stays.** A `TargetTypeValue`, `EditionUID`, `ChapterUID` or
`AttachmentUID` says something the option cannot, and dropping one would be deciding
that a file's tagging is simpler than it is. So the element goes only when the UID
was all it held.

The round trip is asserted end to end: the edit lands, the UID comes back, the target
type survives and the statistics are regenerated. A document that could not go back
in would be a screenshot.

There was a read-only twin of this for an hour, for looking at a row without being
able to change it. It is gone: once a row can be edited, a call that only shows it is
strictly less, and the argument for read-only — nothing reads that copy back —
stopped being true the moment something did.

No count in the reply, deliberately. The row already carries one, and it counts
`<Simple>` elements where this would have counted `<Tag>`: two numbers for one row,
both true and disagreeing.

The edited file is handed back by naming the row it supersedes. The core derives
whether that means `--chapters`, `--global-tags` or a track's `tags` property;
front-ends do not duplicate that mapping. Nothing here parses tag content beyond
the same XML reader used to validate and count it: mkvmerge remains the authority
on the format.

**Tags compose the way chapters do**, which is the part to get right. A source
file's tags are copied when its row is ticked, and `--global-tags` adds more, so an
edited file and a copied embedded row put both sets in the output. Editing one
means activating the path while suppressing the embedded content underneath. The
visible row remains selected because the edited metadata is included. Those
halves are one core operation, so no intermediate duplicate state is observable
and one undo restores both.

A tag with several track UIDs appears in each applicable track's row. A track UID
of zero applies to all tracks in the source segment.
[Matroska specification](https://www.rfc-editor.org/rfc/rfc9559.html#section-5.1.8.1.1.3)

During muxing, each selected track gets its own copy of a shared tag with the
output track's UID. When tracks are appended, selected tags from each contributing
source track use the UID of the joined output track.

### Properties

| method | answers |
|---|---|
| `merge.replaceMetadata {track, path}` | atomically replaces that chapters/tags row; an empty path restores it; returns state |
| `merge.setCopy {track?, tracks?, copy, continues?}` | `{applied, state}` with final effective values in request order, or one value for a single row |
| `merge.setTrack {tracks, props, continues?}` | `{applied, skipped, state}` |
| `merge.editTracks {edits}` | applies a document of track edits as one undo step and returns `{applied, skipped, state}` |
| `merge.set {key, value, continues?}` | one global, with `{key, value, state}` containing the stored value |
| `merge.trackSchema` | the 16 track properties, their kinds and what they apply to |
| `merge.globalSchema` | the globals, their kinds, and their current values |

**A property's `kind` is `string`, `bool`, `enum`, `language`, `unsigned` or
`path`**, and `path` is the one worth reading twice: it means a reference to a file
that has to exist, not a value. A front-end can put a value in a cell or in a text
document; a path wants a chooser, because there is nothing to complete against in a
buffer and nothing refuses a mistyped one until mkvmerge does at mux time. Three
properties carry it — a track's `tags`, and `globalTags` and `chapters` among the
globals. Named in the core's table rather than left for each front-end to recognise
by key, which would be a second copy of the table, wrong the first time one is
added.

**A `string` property with a syntax carries a `hint`**, absent where the kind says
it all. `delay`, `stretchBy` and `defaultDuration` are all strings, and each takes a
form mkvmerge defines: milliseconds, a factor or a ratio, a number with one of seven
unit suffixes. A front-end printing "text" over those has spent a line teaching
nothing. The words come from `doc/man/mkvmerge.xml` and live in the core because the
syntax is mkvmerge's — a copy on the far side would drift from the option that has
to accept it. In the reader's words, though, not the option's: `--sync` names the
stretch `o/p`, and a hint that says so has sent someone to the man page it exists to
replace. Absent rather than empty, so "no guidance" is not something a reader has to
distinguish from "guidance is the empty string".

**`setCopy` can change the destination.** The suffix follows what is going in --
`.mkv` with video, `.mka` without it, `.mks` for subtitles alone, `.mk3d` for
stereoscopy, `.webm` in WebM mode -- so dropping the video from a film renames the
output. A front-end that keeps its own copy of the destination will find it stale;
one that redisplays the state it gets back will not. Not done over a destination
that was set through `merge.set`: the policy tells a chosen name from a derived one,
and only re-derives over the derived one.

That extension is not decoration. mkvmerge writes Matroska whatever the file is
called -- a `.mka` holding video is a valid file and plays -- with one exception:
`.webm` switches WebM compliance on by itself, and then refuses codecs that are not
allowed in it ("Automatically enabling WebM compliance mode due to destination file
name extension", `mkvmerge.cpp:2301`). So naming the output `.webm` is a decision,
and naming it anything else is a label.

`setCopy` takes one track or a list of them — one of the two, not both. The list
exists so that a front-end's "keep or drop every tags row" arrives as one call
and is therefore one thing to undo, rather than twenty-five.

`setTrack` sets one set of values across many tracks. `editTracks` also takes
different values per track and can combine them with copy changes. Each entry
is either `{kind: "property", track, key, value}` or `{kind: "copy", track, copy}`.
A track and property can occur only once in the batch. An unknown track or an
invalid edit rejects the whole request before the configuration or history
changes. Inapplicable properties are reported in `skipped`, alongside the
edits that were applied. When several copy changes interact, the response
reports the final effective copy values.

**Every property `setTrack` writes, `merge.state` reports** — all sixteen, on
every track, whatever their value. Empty and false are sent rather than omitted,
because a field that appears only once set cannot be told from one the core does
not have. `compression` comes back as the word the schema offers and `setTrack`
takes, not as a number.

The two used to disagree: sixteen writable, five readable. Nothing noticed,
because a property no front-end can display is a property none offers, so the
gap was invisible from both sides.

Three disciplines hold across all of these, and a front-end that assumes
otherwise displays a configuration that does not exist:

- **What was applied, not what was asked.** `setCopy` on a track whose parent is
  excluded answers `false`. A language given as `ger` is stored and echoed as
  `de`.
- **What was declined, and why.** `setTrack` reports `skipped` per track with a
  reason — `appended`, `type-mismatch`, `nothing-applicable`. Deciding for
  yourself which properties apply to which type means keeping a second copy of
  the schema.
- **All or nothing.** An unknown key or an unusable value refuses the whole
  request, across every track, before anything is written.

### Undo

| method | answers |
|---|---|
| `merge.undo` | the state, plus `moved` |
| `merge.redo` | the same |

`merge.state` reports `undo` and `redo` as `{can, label}`. Availability is the
core's answer: it knows which edits changed anything, and an edit that changed
nothing is not on the stack.

Covers the order, every property `setTrack` can set, which files are open and
where, and every global `merge.set` can write — the last built from the same
table `merge.globalSchema` publishes, so a key added there is snapshotted without
anyone remembering to. What clears it is a configuration replaced wholesale — `merge.open` and
`merge.new` — because its records name objects by pointer and those objects
really do go.

**The files a session starts with are not undoable.** `merge.new {paths}` is how
a front-end says so: it clears the stack and then adds them, so a starting point
is whatever the stack was cleared over. Files named on a command line are that,
not an edit to something — sent through `merge.addFiles` instead, they land on the
stack and the first undo of a session closes the file that was asked for.

### Measuring

| method | answers |
|---|---|
| `merge.measure` | `started` — which files a scan began on |

Per-track byte counts for files carrying no statistics tags. Runs off the
dispatch thread; the state reports `measuring` while it does, so a front-end
draws its spinner from the state rather than remembering what `started` said.

The core skips files with active or cached measurements, files that provide
their own sizes, and inputs reported as `short` or `sparse`. `started` lists
the files newly scheduled.

One walk at a time, whatever a front-end asks for -- reading four files at once
thrashes the disk more than it gains, and the code doing the walk was written for a
program that reads one file and exits. So a `measure` over several files is a
queue, and `measuring` names every file in it rather than only the one in progress.

**Closing a file stops the scan of it.** The notification arrives with `error:
"the file was closed"` and no numbers, and the file leaves `measuring`. Two things
follow for a front-end: an id in `measuring` may briefly name a file that is no
longer in `files`, so it must be read as "this file, if it is here" rather than as
an index into anything; and the scan's answer can never reappear against a
different file, because ids come from a counter that never goes back. Reordering
the list changes nothing at all: a scan belongs to the file's id, not to its
position.

## Preferences

| method | answers |
|---|---|
| `prefs.languages {query?, limit?}` | `languages` — `[{tag, name, common}]` |
| `prefs.fileTypes` | `types` — `[{title, extensions}]`, what this build can read |

Searched rather than listed: there are 8,783 of them. An empty query is the
shortlist. Each tag is round-tripped through `language_c`, so what is offered is
what would be stored.

`prefs.fileTypes` is mkvmerge's own table of what it reads -- the same one the Qt
GUI builds its file dialog filters from -- and it is answered here because it is a
fact about *this build*: one without libFLAC reads no FLAC, so a list kept by a
front-end would be right for one binary at best. Extensions are bare and lower
case: `mkv`, not `*.mkv`. A front-end matching a file name does that comparison
itself, and the glob is a Qt convention rather than a fact.

Note what is *not* in it: `.mtxcfg`, which is a configuration rather than a source
file, and image formats, which are attachments. A front-end that opens either adds
them itself.

## Jobs

| method | answers |
|---|---|
| `jobs.list` | `jobs` — each as `{uuid, status, description, progress, exitCode, warnings, errors}` |
| `jobs.add {description?, startNow?}` | the queued job, described as above |
| `jobs.remove {uuid}` | `removed` — the uuid it took off the queue |
| `jobs.runPending` | runs them, streaming `jobs.progress` and `jobs.line` |

`jobs.add` queues the configuration that is open and stores copies of edited
metadata beside the queue file. `startNow` defaults to false, which queues
without running.

The on-disk queue is the GUI's own format, and `differential.rb` checks that what
this writes loads back through `Jobs::Job::loadJob`. The GUI holds the writer
lock while its queue is active. Each core queue mutation holds the same lock
from load through save. `jobs.list` can read the persisted queue during a run.
A running checkpoint found with no active writer is reported as aborted. A
later mutation records that status when the checkpoint is writable. When
duplicate job files lack a canonical copy, both runners prefer a copy that
will stay off the automatic queue. When the core finds a damaged canonical
job file, it leaves the file on disk and skips the job and its aliases.

Queue writes preserve unrelated job files and the GUI's ordering for jobs it
alone handles. `jobs.runPending` is synchronous and refuses to start while a
foreground mux is active in the same session. Both front ends stage queued mux
output and require prior approval for any output they replace. The Qt GUI
records each approved output file's identity and checks it again at publication.
Older queue records with path-only approval require fresh approval. New jobs
from `jobs.add` have no overwrite approval. Job files are replaced atomically.
A failed checkpoint leaves the last written job state on disk.
If a job's temporary options file cannot be created, the core records the
job as failed with the filesystem error and continues with the remaining jobs.
At execution time, the core also fails any queued job whose input is known to
be incomplete. Recovery requires an explicit foreground run.

## Notifications

No id, no reply expected.

| notification | when |
|---|---|
| `merge.progress` | during a mux |
| `merge.line` | a mux diagnostic, with `text` and `kind` (`info`, `warning`, or `error`) |
| `merge.measured` | a scan finished |
| `merge.finished` | a mux finished, with `status` and either `exitCode`, `warnings`, and `errors`, or an `error` string if running the mux threw an exception |
| `jobs.progress` | |
| `jobs.line` | |

A front-end must not depend on receiving one. `merge.measured` used to be the
only way to learn a scan had ended, so a dropped notification left a spinner
turning forever; the state reports `measuring` instead, and the notification is
now an invitation to refresh rather than the fact itself.

## Errors

Standard JSON-RPC codes, plus:

| code | meaning |
|---|---|
| `-32001` | `UnknownObject` — an id naming nothing live |
| `-32002` | `IdentifyFailed` |
| `-32004` | `QueueUnavailable` — the queue could not be locked for writing |
| `-32005` | `IncompleteInput` — starting the mux requires approval to recover incomplete input |

An id that no longer names a live object is *not found*, rather than found and
stale: nothing here dereferences a remembered pointer.
