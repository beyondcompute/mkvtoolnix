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
| `↕` before a file name | the pointer is holding this row |
| `▸` before a file name | the row under the cursor came from this file; shown only when there is more than one |
| `⣾` after a file name | this file is being read, to size its tracks |
| `≠` beside a file name | the file on disk is no longer the one that was identified |
| `▲` beside a file name | part of the file is missing: truncated, or still arriving |
| `~` beside the destination | how big the output will be, with every track counted |
| `≥` beside the destination | the same sum, but a track that goes in reports no size, so it is only a floor |

The columns are **fitted to the file in hand**, not to a worst case: the language
column is as wide as the widest tag present (four at its narrowest, five at its
widest, since `zh-Hans-CN` elides to `zh-H…`), the type column is as wide as the
longest word a stream carries, and `chapters` -- which is longer than any of them
-- runs on into its own empty codec cell.

Captions are laid out over the columns rather than by them, so a cell three
columns wide can carry the word "def". A caption leans into slack, shortens when
leaning is not enough, and never leaves the column it names.

**Forced is offered on subtitle tracks, and on any track that already has it.**
mkvmerge takes the flag on audio and video too. It means "play this whatever the
preferences say", which is a subtitle idea — the foreign-language sign in an
otherwise English film — so offering it on every row is a cursor stop on every row
for the sake of the rare one. A flag the file already carries stays editable
wherever it is, because a flag you can see and cannot clear is worse than one you
can set by mistake, and because the front-end has to stay honest about a file it
did not write.

Per row, not per session: a file carrying a forced audio track does not unlock the
flag on every other row on screen. That rule would make a cell's behaviour depend
on a file elsewhere in the list, and closing that file would take the cell away
again. The cost is that a *second* forced audio track cannot be set here — the Qt
GUI is where that belongs.

The bar goes with it. `┃` is the seam between two cells the cursor can stop on, so
an audio row's `def` carries none: `D` with two blank columns after it. Drawing it
as the left cell's own right edge was tried and reverted — a mark against a cell
nobody can stop on is a mark saying nothing.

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
the mark they carry -- keep or drop every tags row -- can be pressed there. It does
not move the cursor to the row it stands for: that row is off the top, so placing
the cursor would scroll the list back to show a control already on screen, and the
tick would leave from under the pointer. A stuck header is somewhere to press, not
somewhere to navigate to.

**The keys about files are drawn on the files pane**, right-aligned in its bottom
border: its captions name its columns from the top, and these say what can be done
to what is between them. Furniture in the frame rather than a row, so the pane
spends no height on them -- and the bar gets the columns back, which is what it is
short of. At eighty columns, moving these two out is what lets `q quit` back onto
the first line.

They leave the bar only when the pane is really drawing them. With `--borders none`
there is nowhere to put them and the bar keeps them, from one answer to "who is
drawing these" rather than two -- a key advertised in neither place is a key nobody
finds. On a pane too narrow to hold them clear of the overflow marks, which own the
middle of that same line, they are dropped rather than crammed; the keys go on
working, as they do when the bar runs out of room.

A files key greys where it stands rather than leaving: `a` is dark when there is
nothing to append onto. That is the treatment global keys get, and the reason these
two are their own scope rather than contextual ones -- a hint that vanishes and
comes back is harder to learn than one that greys.

**The scrollbars are draggable.** Every pane with one: press the thumb and the
list follows the pointer, press the track and the thumb comes to you. Taking the
thumb by its middle keeps it there rather than snapping its top under the pointer,
which is the thing that makes a scrollbar feel like it is arguing. A drag that
wanders off the bar goes on scrolling until the button comes up, as every list
does.

The bar is drawn *in* the pane's border, so every cell of it is also a cell of the
pane -- which is why a press there used to select whatever row it was beside, the
one place the pointer did something other than what it was over. The bars are asked
before the panes now.

Dragging moves the window and the cursor comes along only as far as it must. That
is the opposite of everywhere else, where the cursor leads and the window catches
up, and both directions keep the same invariant: the cursor is on screen, or the
next keystroke teleports the list back to it.

**The hints are buttons.** They read as ones, so pressing a hint does what the key
does -- and only that: no cursor moved, no pane focused, because pressing `o open`
is pressing `o`. A hint that would do nothing is not a target at all; it is dim, and
a press on it is a press on the bar. The pairs are not targets either -- "arrows
move" and "shift+K/J reorder" stand for two keys each, and a click cannot say which
was meant.

Where they are is not something the pointer works out. The bar wraps at one width
and not another, drops what will not fit, and gives its first row to a message when
there is one, so the renderer reports what it drew and where -- `ui::render` hands
back a list of pressable spots, and the next event reads it. A hit test that
recomputed those decisions would be a second copy of the layout, disagreeing on
exactly the narrow terminals the first one is interesting on.

**A box takes the pointer as well as the keyboard.** While a box is on screen,
clicks belong to it rather than reaching the table behind it. The keyboard always
worked this way -- a box takes the keys before the keymap is consulted, which is
why `q` types a `q` into a path instead of quitting.

