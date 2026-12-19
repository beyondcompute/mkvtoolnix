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

Duration alone misses partial recovery: one sparse input
produced audio spanning 1:47:42 with 47:37 of gaps; preserving timestamps kept
the surviving packets aligned. An automatic size scan took 26 seconds on that
input, so scanning is skipped for known-incomplete sources. Buffered resync
reduced the mux from 24 seconds to about 2.3 seconds in local runs, with
matching packet payloads, timestamps, and resync diagnostics.

Because replacing an incomplete source turns it into a shorter valid file that
later passes mux-time extent checks, in-place re-encoding (`mkvtui` and
`merge.installEncodedTrack`), extraction (`merge.extract`), and
queued runs in both `mkvtoolnix-core` and Qt `MuxJob` refuse `short` and
`sparse` inputs instead of writing a truncated replacement or partial output.

### Automatic destination naming

[`computeDestination`](../../src/mkvtoolnix-core/destination.cpp) anchors automatic
output paths on the top file in `config.m_files` rather than
`config.m_firstInputFileName` (keeping `firstInputFileName` itself untouched for
project-format and Qt-model parity), and `merge.moveFiles` refreshes the derived
destination whenever row 0 changes. Because `addFilesAndTracks` sorts files by
track type (`video` before `audio` before `subtitles`), opening a batch or adding
a video file later names the output after the main video instead of whichever
subtitle or audio file came first alphabetically, while manual destination edits
remain preserved by the `destinationAuto` check.

## Measuring per-track sizes

