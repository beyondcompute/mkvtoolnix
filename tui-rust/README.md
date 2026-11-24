# mtx-tui

A terminal front-end for MKVToolNix, driving `mkvtoolnix-core` over JSON-RPC.

[`ARCHITECTURE.md`](ARCHITECTURE.md) records which parts are a contract or a
useful reference for another frontend, which parts deliberately remain
terminal-specific, and the small controller seam to extract when a second
frontend actually begins.

```sh
rake tests:tui                     # clippy, then the tests
cd tui-rust && cargo test          # tests alone
cargo run -- --preview --size 120x30   # look at a layout without running the app
cargo run -p mtx-tui -- --preview-cover   # try the cover art dialog in a terminal
cargo run -- --keys                # see what key combinations this terminal delivers
```

In the interactive cover art preview, press `c` on an image to open the four
selectors. **Open image…** chooses a JPEG or PNG for the current slot.
**Apply** updates the preview attachments and keeps the selected images for
that session.

The Rust workspace uses edition 2024 and leaves the minimum supported version
unset. During the migration, Rust 1.100.0 built the workspace and ran Clippy
and the tests. Rust 1.95.0 passed the all-targets check.

The core owns merge rules. The TUI shows the state and applied values it
gets back. See [Frontend boundaries](ARCHITECTURE.md) for the rationale.

## Light and dark terminals

Use `--theme light`, `--theme dark`, or `--theme plain` to choose a theme, or
set `MTXTUI_THEME` for a default. `--theme-probe` reports the choice and its
source. Automatic detection honours non-empty `NO_COLOR` and `TERM=dumb`
(selecting `plain`, which emits no colour codes and distinguishes states via
modifiers), then asks the terminal for its background color with a deadline for
terminals that stay silent, falling back to `COLORFGBG` and finally dark.

Test contrast on complete foreground/background pairs. Individually
reasonable colors once produced nearly unreadable cursor and input text.
Use position or glyphs for states a user needs to distinguish, since
terminals can remap colors.

## Reading the table

```
 cp   type     codec        def frc lang detail       tags name
⋮ ✓ ♪ audio    AC-3          D┃  ┃ en  5.1 48k         2  Surround
⋮ ✓ ♪²  ↳audio AC-3           ┃  ┃ en  stereo             Commentary
  ✓ § chapters                          34 entries
```

| | |
|---|---|
| `⋮` | this row can be reordered; blank means it has no position in the track order |
| `✓` under **cp** | goes into the output file at all |
| `D` / `F` under **def** / **frc** | flags written *into* the output for players to read |
| a **frc** cell with no grey | forced is not offered on this row — see below |
| `┃` | the seam between two cells the cursor can stop on |
| `↳` | appended to the track above rather than muxed beside it |
| grey cell | you can act on it -- the lane says which cells take a keystroke |
| `²` after the type glyph | the row came from the second file, `³` the third, `⁺` the tenth or later |
| `+` before a file name | joined onto the file above rather than muxed beside it; `ctrl+a` turns it either way |
| `↕` on a row | the pointer is holding it; `↑` / `↓` means it is autoscrolling, `×` means it cannot move farther |
| `▸` before a file name | the row under the cursor came from this file; shown only when there is more than one |
| `⣾` after a file name | this file is being read, to size its tracks |
| `≠` beside a file name | the file on disk is no longer the one that was identified |
| `▲` beside a file name | part of the file is missing: truncated, or still arriving |
| `~` beside the destination | how big the output will be, with every track counted |
| `≥` beside the destination | the same sum, but a track that goes in reports no size, so it is only a floor |

An input marked `▲` can still be opened. Starting a mux asks whether to recover
the available data. Recovery may leave gaps in the output, and the completion
message identifies it as partial. The automatic size scan skips these inputs.
Wait for an active download to finish or use a stable copy before recovering it.

The columns are **fitted to the file in hand**, not to a worst case: the language
column is as wide as the widest tag present (four at its narrowest, five at its
widest, since `zh-Hans-CN` elides to `zh-H…`), the type column is as wide as the
longest word a stream carries, and `chapters` -- which is longer than any of them
-- runs on into its own empty codec cell.

Elision follows the kind of value. A basename keeps both ends and loses its
middle: the title remains at the front and the extension at the back. A full path
loses directories from the front to keep its basename. Ordinary prose loses its
end. The files pane and picker candidate lists use the basename rule; typed paths
and the destination use the full-path rule.

