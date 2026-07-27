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

# Inspect what was actually written, not merely that something was. Everything
# checked here is work the seam did on the front-end's behalf and could get
# wrong without the mux failing: the exclusion, the title, and the language
# normalisation the defaults engine applied on the way in.
src/mkvmerge -J "$WORK/OUT.mka" > "$WORK/out.json" || {
  echo "  FAIL: mkvmerge cannot identify the file the front-end produced"; exit 1; }

python3 - "$WORK/out.json" <<'CHECK' || exit 1
import json, sys

d = json.load(open(sys.argv[1]))
problems = []

if not d["container"]["recognized"] or not d["container"]["supported"]:
    problems.append("the output is not a recognised, supported container")

if d["container"]["type"] != "Matroska":
    problems.append(f"expected Matroska, got {d['container']['type']}")

if d["container"]["properties"].get("title") != "Frontend Smoke Test":
    problems.append(f"the title did not survive: {d['container']['properties'].get('title')!r}")

# One track: the subtitles were excluded through the front-end.
if len(d["tracks"]) != 1:
    problems.append(f"expected 1 track, got {len(d['tracks'])}")

elif d["tracks"][0]["type"] != "audio":
    problems.append(f"expected the audio track to survive, got {d['tracks'][0]['type']}")

# eng in the file name became en, which only happens if the defaults engine ran.
elif d["tracks"][0]["properties"].get("language_ietf") != "en":
    problems.append("the language was not normalised to BCP 47: "
                    f"{d['tracks'][0]['properties'].get('language_ietf')!r}")

for problem in problems:
    print(f"  FAIL: {problem}")
sys.exit(1 if problems else 0)
CHECK

# And the audio survived intact. Compared against the file that went in rather
# than against a written-down duration, so the check keeps meaning something if
# the generated input above ever changes.
src/mkvextract "$WORK/OUT.mka" tracks 0:"$WORK/back.wav" > /dev/null 2>&1 || {
  echo "  FAIL: the audio track cannot be extracted again"; exit 1; }

python3 - "$WORK/Clip.eng.wav" "$WORK/back.wav" <<'CHECK' || exit 1
import sys, wave

def describe(path):
    with wave.open(path) as w:
        return (w.getnchannels(), w.getsampwidth(), w.getframerate(),
                w.getnframes(), w.readframes(w.getnframes()))

before, after = describe(sys.argv[1]), describe(sys.argv[2])

if before != after:
    print(f"  FAIL: the audio changed in the round trip\n"
          f"        in:  {before[:4]}\n        out: {after[:4]}")
    sys.exit(1)
CHECK

echo "  a front-end drove identify → inspect → edit → verify → mux"
echo "  the excluded track is absent, the title and BCP 47 language survived,"
echo "  and the audio extracts back to what went in"
echo "frontend: the seam supports a complete workflow"
