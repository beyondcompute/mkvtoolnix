# `mkvtui`

A terminal frontend for MKVToolNix, backed by `mkvtoolnix-core` over JSON-RPC.
`mkvtoolnix-core` handles track defaults, mux option generation, validation,
undo history, and running `mkvmerge` (matching MKVToolNix GUI), while `mkvtui`
displays that state and sends edits to it.

## Running

```sh
just tui [files…]                           # launch from the workspace
cargo run -p mkvtui -- [files…]            # equivalent Cargo command
just tui-preview                            # render a sample layout without starting the core
cargo run -p mkvtui -- --preview-cover     # try the cover art dialog interactively
just tui-theme-probe                        # print detected terminal theme and source
just tui-keys                               # print raw key events received from this terminal
```

Common flags:

- `--theme dark|light|plain` (or `MKVTUI_THEME`) — override automatic theme
  detection; `--theme-probe` prints the selected theme and source.
- `--isolated` — use a disposable per-run directory for settings and the
  identification cache instead of the user’s real MKVToolNix configuration.
- `--no-measure` — skip background per-track size scans.
- `--once`, `--cursor N`, `--size WxH`, `--inspect` — render one frame or
  print full track details and exit (settings and cache are isolated).
- `--core PATH` — path to `mkvtoolnix-core` (defaults to the workspace build).
- `--preview`, `--preview-cover`, `--keys` — standalone inspection modes.

## Light and dark terminals

`--theme light`, `--theme dark`, or `--theme plain` (or `MKVTUI_THEME`) sets the
color mode explicitly. Automatic detection honors non-empty `NO_COLOR` and
`TERM=dumb` (choosing `plain`, which omits color codes and uses text modifiers),
probes the terminal background color with a short timeout, falls back to
`COLORFGBG`, and finally defaults to `dark`.

## Reading the table

```text
 cp   type     codec       detail     def frc lang name
⋮ ✓ ♪ audio    AC-3        5.1 48k      D     en ┃Surround
⋮ ✓ ♪²  ↳audio AC-3        stereo             en
⋮ ✓ ¶ subs     SubRip/SRT                ┃ F┃ de ┃Forced
  ✓ § chapters             12 entries
```

| Symbol | Meaning |
|---|---|
| `⋮` | Row can be reordered (blank for rows outside track order) |
| `✓` | Under **cp**: included in the output file |
| `D` / `F` | Under **def** / **frc**: default / forced flags written into the output |
| Empty **frc** | Forced flag is not offered on this row |
| `┃` | Divider between adjacent editable cells |
| `↳` | Track appended to the track above rather than muxed beside it |
| Gray cell | Editable cell |
| `²` / `³` / `⁺` | Source file index (`²` second, `³` third, `⁺` tenth or later; first file is unmarked) |
| `+` | Before a filename: appended to the file above (`Ctrl+A` toggles) |
| `▸` | Before a filename: source file of the track under the cursor (when multiple files are open) |
| `↕` / `↑` / `↓` / `×` | Row being dragged (`↑`/`↓` autoscrolling near edge, `×` blocked) |
| `⣾` | Beside a filename: background size scan in progress |
| `≠` | Beside a filename: file on disk changed since identification |
| `▲` | Beside a filename: incomplete input (truncated or still arriving) |
| `~` | Beside destination: estimated output size with every selected track counted |
| `≥` | Beside destination: lower-bound size when at least one selected track lacks a measured size |

An input marked `▲` can still be opened. Starting a mux asks whether to recover
available data; recovery can leave gaps and marks the completion notice as
partial. Background size scans skip incomplete inputs, so wait for active
downloads to finish or use a stable copy before recovering.

The size beside the destination sums the selected streams and attachments. With
`~`, every included item is counted and the final file on disk is only slightly
larger (roughly 0.24% for container overhead; chapters and tags are unmeasured).
With `≥`, at least one included track has no size yet; background scanning
resolves `≥` to `~` unless `--no-measure` is set. When splitting is enabled, the
sum is labeled `total`.

