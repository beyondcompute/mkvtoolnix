# Frontend boundaries

This crate is both a terminal application and the first client of
`mkvtoolnix-core`. A future graphical, web or other frontend should be able to
use it as an executable account of how the protocol is consumed without having
to inherit terminal concepts such as rows, panes and key bindings.

The short version is:

- the protocol and the core's state are the cross-frontend contract;
- commands and structured outcomes are potentially reusable frontend support;
- navigation, selection, layout and wording belong to each frontend.

The TUI is already a good **behavioural reference**. It is not yet intended to
be a stable library that another frontend imports. Keeping those two claims
separate prevents `pub` visibility added for tests from accidentally becoming
an API promise.

## The boundary that matters

All merge semantics stay in `mkvtoolnix-core`. A frontend sends an intention,
adopts the state returned by the core and presents what the core actually
applied. It does not predict applicability, patch dependent fields locally or
infer success from a requested value.

The language-neutral contract is the JSON-RPC surface documented in
[`../doc/frontend-decoupling/protocol.md`](../doc/frontend-decoupling/protocol.md).
That document is checked against the core's dispatch table. It is a stronger
foundation for another frontend than Rust source reuse, especially if that
frontend is written in C++, Go or TypeScript.

Stable object ids are part of that contract. Displayed positions are not. A
frontend may map a track id to a table row, tree index or selected object, but
it must not let one of those presentation indices escape as object identity.
Every adopted state can reorder or rebuild the displayed collection.

The current headless core reuses upstream's mux engine, defaults, and project
serializer. That keeps upstream syncs focused on shared behavior. If we
experiment with a Rust core component, project editing and Undo are one
bounded slice with the real-core history tests as a reference. Scan worker
orchestration is a separate slice with TLA+ counterexamples and deterministic
RPC replays. Either experiment can run behind the existing protocol and use
the C++ reader. Source-level contracts and concurrency tests could add evidence
about a Rust implementation, while the model records shutdown and progress
assumptions. [Scan model scope](../tests/model-checking/README.md)

## What another frontend should reuse

| Concern | Intended treatment |
|---|---|
| JSON-RPC framing, correlation and notifications | Reuse directly when the language permits, otherwise implement the protocol |
| Message declarations (`wire`) | Reuse or generate; they are the protocol in one file, checked against its documents by `tests/documented_protocol.rs` |
| Wire state and capability shapes | Reuse or generate equivalents |
| Semantic commands such as set-track, move-tracks and mux | Share as a vocabulary, not as buttons or keys |
| Applied values and structured refusal reasons | Consume in every frontend |
| Protocol fixtures and behaviour scenarios | Share across languages as conformance tests |
| Human-readable formatting | Share only when product consistency requires identical wording |
| Pane navigation, row arrangement and viewport state | Keep TUI-specific |
| Key and mouse routing | Keep TUI-specific |
| Terminal layout, cell width, glyphs, colours and theme detection | Keep TUI-specific |

In particular, the TUI's navigation is useful evidence about interaction
invariants, not a generic navigation engine. A GUI will naturally have a
selection model, inspectors, menus and model indices of its own.

## Module direction

The intended dependency direction inside this crate is:

```text
model       command       wire
  ^            ^           ^
  |            |           |
layout <----- app <----- keys / mouse / main
  ^            ^
  +----- ui ---+

core/client <----- session -----> app        (temporary coupling)
```

The names in that sketch mean:

- `model` mirrors decoded protocol state. It may provide safe accessors over
  awkward wire shapes, but must not depend on panes, columns or terminal types.
- `command` describes intentions that cross a process boundary. It must not
  know which gesture produced one.
- `wire` is how those intentions are *said*: one declaration per method, carrying
  its dispatch name, its parameters and the shape of its answer. Deliberately not
  `command` -- an intention and a message are not the same shape, and folding them
  together would put the protocol's spelling into the vocabulary the front-end
  thinks in. Nothing above it may build a request by hand; `Client::ask` is the
  only way one leaves, which is what makes a field name checkable at all.
- `layout`, `app`, `keys`, `mouse`, `theme` and `ui` are the TUI. Clean
  separation among them is valuable for tests, but does not make them a shared
  GUI abstraction.
- `core/client` owns transport mechanics, not application state.
- `session` currently executes commands and mutates `App`. This is the main
  remaining obstacle to direct reuse by a second Rust frontend.

Some presentation helpers still live on model types: descriptions, detail
strings, facts, glyphs and human-readable sizes. They do not encode merge
semantics, so this is safe, but it makes `model` a display-shaped model rather
than a clean wire DTO module. Moving them is useful only when another consumer
needs a different presentation; doing it speculatively would create churn
without changing behaviour.

## The extraction to make when a second frontend starts

Do not begin by generalising panes or splitting the repository into crates.
First introduce one headless controller seam:

```text
Backend::execute(Command) -> Outcome

Outcome {
    state,
    notices,
    events,
}
```

`Backend` can be implemented by the current JSON-RPC client. `Outcome` should
carry structured facts rather than status-line prose: a GUI may use a toast, a
dialog or localized text where the TUI uses one line. The TUI then adopts the
outcome into `App`; another frontend adopts it into its own state.

That change entails making `session` return state and events instead of taking
`&mut App`. It should be done with a real second consumer in view, because that
consumer will reveal whether the interface needs synchronous calls, async
completion, cancellation or streaming.

After that, and only where it pays for itself:

1. Separate raw wire DTOs from presentation projections.
2. Move shared formatting behind an explicit product-level formatting module,
   leaving terminal-only glyphs and cell measurements in the TUI.
3. Split `app.rs` by TUI responsibility (`navigation`, `editing`, `encoding`,
   `viewport`) without changing its public role.
4. Add language-neutral JSON command/state fixtures that both frontends run.

## Rules for changes now

Small changes should make the future seam clearer without inventing its API:

- keep dependency arrows pointing toward data and commands, never toward the
  renderer;
- put a new semantic request in `command`, not in a key handler or widget;
- identify files and tracks by core id across state replacement;
- keep visible-row projections in the TUI and test that rendering, navigation
  and hit-testing use the same projection;
- return structured core facts for new outcomes, and turn them into prose at
  the presentation edge;
- resist abstractions whose only caller is the hypothetical GUI.

This leaves the inexpensive decisions reversible while preserving the one
decision that is expensive to recover later: a single authoritative
implementation of merge behaviour behind a language-neutral protocol.
