# Evidence from the manual GUI check

`missing-audio-dialog.png` — mkvtoolnix-gui v98.0.6 on macOS, after adding a
configuration whose only audio track is excluded to the job queue.

Kept because this is the one rule in `tab_policy.cpp` whose result is a modal
question rather than saved state, so it cannot be diffed. The dialog reads:

> With the current multiplex settings the destination file will not contain an
> audio track. Do you want to continue?

which is word for word what `mkvtoolnix-core preflight` prints for the same
configuration. The buttons are "Create file without audio track" and "Cancel";
the core deliberately returns only the question and leaves the choice of
presentation to the front-end.

The saved configurations from the same run are not kept here. They contain
absolute paths from one machine, and the procedure regenerates them in a minute;
see `../GUI-CHECK.md`.
