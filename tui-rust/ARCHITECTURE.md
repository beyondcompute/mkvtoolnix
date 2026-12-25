# TUI architecture and UI design

`mkvtui` is both a terminal application and the first client of
`mkvtoolnix-core`. A future graphical or web frontend should be able to use it
as a behavioral reference for consuming the protocol without inheriting
terminal concepts such as rows, panes, and key bindings.

For user workflows, see [the TUI guide](README.md).

## Frontend boundaries

All merge semantics live in `mkvtoolnix-core`. A frontend sends an intention,
adopts the state returned by the core, and displays what the core applied. It
does not predict applicability, patch dependent fields locally, or infer
success from a requested value.

The language-neutral contract is the JSON-RPC surface in
[`../doc/frontend-decoupling/protocol.md`](../doc/frontend-decoupling/protocol.md),
which is verified against both the core’s dispatch table and this client.
Stable object IDs are part of that contract; display positions are not. Every
adopted state can reorder or rebuild the displayed collection, so frontends
must map IDs to rows rather than letting table indices act as object identity.

The headless core reuses upstream’s mux engine, defaults, and project
serializer. Any future Rust core experiments (such as project editing/Undo or
scan orchestration) can sit behind the same protocol and C++ reader, with the
corpus as reference constraints.

## What another frontend should reuse

| Concern | Intended treatment |
|---|---|
| JSON-RPC framing, correlation, and notifications | Reuse directly when the language permits, otherwise implement the protocol |
| Message declarations (`wire`) | Reuse or generate; verified against the protocol docs by `tests/documented_protocol.rs` |
| Wire state and capability shapes | Reuse or generate equivalents |
| Semantic commands (`set-track`, `move-tracks`, `mux`, …) | Share as a vocabulary, not as buttons or keys |
| Applied values and structured refusal reasons | Consume in every frontend |
| Protocol fixtures and behavior scenarios | Share across languages as conformance tests |
| Human-readable formatting | Share only when product consistency requires identical wording |
| Pane navigation, row arrangement, and viewport state | Keep TUI-specific |
| Key and mouse routing | Keep TUI-specific |
| Terminal layout, cell width, glyphs, colors, and theme detection | Keep TUI-specific |

## Module direction

```text
model       command       wire
  ^            ^           ^
  |            |           |
layout <----- app <----- keys / mouse / hints / runtime <--- main
  ^            ^
  +----- ui ---+

core/client <----- session -----> app        (temporary coupling)
```

- `model` mirrors decoded protocol state. It may provide safe accessors over
  wire shapes, but must not depend on panes, columns, or terminal types. (Some
  display helpers — descriptions, detail strings, facts, glyphs, sizes — still
  live on model types; move them only when a second consumer needs a different
  presentation.)
- `command` describes intentions that cross a process boundary without knowing
  which UI gesture produced them.
- `wire` declares one type per RPC method (dispatch name, parameters, reply
  shape), separate from `command` so protocol spelling stays isolated at the
  wire layer. All requests leave through `Client::ask` so field names remain
  verifiable.
- `layout`, `app` (split into flat submodules by concern), `keys`, `mouse`,
  `hints`, `runtime` (terminal event loop, command dispatch, and `$EDITOR`
  handoff), `theme`, and `ui` are TUI-specific; `main.rs` is a thin CLI
  entrypoint.
- `core/client` owns transport mechanics, not application state.
- `session` currently executes commands and mutates `App` directly, which is
  the main remaining coupling before a second Rust frontend can share it.

## Extraction seam when a second frontend starts

Do not begin by generalizing panes or splitting the workspace into more crates.
Introduce one headless controller seam first:

```text
Backend::execute(Command) -> Outcome { state, notices, events }
```

`Backend` wraps the JSON-RPC client and `Outcome` returns structured facts so a
GUI can show a toast or dialog while the TUI prints a status line. Making
`session` return `Outcome` instead of taking `&mut App` should wait until a
real second consumer reveals whether the interface needs synchronous calls,
async completion, cancellation, or streaming.

