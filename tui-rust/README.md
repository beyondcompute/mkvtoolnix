# mtx-tui

A terminal front-end for MKVToolNix, driving `mkvtoolnix-core` over JSON-RPC.

```sh
rake tests:tui                     # clippy, then the tests
cd tui-rust && cargo test          # tests alone
cargo run -- --preview --size 120x30   # look at a layout without running the app
cargo run -- --keys                # see what key combinations this terminal delivers
```

Clippy lints are **denied**, not warned: `Cargo.toml` sets `clippy::all` to deny, so
a lint fails the build. That is deliberate — clippy went unrun for the first
several commits here simply because nothing made it run, and a warning nobody
reads is a warning that accumulates.

## The rule this crate is built around

**No merge logic lives here.** Every rule about what a configuration means —
which properties apply to which track type, what an appended track inherits,
how a destination is derived, what the command line should be — stays in the
C++ core and is reached over the protocol.

That is not tidiness. The whole point of the sidecar is that there is exactly
one implementation of the merge logic; a second one in Rust would drift from it
silently, and the corpus can only defend the C++ side. So when this front-end
needs a rule, the rule gets added to the core.

The concrete shape of that discipline:

- The property editor is rendered from `merge.trackSchema`, so "default duration
  is video-only" is something the core says rather than something this crate
  knows.
- State is **replaced** from what a mutating call returns, never patched
  locally. Patching would mean knowing that excluding a parent excludes its
  appended children, that adding files recomputes the title and the
  destination — every one of those is a rule.
- Applied values are displayed, never requested ones. Asking to set a language
  to `ger` stores `de`, and echoing the request would show a configuration that
  does not exist.

## What is here

| | |
|---|---|
| `src/core/framing.rs` | the `Content-Length` wire format, with the server's exact tolerances |
| `src/core/client.rs` | the child process, id correlation, and notifications arriving mid-request |
| `tests/against_the_real_core.rs` | the same protocol against the real binary, skipped when it is not built |

## Two things worth knowing before changing the client

**Threads, not async.** One pipe, one request outstanding, and only `merge.run`
takes longer than a millisecond. An executor exists to interleave many I/O
operations; there is one here.

**The id-correlation check in `call` cannot be falsified by a test.** With a
single request outstanding the id always matches, so removing the check passes
the entire suite — verified by trying it. It is defence against a future that
pipelines requests and against a server bug, and what *is* tested is that the
reader reports the id it actually saw, so a mismatch is detectable at all.
