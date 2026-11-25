# Checking `Tab` policy rules against MKVToolNix GUI

This verification requires running MKVToolNix GUI manually. Rules in
`tab_policy.cpp` — automatic title/destination naming, copy-flag propagation,
pre-mux checks, and attachment preparation — live in `Merge::Tab` above the Qt
item models, so `differential.rb` does not cover them.

## Prepare the kit

```sh
./tests/corpus/gui_check.rb --make-kit tests/corpus/gui-check-runs/tab-policy
```

The output directory is git-ignored and holds four small `.mkv` files (~14 KB,
audio and subtitles only) plus a copied system font:

| File | Purpose |
|---|---|
| `Titled.mkv` | carries segment title `The Movie` |
| `Part.1.mkv`, `Part.2.mkv` | identical layouts so one can be appended to the other |
| `NoFlags.mkv` | every track has `FlagEnabled` off |
| `TestFont.ttf` | attachment fixture |

## Procedure

Save every `.mtxcfg` file into the run directory’s `saved/` subdirectory using
the exact names below.

**Use “Add to job queue”, never “Start multiplexing”.** Steps 4 and 6 enqueue a
real job in the GUI’s queue; delete both jobs afterward.

### 1 — Title rule (`01-title.mtxcfg`)

1. New merge tab.
2. Drag in **`Titled.mkv`**.
3. File → Save settings as… → `saved/01-title.mtxcfg`.

Checks `Tab::setTitleMaybe()`: expected title is `The Movie` and expected
destination is `The Movie.mka` (derived from the title, not the filename).

### 2 — Copy-flag propagation (`02-append-before.mtxcfg`, `03-untick.mtxcfg`)

1. New merge tab.
2. Drag in **`Part.1.mkv`**.
3. Drag in **`Part.2.mkv`** and choose **Append** (not Add).
4. File → Save settings as… → `saved/02-append-before.mtxcfg`.
5. In the track list, deselect **“Copy this track”** on `Part.1.mkv`’s **audio**
   track (the parent, not the appended track).
6. File → Save settings as… → `saved/03-untick.mtxcfg`.

Checks `Tab::onTrackItemChanged()`: deselecting a parent track must also
deselect everything appended to it.

### 3 — Attachment preparation (`04-attach.mtxcfg`)

Continue in the same tab from step 2:

1. Open the **Attachments** tab.
2. Add **`TestFont.ttf`**.
3. File → Save settings as… → `saved/04-attach.mtxcfg`.

Checks `Tab::prepareFileForAttaching()`, including the guessed font MIME type.

### 4 — At least one track enabled (`05-flags-before.mtxcfg`, `06-queued.mtxcfg`)

1. New merge tab.
2. Drag in **`NoFlags.mkv`**.
3. File → Save settings as… → `saved/05-flags-before.mtxcfg`.
4. Click **Add to job queue**.
5. Copy the newest queued `.mtxcfg` out of the job queue directory (or use File →
   Save settings as… right after, since `addToJobQueue()` mutates the tab’s
   configuration in place):

   ```sh
   cp ~/Library/Preferences/bunkus.org/mkvtoolnix-gui/jobQueue/*.mtxcfg \
      tests/corpus/gui-check-runs/tab-policy/saved/06-queued.mtxcfg
   ```

6. Delete that job from the GUI queue.

Checks `Tab::ensureAtLeastOneTrackEnabledMaybe()`, which runs on queueing and
enables the first audio and first subtitle tracks.

### 5 — Parent-excluded guard (`08-tick-appended.mtxcfg`)

Continue in the tab from step 3, where `Part.1.mkv`’s audio track is
deselected:

1. Try to select **“Copy this track”** on `Part.2.mkv`’s appended audio track.
2. File → Save settings as… → `saved/08-tick-appended.mtxcfg`.

The child track should remain deselected because its parent is excluded,
leaving `08-tick-appended.mtxcfg` identical to `03-untick.mtxcfg`.

### 6 — Missing-audio warning (`09-audio-unticked.mtxcfg`)

1. New merge tab.
2. Drag in **`Part.1.mkv`** (which contains an audio track).
3. Deselect **“Copy this track”** on its audio track.
4. File → Save settings as… → `saved/09-audio-unticked.mtxcfg`.
5. Click **Add to job queue** and verify the dialog warning that the
   destination has no audio track. Cancel it (and delete the job if created).

Checks `Tab::checkIfMissingAudioTrackIsOK()` by comparing the dialog text
against `mkvtoolnix-core preflight`. The source must originally contain an audio
track, because the default policy (`IfAudioTrackPresent`) does not warn for
audio-less inputs.

## Compare

```sh
./tests/corpus/gui_check.rb tests/corpus/gui-check-runs/tab-policy
```

The script replays each core operation from the saved starting configuration
and diffs the result. Any `DIFFERS` line indicates a discrepancy between
`tab_policy.cpp` and the GUI — unless `saved/UPSTREAM-VERSION` is older than
the current branch (for example, v100.0 changed `.ttf` MIME detection from
`application/x-truetype-font` to `font/ttf`), in which case re-run against a
matching GUI version to refresh.

## Not yet covered

`Tab::findExistingDestination()` warns before overwriting an existing file on
disk (checking split output names when splitting is enabled). Covering it
requires creating the target file beforehand in a separate step.
