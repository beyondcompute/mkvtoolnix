# `mtx-encode`'s surface

A second sidecar, speaking the same wire format as `mkvtoolnix-core`: LSP-style
`Content-Length` framing, JSON-RPC 2.0, capabilities announced rather than
implied. Why it is a third process rather than a feature of either of the two
that already exist is in `transcoding.md`.

**The declarations are in `encode-protocol/src/lib.rs`, and both ends use them.**
Unlike the core's protocol -- whose other end is C++, so the best available there
is `tests/corpus/rpc.rb` comparing two spellings after the fact -- this seam has
Rust on both sides. Renaming a field there fails to compile in `mtx-tui` and
`mtx-encode` at once, which is checked by doing it. What follows is the prose; the
crate is the part a compiler can read.

This matters more than it sounds: the sidecar used to read its parameters as
`params.get("track").and_then(Value::as_u64).unwrap_or(0)`, so a request whose
field name did not match encoded track zero -- a real track, the wrong one -- and
reported success.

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
| `encode.encoders` | `[{name, description, common, lossless}]`, the shortlist first |
| `encode.source {source, track}` | `{channels, bitrate, durationMs}` |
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

## Stopping

`encode.abort` kills the process rather than asking the reader loop to notice.

Setting a flag and letting the loop see it between lines is not enough: the loop
is blocked on ffmpeg's next line, and ffmpeg says nothing while it is working
hard. A scripted encode that paused for thirty seconds took thirty seconds to
stop, which is the same as not stopping. Killing it closes its stdout, which
ends the reader at once.

That was found by a test rather than by reading, and only because the test used
a *scripted* encoder -- see below.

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

## Which encoders, and in what order

ffmpeg lists eighty-one audio encoders on an ordinary macOS build, alphabetically,
and most of them are formats nobody chooses on purpose: ADPCM variants, G.72x
telephony codecs, sixteen flavours of raw PCM. FLAC sits about twenty entries
down, which in a front-end showing six at a time is the same as absent -- and was
reported as absent.

Two things are done about it here rather than in a front-end.

**Experimental encoders are dropped.** Position three of ffmpeg's flag column is
`X`; the native `opus` encoder is one, and ffmpeg refuses those without
`-strict experimental`. Offering one is offering a choice that fails after the
job has started.

**The rest are ordered, and marked.** `Ffmpeg::COMMON` is the shortlist, best
first: opus because it is the best lossy encoder at any bitrate and the reason
this exists, flac because lossless-without-the-size is the other half of the job,
then the ones that exist for compatibility with a receiver, a phone or a car.
Everything else follows in ffmpeg's own order with `common: false`.

Nothing is hidden. What a machine can do is ffmpeg's answer; what to show first
is a judgement, and it is made once here so that every front-end makes it the
same way -- the same bargain `prefs.languages` strikes with its `common` flag.

## What a bitrate should be

Asked here because ffmpeg is the only side that can answer it, and because the
front-end got it wrong in the way that matters: it defaulted to 128k for every
source, so a 5.1 track came out at a third of what six channels need, and the
field was free text, so nothing could say the number was bad.

`encode.source` reports the track's channel count and its current rate, parsed
out of ffmpeg's own description of the input. From those a front-end can offer a
ladder that means the same thing at every channel count -- so many kbps *per
channel*, multiplied -- capped at what the source already is, because
re-encoding lossy audio upward spends space to keep the artefacts it came with.

`lossless` on each encoder comes from `ffmpeg -codecs`, whose flag column marks
`L` for lossy and `S` for lossless and which names the encoders producing each
codec. A lossless encoder takes no bitrate: ffmpeg ignores `-b:a` for FLAC, so
offering the field was offering a control that does nothing.

## Channel layouts

`aformat=channel_layouts=...` is passed before the codec, and it is not
cosmetic. A 5.1(side) track -- which is what plenty of Blu-ray rips carry -- is
refused outright by libopus:

    Invalid channel layout 5.1(side) for specified mapping family -1.

`-mapping_family 1`, the usual advice, was tried and fails identically: the
objection is to the layout's *name*, not to the family. Converting it works, and
the list to convert to comes from `ffmpeg -h encoder=<name>`, which declares
"Supported channel layouts" for the encoders that are fussy -- libmp3lame says
mono and stereo, ac3 lists fifteen. Encoders that declare nothing, libopus among
them, get a canonical list, so 5.1(side) is normalised to the 5.1 they accept.

The channels survive it: the conversion renames a layout, and downmixes only
where the encoder genuinely cannot take them (5.1 meeting mp3).

## Threads

`-threads 0` is passed, and it is for the decoder.

Audio *encoders* are single-threaded -- libopus and libmp3lame both encode one
frame at a time, and no `-threads` value changes that. Decoding is the expensive
half when the source is lossless (DTS-HD MA, TrueHD), and that does thread.
Auto rather than a number, because ffmpeg knows how many cores there are.

## Testing it

`tests/support/fake-ffmpeg` stands in for the real one, the same trick
`tests/corpus/fake-mkvmerge` plays for mkvmerge and for the same reason: the
sidecar takes the first `ffmpeg` on PATH, so putting one earlier is enough.

It exists because the interesting behaviour is timing-dependent and real ffmpeg
is too well behaved to exercise it:

* **Stopping.** Two minutes of silence encodes to opus in half a second --
  faster than the round trip that would ask it to stop. Against the real thing
  the abort always arrives after the end, so the assertion about what a stopped
  encode leaves behind never runs, and deleting the code it checks changes
  nothing.
* **Failing late.** Real ffmpeg does not open the output until it knows it can,
  so "a failure leaves nothing" is true whether or not anything tidies up. The
  fake writes first and fails afterwards.

Both are now sabotage-checked: removing either cleanup fails exactly one test.
The real-ffmpeg tests stay, and skip when there is none -- a machine without one
is a supported machine, and that is what `encode.probe` is for.
