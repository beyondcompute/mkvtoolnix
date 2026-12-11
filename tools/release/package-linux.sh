#!/usr/bin/env bash
set -euo pipefail

# Package a self-contained Linux tarball for mkvtui and its sidecars.
# Bundles non-glibc shared libraries into libexec/mkvtui/lib/ and sets
# $ORIGIN-relative RUNPATHs, plus libqjpeg.so + qt.conf for JPEG cover art.

usage() {
  cat <<'EOF' >&2
Usage: package-linux.sh --version <ver> --arch <x86_64|arm64> --out-dir <dir>
EOF
  exit 2
}

version=""
arch=""
out_dir=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      [[ $# -ge 2 ]] || usage
      version="$2"
      shift 2
      ;;
    --arch)
      [[ $# -ge 2 ]] || usage
      arch="$2"
      shift 2
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || usage
      out_dir="$2"
      shift 2
      ;;
    -h|--help)
      usage
      ;;
    *)
      echo "package-linux: unknown argument: $1" >&2
      usage
      ;;
  esac
done

[[ -n "${version}" && -n "${arch}" && -n "${out_dir}" ]] || usage

case "${arch}" in
  x86_64|arm64) ;;
  *)
    echo "package-linux: unsupported arch '${arch}' (expected x86_64 or arm64)" >&2
    exit 2
    ;;
esac

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "package-linux: must run on Linux" >&2
  exit 1
fi

for tool in patchelf ldd tar sha256sum readlink; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "package-linux: required tool missing on PATH: ${tool}" >&2
    exit 1
  fi
done

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${repo_root}"

bins=(
  "target/release/mkvtui:mkvtui"
  "target/release/mtx-encode:mtx-encode"
  "src/mkvtoolnix-core/mkvtoolnix-core:mkvtoolnix-core"
  "src/mkvmerge:mkvmerge"
  "src/mkvextract:mkvextract"
)

for entry in "${bins[@]}"; do
  src="${entry%%:*}"
  if [[ ! -x "${src}" ]]; then
    echo "package-linux: missing built binary: ${src}" >&2
    exit 1
  fi
done

