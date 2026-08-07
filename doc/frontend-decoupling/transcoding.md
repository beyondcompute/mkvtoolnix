# Re-encoding a track

Built: `encode-rust` is the sidecar, `e` is the key, and
`encode-rust/tests/against_ffmpeg.rs` drives it against a real ffmpeg. This is the
reasoning it came out of, and the hazards that are still hazards -- the first
section is one of those rather than a solved problem.

## The one number that means two things

`encode.run`'s `track` is an **ffmpeg stream index** -- it becomes
`-map 0:{track}` -- and the front-end sends **mkvmerge's track id** for it. For
Matroska those agree, because both enumerate the Tracks element in order, and that
is why this has worked since the first encode. It is not guaranteed for every
container, and the failure is quiet in the worst case: the index lands on a
different stream and the wrong track is re-encoded and put in place of the one that
was chosen.

What is done about it:

* The sidecar asks ffmpeg what that index names before reserving anything, and
  refuses an index that is not audio -- with the kind in the message, so the
  reason is the numbering rather than "ffmpeg failed". Covered by
  `an_index_that_names_a_video_stream_is_refused`, against real ffmpeg.
* A mismatch that lands on *another audio track* is not detectable from either
  side. Both see an audio stream; neither can say which was meant. ffmpeg has no
  selector that carries identity -- `0:a:1` is positional too -- and comparing
  channel counts is not conclusive, because mkvmerge reports the container's and
  ffmpeg the decoded stream's, which legitimately differ on DTS-HD MA and TrueHD.

So it is a named residual rather than a solved problem, which is the honest state
of it. If it ever bites, the fix is a hint in the request -- the codec the
front-end believes it is asking about -- and a refusal when the stream disagrees.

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

## Where the code would live: neither of the two things that exist

Not in `mkvtoolnix-core`. What makes that binary worth anything is that it is
*nothing but* mkvtoolnix -- every line in it mirrors or reuses upstream, which
is the only reason `differential.rb` can say "this agrees with the real Qt item
models" and the corpus can say "this is faithful". Put ffmpeg in there and those
claims stop being true of the whole: it becomes a media tool that happens to
contain mkvtoolnix, and there is no longer a clean sentence describing what it
is.

Not in the front-end either -- though not for the reason the Rust crate's own
rule gives. "Run ffmpeg with these arguments" is genuinely not a *merge* rule,
so "no merge logic here" does not forbid it. The objection is the principle
underneath that rule: **one implementation**. Put it in the TUI and the next
front-end writes it again, differently, and nothing detects the drift.

So a third thing: a second sidecar, same framing and same JSON-RPC shape, with
its own capabilities and its own tests.

    mtx-tui --+-- mkvtoolnix-core    merge rules, muxing, the configuration
              +-- mtx-encode         ffmpeg: what can be encoded, and doing it

This is the shape editors settled on for the same reason -- LSP, DAP and
formatters are separate servers rather than features of one.

### The seam that keeps them apart

Encoder delay *is* mkvtoolnix domain, because it is a muxing correction -- and
it is already there: `delay` is one of the sixteen properties `merge.setTrack`
accepts. So the encoder reports the delay it introduced, as a number, and the
front-end sets it through the core. No new rule on either side, and neither
learns about the other.

### What the front-end then owns

A workflow, not a rule:

    transcode           the file
    merge.addFiles      it joins the configuration
    merge.setCopy       the original's tick comes off
    merge.moveTracks    the substitute takes its place
    merge.setTrack      {delay} from what the encoder reported

Every step is a call that exists, and the TUI already composes calls exactly
like this.

### The costs, stated rather than discovered

* Two processes to spawn, watch and shut down.
* A second protocol surface to keep documented -- `protocol.md` gains a sibling,
  and the drift test that keeps it honest gains one too.
* **The front-end owns the partial failures.** Transcode succeeds and the add
  fails; the add succeeds and the reorder fails; the user quits between the two.
  Today every operation is one call that either happened or did not. This is the
  first that is several, and "what is left behind when it stops halfway" is the
  same question that `interrupting-a-mux.md` had to answer for muxing -- worth
  answering before building, not after.

## What it looks like from the front

Decided, and worth writing down because it is what the workflow is for.

