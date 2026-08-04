# Re-encoding a track

Nothing here is built. This records the shape and the hazards, so that if it is
built it is not designed twice, and if it is not, the reasons are findable.

## Why it needs anything at all

**mkvmerge cannot transcode, by design.** It is a muxer: it copies streams and
rewrites containers. Every option it has about a track's contents is about how
that track is *described*, not what it contains. So "re-encode this audio track
to Opus" is outside mkvtoolnix entirely, and needs an external encoder — ffmpeg
being the obvious one.

The use case that prompted it: an AC-3 or DTS track that is larger than the rest
of the file put together, on a release that will only ever be watched on
something that would rather have Opus.

## The shape that makes it fit

A transcode **produces a file**. Everything after that is machinery that already
exists:

```
transcode.run   → writes <destination>.audio-ja.opus.mka
merge.addFiles  → the new file joins the configuration
merge.setCopy   → the original track's tick comes off
merge.moveTracks→ the substitute takes the original's place in the order
```

No new merge concepts, and the resulting `.mtxcfg` still opens in the Qt GUI as
an ordinary job pointing at an ordinary file. That is the test of whether this
belongs here at all: if the output needed a concept mkvmerge does not have, it
would not.

The original track stays in the list, unticked. It is how you compare, and how
you change your mind.

## Where the code would live

In the core, announced as its own capability, because **it is not mkvtoolnix's
domain**. A front-end must be able to find it missing — the encoder may not be
installed — and a capability string is how the protocol already says that.

Not in the job queue. That is the GUI's own on-disk `.mtxcfg` format, and
`differential.rb` checks that what the core writes loads back through
`Jobs::Job::loadJob`; an ffmpeg job is not a `MuxConfig` and would have no
business there.

`mux_runner.h` is the right *shape* to copy — run one process, stream progress,
map exit codes — but it speaks mkvmerge's `#GUI#` line protocol, so the
transcoder is a sibling of it rather than a reuse.

**Why not in the front-end.** The same reason as everything else: what carries
over from the source, and what the muxer must be told afterwards, are rules. A
second front-end would get them subtly differently, and the corpus can only
defend the C++ side.

## Defaults come almost free

Identification already reports what the source is, and it is in the state now:
`audio_channels`, `audio_sampling_frequency`, `audio_bits_per_sample`. Carrying
them over is reading what we have, not asking for it again.

What must **not** be hardcoded is the encoder list: it depends on the local
ffmpeg build. It comes from `ffmpeg -encoders`, the same discipline as
`prefs.languages` — the vocabulary lives on the side that can be right about it.

## Three hazards, in the order they will bite

1. **Encoder delay.** AAC and Opus emit priming samples, so a re-encoded track
   starts a few milliseconds off. Inaudible alone, infuriating against video.
   mkvmerge has `--sync`, so the core must compute the offset and set it — and
   this is the strongest argument for doing the whole thing next to the muxing
   rules rather than in a front-end.
2. **Lossy to lossy.** Re-encoding AC-3 to AAC loses quality twice. The interface
   has to say so where the choice is made, not in a manual.
3. **Undo.** Adding a file clears the undo stack today, because its records name
   objects by pointer. A transcode would wipe it. See `undo.h`.

## If it is built

Build the **substitution** first, with a pass-through "re-encode" that copies the
stream unchanged — same codec, same everything. That proves the whole path: run a
process, report progress, add the result, untick the original, put the substitute
in its place, and undo the lot. The encoding matrix is the last thing to add, not
the first.

Scope for a first cut: audio only, one encoder, no filters, defaults carried
over, and a warning where the source is already lossy.

**It is bigger than anything else built here** — undo, in-place editing and the
changed-file detector put together.