find_qt_plugins() {
  local dir=""
  if command -v qmake6 >/dev/null 2>&1; then
    dir="$(qmake6 -query QT_INSTALL_PLUGINS 2>/dev/null || true)"
  fi
  if [[ -z "${dir}" ]] && command -v qtpaths6 >/dev/null 2>&1; then
    dir="$(qtpaths6 --query QT_INSTALL_PLUGINS 2>/dev/null || true)"
  fi
  if [[ -z "${dir}" || ! -d "${dir}" ]]; then
    local candidate
    for candidate in /usr/lib/*-linux-gnu/qt6/plugins /usr/lib64/qt6/plugins /usr/lib/qt6/plugins; do
      if [[ -d "${candidate}" ]]; then
        dir="${candidate}"
        break
      fi
    done
  fi
  printf '%s\n' "${dir}"
}

qt_plugins="$(find_qt_plugins)"
qjpeg_src="${qt_plugins}/imageformats/libqjpeg.so"
if [[ -z "${qt_plugins}" || ! -f "${qjpeg_src}" ]]; then
  echo "package-linux: could not locate Qt6 JPEG plugin (looked at '${qjpeg_src}')" >&2
  exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

pkg_name="mkvtui-${version}-linux-${arch}"
stage="${work}/${pkg_name}"
libexec="${stage}/libexec/mkvtui"
libdir="${libexec}/lib"
plugins_dir="${libexec}/plugins/imageformats"
docdir="${stage}/share/doc/mkvtui"

mkdir -p "${stage}/bin" "${libdir}" "${plugins_dir}" "${docdir}"

for entry in "${bins[@]}"; do
  src="${entry%%:*}"
  name="${entry##*:}"
  install -m 0755 "${src}" "${libexec}/${name}"
done

actual_version="$("${libexec}/mkvtui" --version)"
if [[ "${actual_version}" != "mkvtui ${version}" ]]; then
  echo "package-linux: version mismatch: binary reports '${actual_version}', expected 'mkvtui ${version}'" >&2
  exit 1
fi

if command -v strip >/dev/null 2>&1; then
  strip --strip-unneeded \
    "${libexec}/mkvtoolnix-core" \
    "${libexec}/mkvmerge" \
    "${libexec}/mkvextract"
fi

ln -sfn "../libexec/mkvtui/mkvtui" "${stage}/bin/mkvtui"

cp -L "${qjpeg_src}" "${plugins_dir}/libqjpeg.so"
chmod 0755 "${plugins_dir}/libqjpeg.so"

cat > "${libexec}/qt.conf" <<'EOF'
[Paths]
Plugins = plugins
EOF

if [[ -f "${repo_root}/COPYING" ]]; then
  cp "${repo_root}/COPYING" "${docdir}/COPYING"
fi

cat > "${docdir}/README.txt" <<EOF
mkvtui ${version} (Linux ${arch})

Install into ~/.local (no root required):

  mkdir -p ~/.local
  tar -xzf ${pkg_name}.tar.gz -C ~/.local --strip-components=1

Ensure ~/.local/bin is on PATH, then run:

  mkvtui

Optional runtime dependency:
  Install ffmpeg on PATH to enable audio track re-encoding inside mkvtui.

Uninstall:
  rm -f ~/.local/bin/mkvtui
  rm -rf ~/.local/libexec/mkvtui
  rm -rf ~/.local/share/doc/mkvtui
EOF

# Exclude glibc, NSS, and GCC/C++ base runtimes so binaries run across distros
# while bundling Qt6, Boost, FLAC, Ogg, Vorbis, GMP, ICU, and transitive libs.
exclude_re='^(linux-vdso\.so|ld-linux.*\.so|libc\.so|libm\.so|libdl\.so|librt\.so|libpthread\.so|libresolv\.so|libutil\.so|libnsl\.so|libanl\.so|libcrypt\.so|libnss_.*\.so|libgcc_s\.so|libstdc\+\+\.so)(\.|$)'

declare -A visited_elf=()
declare -A bundled_sonames=()
queue=(
  "${libexec}/mkvtui"
  "${libexec}/mtx-encode"
  "${libexec}/mkvtoolnix-core"
  "${libexec}/mkvmerge"
  "${libexec}/mkvextract"
  "${plugins_dir}/libqjpeg.so"
)

idx=0
while [[ ${idx} -lt ${#queue[@]} ]]; do
  elf="${queue[${idx}]}"
  idx=$((idx + 1))

  if [[ -n "${visited_elf[${elf}]+x}" ]]; then
    continue
  fi
  visited_elf["${elf}"]=1

  ldd_out="$(ldd "${elf}" 2>&1 || true)"
  if [[ "${ldd_out}" == *"not a dynamic executable"* || "${ldd_out}" == *"statically linked"* ]]; then
    continue
  fi

  while IFS= read -r line; do
    if [[ "${line}" == *"=> not found"* ]]; then
      echo "package-linux: unresolved shared library in ${elf}: ${line}" >&2
      exit 1
    fi

    if [[ "${line}" =~ ^[[:space:]]*([^[:space:]]+)[[:space:]]*=\>[[:space:]]*(/[^[:space:]]+) ]]; then
      soname="${BASH_REMATCH[1]}"
      resolved="${BASH_REMATCH[2]}"
    elif [[ "${line}" =~ ^[[:space:]]*(/[^[:space:]]+) ]]; then
      resolved="${BASH_REMATCH[1]}"
      soname="$(basename "${resolved}")"
    else
      continue
    fi

    if [[ "${soname}" =~ ${exclude_re} ]]; then
      continue
    fi

    if [[ -z "${bundled_sonames[${soname}]+x}" ]]; then
      if [[ ! -f "${resolved}" ]]; then
        echo "package-linux: resolved library does not exist: ${resolved} (from ${elf})" >&2
        exit 1
      fi
      cp -L "${resolved}" "${libdir}/${soname}"
      chmod 0755 "${libdir}/${soname}"
      bundled_sonames["${soname}"]=1
      queue+=("${libdir}/${soname}")
    fi
  done <<< "${ldd_out}"
done

# Force DT_RPATH with $ORIGIN-relative lookup so bundled libs win even when
# LD_LIBRARY_PATH is set.
patchelf --force-rpath --set-rpath "\$ORIGIN/lib" \
  "${libexec}/mkvtoolnix-core" \
  "${libexec}/mkvmerge" \
  "${libexec}/mkvextract"

patchelf --force-rpath --set-rpath "\$ORIGIN/../../lib" "${plugins_dir}/libqjpeg.so"

bundled_count=0
shopt -s nullglob
for so_file in "${libdir}"/*; do
  patchelf --force-rpath --set-rpath "\$ORIGIN" "${so_file}"
  bundled_count=$((bundled_count + 1))
done
shopt -u nullglob

# Self-audit with LD_LIBRARY_PATH cleared to confirm every non-base dep
# resolves inside libexec/mkvtui/lib/.
libdir_real="$(readlink -f "${libdir}")"
audit_targets=(
  "${libexec}/mkvtoolnix-core"
  "${libexec}/mkvmerge"
  "${libexec}/mkvextract"
  "${plugins_dir}/libqjpeg.so"
)

for target in "${audit_targets[@]}"; do
  while IFS= read -r line; do
    if [[ "${line}" == *"=> not found"* ]]; then
      echo "package-linux: audit found missing library in ${target}: ${line}" >&2
      exit 1
    fi
    if [[ "${line}" =~ ^[[:space:]]*([^[:space:]]+)[[:space:]]*=\>[[:space:]]*(/[^[:space:]]+) ]]; then
      soname="${BASH_REMATCH[1]}"
      resolved="${BASH_REMATCH[2]}"
      resolved_real="$(readlink -f "${resolved}")"
      if [[ ! "${soname}" =~ ${exclude_re} && "${resolved_real}" != "${libdir_real}/"* ]]; then
        echo "package-linux: audit failed: ${target} resolves ${soname} outside bundle (${resolved} -> ${resolved_real})" >&2
        exit 1
      fi
    fi
  done < <(env -u LD_LIBRARY_PATH ldd "${target}")
done

mkdir -p "${out_dir}"
tarball="${pkg_name}.tar.gz"
tar -C "${work}" -czf "${out_dir}/${tarball}" "${pkg_name}"
(
  cd "${out_dir}"
  sha256sum "${tarball}" > "${tarball}.sha256"
)

tarball_size="$(du -h "${out_dir}/${tarball}" | cut -f1)"
echo "Packaged ${out_dir}/${tarball} (${tarball_size}, ${bundled_count} bundled shared libraries)"
