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
# The GUI runs until each job's terminal state is on disk.
set -e
cd "$(dirname "$0")/../.."

CORE=src/mkvtoolnix-core/mkvtoolnix-core
GUI=src/mkvtoolnix-gui/mkvtoolnix-gui
HARNESS=src/model-harness/model-harness

for binary in "$CORE" "$GUI" "$HARNESS"; do
  [ -x "$binary" ] || { echo "interop: $binary is not executable (rake apps:core apps:mkvtoolnix-gui apps:harness)"; exit 1; }
done

WORK=$(mktemp -d /tmp/mtx-interop-XXXXXX)
trap 'rm -rf "$WORK"' EXIT

python3 - "$WORK" "$CORE" "$GUI" "$HARNESS" <<'TEST_PY'
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import wave

work, core, gui, harness = map(Path, sys.argv[1:])
state = work / "state"
state.mkdir()
env = dict(os.environ, MTXCORE_TEST_MODE="1", QT_QPA_PLATFORM="offscreen",
           MKVTOOLNIX_GUI_STATE_DIR=str(state), MKVTOOLNIX_GUI_CONFIG_FILE=str(state / "gui.ini"))
if sys.platform == "darwin":
    qt_home = work / ".qttest"
    qt_home.mkdir()
    env["CFFIXED_USER_HOME"] = str(qt_home)

wave_path = work / "Clip.eng.wav"
with wave.open(str(wave_path), "wb") as audio:
    audio.setparams((2, 2, 48_000, 0, "NONE", "uncompressed"))
    audio.writeframes(b"\0" * (4 * 3 * 48_000))
subtitle = work / "Clip.ger.srt"
subtitle.write_text("1\n00:00:01,000 --> 00:00:04,000\nText\n\n")
config = work / "project.mtxcfg"
queue = state / "jobQueue"

def call(*args):
    result = subprocess.run([core, *args], env=env, text=True, capture_output=True, timeout=15)
    if result.returncode:
        raise RuntimeError(result.stderr)
    return result.stdout

call("build", config, wave_path, subtitle)
project = json.loads(config.read_text())

def enqueue(name, **settings):
    destination = work / (name + ".mkv")
    global_settings = dict(project["global"], destination=str(destination), **settings)
    config.write_text(json.dumps({**project, "global": global_settings}))
    before = set(queue.glob("*.mtxcfg"))
    call("queue-add", config, "start")
    job, = set(queue.glob("*.mtxcfg")) - before
    return job, destination

def update_job(path, **changes):
    record = json.loads(path.read_text())
    record.update(changes)
    path.write_text(json.dumps(record))

def approve(job, output):
    approvals = subprocess.check_output([harness, "approve-outputs", output], env=env, timeout=15)
    update_job(job, approvedOutputFiles=json.loads(approvals))

ordinary, output = enqueue("output")
blocked, collision = enqueue("post-enqueue-file")
update_job(blocked, approvedOutputs=[str(collision)])
approved, approved_output = enqueue("approved-café")
replaced, replaced_output = enqueue("replaced-after-approval")

canonical, already_finished = enqueue("already-finished")
stale = queue / "stale.mtxcfg"
stale.write_bytes(canonical.read_bytes())
update_job(canonical, status=3)
completed, completed_output = enqueue("already-finished-renamed")
stale_without_canonical = queue / "a-stale.mtxcfg"
stale_without_canonical.write_bytes(completed.read_bytes())
update_job(completed, status=3)
renamed_completed = queue / "z-completed.mtxcfg"
completed.rename(renamed_completed)
renamed, renamed_output = enqueue("renamed")
actual_path = renamed.with_name("renamed.mtxcfg")
renamed.rename(actual_path)
interrupted, interrupted_output = enqueue("interrupted")
update_job(interrupted, status=2)

chapters = work / "chapters.txt"
chapters.write_text("CHAPTER01=00:00:00.000\nCHAPTER01NAME=One\n"
                    "CHAPTER02=00:00:01.000\nCHAPTER02NAME=Two\n"
                    "CHAPTER03=00:00:02.000\nCHAPTER03NAME=Three\n")
split, _ = enqueue("split-%d", chapters=str(chapters), additionalOptions="--split chapters:all")
split_first = work / "split-1.mkv"
split_collision = work / "split-2.mkv"
sentinel = b"existing bytes"
for path in (collision, approved_output, already_finished, completed_output, split_first, split_collision, replaced_output):
    path.write_bytes(sentinel)
approve(approved, approved_output)
approve(split, split_first)
approve(replaced, replaced_output)
replacement = work / "replacement"
replacement.write_bytes(sentinel)
replacement.replace(replaced_output)

print("  handing core jobs to the Qt GUI")
gui_log = work / "gui.log"
with gui_log.open("w") as log:
    process = subprocess.Popen([gui], env=env, stdout=log, stderr=log)
try:
    expected = {ordinary: 3, blocked: 5, approved: 3, replaced: 5, canonical: 3, actual_path: 3,
                interrupted: 6, split: 5, renamed_completed: 3}
    for _ in range(150):
        if all(json.loads(job.read_text())["status"] == status for job, status in expected.items()):
            break
        if process.poll() is not None:
            raise RuntimeError(gui_log.read_text())
        time.sleep(0.1)
    else:
        actual = {job.name: json.loads(job.read_text())["status"] for job in expected}
        raise RuntimeError(f"unexpected Qt queue statuses: {actual}\n{gui_log.read_text()}")

    for path in (output, approved_output, renamed_output):
        assert path.read_bytes().startswith(bytes.fromhex("1a45dfa3")), f"{path.name} is not Matroska"
    assert collision.read_bytes() == sentinel, "Qt replaced a destination created after enqueue"
    assert replaced_output.read_bytes() == sentinel, "Qt overwrote a file replaced after approval"
    assert already_finished.read_bytes() == sentinel, "Qt ran a stale copy of a completed job"
    assert completed_output.read_bytes() == sentinel, "Qt ran a stale alias with no canonical file"
    assert not completed.exists(), "Qt recreated a canonical file for the stale alias"
    assert not renamed.exists(), "Qt created a second copy of the renamed job"
    assert not interrupted_output.exists(), "Qt restarted an interrupted job"
    assert split_first.read_bytes() == sentinel, "Qt published part of a blocked split mux"
    assert split_collision.read_bytes() == sentinel, "Qt replaced an unapproved split destination"
    assert not (work / "split-3.mkv").exists(), "Qt published part of a blocked split mux"
    split_errors = json.loads(split.read_text())["errors"]
    assert any(split_collision.name in message for message in split_errors), split_errors
    statuses = sorted(line.split()[1] for line in call("queue-list", config).splitlines())
    assert statuses == ["aborted", "failed", "failed", "failed", "ok", "ok", "ok", "ok", "ok"], statuses
    print("interop: both front ends agree on results and keep unapproved files intact")
finally:
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
TEST_PY