See [synchronous client and event loop](../doc/frontend-decoupling/decisions.md#synchronous-client-and-event-loop)
for why `mkvtui` stays synchronous today, what still blocks on the UI thread,
and the incremental path off it if slow storage or cancellation later requires
one.

After that, and only where needed:
1. Separate raw wire DTOs from presentation projections.
2. Move shared formatting into a product-level formatting module, keeping
   terminal glyphs and cell widths in the TUI.
3. Add language-neutral JSON command/state fixtures that both frontends run.

### Rules for changes now

- Keep dependency arrows pointing toward data and commands, never toward the
  renderer.
- Put new semantic requests in `command`, not in a key handler or widget.
- Identify files and tracks by core ID across state replacement.
- Keep visible-row projections in the TUI and test that rendering, navigation,
  and hit-testing share the same projection.
- Return structured core facts for new outcomes and format prose at the
  presentation edge.
- Avoid abstractions whose only caller is a hypothetical GUI.

## UI design principles

### Adaptive layout and elision

- **Fit columns to the active file.** The language column sizes to the widest
  tag present (4–5 cells; e.g., `zh-Hans-CN` elides to `zh-H…`), the type
  column sizes to the longest stream type and `chapters` flows into its empty
  codec cell rather than widening every row. The tags subtable’s `for track`
  column fits to the widest tags row (at least `for track` plus a 2-cell gap,
  capped at 18 cells). In the Files pane, the `container` column widens past
  its 10-cell floor only out of spare room left after the widest filename fits,
  reverting to 10 when filenames are long.
- **Match elision to value shape.** Basenames elide the middle (preserving
  title and extension); full paths drop leading directories to keep the
  basename; ordinary prose elides at the end.
- **Degrade captions and hints gracefully.** Track captions shift into adjacent
  space, abbreviate, or drop when narrow while cells remain interactive. On the
  destination bar, hints yield first, then the path elides from the front, and
  the size estimate drops whole rather than truncating digits.
- **Keep dialog controls steady.** File dialogs reserve fixed space for lists
  and inline errors so buttons do not jump while browsing or filtering;
  rendering and hit-testing share geometry so blank rows have no click target.
- **Sticky tags header.** The tags section caption pins to the top when
  scrolled past and can still be toggled in place without jumping back to the
  offscreen row.

### Contrast and visual redundancy

Test contrast on complete foreground/background pairs (individually readable
colors can fail when paired on cursor or input text). Always pair color with
position or glyphs for states users need to distinguish, because terminals can
remap colors.

### Interaction invariants

- **Pointer cells act on mouse-up.** Button-down selects the row; a drag
  reorders it (holding onto the item by core ID, constrained to band positions);
  releasing on the same row and column without dragging triggers the cell edit.
  Autoscrolling activates within a two-row plus border edge zone (`↑`/`↓` or
  `×` on the held row, strengthened to `↑↑↑↑`/`↓↓↓↓`/`××××` on the pane
  edge).
- **Scrollbars take priority.** Scrollbar geometry sits inside pane borders, so
  hit-testing checks scrollbars before panes. Grabbing the thumb preserves the
  click offset rather than snapping, and drags continue until mouse-up even if
  the pointer leaves the bar.
- **Inline language cell.** The language list opens above the cell (or below on
  a bare first row) and anchors to the cell’s tracks by ID. Leaving the cell —
  whether by keyboard or by clicking elsewhere — commits the selection, while
  unrelated global keys (such as `U` for redo) do not implicitly commit it. Key
  handling over the cell uses an exhaustive match without a catch-all.
- **Modals own input.** Dialogs capture keyboard, bracketed paste, and mouse
  events; clicking outside a dialog does nothing, and a single click in Open
  selects an item rather than immediately replacing the session.
- **Output dialogs (`d` / `s` / `e`).** Destination, Save, and Extract share
  editable `directory` and `file name` fields (starting on `file name` at the
  end of the stem, accepting typed/pasted paths with `/`, and offering `Ctrl+N`
  new directory). Clicking or pressing `Enter` on a directory row enters it;
  clicking or pressing `Enter` on a file row fills `file name` and focuses it
  without committing, so every button targets the visible name. `Enter` in
  `directory` normalizes the folder and focuses `file name` rather than
  committing. `Esc` keeps browsing local; Save remembers the last opened or
  saved `.mtxcfg`, and Extract remembers its folder per source file without
  moving Open or Save. Existing destinations warn inline (`▲`, `theme.notice`)
  and ask for overwrite consent once at mux time; blocking errors use `×`
  (`theme.alert_notice`).
- **Clickable hints.** Status-bar hints report their rendered `Rect` bounds so
  hit-testing never duplicates wrapping logic; dimmed or paired hints (`arrows`)
  are not click targets.
- **Activity indicator placement.** The per-file scan spinner `⣾` shares the
  file-status lane with `≠` and `▲`, which take priority over the spinner so
  error/incomplete warnings never blink away during a scan.

### Screen vocabulary

User-facing labels follow the reader’s vocabulary rather than internal code
names (for example, `Action::Detach` is presented as `un-append`):

| On screen | Avoided | Rationale |
|---|---|---|
| **selected** / **unselected** | ticked, checked, copied | “Tick” is regional, and there is no checkbox; `cp` and “copy” stay as column/key labels |
| **un-append** | detach, un-parent | Matches the adjacent `append` action |
| **row** | line, entry | Covers streams, chapters, tags, and attachments |
| **track** | stream | A playable row (video, audio, subtitles, buttons) |
| **file** | source, input | Listed in the Files pane (distinct from `destination`) |
| **destination** | output, target | Output file written by the mux |
| **open** | add, import | Matches the `o` key; core uses `addFiles` |

Status messages follow a single-line pattern: what happened, followed by any
side effect or cost (for example, `appended — its tracks take the selections of
the ones they join`, versus `un-appended` when no state was lost).

## Deliberate divergences from MKVToolNix GUI

Documented here so they are not “corrected” back to GUI behavior accidentally:

- **Forced flag availability.** `merge.trackSchema` permits `forced` on audio,
  video, and subtitles, but `mkvtui` offers it only on subtitle tracks and on
  rows that already carry the flag. Offering it everywhere adds an unused
  cursor stop to every audio/video row; keeping it editable when present lets
  users clear an existing flag. (A second forced audio track can be set in
  MKVToolNix GUI or via external row editing if needed.)
- **Decimal-looking size labels (`KB`, `MB`, `GB`) over binary divisors.** Like
  the rest of MKVToolNix (`format_file_size` in
  `src/common/strings/formatting.cpp`), `mkvtui` divides by 1024, but displays
  `KB`/`MB`/`GB` instead of `KiB`/`MiB`/`GiB` for readability (an understatement
  of ~2.4% at GB compared to decimal units, and identical numbers with different
  unit labels next to the GUI).
- **Band-local file reordering.** Both Files and Tracks reorder with `<`/`>` and
  pointer drags, whereas file reordering stays within its parent band rather
  than silently re-parenting an appended file onto a neighbor.
- **`<` / `>` instead of `Ctrl+Arrow` for reordering.** Measured with `--keys`
  on macOS Terminal.app, `Ctrl+Arrow` is intercepted by macOS, `Shift+Arrow`
  loses its modifier, and `Alt+Arrow` arrives as raw escape bytes (`Esc`, `[`,
  `A`). That also rules out `[` / `]` / `A`–`D` / `;` / `~` / digits as plain
  hotkeys. `<` and `>` are safe and symmetrical; `src/keys.rs` documents the
  eight keymap rules and four modal surface rules enforced by unit tests.

## Future work

- **Discover attachments in Open and change file roles.** Let users move a file
  between source and attachment roles.
- **Choose a character set.** Add a searchable selector backed by the core’s
  supported character sets for text subtitles and chapters.
- **Cancel a size scan while keeping the file open.** Show cancelled scan
  state and allow re-triggering it.
- **Reload a changed input.** Preserve edits where the core matches old and new
  tracks reliably, and report any edits that cannot carry over.
- **Pointer input for property options and re-encoding.** Allow clicking
  editable options and encoder controls directly.
- **Clearer action feedback.** Name successful Undo and Redo operations when the
  changed row is offscreen, and distinguish non-mux command failures from
  routine status notices.
- **Preview the mux command.** Display the `mkvmerge` arguments returned by the
  core before starting a mux.

Revisit **multi-select** if concrete batch edits become awkward with `x` /
`Ctrl+X`, and **queue UI** if terminal workflows need multi-job management.
