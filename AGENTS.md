# Repository guidance

Record durable decisions and lessons. State why the choice was made, what
evidence changed it, and any limitation a future maintainer needs to know.
Keep the smallest example or measurement that makes the point unambiguous.

Give each fact one home and link to it elsewhere. Use the
[frontend notes](doc/frontend-decoupling/README.md) for architecture,
[design decisions](doc/frontend-decoupling/decisions.md) for mux/scan/encode
trade-offs, [learnings](doc/frontend-decoupling/learnings.md) for patterns
worth reusing, [the TUI guide](tui-rust/README.md) for user workflows, and
[TUI architecture and design](tui-rust/ARCHITECTURE.md) for TUI boundaries and
UI design rules. The [RPC reference](doc/frontend-decoupling/protocol.md) owns
the wire contract, [README.upstream.md](README.upstream.md) keeps the upstream
MKVToolNix README, and the [justfile](justfile) owns the fork command
repertoire (put new runnable workflows there; keep `Rakefile` for C++ build
targets and existing `tests:*` suites, checked for two-way drift by
`rake tests:source`).

Link to code and tests for implementation details. Document observable
behavior, invariants, and reproducible commands where readers need them.
Remove superseded guidance when behavior changes. Use Git history for old
plans and investigations, and keep proposals clearly marked.

## Running apps and tests

Agents may run `mkvtui` or `mkvtoolnix-gui` in real interactive mode when a task
calls for it. Prefer `--preview`, `--once`, `--inspect` or `just test-*` when a
non-interactive check suffices. When launching interactive `mkvtui`,
`mkvtoolnix-gui` or headless `mkvtoolnix-core` / `mtx-encode` directly outside a
test runner, bound the run with an explicit timeout or drive exit cleanly (`q`,
`Ctrl+C`, `SIGTERM` or closing stdin) rather than relying on broad `pkill`. See
[process lifetimes in tests](doc/frontend-decoupling/testing.md#process-lifetimes-in-tests).