Unless you edit the destination manually, its extension updates automatically
to match the selected tracks (`.mkv`, `.mka`, `.mks`, `.mk3d`, or `.webm`).
Renaming to `.webm` also enables WebM compliance mode in `mkvmerge`; see the
[destination extension rules](../doc/frontend-decoupling/protocol.md#properties).

## Navigation and controls

- **Pane order:** Arrow keys move vertically through `Files ↔ Tracks ↔
  destination` (left column) or `Files ↔ Properties ↔ destination` (right
  column), remembering the last lower pane while visiting `Files` or the
  destination. `Properties` scrolls its own fields before leaving at the top or
  bottom.
- **Direct focus:** `Tab` / `Shift+Tab` cycle focus stops; `f`, `t`, `p`, and
  `d` jump directly to Files, Tracks, Properties, and destination.
- **Reordering and undo:** `<` and `>` reorder the selected file or track; `u`
  and `U` undo and redo.
- **Mouse:** Click rows, cells, scrollbars, and status-bar hints directly; drag
  rows to reorder or drag scrollbar thumbs to scroll.
- **Keyboard help:** Press `?` at any time to open the live keyboard reference,
  generated from the active keymap.

## Editing tracks, options, and metadata

- **Track cells:** Press `Enter` on an editable cell (or click it) to toggle a
  flag, open the **Name** prompt, or search **Language** tags inline (`Up`/`Down`
  navigate the language popup; moving off the cell commits the choice). `Space`
  toggles **cp**; `Ctrl+U` clears the focused cell.
- **Properties pane:** Under **Options**, `Up`/`Down` move between editable
  fields, `Enter` toggles flags, cycles compression, or edits text, and
  `Ctrl+U` resets the selected option. `PageUp`, `PageDown`, and the mouse wheel
  scroll the pane without changing field focus. (Character-set selection is not
  yet implemented.)
- **External editor (`x`, `Ctrl+X`):** In the Tracks table, `x` opens the
  selected row in `$EDITOR` and `Ctrl+X` opens the selected column as one
  undoable batch. On a chapters row, `x` opens a flat chapter list (with notes
  showing original nested/hidden status); on a tags row, `x` opens editable
  Matroska XML (generated statistics such as `DURATION` are omitted). Saving
  replaces the embedded metadata; `Ctrl+U` restores it. See the
  [metadata contract](../doc/frontend-decoupling/protocol.md#files-and-tracks).

## Attachments and cover art

Press `Ctrl+O` to attach files from disk (`@+` marks added attachments; `@`
marks embedded ones). `Ctrl+U` removes an added attachment or restores a
renamed attachment’s original name; `Enter` on the **Name** cell renames it.

In a Matroska project, select an included JPEG or PNG attachment and press `c`
to assign the four cover slots (poster, small poster, landscape, small
landscape). **Open image…** stages a file in the current slot, small slots can
generate thumbnails from the matching full-size image, **Will rename** previews
resulting attachment names, and **Apply** commits the change as one Undo step.
Press `v` on an attachment row to open a read-only preview on the local desktop.
See the [attachment contract](../doc/frontend-decoupling/protocol.md#files-and-tracks).

## Re-encoding audio (`e`)

Press `e` on an audio track to open the re-encode dialog, backed by `mtx-encode`
and `ffmpeg`. Use `Up`/`Down` to choose an encoder, `Left`/`Right` to step the
bitrate (omitted for lossless codecs), and `a` to switch between the shortlist
and all supported encoders. Press `Enter` to start and `Esc` to cancel. When
finished, the encoded audio file is added to the project and swapped in for the
original track as a single undoable edit. See [mtx-encode](../encode-rust/README.md)
and [re-encoding decisions](../doc/frontend-decoupling/decisions.md#re-encoding-ffmpeg-sidecar).

## Extracting text subtitles (`e`)

Press `e` on a container's text subtitle track (`SubRip/SRT`, `SubStationAlpha`,
`Timed Text`, `WebVTT`, `UniversalSubtitleFormat`; excluding appended tracks,
standalone subtitle files, and bitmap subtitles) to open the save dialog
pre-filled with `<source>.<lang>.<ext>` (omitting `.<lang>` when unset/`und`).
Choose **Extract** to save to disk or **Extract & add** to save and attach the
extracted file to the project unselected as an undoable edit. Press `e` while
extracting to stop.

## Muxing and diagnostics (`m`, `l`)

Press `m` to start a mux (or stop a running mux). Press `l` to toggle the
message log, which keeps warnings and errors for the session with the newest
entries at the bottom. Use `PageUp`, `PageDown`, or the mouse wheel to scroll
history, and `End` to jump back to live output.

## Opening and saving projects (`o`, `s`)

Press `o` to open media files, directories, or `.mtxcfg` projects, and `s` to
save a `.mtxcfg` configuration. Saving appends `.mtxcfg` when omitted, asks
before overwriting an existing file, and writes atomically. Adding, closing,
and un-appending media files are undoable; opening a saved project clears the
Undo history.

## Further reading

- [Frontend boundaries and UI design](ARCHITECTURE.md)
- [Frontend decoupling notes](../doc/frontend-decoupling/README.md)
