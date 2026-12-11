#!/usr/bin/env bash
set -euo pipefail

# Verify an unpacked release directory or .tar.gz bundle in complete isolation.
# Works on both Linux (including bare distro containers) and macOS.

usage() {
  echo "Usage: smoke-test-bundle.sh [--expected-version <ver>] <bundle-dir-or-tar.gz>" >&2
  exit 2
}

expected_version=""
target=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --expected-version)
      [[ $# -ge 2 ]] || usage
      expected_version="$2"
      shift 2
      ;;
    -h|--help)
      usage
      ;;
    -*)
      echo "smoke-test: unknown option: $1" >&2
      usage
      ;;
    *)
      [[ -z "${target}" ]] || usage
      target="$1"
      shift
      ;;
  esac
done

[[ -n "${target}" ]] || usage

if [[ -z "${expected_version}" && -f "${target}" ]]; then
  target_base="$(basename "${target}")"
  if [[ "${target_base}" =~ ^mkvtui-(.+)-(linux|macos)-.+\.tar\.gz$ ]]; then
    expected_version="${BASH_REMATCH[1]}"
  fi
fi

unset LD_LIBRARY_PATH DYLD_LIBRARY_PATH DYLD_FALLBACK_LIBRARY_PATH
unset QT_PLUGIN_PATH QT_QPA_PLATFORM_PLUGIN_PATH
unset MTX_ENCODE MTXCORE_BIN
unset DISPLAY WAYLAND_DISPLAY XDG_SESSION_TYPE

tmp_extract=""
cleanup() {
  if [[ -n "${tmp_extract}" && -d "${tmp_extract}" ]]; then
    rm -rf "${tmp_extract}"
  fi
}
trap cleanup EXIT

if [[ -f "${target}" ]]; then
  tmp_extract="$(mktemp -d)"
  tar -xzf "${target}" -C "${tmp_extract}" --strip-components=1
  bundle="${tmp_extract}"
elif [[ -d "${target}" ]]; then
  bundle="$(cd "${target}" && pwd)"
else
  echo "smoke-test: target not found: ${target}" >&2
  exit 1
fi

mkvtui_link="${bundle}/bin/mkvtui"
libexec="${bundle}/libexec/mkvtui"

if [[ ! -L "${mkvtui_link}" ]]; then
  echo "smoke-test: expected symlink at ${mkvtui_link}" >&2
  exit 1
fi

if [[ ! -x "${mkvtui_link}" ]]; then
  echo "smoke-test: symlink target is not executable: ${mkvtui_link}" >&2
  exit 1
fi

for name in mkvtui mtx-encode mkvtoolnix-core mkvmerge mkvextract; do
  if [[ ! -x "${libexec}/${name}" ]]; then
    echo "smoke-test: missing executable ${libexec}/${name}" >&2
    exit 1
  fi
done

