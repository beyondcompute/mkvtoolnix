#!/usr/bin/env bash
set -euo pipefail

# Simple macOS build helper: builds MKVToolNix from the current checkout
# and stages the GUI into ./MKVToolNix.app.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_NAME="MKVToolNix"
APP_DIR="${ROOT_DIR}/${APP_NAME}.app"
CONTENTS_DIR="${APP_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

INFO_PLIST_TMPL="${ROOT_DIR}/packaging/macos/Info.plist"
ICON_SRC="${ROOT_DIR}/share/icons/macos/MKVToolNix.icns"

cd "${ROOT_DIR}"

# Clean prior bundle/build metadata to force a fresh configure/install unless
# CLEAN=0 is set in the environment.
if [[ "${CLEAN:-1}" != "0" ]]; then
  rm -rf "${APP_DIR}" build-config
  if command -v rake >/dev/null 2>&1; then
    rake clean >/dev/null 2>&1 || true
  fi
  rm -f src/common/common_pch.h.pch
  rm -rf rake.d/dependency.d/tmp
fi

mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

if [[ ! -x configure ]]; then
  echo "Running autogen.sh to create configure..."
  ./autogen.sh
fi

if brew_prefix=$(brew --prefix 2>/dev/null); then
  ogg_prefix="${brew_prefix}/opt/libogg"
  vorbis_prefix="${brew_prefix}/opt/libvorbis"
  boost_prefix="${brew_prefix}/opt/boost"
  gmp_prefix="${brew_prefix}/opt/gmp"
  docbook_prefix="${brew_prefix}/opt/docbook-xsl"
  gettext_prefix="${brew_prefix}/opt/gettext"

  for dep_prefix in "$ogg_prefix" "$vorbis_prefix"; do
    if [[ -d "${dep_prefix}" ]]; then
      export PKG_CONFIG_PATH="${dep_prefix}/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
      export CPPFLAGS="-I${dep_prefix}/include ${CPPFLAGS:-}"
      export LDFLAGS="-L${dep_prefix}/lib ${LDFLAGS:-}"
    fi
  done

  for dep_prefix in "$boost_prefix" "$gmp_prefix"; do
    if [[ -d "${dep_prefix}" ]]; then
      export CPPFLAGS="-I${dep_prefix}/include ${CPPFLAGS:-}"
      export LDFLAGS="-L${dep_prefix}/lib ${LDFLAGS:-}"
    fi
  done

  if [[ -d "${gettext_prefix}" ]]; then
    export CPPFLAGS="-I${gettext_prefix}/include ${CPPFLAGS:-}"
    export LDFLAGS="-L${gettext_prefix}/lib ${LDFLAGS:-}"
    export PATH="${gettext_prefix}/bin:${PATH}"
    export PKG_CONFIG_PATH="${gettext_prefix}/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
  fi

  if [[ -d "${docbook_prefix}" ]]; then
    docbook_candidates=(
      "${docbook_prefix}/docbook-xsl"
      "${docbook_prefix}/docbook-xsl-ns"
      "${docbook_prefix}/share/xsl/docbook"
    )
    for candidate in "${docbook_candidates[@]}"; do
      if [[ -d "${candidate}" ]]; then
        export DOCBOOK_XSL_ROOT_DIR="${candidate}"
        break
      fi
    done
  fi
fi

if [[ ! -f build-config ]]; then
  echo "Running configure..."
  configure_args=(
    --prefix="${MACOS_DIR}"
    --bindir="${MACOS_DIR}"
    --datarootdir="${MACOS_DIR}"
  )

  if [[ -d "${boost_prefix:-}" ]]; then
    configure_args+=(--with-boost="${boost_prefix}" --with-boost-libdir="${boost_prefix}/lib")
    export BOOST_ROOT="${boost_prefix}"
  fi

  if [[ -n "${DOCBOOK_XSL_ROOT_DIR:-}" ]]; then
    configure_args+=(--with-docbook-xsl-root="${DOCBOOK_XSL_ROOT_DIR}")
  fi

  ./configure "${configure_args[@]}"
fi

echo "Building..."
rake -j"$(sysctl -n hw.ncpu)"

echo "Staging into ${APP_DIR}..."
rake install prefix="${MACOS_DIR}" datarootdir="${MACOS_DIR}"

MTX_VER=$(awk -F= '/^MTX_VERSION/ {print $2}' build-config 2>/dev/null || echo "0.0.0")

