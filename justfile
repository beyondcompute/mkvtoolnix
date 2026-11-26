# MKVToolNix fork command repertoire — run `just` to list all tasks.
# Delegates to upstream Rakefile, the Rust Cargo workspace, and model checkers
# without cluttering upstream's build definitions.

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

# Build all Rust workspace binaries (mtx-tui, mtx-encode)
[group('build')]
build-rust:
    cargo build

# Build C++ core/tools and the Rust workspace
[group('build')]
build-all: build-core build-rust

# Run macOS configure/build wrapper
[group('build')]
mac-build *args:
    ./mac-build.sh {{args}}

# Build release bundle and install mtx-tui + sidecars into <prefix>/libexec/mtx-tui (symlink in <prefix>/bin)
[group('build')]
install prefix="$HOME/.local": build-core
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release
    prefix="{{prefix}}"
    libexec="${prefix}/libexec/mtx-tui"
    bindir="${prefix}/bin"
    mkdir -p "$libexec" "$bindir"
    install_atomic() {
        local src="$1" name="$2" tmp
        tmp="${libexec}/.${name}.tmp.$$"
        install -m 755 "$src" "$tmp"
        mv -f "$tmp" "${libexec}/${name}"
    }
    install_atomic target/release/mtx-tui mtx-tui
    install_atomic target/release/mtx-encode mtx-encode
    install_atomic src/mkvtoolnix-core/mkvtoolnix-core mkvtoolnix-core
    install_atomic src/mkvmerge mkvmerge
    install_atomic src/mkvextract mkvextract
    ln -sfn "${libexec}/mtx-tui" "${bindir}/mtx-tui"
    echo "Installed mtx-tui bundle to ${libexec}"
    echo "Symlinked ${bindir}/mtx-tui -> ${libexec}/mtx-tui"

# Remove installed mtx-tui symlink and <prefix>/libexec/mtx-tui bundle
[group('build')]
uninstall prefix="$HOME/.local":
    #!/usr/bin/env bash
    set -euo pipefail
    prefix="{{prefix}}"
    rm -f "${prefix}/bin/mtx-tui"
    rm -rf "${prefix}/libexec/mtx-tui"
    echo "Removed ${prefix}/bin/mtx-tui and ${prefix}/libexec/mtx-tui"

# ---- tui -------------------------------------------------------------------

# Launch mtx-tui (pass files or flags after -- or directly)
[group('tui')]
tui *args:
    cargo run -p mtx-tui -- {{args}}

# Render a headless sample TUI frame without starting the core
[group('tui')]
tui-preview size="100x24" theme="dark":
    cargo run -q -p mtx-tui -- --preview --size {{size}} --theme {{theme}}

# Print detected terminal theme mode and detection source
[group('tui')]
tui-theme-probe:
    cargo run -q -p mtx-tui -- --theme-probe

# Print raw terminal key/modifier events until 'q'
[group('tui')]
tui-keys:
    cargo run -q -p mtx-tui -- --keys

# ---- test ------------------------------------------------------------------

# Fast Rust TUI clippy + unit, snapshot, protocol, and parser property tests
[group('test')]
test-tui:
    cd tui-rust && cargo clippy --all-targets && cargo test --lib --bin mtx-tui --test preview_snapshots --test documented_protocol --test parser_properties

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

# Drive skeleton front-end through a full workflow (builds core first)
[group('test')]
test-frontend: build-core
    rake tests:frontend

# End-to-end: core queues a job, real Qt GUI runs it (needs GUI build)
[group('test')]
test-interop:
    rake tests:interop

# Run stateful fuzzers, property suites, and concurrency stress tests (builds core + harness first)
[group('test')]
test-fuzz: build-core build-harness
    MTX_STRICT_TESTS=1 cargo test -p mtx-tui --test tui_fuzzer --test core_fuzzer --test core_measure_stress --test qt_differential_fuzzer -- --include-ignored
    MTX_STRICT_TESTS=1 cargo test -p mtx-tui --test parser_properties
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

# Model-check Rust framing and cover selectors with Kani (needs cargo-kani)
[group('verify')]
kani:
    rake tests:kani

# Model-check C++ scan lifecycle with TLC (needs TLA2TOOLS_JAR)
[group('verify')]
tla:
    #!/usr/bin/env bash
    set -euo pipefail
    : "${TLA2TOOLS_JAR:?Set TLA2TOOLS_JAR to the path of tla2tools.jar}"
    model_dir=$(mktemp -d)
    trap 'rm -rf "$model_dir"' EXIT
    cp tests/model-checking/ScanLifecycle.tla tests/model-checking/ScanLifecycle.cfg "$model_dir"
    (cd "$model_dir" && java -jar "$TLA2TOOLS_JAR" -workers 2 ScanLifecycle)

# Report corpus coverage over core logic
[group('verify')]
coverage:
    rake tests:coverage

# List upstream/all Rake tasks without 80-column truncation
[group('verify')]
rake-list pattern="":
    COLUMNS=200 rake -T {{pattern}}
