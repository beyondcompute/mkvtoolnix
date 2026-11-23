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

The saved configurations and generated media from that run live in
`../gui-check-runs/`, which is git-ignored: they carry absolute paths from one
machine, the media is rebuilt by `gui_check.rb --make-kit`, and the font is a
copied system one. Only this screenshot is kept, because a modal dialog is the
one result the procedure cannot recreate as a file.

`../gui-check-runs/add-path/` holds the two older configurations used to
compare automatic naming in both input orders. The [recorded comparison](../../../doc/frontend-decoupling/README.md#the-real-gui-comparison)
explains what they established.