Arrows walk the screen vertically through **Files**, one of the two lower
columns, and the **destination**. The last lower column is remembered while the
cursor is on a full-width row: Files ↔ Tracks ↔ destination on the left, and
Files ↔ Properties ↔ destination on the right. Properties consumes Up/Down for
its fields and scrolling first, and crosses out only at its true top or bottom.
`Tab` cycles every focus stop and `Shift+Tab` cycles back. `f`, `t`, `p` and `d`
focus one directly. `Enter` changes the focused value, including the destination.

Track captions can use nearby space to line up with their columns. The header
abbreviates captions when space is tight and omits captions it still cannot
place. You can still use the column's cells without its caption.

**Forced is offered on subtitle tracks, and on any track that already has it.**
mkvmerge takes the flag on audio and video too, but it means "play this whatever
the preferences say" — a subtitle idea, the foreign-language sign in an otherwise
English film. Offering it everywhere is a cursor stop on every row for the sake of
the rare one. A flag the file already carries stays editable wherever it is: one
you can see and cannot clear is worse than one you can set by mistake.

Per row, not per session. One file with a forced audio track does not unlock the
flag on the rest — that would make a cell depend on a file elsewhere in the list,
and closing that file would take the cell away again. The cost: a *second* forced
audio track has to be set in the Qt GUI.

`┃` is the seam between two cells you can stop on, so an audio row's `def` has
none.

**copy and enabled are different things.** *Copy* decides whether the track
reaches the output at all. *Enabled* is the Matroska `FlagEnabled` element
written into the finished file, telling players whether to consider the track.
A track can be copied and marked disabled. The enabled flag has **no column at
any width** -- it is on for essentially every track, and the properties pane
shows it for the track under the cursor. It is still editable through
`merge.setTrack`, and would be the first column dropped if it ever got one.

**Which file a row came from is said twice, in two registers.** On the row itself,
a superscript beside the type glyph — `²` for the second file, `³` for the third —
which is static, costs no column (it sits in a blank the table already had) and
says it about every row at once. Nothing marks the first file, so the ordinary case
of one file carries no marks at all.

The tenth file and beyond share `⁺`. Two digits would not fit the blank, a
truncated number would be a wrong number, and widening every row for the
twenty-part recording would charge the file that has two; the properties pane names
the file exactly, one keypress away.

**And the files pane points at the one the cursor's row came from**, with `▸` in a
lane of its own at the left, so no name moves when it appears. That one follows the
cursor, which is what makes the pair work: the superscripts are the map, and the
pointer is where you are on it. Both appear only when there is more than one file.
Where the pointer meets the file cursor's own band, the band keeps the name and the
pointer keeps its glyph.

**The tags captions stick to the top** once their section scrolls past them, and
the mark they carry — keep or drop every tags row — can be pressed there. Pressing
it does not move the cursor to the row it stands for: that row is off the top, so
the list would scroll back and the mark would leave from under the pointer.

**The keys about files are drawn on the files pane**, right-aligned in its bottom
border. Captions above, keys below, and neither costs the pane a row. The status
bar gets those columns back: at eighty, moving these two out is what lets `q quit`
back onto the first line.

The bar keeps them when the pane cannot draw them — with `--borders none` there is
no border to draw in. One answer decides which of the two is drawing, because a key
advertised in neither place is a key nobody finds. On a pane too narrow to fit them
beside the overflow marks they are dropped, as the bar drops hints it has no room
for; the keys still work.

`a` greys where it stands when there is nothing to append onto, rather than
leaving. A hint that comes and goes is harder to learn than one that dims.

**A row being dragged wears a band of its own.** It is also the cursor row — the
cursor goes with what it carries — so the cursor's band cannot be what says it is
in your hand. It used to be said by two `↕` glyphs at the ends of an otherwise
ordinary row, which is a mark in a lane nobody looks at while their hand is moving.

**And the cursor holds onto the file it moves.** A file moves among its own
siblings and carries whatever is appended to it, so one step can cross two rows.
The track list had always followed its row by id; the files pane followed the row
*number*, so after one step the cursor was on some other file and the next motion
of the drag reordered that one. A drag is also counted in band places rather than
rows now — a hand resting between two rows was asking for a place the file can
never sit on, and the file went back and forth over the gap.