if [[ "$(uname -s)" == "Linux" ]]; then
  if [[ ! -f "${libexec}/qt.conf" ]]; then
    echo "smoke-test: missing ${libexec}/qt.conf" >&2
    exit 1
  fi
  if [[ ! -f "${libexec}/plugins/imageformats/libqjpeg.so" ]]; then
    echo "smoke-test: missing ${libexec}/plugins/imageformats/libqjpeg.so" >&2
    exit 1
  fi

  exclude_re='^(linux-vdso\.so|ld-linux.*\.so|libc\.so|libm\.so|libdl\.so|librt\.so|libpthread\.so|libresolv\.so|libutil\.so|libnsl\.so|libanl\.so|libcrypt\.so|libnss_.*\.so|libgcc_s\.so|libstdc\+\+\.so)(\.|$)'
  libdir="${libexec}/lib"
  libdir_real="$(readlink -f "${libdir}")"

  for elf in \
    "${libexec}/mkvtui" \
    "${libexec}/mtx-encode" \
    "${libexec}/mkvtoolnix-core" \
    "${libexec}/mkvmerge" \
    "${libexec}/mkvextract" \
    "${libexec}/plugins/imageformats/libqjpeg.so"; do
    ldd_out="$(ldd "${elf}" 2>&1 || true)"
    if [[ "${ldd_out}" == *"not a dynamic executable"* || "${ldd_out}" == *"statically linked"* ]]; then
      continue
    fi
    while IFS= read -r line; do
      if [[ "${line}" == *"=> not found"* ]]; then
        echo "smoke-test: unresolved library in ${elf}: ${line}" >&2
        exit 1
      fi
      if [[ "${line}" =~ ^[[:space:]]*([^[:space:]]+)[[:space:]]*=\>[[:space:]]*(/[^[:space:]]+) ]]; then
        soname="${BASH_REMATCH[1]}"
        resolved="${BASH_REMATCH[2]}"
        resolved_real="$(readlink -f "${resolved}")"
        if [[ ! "${soname}" =~ ${exclude_re} && "${resolved_real}" != "${libdir_real}/"* ]]; then
          echo "smoke-test: ${elf} resolves ${soname} outside bundle: ${resolved} -> ${resolved_real}" >&2
          exit 1
        fi
      fi
    done <<< "${ldd_out}"
  done
  echo "smoke-test: Linux ldd isolation checks passed"

  for docfile in README.txt COPYING; do
    if [[ -e "${bundle}/${docfile}" ]]; then
      echo "smoke-test: unexpected doc file at bundle root: ${bundle}/${docfile}" >&2
      exit 1
    fi
    if [[ ! -f "${bundle}/share/doc/mkvtui/${docfile}" ]]; then
      echo "smoke-test: missing ${bundle}/share/doc/mkvtui/${docfile}" >&2
      exit 1
    fi
  done
  if [[ -n "${expected_version}" ]]; then
    readme_first_line="$(head -n 1 "${bundle}/share/doc/mkvtui/README.txt")"
    if [[ "${readme_first_line}" != "mkvtui ${expected_version} "* ]]; then
      echo "smoke-test: README version mismatch: '${readme_first_line}', expected 'mkvtui ${expected_version} ...'" >&2
      exit 1
    fi
  fi
fi

version_out="$("${mkvtui_link}" --version)"
if [[ -n "${expected_version}" ]]; then
  if [[ "${version_out}" != "mkvtui ${expected_version}" ]]; then
    echo "smoke-test: version mismatch: '${version_out}', expected 'mkvtui ${expected_version}'" >&2
    exit 1
  fi
elif [[ "${version_out}" != mkvtui\ * ]]; then
  echo "smoke-test: unexpected --version output: ${version_out}" >&2
  exit 1
fi

preview_out="$("${mkvtui_link}" --preview --size 100x24 --theme plain)"
if [[ "${preview_out}" != *"Show.S01E01"* ]]; then
  echo "smoke-test: --preview output missing expected sample content" >&2
  exit 1
fi

"${libexec}/mkvmerge" --version >/dev/null
"${libexec}/mkvextract" --version >/dev/null
echo "smoke-test: CLI checks passed (${version_out})"

if ! command -v python3 >/dev/null 2>&1; then
  echo "smoke-test: python3 is required for RPC end-to-end verification" >&2
  exit 1
fi

python3 - "${bundle}" <<'PY'
import json
import os
import pathlib
import platform
import shutil
import subprocess
import sys
import tempfile
import wave

bundle = pathlib.Path(sys.argv[1]).resolve()
libexec = bundle / "libexec" / "mkvtui"
mkvtui_bin = bundle / "bin" / "mkvtui"
core_bin = libexec / "mkvtoolnix-core"
encode_bin = libexec / "mtx-encode"
mkvmerge_bin = libexec / "mkvmerge"

