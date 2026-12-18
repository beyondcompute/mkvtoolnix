# MKVToolNix fork command repertoire — run `just` to list all tasks.
# Delegates to upstream Rakefile, the Rust Cargo workspace, and model checkers
# without cluttering upstream's build definitions.

default_prefix := home_directory() / ".local"

_default:
    @just --list --unsorted

# ---- build -----------------------------------------------------------------

# Build mkvtoolnix-core and required CLI tools (mkvmerge, mkvextract)
[group('build')]
build-core:
    rake apps:core apps:mkvmerge apps:mkvextract

# Build the Qt model differential harness
[group('build')]
build-harness:
    rake apps:harness

# Build all Rust workspace binaries (mkvtui, mtx-encode)
[group('build')]
build-rust:
    cargo build

# Build C++ core/tools and the Rust workspace
[group('build')]
build-all: build-core build-rust

# Configure the C++ build on macOS using Homebrew dependencies (then run `just build-all`)
[group('build')]
[positional-arguments]
configure-mac *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ ! -x configure ]]; then
        ./autogen.sh
    fi
    if ! brew_prefix="$(brew --prefix 2>/dev/null)"; then
        echo "Homebrew (brew) is required for configure-mac" >&2
        exit 1
    fi
    for dep in libogg libvorbis boost gmp gettext; do
        dep_prefix="${brew_prefix}/opt/${dep}"
        if [[ -d "${dep_prefix}" ]]; then
            export CPPFLAGS="-I${dep_prefix}/include ${CPPFLAGS:-}"
            export LDFLAGS="-L${dep_prefix}/lib ${LDFLAGS:-}"
            if [[ -d "${dep_prefix}/lib/pkgconfig" ]]; then
                export PKG_CONFIG_PATH="${dep_prefix}/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
            fi
            if [[ -d "${dep_prefix}/bin" ]]; then
                export PATH="${dep_prefix}/bin:${PATH}"
            fi
        fi
    done
    qt_prefix="${brew_prefix}/opt/qt@6"
    if [[ -d "${qt_prefix}" ]]; then
        if [[ -d "${qt_prefix}/bin" ]]; then
            export PATH="${qt_prefix}/bin:${PATH}"
        fi
        if [[ -d "${qt_prefix}/lib/pkgconfig" ]]; then
            export PKG_CONFIG_PATH="${qt_prefix}/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
        fi
    fi
    configure_args=()
    boost_prefix="${brew_prefix}/opt/boost"
    if [[ -d "${boost_prefix}" ]]; then
        configure_args+=(--with-boost="${boost_prefix}" --with-boost-libdir="${boost_prefix}/lib")
        export BOOST_ROOT="${boost_prefix}"
    fi
    docbook_prefix="${brew_prefix}/opt/docbook-xsl"
    for candidate in \
        "${docbook_prefix}/docbook-xsl" \
        "${docbook_prefix}/docbook-xsl-ns" \
        "${docbook_prefix}/share/xsl/docbook"; do
        if [[ -d "${candidate}" ]]; then
            configure_args+=(--with-docbook-xsl-root="${candidate}")
            break
        fi
    done
    ./configure ${configure_args[@]+"${configure_args[@]}"} "$@"
    # Upstream rake.d/pch.rb only tracks common_pch.h, not build-config or the
    # compiler version, so clear stale PCH files when re-configuring after a
    # compiler upgrade.
    rm -f src/common/common_pch.h.pch src/common/common_pch.h.gch src/common/common_pch.h.pch-*

# Build release bundle and install mkvtui + sidecars into <prefix>/libexec/mkvtui (symlink in <prefix>/bin)
[group('build')]
[positional-arguments]
install prefix=default_prefix: build-core
    #!/usr/bin/env bash
    set -euo pipefail
    prefix="$1"
    if [[ -z "$prefix" || "$prefix" =~ ^/+$ ]]; then
        echo "Refusing unsafe install prefix: '${prefix}'" >&2
        exit 1
    fi
    cargo build --release
    libexec="${prefix}/libexec/mkvtui"
    bindir="${prefix}/bin"
    mkdir -p "$libexec" "$bindir"
    install_atomic() {
        local src="$1" name="$2" tmp
        tmp="${libexec}/.${name}.tmp.$$"
        install -m 755 "$src" "$tmp"
        mv -f "$tmp" "${libexec}/${name}"
    }
    install_atomic target/release/mkvtui mkvtui
    install_atomic target/release/mtx-encode mtx-encode
    install_atomic src/mkvtoolnix-core/mkvtoolnix-core mkvtoolnix-core
    install_atomic src/mkvmerge mkvmerge
    install_atomic src/mkvextract mkvextract
    ln -sfn "${libexec}/mkvtui" "${bindir}/mkvtui"
    echo "Installed mkvtui bundle to ${libexec}"
    echo "Symlinked ${bindir}/mkvtui -> ${libexec}/mkvtui"

# Remove installed mkvtui symlink and <prefix>/libexec/mkvtui bundle
[group('build')]
[positional-arguments]
uninstall prefix=default_prefix:
    #!/usr/bin/env bash
    set -euo pipefail
    prefix="$1"
    if [[ -z "$prefix" || "$prefix" =~ ^/+$ ]]; then
        echo "Refusing unsafe uninstall prefix: '${prefix}'" >&2
        exit 1
    fi
    rm -f "${prefix}/bin/mkvtui"
    rm -rf "${prefix}/libexec/mkvtui"
    echo "Removed ${prefix}/bin/mkvtui and ${prefix}/libexec/mkvtui"

