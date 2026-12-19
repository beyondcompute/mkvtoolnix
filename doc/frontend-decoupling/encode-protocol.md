# Encoder RPC reference

`mtx-encode` uses JSON-RPC 2.0 with the
[same framing as the core](protocol.md#framing).
[Shared Rust message types](../../encode-protocol/src/lib.rs) define the wire
shapes. See [re-encoding decisions](decisions.md#re-encoding-ffmpeg-sidecar)
for the design and its limits.

## Handshake

| method | answers |
|---|---|
| `core.hello` | `{protocol, version, capabilities}` |
| `core.shutdown` | `{stopping}`. Stops any encode and shuts down. |

`mtx-encode` speaks protocol revision `2` independently of `mkvtoolnix-core`'s
protocol revision. If `mkvtui` encounters a missing or incompatible
`mtx-encode`, it disables re-encoding with an explanation while project
editing and muxing remain available. Baseline capabilities are `encode`,
`passthrough`, `notifications`, and `downmix`.

## Discovery

| method | answers |
|---|---|
| `encode.probe` | `{available}`, plus `version` and `path` when ffmpeg is available |
| `encode.encoders {detailed?}` | `{encoders}` containing entries with `name`, `description`, `common`, `lossless`, and optional `capabilities` (`layouts`, `sampleRates`, `sampleFormats`). Capabilities are probed for `common` encoders by default and for all encoders when `detailed` is `true`. |
| `encode.source {source, selector}` | `{channels, bitrate, durationMs, layout?, sampleFormat?, bitsPerSample?, sampleRate?, lossless?}`. Unknown values can be null or omitted. Bitrate is in bits per second; sample rate is in Hz. |

The encoder list is filtered against a curated Matroska allowlist of encoders
that write native `A_*` CodecIDs (`libopus`, `flac`, `libfdk_aac`, `aac_at`,
`aac`, `libmp3lame`, `alac`, `ac3`, `eac3`, `libvorbis`, `wavpack`, `alac_at`,
`ac3_fixed`, `mp2`, `mp2fixed`, `tta`, `pcm_s16le/be`, `pcm_s24le/be`,
`pcm_s32le/be`, `pcm_f32le`, `pcm_f64le`), excludes experimental encoders, and
places common encoders first. For Matroska/WebM inputs with a positive start
timestamp (`start > 0`), `encode.source` subtracts `start` from FFmpeg's
segment `Duration` so `durationMs` reflects actual track length for progress
reporting. An unavailable `ffmpeg` is a valid `encode.probe` result.

## Encoding

| method | answers |
|---|---|
| `encode.run {source, selector, output, codec?, bitrate?, channels?, durationMs?}` | `{started, arguments}` |
| `encode.abort` | `{stopping}` |
| `encode.state` | `{encoding}` |

Optional `channels` requests an explicit downmix (`1` for mono, `2` for stereo, `6` for 5.1)
using FFmpeg `aresample=ochl=<layout>:rematrix_maxval=1.0`; omitting `channels`
preserves the source channel layout without silently dropping LFE or remapping
speaker roles (and refuses unsupported layouts or unknown layouts on constrained
encoders). `encode.run` refuses `channels` with stream copy (`codec` omitted),
unsupported channel targets, downmixing without a known named source layout
(and `binaural`, which `swresample` cannot downmix directly),
same-channel or upmix requests (`target >= source`), unknown/unlisted/untrimmed
encoder names, malformed or non-positive `bitrate` values, non-table AC-3
bitrates (`ac3`/`ac3_fixed`, minimum `64k` for surround) and MP2 bitrates
(`mp2`/`mp2fixed`, MPEG-1/MPEG-2 tables), out-of-range `libopus` (`500` bps to
`256k/ch`), `libvorbis` (`<= 500k` / `250k/ch`), and `libmp3lame`
(`64k`/`160k`/`320k` by sample rate) bitrates, lossless encodes that would
truncate a **lossless** source's bit depth or floating-point precision (e.g.
lossless `s32` / `fltp` into `flac` or `alac`, or 24-bit into `alac_at`; lossy
decoders emitting `fltp` are allowed), `durationMs: 0`, and `bitrate` on stream
copy or lossless encoders.

When a source sample rate is not in an encoder's discrete `sampleRates` set,
FFmpeg negotiates the nearest supported rate (breaking exact distance ties by
the encoder's declared list order, matching `libavfilter`); `encode.encoders`
exposes `sampleRates` so clients can surface resampling notices or warnings
before starting the job.

Both `encode.source` and `encode.run` require a single tagged `selector`
object (`kind` tag, unknown fields rejected):

- `{"kind": "audio-ordinal", "index": <u64>}` — zero-based ordinal among audio
  streams in `ffmpeg -i` (used on containers such as Matroska and MP4 where
  data/timecode streams or non-zero track IDs can shift global indices).
- `{"kind": "mpeg-ps", "streamId": <u64>, "subStreamId"?: <u64>}` —
  container-native PES stream identity for MPEG program streams (`.vob`/`.mpg`;
  `subStreamId` required for private stream `0xbd`).
- `{"kind": "mpeg-ts", "streamId": <u64>, "codec"?: <string>}` —
  container-native PID identity for MPEG transport streams (`.ts`/`.m2ts`;
  normalized `codec` disambiguates coupled streams sharing a PID such as
  Blu-ray TrueHD + AC-3).

The sidecar refuses absent, malformed, ambiguous, or unknown-`kind` selectors
(`-32602`) and never falls back from a failed container-native match to
positional selection. See
[stream identity](decisions.md#identify-the-stream-before-converting).

Omit `codec` to copy the stream, and omit `bitrate` for lossless encoders. A
caller-supplied `durationMs` sets the basis for percentage progress; otherwise
the sidecar uses the duration reported by `ffmpeg`, when available.

Each sidecar runs one encode at a time. The output path must not already exist,
and a failed or aborted encode cleans up its output. The merge project is
updated separately through the [core](protocol.md#files-and-tracks).

## Notifications

| notification | payload |
|---|---|
| `encode.progress` | `{percent, outTimeMs?}`. The percentage can be null while encoding continues. |
| `encode.finished` | `{status, …}`. With `ok`, includes `output` and `bytes`. With `failed`, includes `error` and may include `exitCode`. With `aborted`, no output is returned. |

Use `encode.state` to refresh the running flag if a notification is missed.

## Errors

| code | meaning |
|---|---|
| `-32602` | invalid parameters or any planning/validation refusal (unknown encoder, illegal bitrate, unsupported layout or downmix, lossless bit-depth truncation, bad selector, `durationMs: 0`) |
| `-32010` | `ffmpeg` is unavailable or a capability probe (`-codecs`, `-encoders`, `-h encoder=`) failed |
| `-32011` | there is no active encode to stop |
| `-32012` | an encode is already running |
| `-32013` | the sidecar could not reserve the output path |

Standard JSON-RPC errors also apply.
