# Design decisions

Architectural and trade-off notes for mux output handling, background track-size
measurement, and the audio re-encoding sidecar.

## Mux output, overwriting, and incomplete inputs

### Staging and stopping

`mkvmerge` can finalize cues and durations when interrupted, so writing
directly to the destination previously left playable fragments at the target
path. Stopping a mux now discards its staged output.

The staging directory sits beside the destination. A mux can produce several
files, and keeping them on the same filesystem lets publication rename them
into place without copying the media again. The saved project keeps the
requested destination. Publication checks the whole output set and restores
previous outputs if moving the new files fails partway. Abrupt process
termination can leave a staging directory behind.

Pause, if implemented later, would keep the child process and its open files
alive for the current session. Resuming after exit would require `mkvmerge`
support or a different workflow.

### Overwriting

Staging hides the final path from `mkvmerge`’s input-protection check, so the
core checks the actual output names at publication — including split files —
against sources and metadata inputs. Qt and the core share that check because
either can run a job created by the other.

The GUI handoff test reproduced a queued job replacing a file created after
enqueueing, and a separate test replaced an approved file at the same path.
Queued overwrite consent therefore belongs to the specific file the user
approved. See the [queue contract](protocol.md#jobs) for the policy.

### Incomplete inputs

Incomplete inputs remain openable so users can inspect or recover the data that
is present. Recovery requires an explicit foreground choice. A 30-second source
cut inside a cluster produced 26.24 seconds of output with `mkvmerge` exit
code 0, so the core surfaces partial recovery even when `mkvmerge` succeeds,
and discards staged output if it detects a source change during recovery. See the
[core recovery contract](protocol.md#the-configuration).

Evaluate recovery by packet coverage as well as duration. One sparse input
produced audio spanning 1:47:42 with 47:37 of gaps; preserving timestamps kept
the surviving packets aligned. An automatic size scan took 26 seconds on that
input, so scanning is skipped for known-incomplete sources. Buffered resync
reduced the mux from 24 seconds to about 2.3 seconds in local runs, with
matching packet payloads, timestamps, and resync diagnostics.

## Measuring per-track sizes

A file may already contain per-track byte counts in its statistics tags. When
those values are absent, the core can measure the tracks by reading the file;
the [RPC reference](protocol.md#measuring) describes when it scans.

These measurements were taken on an M-series Mac with 24 GB RAM and an internal
SSD. They show why the best optimization depends on both the file layout and the
fields a caller needs.

### Skip work the caller did not request

Profiling `mkvinfo --track-info` over a 7.6 GB file found 6,206 of 6,836
main-thread samples in Adler-32. Frame checksums were being computed even
though track statistics only need frame sizes and timestamps. Computing hashes
only for checksum and summary output cut the cost of a 1.76 GB scan:

| Timing | Before | After |
|---|---:|---:|
| CPU | 5.41 s | 0.92 s |
| Cold wall time | 7.22 s | 2.60 s |
| Warm wall time | 5.9 s | 1.00 s |

The output matched byte for byte. Summary mode still needs hashes even when an
API caller enables summary without enabling checksum output. An audit of
`2c5809c1a` compared 13 CLI modes, matched 20 hashes against zlib across both
Matroska block types and all four lacing modes, and confirmed zero frame hashes
on track-only scans. The core measures the same tracks as `mkvinfo --track-info`.

### Reuse counts directly when the process boundary costs more

After removing unnecessary hashing, a 9.64 GB file with few tracks took
23.9 seconds wall time and 4.1 seconds CPU. On a 7.8 GB file with 26 tracks,
the old subprocess took 8.08 seconds wall time and 6.70 seconds CPU to render
and parse 317 MB of text. File layout determines whether disk reads or
per-element formatting dominate.

Using the shared info reader directly gave the core structured counts and
eliminated the text pipe and regex parser. A 1.36 GB file with three tracks went
from 1.08 seconds and 36 MB of text to 0.80 seconds, with identical counts.
Quiet output still leaves some formatting work in the reader.

Running the reader inside the core makes the core responsible for its
isolation: diagnostics once corrupted the protocol stream on stdout, and
parallel scans crashed on shared reader state. Keep diagnostics off stdout,
contain worker failures, and serialize scans unless the reader can safely run
in parallel. The scan cancellation and shutdown replays in
[`tests/corpus/rpc.rb`](../../tests/corpus/rpc.rb) cover those lock-boundary interleavings under TSan.

### Sampling trade-off

A prototype sampled whole clusters and scaled each track’s share by the known
total cluster size. Reading all clusters reproduced exact byte counts on the
tested inputs. With partial sampling, the total stayed useful while per-track
splits were approximate:

| Clusters sampled | Bytes read | Largest track error | Tracks above 5% share |
|---:|---:|---:|---:|
| 10 | ~10 MB | 2.7–4.7% | 2.7–20% |
| 100 | ~90–150 MB | 0.3–0.7% | 0.6–1.4% |
| 1,000 | ~0.8–1.5 GB | 0.02–0.2% | 0.09–0.2% |

With 100 samples, a 14.4 GB file took 2.3 seconds cold versus about 36 seconds
for a full scan. Sparse subtitle tracks were often missed or poorly estimated.
Locating clusters can dominate the work too: on one file, finding 19,259
clusters took 4.04 seconds while reading the samples took 0.05 seconds.

The project kept exact counts. Sampling would require a separate estimate
concept in the protocol and a way to communicate uncertainty for sparse tracks.
If revisiting it, measure both the cost of locating samples and the errors on
small tracks.

## Re-encoding (`ffmpeg` sidecar)

### Process boundary

Re-encoding converts audio through `ffmpeg`, while `mkvmerge` muxes streams
into a container. The encoder sidecar (`mtx-encode`) owns `ffmpeg` and can
serve any frontend, while `mkvtoolnix-core` owns project state and merge rules.
Because an encode produces an ordinary audio file, saved projects that include
a re-encoded track still open in MKVToolNix GUI. See the
[encoder contract](encode-protocol.md).

The TUI installs a completed encode through one core operation so identifying
the file, selecting its track, and deselecting the original form one project
edit and one Undo step. A successful encode can outlive a failed installation,
and the TUI reports the output file path so it can be reused. See the
[installation contract](protocol.md#files-and-tracks).

### Identify the stream before converting

The TUI passes both `track` (the `mkvmerge` `trackId`, for backward
compatibility) and `audioIndex` (the zero-based ordinal of the target audio
track among all audio tracks in that file), plus container-native
`streamIdentity` when the container's track ordering can disagree between tools.
For Matroska, `mkvmerge`’s track ID and `ffmpeg`’s global stream index usually
agree; on MP4 or MPEG-TS (where timecode/data streams or multi-program layouts
shift global indices), `audioIndex` resolves the right audio stream by ordinal.

On MPEG program streams (`.vob`/`.mpg`), however, `mkvmerge` sorts discovered
tracks by PES stream and substream ID (putting Private Stream 1 AC-3 `0xbd/0x80`
before MPEG audio `0xc0`) while `ffmpeg` keeps packet-discovery order, so
ordinal `audioIndex` can invert soundtracks. When the source container is
`"MPEG program stream"` and `mtx-encode` advertises the `"stream-identity"`
capability, the TUI sends `streamIdentity: { kind: "mpeg-ps", streamId, subStreamId? }`
taken from `mkvmerge`'s track properties. The sidecar matches the container hex
stream ID in `ffmpeg -i` (`subStreamId` for `0xbd`, `0x100 | streamId` for
`0xc0..=0xdf`) strictly — refusing missing, ambiguous, or unsupported
identities and refusing older sidecars lacking `"stream-identity"` rather than
guessing another track.

### Keep metadata about the new track

A replacement track should preserve its language and name. Copying chapters,
global tags, and source stream statistics caused duplicated chapters in the
final mux, while stripping all metadata also dropped language and name. Selective
metadata scoping lets the encoder add fresh metadata for the new stream without
duplicating container-level metadata.

Verify timestamp alignment in integration tests. In a multi-track fixture, an
audio stream starting at 1.000 seconds came out at 1.001 seconds with
`libopus`, whereas `ffmpeg` normalized the start timestamp in a single-track
fixture. Check alignment against the actual source rather than assuming codec
behavior. Preserving all timestamps would also retain large absolute clock
offsets in some transport streams, so any default change should explicitly
choose the time origin.

### Discover capabilities and test both ends

The local `ffmpeg` build determines which encoders and channel layouts are
available, so query it before presenting options. Bitrate defaults should
account for channel count, and lossless encoders omit bitrate selection. Lossy
`libopus` normalizes `5.1(side)` / `7.1(wide)` to canonical layouts (`5.1` /
`7.1`) rather than changing channel-mapping family, and lossy `aac_at` maps
`5.1` to `5.1(side)`. Lossless encoders (`alac`, `alac_at`, `flac`, etc.) keep
a direct layout-preserving path without remixing and refuse incompatible layouts
(such as standard `7.1` on `alac` or `alac_at`, where FFmpeg otherwise folds
surround pairs into `7.1(wide)`/`6.1(back)` or zeroes channels); `aac_at` also
refuses standard `7.1` for the same reason.

Use real `ffmpeg` to verify stream selection, timing, and metadata, and a
scripted encoder to reproduce aborts during silence and late failures after an
output file exists. Waiting for another progress line previously blocked an
abort for the duration of the encoder’s silence. See the
[testing guide](testing.md#tests-across-a-process-boundary).

## Item model mirrors: intentional divergences from upstream Qt

Lockstep differential fuzzing (`tui-rust/tests/qt_differential_fuzzer.rs`)
against upstream Qt models (`model-harness session`) surfaced four bugs in
upstream Qt's item models that `mkvtoolnix-core` intentionally does not copy,
because upstream GUI files under `src/mkvtoolnix-gui/` are kept untouched for
cheap rebases:

1. **Blocked cross-parent migration propagates blockage**
   ([`track_mover.cpp`](../../src/mkvtoolnix-core/track_mover.cpp#L148-L149) vs
   [`track_model.cpp`](../../src/mkvtoolnix-gui/merge/track_model.cpp#L669-L686)):
   When an appended track pushed off the edge of its parent finds no
   same-type parent to migrate into, `mkvtoolnix-core` sets
   `couldNotBeMoved[track] = true` (matching `SourceFileModel` at
   [`source_file_model.cpp`](../../src/mkvtoolnix-gui/merge/source_file_model.cpp#L872-L877)),
   whereas upstream `TrackModel` leaves `couldNotBeMoved` unset. Minimal
   reproducer: loading `[Clip.001.wav, Clip.002.wav, Clip.003.wav, Show.ger.srt]`
   and running `moveTracks down ["0.0", "0.1"]` preserves `[0.0, 0.1]` in
   `mkvtoolnix-core` (`0.1` is blocked, so `0.0` stays put), while upstream Qt
   inverts them to `[0.1, 0.0]`.
2. **Cross-parent migration syncs `m_muxThis`**
   ([`track_mover.cpp`](../../src/mkvtoolnix-core/track_mover.cpp#L143) vs
   [`track_model.cpp`](../../src/mkvtoolnix-gui/merge/track_model.cpp#L682-L685)):
   On migration onto another same-type parent, `mkvtoolnix-core` updates
   `track->m_muxThis = otherParent->m_muxThis` so excluded type-mismatched
   tracks adopt the compatible parent's copy flag (and enabled tracks do not
   remain enabled under an unchecked parent); upstream `TrackModel` leaves
   `m_muxThis` stale.
3. **Parent row lookup in `sortTracks`**
   ([`track_mover.cpp`](../../src/mkvtoolnix-core/track_mover.cpp#L34-L38) vs
   [`track_model.cpp`](../../src/mkvtoolnix-gui/merge/track_model.cpp#L584-L605)):
   `mkvtoolnix-core` records `rows[track->m_appendedTo]` before sorting,
   whereas upstream `TrackModel::sortTracks` only populates `rows[track]` —
   leaving unselected parents at `0` in `QHash` when sorting appended tracks
   from multiple parents.
4. **Removing a file that owns another file's redistributed appended track**
   ([`file_remover.cpp`](../../src/mkvtoolnix-core/file_remover.cpp#L203-L205) vs
   [`source_file_model.cpp`](../../src/mkvtoolnix-gui/merge/source_file_model.cpp#L460-L461) and
   [`track_model.cpp`](../../src/mkvtoolnix-gui/merge/track_model.cpp#L556-L577)):
   Upstream Qt calls `reDistributeAppendedTracksForFileRemoval(filesToRemove)`
   *before* `removeTracks(tracksToRemove)`. Because a file about to be removed
   is still in `m_tracks`, `appendTracks()` can re-attach a surviving appended
   track onto the doomed `lastTrack` (or onto `m_tracks->at(0)`'s doomed file),
   which lines 461 and 473 immediately destroy — leaving a dangling
   `m_appendedTo` pointer and an unloadable `.mtxcfg`. Minimal reproducer:
   `AddBatch(["Multi.mkv", "Sub.001.srt"])` ->
   `AppendPaths(target=0, ["Sub.001.srt", "Multi.mkv"])` ->
   `RemoveFiles(["1"])` leaves `harness` pointing `appendedTo` at the freed
   subtitle track (`5075173912`), while `mkvtoolnix-core` removes tracks
   before redistributing and re-attaches cleanly to a surviving track.

Future maintainers should note that
[`qt_differential_fuzzer.rs`](../../tui-rust/tests/qt_differential_fuzzer.rs)
filters out only `MoveTracks` and `RemoveFiles` inputs that trigger these four
documented upstream Qt bugs, while asserting exact byte-for-byte equivalence
with `model-harness` across all other operations.

## Synchronous client and event loop

Both `mtx-tui` and `mtx-encode` stay synchronous (`std::thread` +
`std::sync::mpsc` over stdio JSON-RPC pipes) rather than using Rust `async` or
Tokio.

### Why synchronous execution works today

- **Long-running work is already backgrounded.** Muxing runs in `mkvmerge`,
  per-track size scans run on `mkvtoolnix-core`'s scan worker thread, and
  re-encoding runs on `mtx-encode`'s worker thread driving `ffmpeg`. All three
  stream notifications while returning control quickly.
- **Pipe I/O is already isolated.** Each `Client`
  ([`client.rs`](../../tui-rust/src/core/client.rs)) splits stdin writes, stdout
  frame reading/routing (separating replies from notifications), and stderr
  draining across three dedicated OS threads.
- **Minimal runtime and clean TTY handoffs.** `mtx-tui` keeps a small
  dependency footprint (9 direct Cargo dependencies in
  [`tui-rust/Cargo.toml`](../../tui-rust/Cargo.toml)), keeps `App`, `Stage`,
  unit/snapshot tests, and fuzzers deterministic without an async runtime, and
  keeps terminal stdin owned by the main thread so `$EDITOR` sessions
  ([`external.rs`](../../tui-rust/src/runtime/external.rs)) cannot race a
  background reader.

### Known limitations and blocking points

- **Blocking UI RPCs.** Every `Client::ask` in
  [`session.rs`](../../tui-rust/src/session.rs) and
  [`external.rs`](../../tui-rust/src/runtime/external.rs) blocks rendering and
  keyboard/mouse input until a reply arrives (up to `REQUEST_TIMEOUT = 60s`, or
  `45s` for `merge.applyCoverArt`):
  - *Startup waterfall* ([`main.rs`](../../tui-rust/src/main.rs),
    [`encoder.rs`](../../tui-rust/src/encoder.rs)): `hello`, initial
    `merge.new` (`mkvmerge -J`), and `mtx-encode` initialization (`hello`,
    `encode.probe`, `encode.encoders` running `ffmpeg -encoders`) execute
    sequentially before the first frame draws.
  - *In-session subprocess/disk RPCs:* `merge.addFiles`, `merge.new`,
    `merge.appendFiles`, and `merge.open` (`mkvmerge -J`); `merge.chaptersOf`,
    `merge.editTags`, and `merge.viewAttachment` (`mkvextract`);
    `merge.applyCoverArt`; `encode.source` (`ffmpeg -i`);
    `merge.installEncodedTrack` inside `drain_encoder`; per-keystroke
    `merge.languages` queries; and the 60 s `WATCH_EVERY` `merge.state`
    staleness check in [`terminal.rs`](../../tui-rust/src/runtime/terminal.rs).
  - While blocked in `Client::ask`, UI spinners freeze and `Ctrl+C` cannot be
    read or cancel the in-flight request.
- **Unrecoverable request timeouts.** In
  [`client.rs`](../../tui-rust/src/core/client.rs), hitting `REQUEST_TIMEOUT`
  (or a protocol error) drops `outgoing` and permanently closes that backend
  session so subsequent calls cannot race an in-flight mutation.
- **120 ms polling cadence.** [`terminal.rs`](../../tui-rust/src/runtime/terminal.rs)
  polls `crossterm::event::poll(120ms)`, delaying background notification
  redraws by up to 120 ms and waking an idle session roughly 8 times per second.
- **Dispatch-thread pre-probes in `mtx-encode`.** In
  [`encode-rust/src/server.rs`](../../encode-rust/src/server.rs), `start()`
  rejects a busy `encode.run` immediately before touching `ffmpeg`, while an
  idle `encode.run` still runs `Ffmpeg::find()`, `audio_source()`
  (`ffmpeg -i`), and `channel_layouts()` synchronously on the dispatch thread
  before spawning the worker.

### Why we reject Tokio / full `async` for now

- **State-machine concurrency hazards.** Stopping the UI thread from waiting for
  one request at a time—whether via threads or Tokio—admits out-of-order and
  stale replies (`merge.languages`, `encode.source`, or a 60 s `merge.state`
  poll overwriting newer edits) and late responses arriving while a modal or
  drag is active. That generalizes the async coordination boundary currently
  limited to `merge.measured` and `encode.finished`.
- **Tokio-specific costs.** Adding Tokio pulls roughly 30–50 transitive crates,
  colors `Client`, `session`, `Host`, and integration tests `async`, introduces
  `tokio::select!` cancel-safety hazards across `Content-Length`-framed pipes,
  breaks synchronous `Drop` assumptions (`SHUTDOWN_TIMEOUT = 12s`), still needs
  blocking wrappers for `std::fs::read_dir` in Open/Save dialogs, and creates
  stdin contention between `crossterm::event::EventStream` and `$EDITOR`.
- **Testing complexity.** Live integration tests and PTY suites would need
  explicit completion synchronization and become more sensitive to timing.

### When to revisit and how to escalate incrementally

Revisit this trade-off if slow storage (NAS/SMB or slow external drives making
`mkvmerge -J`/`mkvextract` stall for seconds) freezes the UI in practice, if
users need to cancel slow identification/extraction commands interactively, if a
rich multi-job queue UI demands concurrent workflows, or if Rust hosts a
multi-client HTTP/WebSocket daemon for a browser UI.

Before reaching for Tokio, keep `App` and `Stage` purely synchronous (sans-I/O)
and offload slow paths incrementally using `std::thread` + `std::sync::mpsc`:

1. Move `encoder::start` onto a one-shot background thread at startup
   (`App::learn_encoders` already supports updating encoders after the first
   frame).
2. Route input, backend replies/notifications, and active-only animation ticks
   through a unified `UiEvent` channel with a pauseable stdin reader parked cleanly
   before spawning `$EDITOR`, and tag read-only probes (`merge.languages`,
   `encode.source`, periodic `merge.state`) with monotonic generation numbers so
   stale replies are dropped.
3. Move blocking mutations onto a worker owning `Client` behind the
   `Backend::execute(Command) -> Outcome` seam in
   [`ARCHITECTURE.md`](../../tui-rust/ARCHITECTURE.md#extraction-seam-when-a-second-frontend-starts)
   with an explicit in-flight busy/queue policy.

Adopt Tokio only if an in-process network/multi-client server demands it; even
then, keep `mtx-tui`'s state machine synchronous and avoid
`crossterm::event::EventStream` across `$EDITOR` handoffs.
