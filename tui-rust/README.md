# `mkvtui` user guide

## Quick start

```sh
mkvtui [files…]   # or `just tui [files…]` from a checkout
```

The bottom bar always shows the keys active for the current focus.

#### Core workflow:
1. **`o`** — open files, folders, chapter XMLs or `.mtxcfg` projects (`Space` marks multiple; one chapter XML per project).
2. **Arrows** / **`Tab`** / **`f` `t` `p` `d`** — move across panes (`Files`,
   `Tracks`, `Properties`, destination).
3. **`Space`** — toggle (include/exclude a track or attachment);
   **`Enter`** edits a cell or `Properties` option (Name prompt, inline Language
   search, flags, compression); **`<` `>`** reorders files or tracks.
4. **`d`** (then **`Enter`**) — edit destination (its extension updates automatically to `.mkv`,
   `.mka`, `.mks`, `.mk3d` or `.webm`; warns inline when an output already exists and asks to overwrite once on **`m`**).
5. **`m`** — start or stop muxing; **`q`** — quit.

Press **`?`** anywhere for the full keyboard reference (generated from the keymap),
**`s`** to save a `.mtxcfg` project (suggests the last opened or saved project path,
appends `.mtxcfg` when omitted, confirms overwrite and writes atomically) and **`l`** to toggle the session message log (`PageUp`, `PageDown` or wheel scroll history; `End` jumps
to live output). Destination (`d`), Save (`s`) and Extract (`e`) all share editable
`directory` and `file name` fields (with `Ctrl+N` to create a folder and bracketed
paste for paths); clicking or pressing `Enter` on a file row fills its name without
committing immediately. If Open rejects a selection, adjust the marks and retry or
close the dialog and press **`l`** for the full paths. The log also shows
where to recover a rejected chapter edit before quitting.
Mouse clicks, row drags and scrollbars work throughout.

## Workflows and shortcuts

- **Language cell (`lang`):** Just start typing to filter languages
  (lowercase letters search instead of running shortcuts); `Up`/`Down` pick a
  match, `Enter` or moving off commits and `Esc` cancels.