if [[ -d "${MACOS_DIR}/mkvtoolnix" ]]; then
  mv "${MACOS_DIR}/mkvtoolnix" "${MACOS_DIR}/data"
fi

if [[ -x "${MACOS_DIR}/mkvtoolnix-gui" ]]; then
  mv "${MACOS_DIR}/mkvtoolnix-gui" "${MACOS_DIR}/mkvtoolnix-gui.bin"
  cat > "${MACOS_DIR}/mkvtoolnix-gui" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
QT_PREFIX="$(brew --prefix qt@6 2>/dev/null || true)"
DATA_DIR="${APP_DIR}/MacOS"

export XDG_DATA_DIRS="${DATA_DIR}:${QT_PREFIX:+${QT_PREFIX}/share:}${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export QT_PLUGIN_PATH="${APP_DIR}/MacOS/plugins:${QT_PREFIX:+${QT_PREFIX}/plugins}"
export QT_QPA_PLATFORM_PLUGIN_PATH="${APP_DIR}/MacOS/plugins/platforms:${QT_PREFIX:+${QT_PREFIX}/plugins/platforms}"

if [[ -d "${QT_PREFIX}" ]]; then
  export DYLD_LIBRARY_PATH="${APP_DIR}/MacOS/libs:${QT_PREFIX}/lib:${DYLD_LIBRARY_PATH:-}"
fi

exec "${APP_DIR}/MacOS/mkvtoolnix-gui.bin" "$@"
EOF
  chmod +x "${MACOS_DIR}/mkvtoolnix-gui"
fi

if [[ -f "${INFO_PLIST_TMPL}" ]]; then
  sed -e "s/::MTX_VER::/${MTX_VER}/" \
      -e "s/::MACOSX_DEPLOYMENT_TARGET::/${MACOSX_DEPLOYMENT_TARGET:-11}/" \
      < "${INFO_PLIST_TMPL}" > "${CONTENTS_DIR}/Info.plist"
else
  cat > "${CONTENTS_DIR}/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>mkvtoolnix-gui</string>
  <key>CFBundleIdentifier</key><string>org.bunkus.mkvtoolnix</string>
  <key>CFBundleName</key><string>MKVToolNix</string>
  <key>CFBundleShortVersionString</key><string>${MTX_VER}</string>
  <key>CFBundleVersion</key><string>${MTX_VER}</string>
</dict>
</plist>
EOF
fi

cat > "${CONTENTS_DIR}/PkgInfo" <<EOF
APPL????
EOF

if [[ -f "${ICON_SRC}" ]]; then
  mkdir -p "${RESOURCES_DIR}"
  cp "${ICON_SRC}" "${RESOURCES_DIR}/MKVToolNix.icns"
fi

qt_prefix=$(brew --prefix qt@6 2>/dev/null || true)
if [[ -d "${qt_prefix}" ]]; then
  mkdir -p "${MACOS_DIR}/libs" "${MACOS_DIR}/plugins"

  qt_libs=(
    libQt6Core
    libQt6Gui
    libQt6Widgets
    libQt6Network
    libQt6PrintSupport
    libQt6Svg
    libQt6SvgWidgets
    libQt6Concurrent
    libQt6Multimedia
  )

  for lib in "${qt_libs[@]}"; do
    for dylib in "${qt_prefix}/lib/${lib}"*.dylib; do
      [[ -e "${dylib}" ]] && cp -p "${dylib}" "${MACOS_DIR}/libs/" || true
    done
  done

  plugin_groups=(
    iconengines
    imageformats
    platforms
    styles
    tls
    multimedia
  )

  for group in "${plugin_groups[@]}"; do
    src="${qt_prefix}/plugins/${group}"
    dst="${MACOS_DIR}/plugins/${group}"
    [[ -d "${src}" ]] || continue
    mkdir -p "${dst}"
    cp -p "${src}"/*.dylib "${dst}/" 2>/dev/null || true
  done
fi

icon_root="${MACOS_DIR}/icons/hicolor"
if [[ -d "${icon_root}" && ! -f "${icon_root}/index.theme" ]]; then
  dirs=$(find "${icon_root}" -mindepth 1 -maxdepth 1 -type d -exec basename {} \; | tr '\n' ',' | sed 's/,\+$//')
  cat > "${icon_root}/index.theme" <<EOF
[Icon Theme]
Name=Hicolor
Comment=Fallback icon theme
Directories=${dirs}
EOF
fi

echo "Built ${APP_DIR} with bundled Qt libs/plugins (falls back to Homebrew Qt@6 if present)."
