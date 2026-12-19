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

MKVMERGE=src/mkvmerge
MKVEXTRACT=src/mkvextract

for binary in "$CORE" "$GUI" "$HARNESS" "$MKVMERGE" "$MKVEXTRACT"; do
  [ -x "$binary" ] || { echo "interop: $binary is not executable (rake apps:core apps:mkvtoolnix-gui apps:harness apps:mkvmerge apps:mkvextract)"; exit 1; }
done

WORK=$(mktemp -d /tmp/mtx-interop-XXXXXX)
trap 'rm -rf "$WORK"' EXIT

python3 - "$WORK" "$CORE" "$GUI" "$HARNESS" "$MKVMERGE" "$MKVEXTRACT" <<'TEST_PY'
import json
import math
import os
from pathlib import Path
import select
import shutil
import signal
import struct
import subprocess
import sys
import time
import wave

def _handle_termination_signal(_signum, _frame):
    sys.exit(143)

signal.signal(signal.SIGTERM, _handle_termination_signal)
signal.signal(signal.SIGHUP, _handle_termination_signal)

work, core, gui, harness, mkvmerge, mkvextract = (Path(p).resolve() for p in sys.argv[1:])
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

def call(*args, cwd=None, custom_env=None):
    result = subprocess.run([core, *args], env=custom_env or env, cwd=cwd, text=True, capture_output=True, timeout=15)
    if result.returncode:
        raise RuntimeError(result.stderr)
    return result.stdout

call("build", config, wave_path, subtitle)
project = json.loads(config.read_text())

def enqueue(name, cfg=config, base_project=None, cfg_data=None, cwd=None, custom_env=None, target_queue=queue, **settings):
    base = cfg_data or project
    destination = (cwd or work) / (name + ".mkv")
    global_settings = dict(base["global"], destination=str(destination), **settings)
    cfg.write_text(json.dumps({**base, "global": global_settings}))
    target_queue.mkdir(parents=True, exist_ok=True)
    before = set(target_queue.glob("*.mtxcfg"))
    call("queue-add", cfg, "start", cwd=cwd, custom_env=custom_env)
    job, = set(target_queue.glob("*.mtxcfg")) - before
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

# Short input stays blocked at execution time unless completed before Qt runs it.
long_wav = work / "long.wav"
with wave.open(str(long_wav), "wb") as audio:
    audio.setparams((1, 2, 8_000, 0, "NONE", "uncompressed"))
    audio.writeframes(b"\0" * (8 * 8_000 * 2))
full_mka = work / "full.mka"
subprocess.check_call([mkvmerge, "-q", "--cluster-length", "1000ms", "-o", str(full_mka), str(long_wav)], timeout=30)
full_bytes = full_mka.read_bytes()
short_cut = (len(full_bytes) * 2) // 3
short_mka = work / "short.mka"
completed_mka = work / "completed_later.mka"
short_mka.write_bytes(full_bytes[:short_cut])
completed_mka.write_bytes(full_bytes[:short_cut])

short_cfg = work / "short.mtxcfg"
call("build", short_cfg, short_mka)
short_proj = json.loads(short_cfg.read_text())
short_job, short_out = enqueue("short-out", cfg=short_cfg, cfg_data=short_proj)

completed_cfg = work / "completed_later.mtxcfg"
call("build", completed_cfg, completed_mka)
completed_proj = json.loads(completed_cfg.read_text())
completed_job, completed_out = enqueue("completed-out", cfg=completed_cfg, cfg_data=completed_proj)
completed_mka.write_bytes(full_bytes)

# Working directory round-trips through Qt MuxJob instead of falling back to HOME (dir_b).
dir_a = work / "dir_a"
dir_b = work / "dir_b"
dir_a.mkdir()
dir_b.mkdir()
env["HOME"] = str(dir_b)
(dir_a / "chapters.txt").write_text("CHAPTER01=00:00:00.000\nCHAPTER01NAME=Episode A\n")
(dir_b / "chapters.txt").write_text("CHAPTER01=00:00:00.000\nCHAPTER01NAME=Episode B\n")
wd_cfg = dir_a / "wd.mtxcfg"
call("build", wd_cfg, wave_path, cwd=dir_a)
wd_proj = json.loads(wd_cfg.read_text())
wd_job, wd_out = enqueue("wd-chapters", cfg=wd_cfg, cfg_data=wd_proj, cwd=dir_a,
                         additionalOptions="--chapters chapters.txt")

