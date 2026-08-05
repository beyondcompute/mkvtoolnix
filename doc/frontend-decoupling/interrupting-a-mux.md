# What a stopped mux should leave behind

Nothing here is decided. It is written down because the current behaviour is
defensible only by accident, and the fix is a choice rather than a bug.

## Where it stands

`merge.run` starts mkvmerge writing **directly to the destination**. Stopping
sends SIGINT, which mkvmerge handles by sanitising what it has written
(`output_control.cpp:255`): the cues are rendered, the duration is filled in
from the largest timestamp seen, the EBML head is updated.

So a stopped mux leaves, at the path the user chose for their finished file:

* nothing at all, if it had not opened the output yet — the good case;
* otherwise a short file **that plays**, and therefore looks finished.

Running again overwrites it. That is the whole of the current design, and the
objection to it is right: a file that is not the output, wearing the output's
name, waiting to be mistaken for it. "Stop" does not mean "pause", so there is
nothing that partial file is *for*.

## The shape of the fix

**Mux into a working directory beside the destination, and move on success.**
The destination is then never a lie: it either does not exist or is complete.

```
/media/archive/.mkvtoolnix-tui-a3f2/Show.S01E01.mkv   ← mkvmerge writes here
/media/archive/Show.S01E01.mkv                        ← moved here when clean
```

A directory rather than a `.part` file, because **splitting produces several
outputs** whose names mkvmerge derives from the one it was given —
`Show-001.mkv`, `Show-002.mkv`. One temporary file cannot stand in for that; a
directory can hold whatever it produces, and everything in it moves together.

Beside the destination, not in `/tmp`, so the move is a rename within one
filesystem: atomic, instant, and no second copy of a fifty-gigabyte file.

The substitution belongs in the runner, at the moment of running. The
configuration keeps the real destination — `merge.buildOptions` has to keep
showing what the user asked for, and a `.mtxcfg` saved from a session must open
in the Qt GUI pointing at the right place.

## What happens on stop

**Discarded.** The working directory goes with the run. Nothing is left at the
destination and nothing is left beside it.

Chosen over keeping the fragment because a stopped mux is abandoned rather than
paused: nothing resumes it, and a playable partial with no way to continue it is
litter that looks like a result. Salvage remains available deliberately -- stop
without the staging and mkvmerge's sanitised output is what you get -- but it is
not what stopping means here.

The one hazard this leaves is a program that dies mid-mux: the working directory
is removed by a scope guard on the muxing thread, and nothing removes it if the
process is killed outright. It is named `.mkvtoolnix-core-<uuid>` beside the
destination, which at least says where it came from.

## Overwriting

Asked about first. mkvmerge overwrites without comment, and a destination is
usually derived from an input file's name, so the file about to be replaced is
often one that was meant to be kept. The state reports `destinationExists`, and
the front-end asks before starting.

## On pause

Worth separating, because "stop" got asked about as though it were pause.

mkvmerge has no protocol for being paused. SIGSTOP and SIGCONT would do it at
the process level — the file handle stays open, the state stays in memory, and
it resumes exactly where it was. That is a real pause and it is cheap.

What it is not is durable: it lasts only as long as the core, and quitting with
a mux paused leaves either a stopped process holding a large file open or the
same partial-output question as before. If pause is wanted, it should be
explicitly session-scoped, and quitting should ask.

**Resuming a mux across sessions is not available at any price.** mkvmerge has
no notion of continuing a previous run; it would mean muxing the remainder and
concatenating, which is a different operation with its own failure modes.