**The scrollbars are draggable**, in every pane that has one. Press the thumb and
the list follows the pointer; press the track and the thumb comes to you. Taking
the thumb by its middle keeps it there instead of snapping it under the pointer. A
drag that wanders off the bar goes on scrolling until the button comes up.

A held row autoscrolls in a forgiving edge zone: the pane border and its nearest
two rows. A terminal reports mouse positions in whole cells, and making the
gesture depend on one exact row left only a very narrow band that worked. Its
held mark becomes `↑` or `↓` while the edge is moving it and `×` if that
direction is refused. The overflow run at that edge strengthens to `↑↑↑↑` /
`↓↓↓↓`, or `××××` when blocked, so the feedback sits beside the
pointer rather than relying on the grip at the other end of a wide row.

**A track-table cell acts on mouse-up.** The button-down selects its row;
if a drag event follows, the gesture reorders and release does nothing else. If
the button comes up on the same row and column without a drag, that editable cell
becomes the cell cursor and does what Enter does there: a flag toggles, Name
opens its prompt, and Language takes inline typing. The row and column are one
atomic action, so refusing a nonexistent cell cannot accidentally edit the cell
that was selected before the click. This uses the terminal's own down/drag/up
distinction rather than a timing guess.

A bar is drawn *in* the pane's border, so its cells are the pane's cells too — which
is why pressing one used to select the row beside it. Bars are asked before panes
now.

Dragging moves the window; the cursor follows only as far as it must to stay on
screen. Everywhere else the cursor leads and the window catches up.

**The language list opens above the cell**, with the best match against it and the
rest reading upwards. Up walks into the list; down comes back, and at the bottom
steps out of the cell onto the next track's language — storing what was chosen on
the way, so "down, fi, down, ja" is a sentence. It only opens below on a row with
nothing over it, which needs a bare header and the first track.

**Leaving the cell stores the choice; a key that is not about the cell does not.**
Those are two different things and were one: the handler ended in "anything else
means leaving", so `U` — redo — stored the highlighted language *and* redid the last
change, one keystroke for two edits. `app::Intent` now names what each key means to
the field, in a match that is exhaustive over `KeyCode` with no catch-all, so a key
nobody has thought about is a compile error rather than a guess at the destructive
reading. `App::follow` turns an intent into "what to store" and "is the key used
up", together, in one place — and both types live in `app.rs` because the handler is
in the binary where no test reaches it, which is how the catch-all lasted.

**The field is anchored to the cell it was opened on.** It records which tracks it
is about; committing writes there, not wherever the cursor has since ended up. That
is not belt-and-braces: `Intent` covers the keyboard, and the pointer does not go
near it — a click is an `Action` dispatched straight to the table. So choosing a
language on one row and clicking another wrote it to the row you clicked, and a
click onto a cell where no language can go stranded the list with no key able to
reach it. `settle_the_field` runs once a turn, after the actions, and ends the field
as soon as the cursor is off its cell — storing, because leaving stores, and which
device did the leaving is not a difference the user made.

**The hints are buttons.** Pressing one does what the key does and nothing else —
no cursor moved, no pane focused, because pressing `o open` is pressing `o`. A dim
hint is not a target. Nor are the pairs: "arrows move" stands for two keys, and a
click cannot say which.

The pointer does not work out where they are. The bar wraps at one width and not
another, drops what will not fit, and gives its first row to a message when there
is one — so `ui::render` reports what it drew and where, and the next event reads
that. Recomputing it would be a second copy of the layout, wrong on exactly the
narrow terminals the first one is interesting on.

**Adding, closing, and un-appending media files are undoable.** Undo can
restore a closed file with its previous settings. Un-appending keeps the
file and track IDs, selections, and measurements. Opening a saved project
starts a new Undo history.

**A box takes the pointer as well as the keyboard.** Clicks belong to the box, not
to the table behind it — as the keys always have: a box takes them before the
keymap is consulted, which is why `q` types a `q` into a path.

In the open box, a click chooses the name under the pointer and the wheel walks the
list. Choosing, not opening: enter opens, and a single click that took a `.mtxcfg`
would be one stray press from discarding the session. There is no double click to
tell them apart — terminal mouse reporting has no such event, only two presses and
a clock. A click beside the box does nothing.

