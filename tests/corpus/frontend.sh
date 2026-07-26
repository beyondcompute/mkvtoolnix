#!/bin/bash
#
# Drives tools/mtx-tui through a complete workflow, to check that the core's
# contract is one a front-end can actually be built against.
#
# This is not a test of the TUI, which is a walking skeleton. It is a test of
# the seam: identify, inspect, edit, verify, mux, using only documented
# commands and without the front-end knowing anything about the .mtxcfg format.
set -e
cd "$(dirname "$0")/../.."

[ -x src/mkvtoolnix-core/mkvtoolnix-core ] || { echo "frontend: core not built (rake apps:core)"; exit 1; }

WORK=$(mktemp -d /tmp/mtx-frontend-XXXXXX)
trap 'rm -rf "$WORK"' EXIT

printf '1\n00:00:01,000 --> 00:00:04,000\nText\n\n' > "$WORK/Clip.ger.srt"
python3 - "$WORK/Clip.eng.wav" <<'PY'
import sys, wave
w = wave.open(sys.argv[1], "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
w.writeframes(b"\x00\x00\x00\x00" * 4800); w.close()
PY

cat > "$WORK/script" <<SCRIPT
add $WORK/Clip.eng.wav
add $WORK/Clip.ger.srt
title Frontend Smoke Test
mux 1 off
ls
dest $WORK/OUT.mka
check
run
quit
SCRIPT

MTXCORE_TEST_MODE=1 tools/mtx-tui "$WORK/script" > "$WORK/log" 2>/dev/null

grep -q "status ok"  "$WORK/log" || { echo "  FAIL: the mux did not report ok"; cat "$WORK/log"; exit 1; }
grep -q "track 1 .* skip" "$WORK/log" || { echo "  FAIL: excluding a track was not reflected in the state"; exit 1; }
[ -f "$WORK/OUT.mka" ] || { echo "  FAIL: no destination file"; exit 1; }

tracks=$(src/mkvmerge -J "$WORK/OUT.mka" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["tracks"]))')
[ "$tracks" = "1" ] || { echo "  FAIL: expected 1 track in the output, got $tracks"; exit 1; }

echo "  a front-end drove identify → inspect → edit → verify → mux"
echo "  and the excluded track is absent from the result"
echo "frontend: the seam supports a complete workflow"