# Valid minimal 1x1 red baseline JFIF JPEG (matches tui-rust/tests/core_fuzzer.rs).
TINY_JPEG = bytes([
    0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
    0x48, 0x00, 0x48, 0x00, 0x00, 0xff, 0xe1, 0x00, 0x4c, 0x45, 0x78, 0x69, 0x66, 0x00, 0x00,
    0x4d, 0x4d, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x08, 0x00, 0x01, 0x87, 0x69, 0x00, 0x04, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x1a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xa0, 0x01,
    0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xa0, 0x02, 0x00, 0x04, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0xa0, 0x03, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0xff, 0xed, 0x00, 0x38, 0x50, 0x68, 0x6f,
    0x74, 0x6f, 0x73, 0x68, 0x6f, 0x70, 0x20, 0x33, 0x2e, 0x30, 0x00, 0x38, 0x42, 0x49, 0x4d,
    0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x38, 0x42, 0x49, 0x4d, 0x04, 0x25, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x10, 0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80,
    0x09, 0x98, 0xec, 0xf8, 0x42, 0x7e, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x01, 0x00, 0x01,
    0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xc4, 0x00, 0x1f, 0x00,
    0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4,
    0x00, 0xb5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04,
    0x00, 0x00, 0x01, 0x7d, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41,
    0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42,
    0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17,
    0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
    0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77,
    0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95,
    0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2,
    0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8,
    0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4,
    0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9,
    0xfa, 0xff, 0xc4, 0x00, 0x1f, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
    0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4, 0x00, 0xb5, 0x11, 0x00, 0x02, 0x01, 0x02, 0x04, 0x04,
    0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77, 0x00, 0x01, 0x02, 0x03, 0x11,
    0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81,
    0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72,
    0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86,
    0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3,
    0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9,
    0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6,
    0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3,
    0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03, 0x05, 0x03, 0x03, 0x03, 0x05, 0x06, 0x05, 0x05,
    0x05, 0x05, 0x06, 0x08, 0x06, 0x06, 0x06, 0x06, 0x06, 0x08, 0x0a, 0x08, 0x08, 0x08, 0x08,
    0x08, 0x08, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c,
    0x0c, 0x0e, 0x0e, 0x0e, 0x0e, 0x0e, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f,
    0x0f, 0xff, 0xdb, 0x00, 0x43, 0x01, 0x02, 0x02, 0x02, 0x04, 0x04, 0x04, 0x07, 0x04, 0x04,
    0x07, 0x10, 0x0b, 0x09, 0x0b, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0xff, 0xdd, 0x00, 0x04, 0x00, 0x01,
    0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3f, 0x00, 0xf8,
    0xbe, 0x8a, 0x28, 0xaf, 0xe5, 0x33, 0xfd, 0xfc, 0x3f, 0xff, 0xd9,
])


def send_frame(proc, obj):
    payload = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(payload)}\r\n\r\n".encode("ascii")
    proc.stdin.write(header + payload)
    proc.stdin.flush()


def read_frame(proc):
    headers = {}
    while True:
        line = proc.stdout.readline()
        if not line:
            stderr = proc.stderr.read().decode("utf-8", "replace")
            raise RuntimeError(f"unexpected EOF from RPC child; stderr:\n{stderr}")
        stripped = line.decode("ascii").rstrip("\r\n")
        if stripped == "":
            break
        k, _, v = stripped.partition(":")
        headers[k.strip().lower()] = v.strip()
    length = int(headers["content-length"])
    body = proc.stdout.read(length)
    return json.loads(body.decode("utf-8"))


def call_rpc(proc, req_id, method, params=None):
    req = {"jsonrpc": "2.0", "id": req_id, "method": method}
    if params is not None:
        req["params"] = params
    send_frame(proc, req)
    notifications = []
    while True:
        msg = read_frame(proc)
        if "id" not in msg:
            notifications.append(msg)
            continue
        if msg["id"] != req_id:
            raise AssertionError(f"mismatched RPC id: {msg!r}")
        if "error" in msg:
            raise AssertionError(f"{method} returned error: {msg['error']!r}")
        return msg["result"], notifications


