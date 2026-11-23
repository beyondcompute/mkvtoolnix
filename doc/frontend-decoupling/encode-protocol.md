# Encoder RPC reference

`mtx-encode` uses JSON-RPC 2.0 and the [same framing as the core](protocol.md#framing).
[Shared Rust message types](../../encode-protocol/src/lib.rs) define the wire
shapes. See [re-encoding decisions](transcoding.md) for the design and its limits.

## Handshake

| method | answers |
|---|---|
| `core.hello` | `{protocol, version, capabilities}` |
| `core.shutdown` | `{stopping}`. Stops any encode and shuts down. |

Capabilities are `encode`, `passthrough`, and `notifications`.

## Discovery

| method | answers |
|---|---|
| `encode.probe` | `{available}`, plus `version` and `path` when ffmpeg is available |
| `encode.encoders` | `{encoders}` containing entries with `name`, `description`, `common`, and `lossless` |
| `encode.source {source, track}` | `{channels, bitrate, durationMs}`. Unknown values can be null. Bitrate is in bits per second. |

The list comes from the local ffmpeg, excludes experimental encoders, and
puts common encoders first. An unavailable ffmpeg is a valid probe result.

## Encoding

| method | answers |
|---|---|
| `encode.run {source, track, output, codec?, bitrate?, durationMs?}` | `{started, arguments}` |
| `encode.abort` | `{stopping}` |
| `encode.state` | `{encoding}` |

For both source inspection and encoding, `track` is the zero-based **ffmpeg
stream index**. The TUI currently supplies mkvmerge's track ID. See the
[stream identity limitation](transcoding.md#identify-the-stream-before-converting).

Omit `codec` to copy the stream and omit `bitrate` for lossless encoders.
A caller-supplied `durationMs` sets the basis for percentage progress. Otherwise
the sidecar uses the duration reported by ffmpeg, when available.

Each sidecar runs one encode at a time. The output path must be new. A failed
or aborted encode cleans up its own output. The merge project is updated
separately through the [core](protocol.md#files-and-tracks).

## Notifications

| notification | payload |
|---|---|
| `encode.progress` | `{percent, outTimeMs?}`. The percentage can be null while encoding continues. |
| `encode.finished` | `{status, …}`. With `ok`, includes `output` and `bytes`. With `failed`, includes `error` and may include `exitCode`. With `aborted`, no output is returned. |

Use `encode.state` to refresh the running flag if a notification is missed.

## Errors

| code | meaning |
|---|---|
| `-32010` | ffmpeg is unavailable |
| `-32011` | there is no active encode to stop |
| `-32012` | an encode is already running |
| `-32013` | the sidecar could not reserve the output path |

Standard JSON-RPC errors also apply.