The file dialogs keep their controls in place while browsing or filtering,
including in empty directories. Reserving space for short lists or inline
errors leaves some blank rows and keeps the controls steady. Rendering and
hit testing share the same geometry so an empty row has no click target.

**A file being read spins after its name**, in the lane `≠` and `▲` use, because
what those say is about the file's bytes and so is this. They win it while they
have something to say: both are red, bold and permanent, and a warning that blinks
out for the few seconds a scan takes is worse than a spinner that waits.

There is a second spinner on the size caption in the table, and it is not a
duplicate: that one says a scan is running, this one says *which file* is being
read, which is the question the caption cannot answer when three files are open
and one of them is a 40 GB remux.

**Per-track sizes come from the file's statistics tags**, which mkvmerge writes
into everything it produces. A file carrying none shows nothing rather than
zero — the size is genuinely unknown without reading the file, and
`mkvinfo --track-info` is what would read it, at the cost of a pass over it.

An attachment is the exception — identification reports its size. Its row shows
that size, its file name in the name column, and its content type where a chapters
row puts its count.

**The destination's suffix follows what goes into it.** Take the video out and the
output becomes `.mka`; put it back and it is `.mkv` again. The core decides this,
as the Qt GUI does, and a destination you typed yourself is left alone.

The suffix is a label rather than a format -- mkvmerge writes Matroska whatever the
file is called -- with one exception worth knowing: `.webm` switches WebM compliance
on by itself and then refuses codecs that WebM does not allow. So renaming an output
to `.webm` is a decision; every other rename is a name.

**The number beside the destination is the tracks, not the file.** It is the sum
of what goes into the output and nothing else, so the file on disk is always a
little larger: writing a container costs something — 3.1 MB on a 1.36 GB file,
0.24%, measured — and chapters and tags report no size at all. That difference is
named here rather than hidden in a fudge factor, because it is exactly what
someone comparing the estimate with `ls -l` is looking at.

Attachments are in the sum, and were the one real hole in it: two audio tracks and
a 3 MB attachment projected 1.54 MB and muxed to 4.54 MB. Worse than the error was
the mark — a row skipped by kind is not a row whose size is unknown, so the sum
still wore `~`.

The two marks carry the distinction that matters. `~83.5GB` means every stream
that goes in was counted, so the only thing missing is the container. `≥83.5GB`
means one of them reports no size, and an unmeasured video track is most of a
file — the number is a floor, not an estimate. The scan is what turns one into
the other, so `≥` on a file with no statistics tags is usually a number that is
still arriving; with `--no-measure` it is the final answer.

**The scan runs whenever a file arrives**, not only at startup: opening,
appending and opening a saved configuration all ask for one. Which requests can
bring a file in is answered by the request (`Request::brings_files`), not
remembered at each call site.

Un-appending used to be on that list, because it closed the file and opened it
again. It moves the file now, so its sizes come with it — and the core learned to
scan appended files at the same time, which it never had: they were reachable only
through the accident of being re-added.

Asking costs nothing when there is nothing to do — the core skips a file that
states its own sizes, and one already being scanned. It reads one file at a time,
so several arriving at once is a queue rather than four passes over the disk.

When splitting is on the sum is labelled `total`: mkvmerge writes
`<base>-001.mkv` and as many more as it needs, so it is not the size of the path
it sits beside.

The path and the estimate shorten in the order they are wanted. The hints yield
first — the bar asks for room for the whole path before laying them out — then the
path elides from the front, and the estimate is dropped whole rather than cut,
since half a number is not a number.

## The words on screen

Settled after saying the same thing three different ways in three messages. The
rule underneath: **the screen's words are the reader's, the code's names are ours,
and they do not have to match.** An action called `Detach` whose hint says
`un-append` is not an inconsistency to fix.

| on screen | not | why |
|---|---|---|
| **selected** / **unselected** | ticked, checked | "tick" is unfamiliar outside British English, and there is no box to check |
| | copied | `cp` is the column's name and "copy" the key's label — both fine as labels, neither is what a person says about the thing they just did |
| **un-append** | detach, un-parent | the word for undoing what the key beside it does; `Action::Detach` keeps the code name |
| **row** | line, entry | a line of the track table, which may be a stream, chapters, tags or an attachment |
| **track** | stream | a row that plays: video, audio, subtitles, buttons |
| **file** | source, input | what the files pane lists; the thing being written is the destination |
| **destination** | output, target | the file written by the mux |
| **open** | add, import | the key is `o`; the core calls it `addFiles` and the screen does not |

