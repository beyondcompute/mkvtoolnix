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

- Which properties apply to which track type is never decided here. An edit is
  sent, and `merge.setTrack` answers with `skipped` and a reason -- `appended`,
  `type-mismatch` -- which the status line reports. `merge.trackSchema` describes
  the same rules as data, for when a property editor exists to render from it.
- State is **replaced** from what a mutating call returns, never patched
  locally. Patching would mean knowing that excluding a parent excludes its
  appended children, that adding files recomputes the title and the
  destination — every one of those is a rule.
- Applied values are displayed, never requested ones. Asking to set a language
  to `ger` stores `de`, and echoing the request would show a configuration that
  does not exist.

There is exactly one place a track *type* is interpreted here: whether to offer
the reorder key and the `⋮` grip, since chapters and attachments have no
position in the track order. That is a decision about what to put on screen, not
about what a merge means, and the core still declines the move regardless of
what was offered.

## Light and dark terminals

The screen has to work on both, and a terminal front-end does not get to know
which it is in until it asks. It asks once, at startup: `theme::detect` queries
the terminal's background with OSC 11 and falls back to `COLORFGBG`. `--theme`
pins it, and `--theme-probe` prints what was chosen and why.

Everything else lives in `src/theme.rs`, as two palettes with the rules written
down beside them:

- **Ordinary text is `Color::Reset`** -- the terminal's own foreground. Absolute
  colours are wrong on one background or the other, and overriding the user's
  own choice dulls every value on screen to leave headroom for a heading.
- **Anywhere a background carries text, the theme supplies the whole style.**
  Renderers ask for an editable cell, cursor row, cursor lane, text entry,
  notice or alert rather than combining palette fields themselves. That is the
  rule with several scars: individually sound colours had produced cursor text
  at 1.32:1 and active text entry at 1.73:1 because their combinations were
  never checked.
- **Real greys, not `Modifier::DIM`.** DIM is optional and some terminals ignore
  it, and a distinction that silently fails to render is not a distinction.
- **256-colour indices, not 24-bit.** Terminal.app has no truecolor, and
  approximates an `Rgb` white into a grey. Where a literal white is wanted --
  the bar between two flag cells -- it is `Indexed(231)`, the white corner of the
  colour cube, not `Indexed(255)`, which is the top of the *greyscale ramp* and
  is `#eeeeee`.
- **The named hues are the ANSI palette**, which terminals remap to
  theme-appropriate values. They carry meaning that is nice to have, never
  meaning that is required: every distinction they draw is also drawn by a glyph
  or a position. The exception is blue, which the sixteen do not give in a form
  that survives both grounds -- navy vanishes on black, bright blue comes out
  violet -- so `glyph_blue` is per theme.

`mod contrast` in `src/theme.rs` checks both page colours and every complete
foreground/background style, and checks every tint for being visible *and* not
a slab. A terminal-defined or remappable colour cannot silently skip the test.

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
`Tab` cycles every focus stop; `f`, `t`, `p` and `d` focus one directly. `Enter`
changes the focused value, including the destination.

Captions are laid out over the columns rather than by them, so a cell three
columns wide can carry the word "def". A caption leans into slack, shortens when
leaning is not enough, and never leaves the column it names.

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

**Opening and closing files is undoable**, and a closed file comes back as itself:
the core's undo record owns what it removed, so the file keeps its id, its flags
and its place. Un-appending is a close and an open, so it costs two presses of `u`
for now -- each labelled truthfully.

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

## Editing somewhere bigger

`x` hands the row under the cursor to `$EDITOR`; `ctrl+x` hands the column the
cursor is in. Both only in the track table: a row and a column are *of it*, and
the files pane has neither.

`enter` says **change** rather than "edit", because three keys now do something a
person would call editing and a bar reading "enter edit  x row  ctrl+x column"
invites the question of which one is the real one. `enter` changes the cell under
the cursor, in place; that is the narrower word. The cursor decides what, the key decides how much — a row is one
track's sixteen properties, a column is one property down every track that has
it. Both are what the table is worst at: eleven properties have no column, and a
column is twenty cells to walk to.

