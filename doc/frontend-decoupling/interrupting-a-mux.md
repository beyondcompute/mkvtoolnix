# What a stopped mux leaves behind

Built, and this is the reasoning it came out of. `mux_runner.cpp` is the code.

## What it used to do

`merge.run` started mkvmerge writing **directly to the destination**. Stopping
sends SIGINT, which mkvmerge handles by sanitising what it has written
(`output_control.cpp:255`): the cues are rendered, the duration is filled in
from the largest timestamp seen, the EBML head is updated.

So a stopped mux left, at the path chosen for the finished file:

* nothing at all, if it had not opened the output yet — the good case;
* otherwise a short file **that plays**, and therefore looks finished.

Running again overwrote it. The objection is the one that decided this: a file
that is not the output, wearing the output's name, waiting to be mistaken for it.
"Stop" does not mean "pause", so there is nothing that partial file is *for*.

## What it does now

**Muxes into a working directory beside the destination, and moves on success.**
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

The substitution is made in the runner, at the moment of running, and nowhere
else. The configuration keeps the real destination — `merge.buildOptions` has to
go on showing what was asked for, and a `.mtxcfg` saved from a session must open
in the Qt GUI pointing at the right place.

Moving into place is a transaction rather than a rename. Splitting produces
several files and they must all arrive or none: an existing destination is moved
aside as `.mkvtoolnix-core-backup-<transaction>-<name>` first, the new files are
moved in, and the backups are removed only when every one of them has landed. A
failure part-way puts the backups back.

## On stop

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