"Selection" was free because nothing else on screen claims it: the open box
**marks**, the cursor is a **cursor**.

A message says what happened, then what it cost, in one line:

> appended — its tracks take the selections of the ones they join

And says only the first half when there is no cost. Un-appending answers with

> un-appended

because it costs nothing: the file moves rather than being read again, so it
keeps its selections, its place in the table and what a scan measured. The
message it used to carry — "re-read from disk, its tracks are selected again" —
was accurate, and getting rid of the thing it described was better than wording
it well.

## Mux diagnostics

Press `l` to open the message log during or after a mux. While the mux runs,
the progress bar stays visible. When it finishes with warnings, the status
bar reports the warning count. Press `l` again to close the log.

The log keeps mux warnings and errors for the terminal session, with the newest
entry at the bottom. Use Page Up, Page Down, or the mouse wheel over the log to
read older entries. Incoming messages leave a scrolled page in place. Press End
to return to the newest entry and follow incoming messages again.

## Editing track options

The Properties pane puts the less common track controls in an **Options**
section between the file facts and the read-only tags. Delay comes first, then
stretch, default duration, compression and the role/accessibility flags that
apply to that kind of track. Character set is held back until the
core exposes MKVToolNix's supported charset vocabulary; the Qt control is a
list, not a free-text field. The list comes from
`merge.trackSchema`; an audio row therefore cannot acquire a video-only field.
The tags-file path is deliberately absent—the **Tags** section describes parsed
metadata, and putting a second, unrelated meaning of “tags” beside it would be
misleading.

The field cursor stops only on editable values; labels, facts and tag lines are
not cursor positions. Up and down move between values; leaving for the track
table and returning restores the same value. At the first or last value, the
same arrows scroll into the reference text instead of jumping into another
pane. `enter` toggles a yes/no option, cycles compression or puts a caret in the
value itself for text such as delay. Enter commits text and Esc cancels it,
exactly as for a name in the track table. `Ctrl+U` clears the selected value:
text becomes empty, a flag becomes `no`, and compression returns to `default`.
The wheel and scrollbar move the surrounding reference text without changing
which value is selected; `PageUp` and `PageDown` provide the same separation
from the keyboard.

## Editing a row or column

In the Tracks table, `x` opens the selected row in `$EDITOR`, and `Ctrl+X`
opens the selected column. Saving applies the changes as one undoable edit.
The copy column works for every row type, so a batch can include tags or
chapters as well as streams.

On a chapters row, `x` opens a chapter list. Nested and hidden chapters appear
as ordinary entries with notes about their original status. The edited output
is flat. On a tags row, `x` opens editable Matroska XML. XML preserves
structures such as nested tags and binary values.