No prefix key and no mode, deliberately. A prefix that is also a command has to
guess when you have stopped typing, and reading the key *release* is not
available — ordinary terminal input has no key-up, and only kitty-protocol
terminals report one.

**What comes back is applied as one thing to take back.** Twenty lines changed is
one press of `u`. The TUI submits the saved edits in one `merge.editTracks` call.
The core validates the batch and returns the resulting project state.

A column's file opens with its name in a box, because every line in one reads
`t3: yes` and five of the sixteen properties render identically. A row and the
chapters get no box: their lines are already named — `language:`, `CHAPTER01=`.

**The `cp` column is editable too.** The batch represents copy flags separately
from the properties listed in the schema. Every kind of row has a copy flag, so
dropping every tags row is one pass down a file instead of a dozen keystrokes.

**A chapters row goes to the chapters**, not to the three properties the schema
lists for one. They are flattened: a nested or hidden chapter becomes an ordinary
line, so nothing disappears, and a note above each says what it was. mkvextract's
own writer drops those instead — one chapter out of three, on a file with a
nested one and a hidden one.

The notes are ours and never leave. mkvmerge's simple parser accepts nothing but
`CHAPTERxx=` and `CHAPTERxxNAME=` lines, so the file you edit and the file it
reads are two files.

Saving chapters atomically installs the edited file and suppresses the embedded
contents. The row stays selected because the edited chapters are included. Both
sources at once is not a choice: measured, two chapters in the file plus one
edited comes out as three. The count remains visible and is drawn in the changed
value style; `Ctrl+U` on the row restores the embedded chapters.

A tags row uses the same operation. `x` edits its Matroska tags XML, the effective
counter gets the same changed treatment, and the tags table is rebuilt from the
active edited values. `Ctrl+U` restores the embedded tags.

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

## The theme is asked for, not guessed

Theme selection tries four things in order, and reports which one answered:

1. `--theme light`, if set. The CLI only accepts `light` or `dark`; a typo is an
   error rather than a silent request for automatic detection.
2. `MTXTUI_THEME=light`, if set.
3. **OSC 11** — `\x1b]11;?` — which asks the terminal what colour its background
   actually is. Answered by essentially everything modern.
4. `COLORFGBG`, a urxvt convention that a handful of terminals copied.
   Terminal.app and iTerm2 do not set it.

`--theme-probe` prints the answer and the reason, so "why is it dark" needs no
source reading.

It was COLORFGBG alone for a long time, which meant Terminal.app and iTerm2
silently got the dark theme whatever their background — through a stretch of
design work where colours were being judged against a theme the user was not in.

Three things make OSC 11 fiddly, and each is a way to get it wrong:

- The reply arrives on **stdin**, so the terminal must be in raw mode or the line
  discipline holds it until Enter and echoes it across the screen.
- A terminal that does not implement OSC 11 replies with **nothing at all**
  rather than refusing, so the read needs a deadline. A blocking read would hang
  until the user pressed a key — and would then eat that keypress.
- Components are **one to four hex digits** and terminals differ on which they
  send. `rgb:f/f/f` and `rgb:ffff/ffff/ffff` are the same white; reading the
  first as 15/65535 calls white black.

**Open and Save use the same path-entry grammar, not the same object list.** `o`
offers media, directories and configurations because each is something Open can
act on. `s` has its own "save configuration" surface and offers only directories
and existing `.mtxcfg` files; a video is not a save target and is absent. The
directory and filename are separate state and sit above a browser containing
`..`, subdirectories and existing configurations. A `Save` button sits below the
browser and is selected initially. Arrows select a browser row or the button and
Enter activates it: moving through a directory, replacing the named
configuration, or saving the filename in the shown directory. Saving supplies
`.mtxcfg` when omitted and asks for an explicit `y` before replacement. The core
commits atomically and answers an error without removing the old file when
writing fails.