In the open box that means the list can be clicked: a click chooses the name under
the pointer and the wheel walks the list. Choosing, not opening -- enter is what
opens, as the footer says, and a single click that took a `.mtxcfg` would be one
stray press from discarding the session. There is no double click to tell the two
apart with: terminal mouse reporting has no such event, only two presses and a
clock. A click beside the box does nothing; it is neither the box's business nor
the table's.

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

An attachment is the exception: identification reports its size, because an
attached file's length is a fact about the file rather than something to be
counted through it. Its row shows that size, its file name in the name column, and
its content type where a chapters row puts its count — the codec cell is given up
so the long word "attachment" can run into it.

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

Attachments are in the sum, and were the one real hole in it: a file with two
audio tracks and a 3 MB attachment projected 1.54 MB and muxed to 4.54 MB. Their
bytes are copied in whole, which makes them a surer number than a stream's — and
the danger was not the error but the mark, since a row skipped by kind is not a
row whose size is unknown, so the sum still wore `~`.

The two marks carry the distinction that matters. `~83.5GB` means every stream
that goes in was counted, so the only thing missing is the container. `≥83.5GB`
means one of them reports no size, and an unmeasured video track is most of a
file — the number is a floor, not an estimate. The scan is what turns one into
the other, so `≥` on a file with no statistics tags is usually a number that is
still arriving; with `--no-measure` it is the final answer.

**The scan runs whenever a file arrives**, not only at startup — opening,
appending, opening a saved configuration, and detaching a file all ask for one.
It used to run once, so a file opened a minute in had an empty size column for
the rest of the session, and the sum beside the destination stayed a floor
forever. Which requests can bring a file in is a question the request answers
(`Request::brings_files`) rather than something remembered at each call site.

Asking is cheap by design: the core skips a file that states its own sizes and
one that is already being scanned, so the request costs a round trip when there
is nothing to do. It also reads one file at a time, so several arriving at once
is a queue rather than four passes over the disk.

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
| **destination** | output, target | except the key hint, which says `output` because the bar is short of columns |
| **open** | add, import | the key is `o`; the core calls it `addFiles` and the screen does not |

Two of those are worth the whole table. "Selection" was free because nothing else
on screen claims it: the open box **marks**, the cursor is a **cursor**. And the
`output`/`destination` split is a real inconsistency, kept because eight columns in
the hint bar are worth more than the word — if the bar ever has room, the hint
should say destination.

Messages say what happened and, when it cost something, what it cost — in that
order, in one line. "un-appended, re-read from disk, its tracks are selected again"
is the shape: the act, the mechanism only where it explains the cost, and the cost
in words nobody has to decode. Two earlier goes at that line named the mechanism
alone ("its ticks are the ones identification gives") and then the cost in a
register nobody speaks ("copy choices reset to defaults").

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

**Both lists reorder, with the same keys and the same drag.** shift+K and shift+J
move whatever the cursor is on, and the pointer picks a row up in either pane. A
file moves only within its own band, though: the core's mover carries an appended
file off the end of its parent's list and re-parents it onto the neighbour, and a
reorder should not change a relationship by accident. When that gesture is wanted it
should be its own -- a drop onto a parent, not one step too many.

**Reordering is shift+K and shift+J, not ctrl+arrow.** The Qt GUI uses
ctrl+arrow. Measured with `--keys` on Terminal.app: ctrl+arrow never arrives —
macOS takes it — shift+arrow arrives with the modifier stripped, and alt+arrow
decomposes into the literal bytes of its own escape sequence, so a single press
surfaces as `Esc`, `[`, `A`. Nothing that depends on a modifier reaching an
arrow key can work there.

That last point rules out a whole family of bindings: `[`, `]`, `O`, `A`–`D`,
`;`, `~` and digits can all arrive as phantom keypresses from a mangled
sequence, so binding any of them means a stray alt+arrow silently triggering it.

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

## Asked for, not built yet

Recorded here rather than left in a conversation, since each is a decision
already taken and only the work is outstanding.

**The output file name should be a cursor stop.** `d` edits it from anywhere,
which is most of what was wanted, but the cursor still cannot reach it — arrows
move between the files and tracks panes only. Note that `App::cursor_destination`
models the screen as two lists; a third stop is a change to that shape, not
another branch in the same match.

**Save a `.mtxcfg`.** Opening one works — the path field takes a configuration or
a media file and tells them apart — so this is the half that makes "start in the
TUI, finish in the Qt GUI" true, and `merge.save` is built and uncalled. It wants
a core-side fix first: `MuxConfig::save` returns void and removes the target
before writing, so a failed write destroys the configuration that was there while
`merge.save` still answers ok.

**Attachments have no key yet, and the keyspace is why.** The mnemonic letter is
`a`, which appends, and `A` reads as the same word. The scheme worth trying is that
verbs acting on a file belong to the open box rather than to the keymap -- the box
already names its act in its own title, so a third one costs no global key. See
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