work = pathlib.Path(tempfile.mkdtemp(prefix=".qttest-mkvtui-smoke-"))
try:
    state_dir = work / "state"
    state_dir.mkdir()
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": str(work / "home"),
        "TMPDIR": str(work / "tmp"),
        "MTXCORE_TEST_MODE": "1",
        "MKVTOOLNIX_GUI_STATE_DIR": str(state_dir),
        "MKVTOOLNIX_GUI_CONFIG_FILE": str(state_dir / "prefs.ini"),
        "MKVTUI_THEME": "plain",
    }
    pathlib.Path(env["HOME"]).mkdir()
    pathlib.Path(env["TMPDIR"]).mkdir()
    if platform.system() == "Darwin":
        qt_home = work / ".qttest-home"
        qt_home.mkdir()
        env["CFFIXED_USER_HOME"] = str(qt_home)

    # 1. Verify mtx-encode serve handshake + clean shutdown.
    enc = subprocess.Popen(
        [str(encode_bin), "serve"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        cwd=str(work),
    )
    hello_enc, _ = call_rpc(enc, 1, "core.hello")
    assert "protocol" in hello_enc and "capabilities" in hello_enc, hello_enc
    call_rpc(enc, 2, "core.shutdown")
    assert enc.wait(timeout=10) == 0, f"mtx-encode exit {enc.returncode}"

    # 2. Generate minimal WAV + baseline JPEG fixtures.
    wav_path = work / "Clip.eng.wav"
    with wave.open(str(wav_path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(48000)
        wf.writeframes(b"\x00\x00" * 4800)

    jpg_path = work / "poster.jpg"
    jpg_path.write_bytes(TINY_JPEG)
    out_mkv = work / "out.mkv"

    # 3. Drive mkvtoolnix-core: sibling mkvmerge check, WAV add, JPEG cover art
    #    (proving libqjpeg.so + qt.conf on Linux), mux, and clean shutdown.
    core = subprocess.Popen(
        [str(core_bin), "serve"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        cwd=str(work),
    )
    hello_core, _ = call_rpc(core, 1, "core.hello", {"checkMkvmerge": True})
    assert "coverArt" in hello_core.get("capabilities", []), hello_core

    new_res, _ = call_rpc(core, 2, "merge.new", {"paths": [str(wav_path)]})
    assert len(new_res["files"]) == 1 and len(new_res["tracks"]) == 1, new_res

    call_rpc(core, 3, "merge.set", {"key": "destination", "value": str(out_mkv)})

    choices = [{"path": str(jpg_path)}, {"generate": True}, None, None]
    plan, _ = call_rpc(core, 4, "merge.previewCoverArt", {"choices": choices})
    assert plan["names"] == ["cover.jpg", "small_cover.jpg", None, None], plan

    call_rpc(core, 5, "merge.applyCoverArt", {"choices": choices, "preview": plan})

    run_res, notes = call_rpc(core, 6, "merge.run", {"overwrite": True})
    assert run_res["started"] is True, run_res

    finished = next(
        (n["params"] for n in notes if n.get("method") == "merge.finished"),
        None,
    )
    while finished is None:
        note = read_frame(core)
        if note.get("method") == "merge.finished":
            finished = note["params"]
    assert finished.get("status") == "ok", finished

    call_rpc(core, 7, "core.shutdown")
    assert core.wait(timeout=10) == 0, f"mkvtoolnix-core exit {core.returncode}"

    # 4. Verify muxed MKV via bundled mkvmerge -J.
    ident = subprocess.run(
        [str(mkvmerge_bin), "-J", str(out_mkv)],
        check=True,
        capture_output=True,
        text=True,
        env=env,
    )
    info = json.loads(ident.stdout)
    assert len(info.get("tracks", [])) == 1, info
    att_names = sorted(a.get("file_name") for a in info.get("attachments", []))
    assert att_names == ["cover.jpg", "small_cover.jpg"], info
    for att in info["attachments"]:
        assert att.get("content_type") == "image/jpeg", att

    # 5. Verify mkvtui end-to-end against bundled mkvtoolnix-core + mtx-encode.
    tui = subprocess.run(
        [
            str(mkvtui_bin),
            "--isolated",
            "--no-measure",
            "--once",
            "--size",
            "120x24",
            str(out_mkv),
        ],
        capture_output=True,
        text=True,
        env=env,
        cwd=str(work),
    )
    assert tui.returncode == 0, f"mkvtui exited {tui.returncode}:\n{tui.stderr}"
    assert (
        "out.mkv" in tui.stdout
        and "cover.jpg" in tui.stdout
        and "small_cover.jpg" in tui.stdout
    ), tui.stdout
    print("smoke-test: end-to-end RPC, JPEG cover art, mux, and mkvtui --once passed")
finally:
    shutil.rmtree(work, ignore_errors=True)
PY