Saving either kind of edit replaces the embedded metadata for that row.
Deselecting and reselecting the row parks and reapplies the edit.
`Ctrl+U` restores the embedded metadata. Generated statistics stay out of
the editable tags list. A track whose only tag was `DURATION` can therefore
lose its tag row on remux, when mkvmerge regenerates it as a statistic.
[Metadata contract](../doc/frontend-decoupling/protocol.md#files-and-tracks)

## Attachments and cover art

Press `Ctrl+O` (**attach**) to add files as attachments. When both streams and
attachments are present, a `── attachments ──` divider separates them in the
track list. Attachments added from disk display an `@+` glyph mark, while
embedded attachments show `@`. Properties shows the disk path (`File`) for
added attachments so they stay distinct from attachments embedded in a source
container. Press `Ctrl+U` (**remove**) on an added attachment row to remove it
(undoable with `u`). Move to the **Name** cell of an added or embedded
attachment and press `Enter` to edit the filename stored in the next mux, or
press `Ctrl+U` on that cell to restore the original name. Undo and Redo work for
all three edits.

In a Matroska project, select an included JPEG or PNG attachment and press `c`
to edit the four cover slots.
**Open image…** stages a JPEG or PNG in the current slot until **Apply**.
The small slots can generate a thumbnail from the corresponding full-size
image. Review the names under **Will rename** before applying the edit.
One Undo reverses the cover edit.

Press `v` on an attachment row to open a read-only preview on the local
desktop. The action needs a graphical session. The preview outlives the TUI
because some desktop apps read it after accepting the open request.
[Attachment contract](../doc/frontend-decoupling/protocol.md#files-and-tracks)

## Deliberate divergences from the rest of mkvtoolnix

Kept here rather than only in code comments, so they are findable before someone
"corrects" one.

**Forced is not offered on every track.** `merge.trackSchema` says the flag applies
to audio, video and subtitles, and mkvmerge accepts it on all three; this front-end
offers it on subtitles and on any track that already carries it. Presentation, not a
merge rule — nothing here changes what the core will accept, and the reasoning is
under "Reading the table" above.

**Sizes say KB, MB and GB while dividing by 1024.** mkvtoolnix says KiB, MiB and
GiB — `format_file_size` in `src/common/strings/formatting.cpp`. This front-end
uses the familiar labels instead, which understates by about 2.4% at GB. That is
known and accepted: the audience is better served by a unit read without pausing
than by one defensible in a standards document. The cost is that the same file
reads as "2.3 GB" here and "2.3 GiB" in the GUI.

**Both lists reorder, with the same keys and the same drag.** `<` and `>` move
whatever the cursor is on, and the pointer picks a row up in either pane. A
file moves only within its own band, though: the core's mover carries an appended
file off the end of its parent's list and re-parents it onto the neighbour, and a
reorder should not change a relationship by accident. When that gesture is wanted it
should be its own -- a drop onto a parent, not one step too many.

**Reordering is `<` and `>`, not ctrl+arrow.** The Qt GUI uses
ctrl+arrow. Measured with `--keys` on Terminal.app: ctrl+arrow never arrives —
macOS takes it — shift+arrow arrives with the modifier stripped, and alt+arrow
decomposes into the literal bytes of its own escape sequence, so a single press
surfaces as `Esc`, `[`, `A`. Nothing that depends on a modifier reaching an
arrow key can work there.

That last point rules out a whole family of bindings: `[`, `]`, `O`, `A`–`D`,
`;`, `~` and digits can all arrive as phantom keypresses from a mangled
sequence, so binding any of them means a stray alt+arrow silently triggering it.
The angle brackets are safe, which is why reorder is there — it was `shift+K/J` for
a while, and moved because a capital is where an *inverse* belongs (`u`/`U`) and
reorder is a pair, not a verb and its undoing. See the eight rules at the top of
`src/keys.rs`, each of which is a test rather than an intention.

## Opening and saving projects

**Open and Save use the same path-entry grammar, not the same object list.** `o`
offers media, directories and configurations because each is something Open can
act on. `s` has its own "save configuration" surface and offers only directories
and existing `.mtxcfg` files; a video is not a save target and is absent. The
directory and filename are separate state and sit above a browser containing
`..`, subdirectories and existing configurations. A `Save` button sits below the
browser and is selected initially. Arrows select a browser row or the button and
Enter activates it: moving through a directory, replacing the named
configuration, or saving the filename in the shown directory. Saving supplies
`.mtxcfg` when omitted and asks for confirmation before replacement. The core
commits atomically and answers an error without removing the old file when
writing fails.

## Future work

- **Discover attachments in Open and change file roles.** Let users move a
  whole file between source and attachment roles.
- **Choose a character set.** Use a searchable selector backed by the core's
  supported character sets for text subtitles and chapters.
- **Cancel a size scan while keeping the file open.** Show that the scan was
  cancelled and let the user request it again.
- **Reload a changed input.** Preserve edits where the core can match the
  old and new tracks reliably. Report any edits that cannot be carried over.
- **Support pointer input for property edits and re-encoding.** Let users
  select an editable property or encoder option directly and give each
  click the same effect as the corresponding keyboard action.
- **Make action feedback clear.** Name successful Undo and Redo operations
  even when the changed row is offscreen. Distinguish command failures from
  routine notices, as the mux log already does.
- **Show the full key list.** Derive it from the active bindings so keys
  hidden by a narrow status bar are still discoverable.
- **Preview the mux command.** Show the arguments returned by the core before
  starting the mux.

Revisit **multi-select** when a concrete batch edit is awkward with the
row and column editors. Revisit a **queue UI** when there is a workflow
that needs managing several jobs from the terminal.

The original working notes and review are in Git at
`git show f6ce02462:tui-rust/todo.txt` and
`git show 55c8bb325:tui-rust/review.txt`.
