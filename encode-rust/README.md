# mtx-encode

Re-encodes a track through ffmpeg, for front-ends that already speak
`mkvtoolnix-core`'s protocol.

```sh
cargo test
cargo run -- serve      # the same framing mkvtoolnix-core uses, on stdio
```

## Why this is not part of either thing that already exists

`mkvtoolnix-core` is worth what it is because it is **nothing but** mkvtoolnix:
every line mirrors or reuses upstream, which is the only reason the differential
check can say it agrees with the real Qt models. ffmpeg inside it would make it a
media tool that happens to contain mkvtoolnix.

A front-end is not the place either — not because running ffmpeg is a merge rule
(it is not) but because the next front-end would write it again, differently, and
nothing would detect the drift.

So: a third process. The full argument is in
`doc/frontend-decoupling/transcoding.md`.

## What it does not do

**It does not touch a configuration.** It reads one file and writes another. The
front-end is what adds the result to a merge, unticks the original and puts the
new track in its place — every one of those is an `mkvtoolnix-core` call, and
none of them belong here.

**It does not decide what a good encode is.** The encoder list comes from
`ffmpeg -encoders`, so it is whatever the local build supports rather than
whatever was true when this was written.
