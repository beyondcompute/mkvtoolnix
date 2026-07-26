# Checking the `Tab` policy rules against the real GUI

This is the one verification in the project that needs a human. Everything in
`tab_policy.cpp` — the title rule, copy-this-track propagation, the pre-flight
checks, attachment preparation — lives in `Merge::Tab`, *above* the Qt item
models. `differential.rb` drives the models, so it cannot reach these rules at
all, and the corpus only compares them against our own output. Until this
procedure is run, those 230 lines rest on having read `merge/input.cpp` and
`merge/tab.cpp` correctly.

## Prepare the kit

```sh
./tests/corpus/gui_check.rb --make-kit tests/corpus/gui-check-runs/tab-policy
```

That directory is git-ignored. It holds generated media, a copied system font
and whatever you save out of the GUI — none of which belongs in the repository,
and all of which this procedure recreates.

Builds four tiny `.mkv` files and a font with `src/mkvmerge`. No video: audio
and subtitles exercise every rule here, and keep the files at ~14 KB.

| File | Why |
|---|---|
| `Titled.mkv` | carries the segment title `The Movie` |
| `Part.1.mkv`, `Part.2.mkv` | identical layouts, so one can be appended to the other |
| `NoFlags.mkv` | every track has its "track enabled" flag **off** |
| `TestFont.ttf` | something to attach |

## The steps

Save everything into the run directory's `saved/` subdirectory, using the exact
file names below — the comparison script looks them up by name.

**Use "Add to job queue", never "Start multiplexing".** Two of these steps put a
real job in your real job queue; starting it would mux for real. Delete both
jobs when you are done.

Tabs need not contain only the files a step names — the first run kept
`Titled.mkv` alongside `Part.1`/`Part.2`, which moved the track under test from
index 0 to index 1. The script addresses tracks by file and type, not by index,
so that is fine.

### 1 — the title rule · saves `01-title.mtxcfg`

1. New merge tab.
2. Drag in **`Titled.mkv`**.
3. File → Save settings as… → `saved/01-title.mtxcfg`.

Checks `Tab::setTitleMaybe()`. The core predicts the title becomes `The Movie`
and, less obviously, that the destination becomes `The Movie.mka` — derived from
the *title*, not the file name.

### 2 — copy-this-track propagation · saves `02-append-before` and `03-untick`

1. New merge tab.
2. Drag in **`Part.1.mkv`**.
3. Drag in **`Part.2.mkv`** and choose **Append** (not Add) when asked.
4. File → Save settings as… → `saved/02-append-before.mtxcfg`.
5. In the track list, untick **"Copy this track"** on `Part.1.mkv`'s **audio**
   track — the parent's, not the appended one's.
6. File → Save settings as… → `saved/03-untick.mtxcfg`.

Checks `Tab::onTrackItemChanged()`'s invariant: unticking a parent track must
also untick everything appended to it. The GUI maintains this in three separate
places, which is why it is worth pinning.

### 3 — attachment preparation · saves `04-attach.mtxcfg`

Continue in the same tab as step 2, so the input is exactly `03-untick`.

1. Go to the **Attachments** tab.
2. Add **`TestFont.ttf`**.
3. File → Save settings as… → `saved/04-attach.mtxcfg`.

Checks `Tab::prepareFileForAttaching()` — chiefly the guessed MIME type, which
for a `.ttf` should be a font type rather than `application/octet-stream`.

### 4 — at least one track enabled · saves `05-flags-before` and `06-queued`

1. New merge tab.
2. Drag in **`NoFlags.mkv`**.
3. File → Save settings as… → `saved/05-flags-before.mtxcfg`.
4. Click **Add to job queue**.
5. Copy the queued job's configuration out of the job queue directory:

   ```sh
   cp ~/Library/Preferences/bunkus.org/mkvtoolnix-gui/jobQueue/*.mtxcfg \
      tests/corpus/gui-check-runs/tab-policy/saved/06-queued.mtxcfg
   ```

   (If several are queued, take the newest.) Saving from File → Save settings
   as… straight after works just as well: the rule mutates the tab's own
   configuration, so it is already applied by then.
6. Delete that job from the queue in the GUI.

Checks `Tab::ensureAtLeastOneTrackEnabledMaybe()`. It runs in `addToJobQueue()`,
not on save, which is why this one has to go through the queue. Both tracks in
`NoFlags.mkv` arrive with the enabled flag off, so the rule should switch on the
first audio and the first subtitle track.

### 5 — the parent-excluded guard · saves `08-tick-appended.mtxcfg`

Continue in the tab from step 3, where `Part.1.mkv`'s audio track is unticked.

1. Try to **tick "Copy this track" on `Part.2.mkv`'s appended audio track** —
   the child of the track you unticked.
2. File → Save settings as… → `saved/08-tick-appended.mtxcfg`.

The expected result is that it stays unticked: an appended track cannot be
included while the track it is appended to is excluded. So this file should come
out identical to `03-untick.mtxcfg`.

This is the other half of the `setMuxThis` invariant, and step 2 does not reach
it — step 2 only shows that unticking a parent drags the child down with it.
The first run of this procedure missed it: sabotaging the guard so that an
appended track could be included while its parent was not left all four checks
green.

### 6 — the missing-audio question · saves `09-audio-unticked.mtxcfg`

1. New merge tab.
2. Drag in **`Part.1.mkv`** — note this file *has* an audio track.
3. Untick **"Copy this track"** on its audio track.
4. File → Save settings as… → `saved/09-audio-unticked.mtxcfg`.
5. Click **Add to job queue**, and **note whether a dialog appears** about the
   destination having no audio track. Cancel it, and delete the job if one was
   created.

Checks `Tab::checkIfMissingAudioTrackIsOK()`. Its result is a modal question,
not state, so it cannot be diffed; the core's `preflight` prints the same text
and the two are compared by eye. A screenshot of the dialog next to the saved
configuration is the most useful thing to keep.

**The file must have an audio track that you then exclude.** The default policy
is `IfAudioTrackPresent`, which deliberately does not nag when the source had no
audio to begin with. The first version of this step used a subtitles-only file
and so could never have raised the dialog it was written to observe — it would
have "passed" while testing nothing.

## Compare

```sh
./tests/corpus/gui_check.rb tests/corpus/gui-check-runs/tab-policy
```

For each check it replays the equivalent core operation **on the same input
configuration the GUI started from** and diffs the result. Paths are collapsed
per document rather than against the current kit location, so a run stays
comparable after the directory is moved. That isolates the
rule under test: step 2 does not re-test the add path, because both sides start
from `02-append-before.mtxcfg`.

Anything reported as `DIFFERS` is a place where our reading of `Tab` was wrong.
That is the point of the exercise, and a difference here is a finding, not a
failure of the script.

**Unless the evidence is older than the tree.** Record the GUI's version in
`saved/UPSTREAM-VERSION`; the script compares it against the upstream release
the branch sits on and says so when they differ. A saved configuration is
evidence only for the version that wrote it, so after a rebase any field
upstream deliberately changed will differ with nothing wrong — adopting 100.0
changed the guessed MIME type of a `.ttf` from `application/x-truetype-font` to
`font/ttf`, and both the 98.0.6 evidence and the 100.0 core were right for their
own version. Read upstream's log before suspecting the port, and re-run the
procedure against a matching GUI to refresh.

## Still not covered

`Tab::findExistingDestination()` warns that the mux would overwrite something.
It only speaks when the destination already exists on disk, and — the part worth
knowing before writing the step — when splitting is on it must check the *split*
names rather than the configured one. Triggering it means creating the
destination first, so it is a separate step rather than an extension of these.