A file may already contain per-track byte counts in its statistics tags. When
those values are absent, the core can measure the tracks by reading the file;
the [RPC reference](protocol.md#measuring) describes when it scans.

These measurements were taken on an M-series Mac with 24 GB RAM and an internal
SSD.

### Skipping Adler-32 hashing on track-only scans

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

### In-process info reader vs subprocess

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
parallel scans crashed on shared reader state. The core redirects reader
diagnostics to stderr, contains worker failures, and serializes scans. The scan
cancellation and shutdown replays in [`tests/corpus/rpc.rb`](../../tests/corpus/rpc.rb)
cover those lock-boundary interleavings under TSan.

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
Any revisit would need to solve both cluster-location cost and sparse-track
errors.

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

`mkvtui` constructs one required tagged
[`TrackSelector`](../../encode-protocol/src/lib.rs) per source audio track and
passes that same selector to both `encode.source` (probing) and `encode.run`
(converting, after revalidating the source). For Matroska, MP4 (where
timecode/data streams shift global indices), and general containers, `mkvtui`
sends `{ kind: "audio-ordinal", index }`, computed as the zero-based ordinal of
the target audio track ordered by immutable `trackId` rather than mutable
project row order.

On MPEG program streams (`.vob`/`.mpg`) and MPEG transport streams
(`.ts`/`.m2ts`), ordinal selection is unsafe because `mkvmerge` and `ffmpeg`
can order tracks differently (by PES stream/substream ID vs packet discovery, or
across multi-program layouts). When `File::requires_stream_identity()` holds
(checked via canonical `containerId`), `mkvtui` sends a container-native
selector from `mkvmerge`'s track properties (`{ kind: "mpeg-ps", streamId,
subStreamId? }` or `{ kind: "mpeg-ts", streamId, codec? }`, where `codec` also
disambiguates coupled Blu-ray TrueHD + AC-3 streams sharing a PID). Encoder
protocol revision `2` makes `TrackSelector` mandatory across `encode.source` and
`encode.run`, retiring legacy `track`/`audioIndex`/`streamIdentity` precedence and
the separate `"stream-identity"` capability; `mtx-encode` refuses absent,
malformed, ambiguous, or unknown-`kind` selectors without positional fallback,
and a missing or protocol-mismatched sidecar disables re-encoding with an
explanation while keeping editing and muxing available.

### Metadata, start offsets, and custom timestamps

A replacement track should preserve its language and name. Copying chapters,
global tags, and source stream statistics caused duplicated chapters in the
final mux, while stripping all metadata also dropped language and name. Selective
metadata scoping lets the encoder add fresh metadata for the new stream without
duplicating container-level metadata.

When `ffmpeg` re-encodes a single stream to `.mka`, it drops non-zero start
offsets that `mkvmerge` preserves in multi-track muxes. `mtx-encode` therefore
passes `-output_ts_offset` (`output_ts_offset_us` in
[`ffmpeg.rs`](../../encode-rust/src/ffmpeg.rs)): positive `input_start` on
Matroska/WebM, relative `stream_start - input_start` on MPEG-TS/MPEG-PS (so
large broadcast clock origins are not copied verbatim), and positive initial
granulepos offsets on Ogg/Opus (leaving MP4 edit-list priming untouched). When
installing the replacement track, `mkvtoolnix-core`
(`composeDelayWithResidualOffset` in [`rpc.cpp`](../../src/mkvtoolnix-core/rpc.cpp))
folds any residual start-time delta (> 1 ms) into the track's `delay`. Tracks
with a custom `timestamps` file cannot be re-encoded in place because per-packet
timestamps do not survive re-encoding; both `mkvtui` and
`merge.installEncodedTrack` refuse them upfront.

### Encoder capability discovery, layouts, and decode errors

The local `ffmpeg` build determines which encoders are present from a curated
allowlist of native Matroska `A_*` encoders (`MATROSKA_AUDIO_ENCODERS` in
[`ffmpeg.rs`](../../encode-rust/src/ffmpeg.rs)), avoiding telephony, WMA/ACM,
and pseudo codecs that either write opaque `A_MS/ACM` tags or crash `mkvmerge`
(such as `dfpwm`). Channel layouts, sample rates, and sample formats are queried
before presenting options and failed probes are never cached. Bitrate defaults
account for channel count, AC-3 and MP2 ladders snap to valid bitrate tables,
and lossless encoders omit bitrate selection. Shared layout/codec/bitrate rules
live in `encode-protocol` (`max_bitrate_kbps` and `validate_bitrate`) so
`mkvtui` and `mtx-encode` agree on capabilities. Lossy `libopus` normalizes only
speaker-preserving equivalents (`quad(side)` → `quad`, `5.0(side)` → `5.0`,
`5.1(side)` → `5.1`) and refuses layouts that would drop LFE (`2.1`, `3.1`,
`4.1`) or fold speakers (`6.0`, `6.1(back)`, `7.0`, `7.1(wide)`,
`7.1(wide-side)`, `5.1.2`). Apple's `aac_at` is restricted to
`AAC_AT_SAFE_LAYOUTS` (`mono`, `stereo`, `3.0`, `5.0(side)`, `5.1(side)`)
because CoreAudio silently zeroes/permutes `quad`, `4.0`, `6.0`, `6.1`,
`7.1(wide)`, and `octagonal` in FFmpeg 9.1. Native `alac` and `alac_at` preserve
`5.0(side)`/`5.1(side)` via speaker equivalence; `alac_at` refuses >16-bit
lossless sources because CoreAudio only declares `s16 u8`, `flac` is capped at
8 channels, and lossless bit-depth/float truncation guards apply only to
lossless sources (not lossy decoders emitting `fltp`). Explicit channel
downmixing via `channels` (`1` for mono, `2` for stereo, `6` for 5.1) in
`encode.run` opts into `aresample=ochl=<layout>:rematrix_maxval=1.0` to prevent
clipping while requiring a known named source channel layout and rejecting
`binaural`, same-channel/upmix targets, and incompatible layouts upfront.

In `mkvtui`, re-encode (`r`) stays available on lossy sources, preselecting
the matching codec and exact source bitrate when keeping source channels. The
source-bitrate cap applies only when re-encoding a lossy source to the same
codec family — lossless masters (such as quiet 5.1 FLAC with a low `BPS` tag)
and cross-codec lossy transcodes (such as Opus → AC-3) offer the full
`32..128 k/ch` ladder constrained only by `encode_protocol::max_bitrate_kbps`
and `validate_bitrate` (for example `libopus` `256k/ch` and `libvorbis` `500k`
total / `250k/ch`). Manually chosen bitrates survive channel and codec
changes. A `from -> to` summary row with a dedicated alert line below warns on
`lossy -> lossless` size-inflation mistakes while omitting noise for
intentional `lossy -> lossy` transcodes, and lossless checks (such as DTS-HD
Master Audio) precede `A_DTS` so lossless tracks do not false-warn.

Re-encoding passes `-xerror` to `ffmpeg` (omitted for stream copy) so damaged
or zeroed packet payloads fail the encode and discard staged output instead of
publishing a gapped track on a zero exit code. Truncated or sparse sources are
refused upfront.

Integration tests pair real `ffmpeg` (stream selection, timing, metadata, and
corrupt packets) with a scripted encoder (aborts during silence and late
failures after an output file exists). Waiting for another progress line
previously blocked an abort during encoder silence; see the
[testing guide](testing.md#tests-across-a-process-boundary).

## Item model mirrors: intentional divergences from upstream Qt

Lockstep differential fuzzing (`tui-rust/tests/qt_differential_fuzzer.rs`)
against upstream Qt models (`model-harness session`) surfaced four bugs in
upstream Qt's item models that `mkvtoolnix-core` intentionally does not copy,
and `mkvtoolnix-core` adds one intentional product divergence around caller
input ordering, while keeping upstream GUI files under `src/mkvtoolnix-gui/`
untouched for cheap rebases:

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
5. **Caller-order preservation and same-directory sequence reconstruction**
   ([`file_adder.cpp`](../../src/mkvtoolnix-core/file_adder.cpp) vs
   [`source_file_model.cpp`](../../src/mkvtoolnix-gui/merge/source_file_model.cpp#L343-L370)):
   Upstream Qt's `addFilesAndTracks` naturally sorts the entire batch by full
   pathname before checking `SequencedFileNameData::follows()` on consecutive
   entries, which silently reorders unrelated files (`z.srt, a.srt, m.srt` ->
   `a, m, z`) and joins similarly named files across directories (`a/part.9.srt`
   + `b/part.10.srt`). `mkvtoolnix-core` instead preserves caller selection order
   for unrelated inputs (matching `mkvtui`'s numbered Open marks and deriving
   automatic destinations from the earliest selected item of each type), scopes
   automatic sequence grouping to a single directory (`directoryKey`), places
   each unambiguous consecutive sequence (`len >= 2` with unique sequence numbers)
   in natural number order at its earliest member's caller slot, falls back to
   preserving caller order on duplicate/ambiguous sequence numbers (`part.01` +
   `part.1` + `part.02`), and leaves explicit `merge.appendFiles` for
   cross-directory joins. Verified positively in [`tests/corpus/rpc.rb`](../../tests/corpus/rpc.rb).

[`qt_differential_fuzzer.rs`](../../tui-rust/tests/qt_differential_fuzzer.rs)
filters out only `MoveTracks`, `RemoveFiles`, and `AddBatch` inputs that
trigger these five documented divergences, while asserting exact equivalence
with `model-harness` across all other operations.

## Synchronous client and event loop

Both `mkvtui` and `mtx-encode` stay synchronous (`std::thread` +
`std::sync::mpsc` over stdio JSON-RPC pipes) rather than using Rust `async` or
Tokio.

### Why synchronous

- **Long work is already backgrounded.** Muxing runs in `mkvmerge`, per-track
  size scans run on `mkvtoolnix-core`'s scan worker thread, and re-encoding
  runs on `mtx-encode`'s worker thread driving `ffmpeg`; all three stream
  notifications back. Each `Client`
  ([`client.rs`](../../tui-rust/src/core/client.rs)) isolates pipe writes,
  stdout frame routing, and stderr draining across three dedicated OS threads.
- **No `async` state-machine hazards.** Running the UI strictly sequentially
  keeps [`tui-rust/Cargo.toml`](../../tui-rust/Cargo.toml) minimal, keeps unit,
  snapshot, PTY, and fuzz tests deterministic, avoids out-of-order or stale
  replies (`merge.languages`, `encode.source`, or the 60 s `WATCH_EVERY` poll
  overwriting newer edits or landing during a modal/drag), and keeps terminal
  stdin owned by the main thread so `$EDITOR` handoffs
  ([`external.rs`](../../tui-rust/src/runtime/external.rs)) cannot race an
  async reader (`crossterm::event::EventStream`).
- **Tokio costs avoided.** Tokio pulls dozens of transitive crates, colors
  `Client`, `session`, `Host`, and tests `async`, introduces `tokio::select!`
  cancel-safety hazards across `Content-Length`-framed pipes, breaks synchronous
  `Drop` teardown (`SHUTDOWN_TIMEOUT = 12s`), and still needs blocking wrappers
  for `std::fs::read_dir` in file dialogs.

### Blocking points and limits

- **Blocking UI RPCs.** Every `Client::ask` in
  [`session.rs`](../../tui-rust/src/session.rs) and
  [`external.rs`](../../tui-rust/src/runtime/external.rs) blocks rendering and
  input until a reply arrives (up to `REQUEST_TIMEOUT = 60s`, or `45s` for
  `merge.applyCoverArt`), freezing spinners and ignoring `Ctrl+C` while in
  flight:
  - *Startup waterfall* ([`main.rs`](../../tui-rust/src/main.rs),
    [`encoder.rs`](../../tui-rust/src/encoder.rs)): `mkvtoolnix-core` startup
    and identification run before frame 1, while `mtx-encode`
    (`encoder::start_in_background`) starts on a background thread overlapped
    with the core handshake and frame 1 (joined only if `r` is pressed before
    startup finishes).
  - *In-session subprocess/disk RPCs and UI probes:* identification, metadata
    extraction, attachment/cover-art work, source probing, encoded-track
    installation, inline `merge.languages` queries, and the 60 s `WATCH_EVERY`
    `merge.state` staleness poll ([`terminal.rs`](../../tui-rust/src/runtime/terminal.rs)).
- **Unrecoverable timeouts.** In
  [`client.rs`](../../tui-rust/src/core/client.rs), hitting `REQUEST_TIMEOUT`
  or a protocol error drops `outgoing` and closes that backend session so
  later requests cannot race an in-flight mutation.
- **120 ms polling cadence.** [`terminal.rs`](../../tui-rust/src/runtime/terminal.rs)
  polls `crossterm::event::poll(120ms)`, delaying notification redraws by up to
  120 ms and waking idle sessions roughly 8 times per second.
- **Dispatch-thread pre-probes in `mtx-encode`.** In
  [`encode-rust/src/server.rs`](../../encode-rust/src/server.rs), `start()`
  rejects busy runs immediately, while an idle `encode.run` runs `ffmpeg`
  discovery and source/channel-layout probes synchronously before spawning the
  worker.

### Escalation path

If slow storage (NAS/SMB) stalls `mkvmerge -J`/`mkvextract` for seconds or
interactive cancellation of slow probes/extractions is needed, offload slow
paths with `std::thread` + `std::sync::mpsc` while keeping `App` and `Stage`
synchronous:

1. Route input, backend messages, and active-only animation ticks through one
   `UiEvent` channel with a pauseable stdin reader parked before `$EDITOR`,
   tagging read-only probes with generation numbers so stale replies drop.
2. Move blocking mutations behind `Backend::execute(Command) -> Outcome` in
   [`ARCHITECTURE.md`](../../tui-rust/ARCHITECTURE.md#extraction-seam-when-a-second-frontend-starts)
   with an explicit in-flight busy/queue policy.

Adopt Tokio only if an in-process network or multi-client server requires it;
even then, keep `mkvtui`'s state machine synchronous and avoid
`crossterm::event::EventStream` across `$EDITOR` handoffs.

## Unified input protection across save, mux, and extract

Every path-writing operation (`merge.save`, `merge.run`, `merge.extract`, and the CLI `save` helper) resolves protected inputs through [`Merge::protectedInputPaths`](../../src/mkvtoolnix-gui/merge/mux_output.h) using the expanded `buildMkvmergeOptions().effectiveOptions(Util::DontEscape)` list:

- **`OutputProtectionTarget::MediaOrAsset`** (mux destinations and extracted tracks/attachments/chapters) protects all media sources, metadata files, option-referenced files, and the active `.mtxcfg` project file (`m_configFileName`).
- **`OutputProtectionTarget::ProjectSave`** (`merge.save`) protects all media sources, metadata files, and option-referenced files while permitting saving onto `m_configFileName` itself.
- `collectOptionInputs` preserves whitespace after the first `:` on `TID:path` options (`-t`, `--tags`, `--timestamps`, `--timecodes`) instead of trimming leading/trailing filename spaces, and `isSourcePath` matches symlinks and hardlinks via `boost::filesystem::equivalent`.

## Matroska track-binding verification and explicit `TrackSelector`

Every use of a previously identified Matroska track — `merge.verifyTrack`, `merge.run` upfront and pre-publish on in-flight file changes, queued execution in both `mkvtoolnix-core` (`runMux`) and this fork's Qt `MuxJob` (sharing snapshot capture and pre-publish re-verification via [`Merge::MuxOutput`](../../src/mkvtoolnix-gui/merge/mux_output.h)), `merge.installEncodedTrack`, and `merge.extract` — verifies that the physical container entry at `track_id` still matches the expected `TrackType`, `CodecID`, and `TrackUID` via [`verifyMatroskaTrackBinding`](../../src/mkvtoolnix-core/track_binding.h) (`Rpc::Run` passes its verified snapshot to `runMux` so unchanged sources only parse `KaxTracks` once). Separately installed upstream Qt GUI binaries remain format-compatible with queued jobs but cannot enforce fork-added execution checks.

`TrackUID` verification distinguishes saved identity from legacy projects lacking UID metadata:
- Saved `uid != 0` with an equal current `TrackUID` proceeds; any different or absent/zero current `TrackUID` (such as an EBML-voided `TrackUID`) fails and asks for fresh identification.
- Legacy saved `uid == 0` retains `track_id`, `TrackType`, and `CodecID` checks (and `TrackNumber` fallback when reading tags), though `TrackUID` identifies a track rather than certifying file bytes against same-extent in-place edits.

`mkvtui` invokes `merge.verifyTrack` before both `encode.source` and `encode.run` (requiring `{ok: true}` and failing closed on any RPC or protocol error, including `-32601`), while protocol `2` [`TrackSelector`](../../encode-protocol/src/lib.rs) replaces positional parameter precedence with one required tagged enum matched exhaustively in `mtx-encode`.

## Freezing queued job paths

[`JobQueue::add`](../../src/mkvtoolnix-core/job_queue.cpp) freezes paths in the queued config snapshot using [`Merge::resolvePathParts`](../../src/mkvtoolnix-gui/merge/mux_output.cpp) against the enqueueing working directory instead of Qt's lexical `QDir::cleanPath(absoluteFilePath(trimmed))`. This preserves leading/trailing whitespace on filenames, resolves symlinks before collapsing `..`, and refuses unresolved parent traversals (`!parentResolved`, such as broken symlinks with `..`) upfront with `-32602` without writing a queue entry.