# Remove compiled Rust artifacts (target/) without touching C++ objects
[group('build')]
clean-rust:
    cargo clean

# Remove compiled C++ objects and binaries without touching Rust target/ or build-config
[group('build')]
clean-cpp:
    rake clean

# Remove all compiled build artifacts (Rust, C++, and sanitizer worktrees)
[group('build')]
clean: clean-rust clean-cpp sanitizers-clean

# ---- tui -------------------------------------------------------------------

# Launch mkvtui (pass files or flags after -- or directly)
[group('tui')]
[positional-arguments]
tui *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "${1-}" == "--" ]]; then
        shift
    fi
    exec cargo run -p mkvtui -- "$@"

# Render a headless sample TUI frame without starting the core
[group('tui')]
[positional-arguments]
tui-preview size="100x24" theme="dark":
    cargo run -q -p mkvtui -- --preview --size "$1" --theme "$2"

# Print detected terminal theme mode and detection source
[group('tui')]
tui-theme-probe:
    cargo run -q -p mkvtui -- --theme-probe

# Preview folder markers, palette candidates, and status banners with live WCAG contrast math
[group('tui')]
[positional-arguments]
tui-theme-lab *args:
    cargo run -q -p mkvtui --example theme_lab -- "$@"

# Generate a self-contained HTML gallery of real mkvtui screens across Dark, Light, and Plain themes
[group('tui')]
[positional-arguments]
tui-gallery *args:
    cargo run -q -p mkvtui --example theme_gallery -- "$@"

# Print raw terminal key/modifier events until 'q'
[group('tui')]
tui-keys:
    cargo run -q -p mkvtui -- --keys

# ---- test ------------------------------------------------------------------

# Fast Rust TUI clippy + unit, snapshot, protocol, and parser property tests
[group('test')]
test-tui:
    cd tui-rust && cargo clippy --all-targets && cargo test --lib --bin mkvtui --test preview_snapshots --test documented_protocol --test parser_properties

# Full Rust workspace clippy + tests (all 4 crates)
[group('test')]
test-rust:
    rake tests:tui

# Check TUI rustdoc with warnings denied
[group('test')]
test-rust-docs:
    cd tui-rust && RUSTDOCFLAGS="-D warnings" cargo doc --no-deps

# Run built-in source checks (include guards and justfile/Rakefile sync)
[group('test')]
test-source:
    rake tests:source

# Build and run all fork C++ core & front-end integration suites
[group('test')]
test-fork:
    rake tests:fork

# Run JSON-RPC framing, session state, and stable-id tests (builds core first)
[group('test')]
test-rpc: build-core
    rake tests:rpc

# Run cross-frontend behavioural corpus (builds core first)
[group('test')]
test-corpus: build-core
    rake tests:corpus

# Compare mkvtoolnix-core against real Qt item models (builds core + harness)
[group('test')]
test-diff: build-core build-harness
    rake tests:differential

# Check mkvmerge --identify output against real binary
[group('test')]
test-id:
    rake apps:mkvmerge && rake tests:identification

# End-to-end: core queues a job, real Qt GUI runs it (needs GUI build)
[group('test')]
test-interop:
    rake tests:interop

# Run stateful fuzzers, property suites, and lifecycle stress tests (builds core + harness first)
[group('test')]
test-fuzz: build-core build-harness
    MTX_STRICT_TESTS=1 cargo test -p mkvtui --test tui_fuzzer --test core_fuzzer --test qt_differential_fuzzer -- --include-ignored
    MTX_STRICT_TESTS=1 cargo test -p mkvtui --test parser_properties
    MTX_STRICT_TESTS=1 cargo test -p mtx-encode --bin mtx-encode ffmpeg::proptests
    MTX_STRICT_TESTS=1 cargo test -p mtx-encode --test server_lifecycle

# Record missing corpus goldens
[group('test')]
corpus-create: build-core
    rake tests:corpus:create

# ---- verify ----------------------------------------------------------------

# Run tests:fork and Rust C++-driving fuzzers with ASan + UBSan in cached git worktree
[group('verify')]
asan:
    rake tests:asan

# Run tests:fork and Rust C++-driving fuzzers with TSan in cached git worktree
[group('verify')]
tsan:
    rake tests:tsan

# Run both ASan+UBSan and TSan suites sequentially
[group('verify')]
sanitizers:
    rake tests:sanitizers

# Remove cached sanitizer git worktrees under .cache/sanitizers
[group('verify')]
sanitizers-clean:
    rake tests:sanitizers:clean

# Report corpus coverage over core logic
[group('verify')]
coverage:
    rake tests:coverage

# Regenerate README codebase statistics SVGs (light and dark) from git history
[group('verify')]
code-stats:
    python3 tools/development/gen_code_stats_svg.py

# List upstream/all Rake tasks without 80-column truncation
[group('verify')]
[positional-arguments]
rake-list pattern="":
    COLUMNS=200 rake -T"$1"
