# Re-encoding decisions

## Process boundary

Re-encoding changes audio. mkvmerge combines streams and writes the container.
The encoder sidecar owns ffmpeg and can serve any frontend. The core owns
which files and tracks are in a merge project. An encode produces an ordinary
audio file, so projects containing one still open in the Qt GUI.
[Encoder contract](encode-protocol.md)

The TUI installs a completed encode through one core operation. Identifying
the file, selecting its track, and deselecting the original are one project
edit and one Undo step. A successful encode can outlive a failed installation.
The TUI reports the resulting file's path so it can be used again.
[Installation contract](protocol.md#files-and-tracks)

## Identify the stream before converting

The TUI passes both `track` (the `mkvmerge` `trackId`, for backward
compatibility) and `audioIndex` (the zero-based ordinal of the target audio
track among all audio tracks of that file). For Matroska, `mkvmerge`'s track ID
and ffmpeg's global stream index usually agree, but on non-Matroska containers
such as MP4 or MPEG-TS (for example when timecode/data streams are present or
programs reorder streams), `trackId` can diverge from ffmpeg's global stream
index and even land on a different audio track.

When `audioIndex` is provided, the sidecar parses all `Stream #0:<index>`
lines from `ffmpeg -i` in order, selects the `audioIndex`-th audio stream
(returning an error if out of bounds or non-audio), and passes its resolved
global stream index to `-map 0:{resolved}`. When `audioIndex` is omitted by a
legacy caller, the sidecar falls back to looking up `track` as a global ffmpeg
stream index and verifying that it is audio.

## Keep metadata about the new track

A replacement track should carry its language and name. Chapters, global tags,
and source stream statistics describe the original file. Carrying those across
once doubled the chapters in the final mux. Clearing all metadata also
removed the track's language and name in testing, so the scope of metadata
removal matters. The encoder can add fresh metadata about the output stream.

Keep timestamp alignment in integration tests. In a multi-track fixture, an
audio stream starting at 1.000 seconds came out at 1.001 seconds with libopus.
ffmpeg normalized the starting timestamp in a single-track fixture. Check
alignment against the actual source rather than inferring it from the codec.
Preserving all timestamps would also keep large absolute clock offsets in
some transport streams. Decide which time origin the output should use
before changing the default.

## Discover capabilities and test both ends

The local ffmpeg build determines which encoders and channel layouts are
available. Query it before offering choices. A bitrate default should account
for channel count, and lossless encoders need no bitrate choice. A common
compatibility issue was libopus rejecting the named layout `5.1(side)`.
Changing the mapping family did not help. Normalizing the layout did.

Use real ffmpeg to verify stream selection, timing, and metadata. A scripted
encoder can reproduce abort while reading a silent process and a late failure
after an output file exists. Waiting for another progress line once blocked
an abort for the duration of the encoder's silence. The [testing guide](testing.md#tests-on-one-side-of-a-boundary)
explains why the full workflow also needs a test.
