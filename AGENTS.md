# Repository guidance

Record durable decisions and lessons. State why the choice was made, what
evidence changed it, and any limitation a future maintainer needs to know.
Keep the smallest example or measurement that makes the point unambiguous.

Give each fact one home and link to it elsewhere. Use the
[frontend notes](doc/frontend-decoupling/README.md) for architecture,
[learnings](doc/frontend-decoupling/learnings.md) for patterns worth reusing,
and the [TUI guide](tui-rust/README.md) for user workflows. The
[RPC reference](doc/frontend-decoupling/protocol.md) owns the wire contract,
and the [justfile](justfile) owns the fork command repertoire (put new runnable
workflows there; keep `Rakefile` for C++ build targets and existing `tests:*`
suites, checked for two-way drift by `rake tests:source`).

Link to code and tests for implementation details. Document observable
behavior, invariants, and reproducible commands where readers need them.
Remove superseded guidance when behavior changes. Use Git history for old
plans and investigations, and keep proposals clearly marked.
