# Evidence from the manual GUI check

`missing-audio-dialog.png` shows `mkvtoolnix-gui` v98.0.6 on macOS after adding
a configuration whose only audio track was deselected to the job queue.

This screenshot is kept because `Tab::checkIfMissingAudioTrackIsOK()` produces
a modal prompt rather than saved `.mtxcfg` state. The prompt reads:

> With the current multiplex settings the destination file will not contain an
> audio track. Do you want to continue?

That matches `mkvtoolnix-core preflight` word for word; the buttons (“Create
file without audio track” and “Cancel”) remain a frontend presentation choice.

The saved configurations and generated media from that run live in
`../gui-check-runs/` (git-ignored because they contain machine-specific paths
and generated fixtures). `../gui-check-runs/add-path/` holds the two older
configurations used for the
[real GUI naming comparison](../../../doc/frontend-decoupling/learnings.md#3-establish-a-known-good-reference-early).
