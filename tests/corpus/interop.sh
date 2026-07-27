#!/bin/bash
#
# End-to-end interoperability: mkvtoolnix-core queues a job, the real Qt GUI
# picks it up and runs it, and the core reads the result back.
#
# This is the one check that exercises both halves against each other for real,
# rather than comparing them against a recording. It needs a GUI build and the
# offscreen platform plugin, so it is not part of "rake tests:corpus"; run it
# with "rake tests:interop".
#
# The GUI has no "run the queue and quit" mode, so it is stopped by a timeout.
# That is fine here -- the job status is written when it changes, not only on a
# clean close. It does mean a leftover process must be cleaned up, and that
# matters beyond tidiness: MKVToolNix does single-instance detection, so a stray
# instance makes the next run exit immediately and do nothing.
set -e
cd "$(dirname "$0")/../.."

CORE=src/mkvtoolnix-core/mkvtoolnix-core
GUI=src/mkvtoolnix-gui/mkvtoolnix-gui

for binary in "$CORE" "$GUI"; do
  [ -x "$binary" ] || { echo "interop: $binary is not executable (rake && rake apps:core)"; exit 1; }
done

WORK=$(mktemp -d /tmp/mtx-interop-XXXXXX)
trap 'pkill -f "$PWD/$GUI" 2>/dev/null; rm -rf "$WORK"' EXIT

mkdir -p "$WORK/state"
printf '1\n00:00:01,000 --> 00:00:04,000\nText\n\n' > "$WORK/Clip.ger.srt"
python3 - "$WORK/Clip.eng.wav" <<'PY'
import sys, wave
w = wave.open(sys.argv[1], "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
w.writeframes(b"\x00\x00\x00\x00" * 4800); w.close()
PY

# HOME is deliberately not overridden: Qt builds its test-mode paths from it,
# so relocating HOME puts the identification cache back in the real one.
export MTXCORE_TEST_MODE=1
export MKVTOOLNIX_GUI_STATE_DIR="$WORK/state" MKVTOOLNIX_GUI_CONFIG_FILE="$WORK/state/gui.ini"

"$CORE" build "$WORK/job.mtxcfg" "$WORK/Clip.eng.wav" "$WORK/Clip.ger.srt" > /dev/null 2>&1
python3 - "$WORK/job.mtxcfg" "$WORK/OUT.mkv" <<'PY'
import json, sys
path = sys.argv[1]
config = json.load(open(path))
config["global"]["destination"] = sys.argv[2]
json.dump(config, open(path, "w"))
PY
"$CORE" queue-add "$WORK/job.mtxcfg" start > /dev/null 2>&1

echo "  core queued a job; handing the queue to the GUI"

QT_QPA_PLATFORM=offscreen timeout 60 "$GUI" > "$WORK/gui.log" 2>&1 || true
pkill -f "$PWD/$GUI" 2>/dev/null || true

[ -f "$WORK/OUT.mkv" ] || { echo "  FAIL: the GUI did not produce the destination file"; exit 1; }

status=$("$CORE" queue-list "$WORK/job.mtxcfg" 2>/dev/null | awk '{print $2}')
[ "$status" = "ok" ] || { echo "  FAIL: the core reads the job back as '$status', expected 'ok'"; exit 1; }

echo "  the GUI ran it and wrote $(wc -c < "$WORK/OUT.mkv" | tr -d ' ') bytes"
echo "  the core reads the finished job back as: $status"
echo "interop: the core and the GUI share a queue"
