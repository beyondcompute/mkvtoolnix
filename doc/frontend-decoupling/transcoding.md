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

The sidecar interprets its track parameter as an ffmpeg stream index. The TUI
currently passes the mkvmerge track ID. The expected Matroska ordering agrees,
but files where the tools enumerate streams differently can map that number
to the wrong stream. The audio-type check catches a mismatch that points to
video. A mismatch that lands on a second audio stream remains a risk. When
extending support to more source formats, verify the selected stream's
identity as well as its type.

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