# Symlink + '..' traversal and leading-space filenames frozen against dir_a survive HOME=dir_b in Qt GUI.
real_qt = dir_a / "real_qt"
sub_qt = real_qt / "sub"
sub_qt.mkdir(parents=True)
(dir_a / "link_qt").symlink_to(sub_qt)
qt_real_mka = real_qt / "tone_qt.mka"
qt_decoy_mka = dir_a / "tone_qt.mka"
qt_lead_mka = dir_a / " leading_qt.mka"
decoy_wav = work / "decoy.wav"
with wave.open(str(decoy_wav), "wb") as audio:
    audio.setparams((6, 2, 48_000, 0, "NONE", "uncompressed"))
    audio.writeframes(b"\0" * (6 * 2 * 24_000))
lead_wav = work / "lead.wav"
with wave.open(str(lead_wav), "wb") as audio:
    audio.setparams((1, 2, 48_000, 0, "NONE", "uncompressed"))
    audio.writeframes(b"\0" * (2 * 24_000))
subprocess.check_call([mkvmerge, "-q", "-o", str(qt_real_mka), str(wave_path)], timeout=30)
subprocess.check_call([mkvmerge, "-q", "-o", str(qt_decoy_mka), str(decoy_wav)], timeout=30)
subprocess.check_call([mkvmerge, "-q", "-o", str(qt_lead_mka), str(lead_wav)], timeout=30)
qt_rel_cfg = dir_a / "qt_rel.mtxcfg"
call("build", qt_rel_cfg, "link_qt/../tone_qt.mka", " leading_qt.mka", cwd=dir_a)
qt_rel_proj = json.loads(qt_rel_cfg.read_text())
qt_rel_job, qt_rel_out = enqueue("qt-rel-sym", cfg=qt_rel_cfg, cfg_data=qt_rel_proj, cwd=dir_a)

# TrackUID mismatch after enqueueing must fail in both headless core queue-run and fork Qt GUI.
def write_sine_wav(path, freq_hz, rate=48_000, frames=48_000):
    pcm = struct.pack(f"<{frames}h", *(round(math.sin(2.0 * math.pi * freq_hz * i / rate) * 16_000) for i in range(frames)))
    with wave.open(str(path), "wb") as audio:
        audio.setparams((1, 2, rate, 0, "NONE", "uncompressed"))
        audio.writeframes(pcm)
    return pcm

def verify_440hz_wav(wav_path, expected_pcm, label):
    with wave.open(str(wav_path), "rb") as audio:
        assert audio.getnchannels() == 1 and audio.getsampwidth() == 2 and audio.getframerate() == 48_000, label
        nframes = audio.getnframes()
        assert nframes == 48_000, f"{label}: expected 48,000 samples, got {nframes}"
        pcm = audio.readframes(nframes)
    assert pcm == expected_pcm, f"{label}: PCM payload mismatch"
    samples = struct.unpack(f"<{nframes}h", pcm)
    def energy(freq_hz):
        omega = 2.0 * math.pi * freq_hz / 48_000.0
        cos_sum = sum(s * math.cos(omega * i) for i, s in enumerate(samples))
        sin_sum = sum(s * math.sin(omega * i) for i, s in enumerate(samples))
        return math.hypot(cos_sum, sin_sum)
    e440 = energy(440.0)
    e880 = energy(880.0)
    assert e440 > e880 * 10.0, f"{label}: expected 440 Hz ({e440}) > 10x 880 Hz ({e880})"

tone_440_wav = work / "eng_440.wav"
tone_880_wav = work / "jpn_880.wav"
pcm_440 = write_sine_wav(tone_440_wav, 440.0)
write_sine_wav(tone_880_wav, 880.0)

eng_jpn_src = work / "eng_jpn_src.mkv"
eng_jpn_reordered = work / "eng_jpn_reordered.mkv"
eng_jpn_control = work / "eng_jpn_control.mkv"
subprocess.check_call([mkvmerge, "-q", "-o", str(eng_jpn_src),
                       "--language", "0:eng", str(tone_440_wav),
                       "--language", "0:jpn", str(tone_880_wav)], timeout=30)