## Asked for, not built yet

Recorded here rather than left in a conversation, since each is a decision
already taken and only the work is outstanding.

**Attachments have no key yet, and the keyspace is why.** The mnemonic letter is
`a`, which appends, and `A` reads as the same word. The scheme worth trying is that
verbs acting on a file belong to the open box rather than to the keymap -- the box
already names its act in its own title, so another one costs no global key. See
todo.txt; the note is there so the next key spent does not make the scheme
impossible.

**Multi-select.** `App::selected` returns one track today, and the properties pane
already says "editing N tracks" when given more than one. `merge.setTrack` takes a
list precisely so the core does the per-track type filtering, so this is a
front-end change only. It is for the files that arrive with a dozen audio tracks
and thirty subtitle tracks; below that, space is already one press per row.

**Multi-select.** `App::selected` returns one track today. `merge.setTrack` takes
a list precisely so that the core does the per-track type filtering, so this is a
front-end change only.

**`x` on a tags row edits them as XML.** The core writes that row's tags out --
filtered to the row, since `mkvextract` puts every tag in one document -- and what
comes back is handed over as `--global-tags`, or as that track's `tags` property.
Nothing here parses it: mkvmerge reads that XML and complains about it better than a
second parser would.

**What is in that document is only what you would want to change.** The `<TrackUID>`
is gone, because the option the file is handed back to supplies it; the statistics
mkvmerge writes and recomputes -- BPS, DURATION, NUMBER_OF_FRAMES, `_STATISTICS_*` --
are gone too. Neither is carried through: mkvmerge puts both back, so leaving them
out costs nothing, and a typical track's row goes from forty lines to a dozen.

The rest of `<Targets>` stays. A `TargetTypeValue` says something the option cannot,
so dropping it would be deciding a file's tagging is simpler than it is.

Still XML, and no flattening. A flat form would be friendlier, and the reason to
wait is that it cannot be lossless the way this is: a tag value may contain
newlines, may be binary, and may nest, and a name/value line holds none of those.

Tags compose the way chapters do, which is the part that has to be right. A source's
tags are copied while its row is ticked and the edited file adds more, so editing one
activates the path and suppresses the embedded tags in one core operation while the
row remains visibly selected. Deselect/reselect parks and reactivates the edit; only
`Ctrl+U` restores embedded tags. One press of `u` restores both storage halves.

**`v` hands an attachment to the desktop**, which is the one-way handover. `x` and `ctrl+x` open a text editor and read the result back;
this writes the attachment out and calls `open` / `xdg-open` / `start`, and nothing
comes back — which is why the file the core writes is read-only. Someone who marks
up an attached PDF and saves it would otherwise lose the work into a temporary file,
with no error at any point.

It needs no terminal handover at all: the launcher returns as soon as the desktop
has accepted the request. That also means it needs a desktop to hand the file to,
and **that is not a platform question** — a Mac reached over SSH is as useless as a
headless Linux box, because the file opens where the program is running rather than
where the person is. So the key is dark when `SSH_CONNECTION` is set, or when
neither `DISPLAY` nor `WAYLAND_DISPLAY` is on a platform that needs one. Dark
rather than lit and silent: `open` would succeed and show nothing.

The file goes to `paths::viewing()`, deliberately **not** the run's scratch
directory, which is deleted on exit. Some handlers keep the path and read it again
later — Font Book when the font is actually installed, Preview on save — so those
lose the file whenever the program exits, not only if you quit quickly. It outlives
the run and the operating system reaps it, which is what every mail client does with
"open attachment".

Nothing the container says about the attachment is used. See
`src/mkvtoolnix-core/attachments.h`: the name is ours and the extension is derived
from sniffing the bytes, because every desktop picks the handler by extension, so
writing it ourselves is what makes the allowlist real.
