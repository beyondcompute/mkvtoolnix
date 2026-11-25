# `mtx-encode`

Audio re-encoding sidecar using `ffmpeg`, for frontends that already speak
`mkvtoolnix-core`’s JSON-RPC protocol.

```sh
cargo test -p mtx-encode
cargo run -p mtx-encode -- serve    # JSON-RPC over stdio (same framing as mkvtoolnix-core)
```

## Process boundary

`mtx-encode` runs as a separate process so `mkvtoolnix-core` stays strictly a
wrapper around upstream MKVToolNix (keeping differential checks against the Qt
GUI clean) while avoiding duplicated `ffmpeg` logic across frontends. See
[re-encoding decisions](../doc/frontend-decoupling/decisions.md#re-encoding-ffmpeg-sidecar).

## Scope

- **Does not modify merge configurations.** It reads one input file and writes
  an encoded output file; the frontend adds the output to the merge, deselects
  the original track, and positions the replacement via `mkvtoolnix-core`.
- **Queries the local `ffmpeg` build.** Supported encoders come from
  `ffmpeg -encoders` at runtime rather than a hardcoded list.