subprocess.check_call([mkvmerge, "-q", "-o", str(eng_jpn_reordered), "--track-order", "0:1,0:0", str(eng_jpn_src)], timeout=30)
orig_uids = [t["properties"]["uid"] for t in json.loads(subprocess.check_output([mkvmerge, "-J", str(eng_jpn_src)], text=True, timeout=30))["tracks"]]
reordered_uids = [t["properties"]["uid"] for t in json.loads(subprocess.check_output([mkvmerge, "-J", str(eng_jpn_reordered)], text=True, timeout=30))["tracks"]]
assert reordered_uids == [orig_uids[1], orig_uids[0]], f"UIDs did not follow reordered tracks: {orig_uids!r} vs {reordered_uids!r}"
shutil.copyfile(eng_jpn_src, eng_jpn_control)

swap_cfg = work / "swap_eng.mtxcfg"
control_cfg = work / "control_eng.mtxcfg"
call("build", swap_cfg, eng_jpn_src)
assert call("muxthis", swap_cfg, swap_cfg, "1", "no").strip() == "applied no"
swap_proj = json.loads(swap_cfg.read_text())
call("build", control_cfg, eng_jpn_control)
assert call("muxthis", control_cfg, control_cfg, "1", "no").strip() == "applied no"
control_proj = json.loads(control_cfg.read_text())

core_state = work / "core_state"
core_state.mkdir()
core_queue = core_state / "jobQueue"
core_env = dict(env, MKVTOOLNIX_GUI_STATE_DIR=str(core_state))

core_swap_absent, core_swap_absent_out = enqueue("core-swap-absent", cfg=swap_cfg, cfg_data=swap_proj, custom_env=core_env, target_queue=core_queue)
core_swap_approved, core_swap_approved_out = enqueue("core-swap-approved", cfg=swap_cfg, cfg_data=swap_proj, custom_env=core_env, target_queue=core_queue)
core_control, core_control_out = enqueue("core-control", cfg=control_cfg, cfg_data=control_proj, custom_env=core_env, target_queue=core_queue)

qt_swap_absent, qt_swap_absent_out = enqueue("qt-swap-absent", cfg=swap_cfg, cfg_data=swap_proj)
qt_swap_approved, qt_swap_approved_out = enqueue("qt-swap-approved", cfg=swap_cfg, cfg_data=swap_proj)
qt_control, qt_control_out = enqueue("qt-control", cfg=control_cfg, cfg_data=control_proj)

for approved_job, approved_dest in ((core_swap_approved, core_swap_approved_out), (qt_swap_approved, qt_swap_approved_out)):
    approved_dest.write_bytes(sentinel)
    approve(approved_job, approved_dest)

shutil.copyfile(eng_jpn_reordered, eng_jpn_src)

core_run = subprocess.run([core, "queue-run", str(swap_cfg)], env=core_env, text=True, capture_output=True, timeout=30)
assert core_run.returncode == 1, f"expected core queue-run failure exit 1, got {core_run.returncode}: {core_run.stdout}\n{core_run.stderr}"
for swapped_job in (core_swap_absent, core_swap_approved):
    saved = json.loads(swapped_job.read_text())
    assert saved["status"] == 5, f"expected core swapped job failure: {saved}"
    assert any("UID mismatch" in msg for msg in saved["errors"]), saved["errors"]
assert not core_swap_absent_out.exists(), "core swapped job created absent destination"
assert core_swap_approved_out.read_bytes() == sentinel, "core swapped job overwrote approved destination"
core_ctrl_saved = json.loads(core_control.read_text())
assert core_ctrl_saved["status"] == 3, f"expected core control job ok: {core_ctrl_saved}"
core_ctrl_wav = work / "core_control_extracted.wav"
subprocess.check_call([mkvextract, "-q", str(core_control_out), "tracks", f"0:{core_ctrl_wav}"], timeout=30)
verify_440hz_wav(core_ctrl_wav, pcm_440, "core queued control")

print("  handing core jobs to the Qt GUI")
gui_log = work / "gui.log"
watchdog_code = """
import os, select, signal, sys, time
guard_fd, gui_pid, cap_secs = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3])
deadline = time.monotonic() + cap_secs
buf = b""
clean = False
while True:
    left = deadline - time.monotonic()
    if left <= 0:
        break
    rlist, _, _ = select.select([guard_fd], [], [], left)
    if not rlist:
        break
    chunk = os.read(guard_fd, 64)
    if not chunk:
        break
    buf += chunk
    if b"ok" in buf:
        clean = True
        break
if not clean:
    try:
        os.killpg(gui_pid, signal.SIGTERM)
    except ProcessLookupError:
        sys.exit(0)
    time.sleep(1.0)
    try:
        os.killpg(gui_pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
"""
guard_r, guard_w = os.pipe()
watchdog = None
with gui_log.open("w") as log:
    process = subprocess.Popen(
        [gui], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True
    )
