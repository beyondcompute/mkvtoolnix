# `mtx-encode`'s surface

A second sidecar, speaking the same wire format as `mkvtoolnix-core`: LSP-style
`Content-Length` framing, JSON-RPC 2.0, capabilities announced rather than
implied. Why it is a third process rather than a feature of either of the two
that already exist is in `transcoding.md`.

**It never touches a configuration.** It reads one file and writes another.
Adding the result to a merge, unticking the original and putting the new track
in its place are `mkvtoolnix-core` calls, made by whoever is driving both.

## Handshake

| method | answers |
|---|---|
| `core.hello` | `{protocol, version, capabilities}` |
| `core.shutdown` | ends the session |

Capabilities: `encode`, `passthrough`, `notifications`. The first two are
separate on purpose — a build that can copy a stream but has no encoders is
still useful, and a front-end should be able to tell.

## Asking what is possible

| method | answers |
|---|---|
| `encode.probe` | `{available}`, and `{version, path}` when there is one |
| `encode.encoders` | `[{name, description}]` — audio encoders this build has |

Both come from the local ffmpeg rather than from a table written here, the same
discipline as the core's language vocabulary: the answer depends on something
this side cannot see, and a hardcoded list is one that is wrong on somebody's
machine.

`available: false` is an answer, not a failure. A machine without ffmpeg is a
supported machine, and a front-end should be able to say "install ffmpeg"
instead of failing at the moment somebody asks for an encode.

## Doing it

| method | answers |
|---|---|
| `encode.run {source, track, output, codec?, bitrate?, durationMs?}` | `{started, arguments}` |
| `encode.abort` | `{stopping}` |
| `encode.state` | `{encoding}` |

`codec` absent means **pass-through**: the stream is copied rather than encoded.
That is the whole path — start a process, report on it, produce a file — with no
encoder involved, which is why it was built first.

`track` is the id mkvmerge uses, which is what a front-end already holds as
`trackId`.

`durationMs` is what progress is a fraction *of*. Without it there is no
fraction, and none is reported — a thing to say rather than to guess.

`arguments` comes back so a front-end can show exactly what was run. It is the
difference between a tool that failed and a tool you can ask why.

One encode at a time. Test-and-set, so two calls in a row cannot both start one.

## Notifications

| notification | when |
|---|---|
| `encode.progress` | `{percent}`, when a duration was given |
| `encode.finished` | `{status, …}` — always, whatever happened |

`status` is `ok` (with `output` and `bytes`), `failed` (with `error`, and
`exitCode` when there was one), or `aborted`.

`encode.state` exists so that a lost notification is a missed refresh rather
than a stuck screen — the same reason the core reports `muxing`.

## What is left behind

Nothing, unless it worked.

A failed encode leaves no file: ffmpeg does not open the output until it knows
it can, and anything it did leave is removed. A stopped one is removed too — an
encode is abandoned rather than paused, nothing resumes it, and a partial file
at the path a front-end is about to be told is a result is litter that looks
like one.

**"If it failed, it failed" is a complete answer only because of this.** The
front-end changes nothing until `encode.finished` says `ok`, so a failure leaves
the original track ticked and the configuration exactly as it was.

## Errors

| code | meaning |
|---|---|
| `-32010` | no ffmpeg |
| `-32011` | nothing is running |
| `-32012` | one is already running |

Plus the standard JSON-RPC ones. An unknown method is an error the session
survives.