- **Re-encode audio (`r`):** On an audio track, opens the three-column
  `ffmpeg`-backed encoder box (`Left`/`Right` or `Tab`/`Shift-Tab` switch
  between `codec`, `bitrate`, and `channels` panels; `Up`/`Down` or click
  selects; preselects the matching codec and exact source bitrate when keeping
  source channels, caps downmix bitrates at total source bitrate and encoder
  limits on the standard ladder, and preserves a chosen bitrate across panel
  changes; `channels` downmixes `5.1` / `stereo` / `mono`; codecs are grouped
  into lossy and lossless; `Enter` starts; `Esc` cancels; shows a `from → to` summary
  with a dedicated `lossy → lossless` warning line below) and swaps the encoded
  track in as one undo step
  ([mtx-encode](../encode-rust/README.md),
  [re-encoding decisions](../doc/frontend-decoupling/decisions.md#re-encoding-ffmpeg-sidecar)).
- **Extract (`e`):** Extracts a container’s text subtitle track (`SubRip/SRT`,
  `SubStationAlpha`, `Timed Text`, `WebVTT`, `UniversalSubtitleFormat`;
  excluding appended, standalone or bitmap subtitles), an embedded attachment
  (`@`) or original embedded chapters (`§`, Matroska XML — full hierarchy and
  metadata from Matroska sources; converted via `mkvmerge` from other
  containers like MP4, keeping titles and start times without explicit end
  times). Subtitles show their format (`SRT`, `ASS`, `SSA`, `WebVTT`, `USF`),
  list only matching files, and warn if a typed extension does not match.
  Subtitles and chapters offer **Extract** or **Extract & add**
  (imports extracted chapters as the active `§+` set); embedded attachments
  offer **Extract** with raw bytes preserved. Extract remembers its folder per
  source file. Press `e` while running to stop.
- **External editor & clearing (`x`, `Ctrl+X`, `Ctrl+U`):** `x` edits the
  selected track, chapters row (preserving XML for standalone chapter files, or
  a flat chapter list noting nested/hidden status for embedded chapters) or tags
  row (editable Matroska XML, generated statistics omitted) in `$EDITOR`;
  `Ctrl+X` edits the focused column across tracks in one batch. `Ctrl+U` clears
  a cell or option, closes a file (in `Files`), removes an added attachment or
  standalone chapters row (without deleting the file on disk) or restores
  embedded chapters, tags or attachment names
  ([metadata contract](../doc/frontend-decoupling/protocol.md#files-and-tracks)).
- **Attachments and cover art (`Ctrl+O`, `c`, `v`):** `Ctrl+O` attaches any
  file from disk (`@+` added, `@` embedded); `o` also marks common fonts,
  images and text files with `+` to attach alongside media. On an included JPEG or PNG in a
  Matroska project, `c` assigns or generates the four cover slots (poster, small
  poster, landscape, small landscape) with rename preview (**Will rename**) and
  applies as one undo step. `v` opens a read-only preview on the local desktop
  ([attachment contract](../doc/frontend-decoupling/protocol.md#files-and-tracks)).
- **Append files (`a`, `Ctrl+A`):** `a` appends files from disk; `Ctrl+A`
  toggles appended state in the `Files` pane.
- **Undo and redo (`u`, `U`):** Covers file adds/closes, appends, reorders,
  `$EDITOR` column batches, cover-art renames and completed re-encodes in one
  step (opening a `.mtxcfg` resets undo history).
- **`Properties` scrolling:** `PageUp`, `PageDown` and the mouse wheel scroll
  fields without changing cursor focus (character-set selection is not yet
  implemented).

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
| `⋮` | Row can be reordered (blank outside track order) |
| `✓` | Under **cp**: included in the output file |
| `D` / `F` | Under **def** / **frc**: default / forced flags written to output |
| Empty **frc** | Forced flag not offered on this row |
| `┃` | Divider between adjacent editable cells |
| `↳` | Track appended to the track above rather than muxed beside it |
| Gray cell | Editable cell |
| `²` / `³` / `⁺` | Source file index (`²` second, `³` third, `⁺` tenth+; first unmarked) |
| `+` | Before filename: appended to the file above (`Ctrl+A` toggles); after `@` or `§`: added attachment or external chapters |
| `▸` | Before filename: source file of the selected track (multi-file projects) |
| `↕` / `↑` / `↓` / `×` | Dragged row (`↑`/`↓` autoscrolling near edge, `×` blocked) |
| `⣾` | Beside filename: background size scan; in status bar: active or starting operation |
| `≠` | Beside filename: file on disk changed since identification |
| `▲` | Beside filename: incomplete input (truncated or sparse download) |
| `~` / `≥` | Beside destination: exact vs lower-bound size when a track is unmeasured |

Inputs marked `▲` stay openable. Muxing asks before recovering partial data
(gaps possible; completion banner marks partial); background size scans skip `▲`
inputs, and in-place re-encoding and extraction refuse them until the
download finishes.

With `~`, every selected stream and attachment is counted and output on disk is
only slightly larger (~0.24% container overhead; chapters and tags unmeasured);
`total` replaces the label when splitting is enabled. Renaming the destination
to `.webm` enables [WebM compliance mode](../doc/frontend-decoupling/protocol.md#properties).
If WebM would drop fields from your chapter XML, the banner names one of them.
Select the `§+` row to see the warning again. Choose Matroska output to keep
those fields.

## Themes and CLI options

- **`--theme dark|light|plain`** (or `MKVTUI_THEME`): Override theme detection.
  Auto-detection honors non-empty `NO_COLOR` and `TERM=dumb` (`plain`, no
  color codes), probes terminal background with a short timeout, falls back to
  `COLORFGBG` and defaults to `dark`.
- **`--isolated`**: Use a disposable per-run directory for settings and the
  identification cache instead of your real MKVToolNix configuration.
- **`--no-measure`**: Skip background per-track size scans.
- **Workspace & inspection flags:** `just tui`, `cargo run -p mkvtui --`,
  `--core PATH` (override `mkvtoolnix-core`), `--preview`, `--preview-cover`,
  `--once` / `--cursor N` / `--size WxH` / `--inspect`, `--theme-probe` and
  `--keys`.

## Further reading

- [Frontend boundaries and UI design](ARCHITECTURE.md)
- [Frontend decoupling notes](../doc/frontend-decoupling/README.md)