try:
    watchdog = subprocess.Popen(
        [sys.executable, "-c", watchdog_code, str(guard_r), str(process.pid), "120"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        pass_fds=(guard_r,),
        start_new_session=True,
    )
finally:
    os.close(guard_r)
try:
    expected = {ordinary: 3, blocked: 5, approved: 3, replaced: 5, canonical: 3, actual_path: 3,
                interrupted: 6, split: 5, renamed_completed: 3,
                short_job: 5, completed_job: 3, wd_job: 3, qt_rel_job: 3,
                qt_swap_absent: 5, qt_swap_approved: 5, qt_control: 3}
    for _ in range(150):
        if all(json.loads(job.read_text())["status"] == status for job, status in expected.items()):
            break
        if process.poll() is not None:
            raise RuntimeError(gui_log.read_text())
        time.sleep(0.1)
    else:
        actual = {job.name: json.loads(job.read_text())["status"] for job in expected}
        raise RuntimeError(f"unexpected Qt queue statuses: {actual}\n{gui_log.read_text()}")

    for path in (output, approved_output, renamed_output, completed_out, wd_out, qt_rel_out):
        assert path.read_bytes().startswith(bytes.fromhex("1a45dfa3")), f"{path.name} is not Matroska"
    qt_rel_info = json.loads(subprocess.check_output([mkvmerge, "-J", str(qt_rel_out)], text=True, timeout=30))
    qt_rel_ch = [t["properties"]["audio_channels"] for t in qt_rel_info["tracks"]]
    assert qt_rel_ch == [2, 1], f"Qt resolved wrong symlink/leading-space target or order (expected [2, 1]; 6ch is the decoy): {qt_rel_ch!r}"
    assert not short_out.exists(), "Qt recovered a short input without foreground consent"
    short_errors = json.loads(short_job.read_text())["errors"]
    assert any("shorter" in message or "incomplete" in message.lower() for message in short_errors), short_errors
    wd_saved = json.loads(wd_job.read_text())
    assert wd_saved.get("workingDirectory") == str(dir_a), f"Qt dropped workingDirectory: {wd_saved.get('workingDirectory')!r}"
    extracted_wd_ch = work / "wd_chapters.txt"
    subprocess.check_call([mkvextract, "-q", str(wd_out), "chapters", "--simple", str(extracted_wd_ch)], timeout=30)
    wd_ch_text = extracted_wd_ch.read_text()
    assert "Episode A" in wd_ch_text and "Episode B" not in wd_ch_text, wd_ch_text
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
    for qt_swapped_job in (qt_swap_absent, qt_swap_approved):
        qt_swapped_errors = json.loads(qt_swapped_job.read_text())["errors"]
        assert any("UID mismatch" in message for message in qt_swapped_errors), qt_swapped_errors
    assert not qt_swap_absent_out.exists(), "Qt swapped job created absent destination"
    assert qt_swap_approved_out.read_bytes() == sentinel, "Qt swapped job overwrote approved destination"
    qt_ctrl_wav = work / "qt_control_extracted.wav"
    subprocess.check_call([mkvextract, "-q", str(qt_control_out), "tracks", f"0:{qt_ctrl_wav}"], timeout=30)
    verify_440hz_wav(qt_ctrl_wav, pcm_440, "Qt queued control")
    statuses = sorted(line.split()[1] for line in call("queue-list", config).splitlines())
    assert statuses == ["aborted", "failed", "failed", "failed", "failed", "failed", "failed", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok"], statuses
    print("interop: both front ends agree on results and keep unapproved files intact")
finally:
    if process.poll() is None:
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
    try:
        os.write(guard_w, b"ok")
    except OSError:
        pass
    os.close(guard_w)
    if watchdog is not None and watchdog.poll() is None:
        try:
            watchdog.wait(timeout=3)
        except subprocess.TimeoutExpired:
            watchdog.kill()
            watchdog.wait()
TEST_PY