**Initiated on a track, confirmed with options, then it goes.** Nothing blocks:
the mux already runs in the background and this is the same arrangement.

**If it fails, it failed.** Nothing changes -- the original track is still
ticked, still the one that will be muxed -- and the error is shown rather than
swallowed. That is the whole error handling, and it is enough because the
front-end changes nothing until the encoder says it worked.

**The result is a file, and joins the Files pane as one.** It is a file; there is
nowhere else it could honestly go, and `merge.addFiles` puts it there for free.

**And it holds the track, not the film it came out of.** ffmpeg's defaults are
built for converting a file, so the obvious command line brings across everything
that describes the whole thing:

| | |
|---|---|
| chapters | refused with `-map_chapters -1` |
| the file's title and segment tags | refused with `-map_metadata:g -1` |
| the source's statistics tags | cleared by name, per stream |
| the track's language and name | **kept** — the new track stands in for the old |
| attachments, other tracks | never came: only the one stream is mapped |
| ffmpeg's file-level `ENCODER` stamp | refused with `-fflags +bitexact` |
| ffmpeg's `ENCODER` on the track | **kept** — it says what made the track |

Chapters were the one that did damage rather than clutter. The produced file goes
into the mux *beside* the source it came from, so mkvmerge saw two chapter sets
and wrote both: four chapters out of a two-chapter film.

`:g` on the metadata one is load-bearing. Plain `-map_metadata -1` takes the
stream's language and name with it — verified against ffmpeg 8.1, which returns
`und` and no name — and those are the two things that must survive, because the
whole point is a track that can replace the one it was made from.

The `ENCODER` stamps are ffmpeg's own statements rather than anything carried over,
and they were left alone at first for that reason. Counting the rows changed the
answer: the produced file arrived with three — the track, a tags row and a
global-tags row — where a file mkvmerge writes has one row per track and no tags
rows at all, because it folds its statistics into a track's properties. The
file-level one is also a claim about the eventual *film*: "written by Lavf62",
which mkvmerge carries into the mux.

Only that one goes. There is no way to clear it by name — the muxer writes it after
all metadata handling, and `-metadata:g encoder=` does nothing — so it takes
`-fflags +bitexact`, whose other effect is a bare "Lavf" as the writing
application. That costs no provenance in practice, because the tag on the *track*
says `Lavc62.28.102 libopus` and is kept.

One tags row remains on the produced track and cannot be removed: the matroska
muxer writes the new track's `DURATION` whatever it is told, `-metadata:s:0
DURATION=` included — it fills its own value back in. It is true of the track in
hand, which is the line this draws: what came from somewhere else goes, what this
file has to say stays.

A track's delay survives: an audio track starting a second after its file's video
comes out starting a second in, give or take the encoder's frame granularity —
1.000s in, 1.001s out on libopus. The exception is a file whose *only* track starts
late, where that start is the file's own and ffmpeg normalises it away.

**Its track lands after the original, and the original is unticked.** Both stay
listed. That is how you compare them, and how you change your mind.

**Its size is visible**, which is usually the reason for doing this at all. A
file from ffmpeg carries no statistics tags, so per-track sizes need a scan --
`merge.measure` already does exactly that, and already reports itself in the
state.

**And the table says where it came from.** Some mark -- an arrow -- on the
derived track, pointing at the one it was made from.

That last one has nowhere to live in mkvtoolnix: a configuration has no notion
of one track being derived from another, and inventing a field for it would be
inventing a merge concept. So it is the front-end's, for the session only, as a
map from produced track id to source track id -- dropped when the configuration
is rebuilt, since `merge.open` and `merge.new` mint new ids for everything and a
remembered pairing would then point at strangers.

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
   This is the one piece that crosses the boundary, and the seam above is how:
   the encoder reports the delay it introduced, the core stores it as the
   `delay` property it already has, and mkvmerge applies it. Neither side gains
   a rule.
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

It also proves the two-process arrangement on something where a mistake costs
nothing, which is the part with no precedent here: everything so far has been one
front-end and one core.

Scope for a first cut: audio only, one encoder, no filters, defaults carried
over, and a warning where the source is already lossy.

**It is bigger than anything else built here** — undo, in-place editing and the
changed-file detector put together.
