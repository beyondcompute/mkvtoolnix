#!/bin/bash
#
# Measure how much of the logic under test the corpus actually exercises.
#
#   ./tests/corpus/coverage.sh
#
# Uses clang's source-based coverage (-fprofile-instr-generate), not gcov.
# That choice is deliberate and was paid for: `llvm-cov gcov` mis-attributes
# counts around loops and exception edges, and reported a guard in
# SourceFile::loadSettings as never executed while disabling that very guard
# failed exactly one corpus case. Source-based coverage agrees with the
# sabotage. See doc/frontend-decoupling/testing.md section 6.
#
# Two numbers are reported per group. LINES is what most tools mean by
# coverage and is the more flattering of the two. REGIONS counts each
# conditional sub-expression separately, so a half-tested compound condition
# shows up. Region coverage is the one worth acting on.
#
# Instrumentation is a whole-build property here -- objects live next to their
# sources with no per-target object directory (Rakefile:104), so there is
# nowhere to put a second set. The script therefore edits build-config, builds,
# measures, and restores. The restore runs on any exit, including Ctrl-C,
# because leaving instrumented objects behind poisons every later run: a
# --coverage binary writes "profiling:" warnings to stderr, and the corpus's
# rejection cases compare stderr.

set -euo pipefail

cd "$(dirname "$0")/../.."
ROOT=$(pwd)

PROFDIR=${TMPDIR:-/tmp}/mtx-corpus-coverage.$$
BACKUP=$PROFDIR/build-config.orig

INSTR_CXX="-fprofile-instr-generate -fcoverage-mapping"
INSTR_LD="-fprofile-instr-generate"

# The translation units whose coverage we care about: the GUI logic the core
# links, plus the core's own reimplementations.
MEASURED=(
  src/mkvtoolnix-gui/merge/mux_config.cpp
  src/mkvtoolnix-gui/merge/track.cpp
  src/mkvtoolnix-gui/merge/source_file.cpp
  src/mkvtoolnix-gui/merge/attachment.cpp
  src/mkvtoolnix-core/rpc.cpp
  src/mkvtoolnix-core/rpc_tracks.cpp
  src/mkvtoolnix-core/rpc_metadata.cpp
  src/mkvtoolnix-core/rpc_run.cpp
  src/mkvtoolnix-core/tool_process.cpp
  src/mkvtoolnix-core/session.cpp
)

restore() {
  local status=$?
  echo
  echo "restoring an uninstrumented build..."
  [[ -f $BACKUP ]] && cp "$BACKUP" "$ROOT/build-config"
  touch "${MEASURED[@]}" src/mkvtoolnix-core/*.cpp 2>/dev/null || true
  rake apps:core apps:harness >/dev/null 2>&1 || true
  find src \( -name '*.gcda' -o -name '*.gcno' \) -delete 2>/dev/null || true

  # Prove the restore worked rather than assuming it. An instrumented binary
  # left in place is the failure this script most easily causes.
  local leftover
  leftover=$(nm src/mkvtoolnix-core/mkvtoolnix-core 2>/dev/null | grep -c 'profile\|gcov' || true)
  if [[ ${leftover:-0} -gt 0 ]]; then
    echo "WARNING: the rebuilt binary still contains $leftover profiling symbols." >&2
    echo "Run 'rake apps:core' by hand before trusting any later test run." >&2
  else
    echo "clean build restored."
  fi
  rm -rf "$PROFDIR"
  exit $status
}
trap restore EXIT INT TERM

mkdir -p "$PROFDIR"
cp "$ROOT/build-config" "$BACKUP"

echo "building instrumented..."
python3 - "$ROOT/build-config" "$INSTR_CXX" "$INSTR_LD" <<'PY'
import sys, re
path, cxx, ld = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(path).read()
s = re.sub(r'^USER_CXXFLAGS = (.*)$', lambda m: f'USER_CXXFLAGS = {m.group(1)} {cxx}', s, count=1, flags=re.M)
s = re.sub(r'^USER_LDFLAGS = (.*)$',  lambda m: f'USER_LDFLAGS = {m.group(1)} {ld}',   s, count=1, flags=re.M)
open(path, 'w').write(s)
PY

touch "${MEASURED[@]}" src/mkvtoolnix-core/*.cpp
rake apps:core >/dev/null

# Every suite, not just the corpus. The RPC layer is only reached by rpc.rb,
# and measuring the corpus alone would report it as dead code.
echo "running the corpus..."
LLVM_PROFILE_FILE="$PROFDIR/%p.profraw" ruby tests/corpus/run.rb | tail -1
echo "running the RPC suite..."
LLVM_PROFILE_FILE="$PROFDIR/%p.profraw" ruby tests/corpus/rpc.rb | tail -1

xcrun llvm-profdata merge -sparse "$PROFDIR"/*.profraw -o "$PROFDIR/merged.profdata"

BIN=src/mkvtoolnix-core/mkvtoolnix-core
for f in "${MEASURED[@]}"; do
  xcrun llvm-cov report "$BIN" -instr-profile="$PROFDIR/merged.profdata" --show-functions "$f" 2>/dev/null
done > "$PROFDIR/perfunc.txt"

xcrun llvm-cov export "$BIN" -instr-profile="$PROFDIR/merged.profdata" --format=text 2>/dev/null > "$PROFDIR/cov.json"
python3 -c "
import json,sys
d=json.load(open('$PROFDIR/cov.json'))
print('\n'.join(f['name'] for f in d['data'][0]['functions']))
" > "$PROFDIR/names.txt"
xcrun llvm-cxxfilt -n < "$PROFDIR/names.txt" > "$PROFDIR/demangled.txt"

python3 "$ROOT/tests/corpus/coverage_report.py" "$PROFDIR" "$@"
