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

Capabilities are `encode`, `passthrough`, `notifications`, and `stream-identity`.

## Discovery

| method | answers |
|---|---|
| `encode.probe` | `{available}`, plus `version` and `path` when ffmpeg is available |
| `encode.encoders` | `{encoders}` containing entries with `name`, `description`, `common`, and `lossless` |
| `encode.source {source, track, audioIndex?, streamIdentity?}` | `{channels, bitrate, durationMs}`. Unknown values can be null. Bitrate is in bits per second. |

The encoder list is queried from the local `ffmpeg`, excludes experimental
encoders, and places common encoders first. An unavailable `ffmpeg` is a valid
`encode.probe` result.

## Encoding

| method | answers |
|---|---|
| `encode.run {source, track, output, audioIndex?, streamIdentity?, codec?, bitrate?, durationMs?}` | `{started, arguments}` |
| `encode.abort` | `{stopping}` |
| `encode.state` | `{encoding}` |

For both source inspection and encoding, resolution follows three rules in order:
when `streamIdentity` is present (and advertised via `stream-identity`), the
sidecar resolves the unique matching audio stream by container-native identity
without falling back (`{kind: "mpeg-ps", streamId, subStreamId?}` or
`{kind: "mpeg-ts", streamId, codec?}`); otherwise
when `audioIndex` is provided, it selects the zero-based ordinal among audio
streams in `ffmpeg -i` (preventing mismatches on MP4 or multi-track streams where
`mkvmerge`’s `trackId` diverges from `ffmpeg`’s global stream index); otherwise
`track` is treated as a legacy zero-based `ffmpeg` stream index for `-map 0:{track}`.
See [stream identity](decisions.md#identify-the-stream-before-converting).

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
| `-32010` | `ffmpeg` is unavailable |
| `-32011` | there is no active encode to stop |
| `-32012` | an encode is already running |
| `-32013` | the sidecar could not reserve the output path |

Standard JSON-RPC errors also apply.
