#!/usr/bin/env python3
"""Turn llvm-cov output into the per-group figures the gates are stated in.

Called by coverage.sh; not useful on its own.

Two metrics per group. LINES answers "did this line run at all". REGIONS
counts each conditional sub-expression, so `if (a || b)` is not fully covered
until both operands have decided the branch. Regions are the stricter and more
honest number, and are what the gaps below are ranked by.

Functions are matched on demangled names. Lambdas defined inside a target
function are counted as part of it, which is why the line counts here are
larger than a naive reading of the function bodies suggests.
"""

import json
import os
import re
import sys

GROUPS = {
    "Option builder": (
        ["MuxConfig::buildMkvmergeOptions", "MuxConfig::buildFileNumbers",
         "MuxConfig::buildTrackOrder", "MuxConfig::buildAppendToMapping",
         "Track::buildMkvmergeOptions", "SourceFile::buildMkvmergeOptions",
         "Attachment::buildMkvmergeOptions"],
        95,
    ),
    "Defaults engine": (
        ["Track::setDefaults", "Track::setDefaultsNonRegular",
         "Track::setDefaultsLanguage", "Track::setDefaultsName",
         "Track::setDefaultsFlags", "Track::setDefaultsColor",
         "Track::setDefaultsMuxThis", "Track::setDefaultsForcedDisplayFlag",
         "Track::setDefaultsDisplayDimensions",
         "Track::setDefaultsOriginalLanguageFlag", "SourceFile::setDefaults"],
        95,
    ),
    "RPC layer": (
        ["Server::dispatch", "Server::handle", "Server::serve", "Server::notify",
         "Session::refreshIds", "Session::reset", "Session::file", "Session::track",
         "Session::idFor"],
        0,   # no gate: reported for information, not gated on
    ),
    "load/save/fixOlder": (
        ["MuxConfig::load", "MuxConfig::save", "MuxConfig::fixOlderVersions",
         "MuxConfig::fixOldVersion1", "MuxConfig::fixOldVersion2",
         "SourceFile::saveSettings", "SourceFile::loadSettings",
         "Track::saveSettings", "Track::loadSettings"],
        90,
    ),
}

PREFIXES = ("mtx::gui::Merge::", "mtx::gui::Core::")


def owns(demangled, target):
    """True when this symbol is `target` itself or a lambda inside it."""
    for prefix in PREFIXES:
        full = prefix + target
        if demangled.startswith(full + "(") or (full + "(") in demangled:
            return True
    return False


# llvm-cov region kinds. 0 is ordinary code and 4 is a branch condition; the
# rest are bookkeeping (expansions, skipped preprocessor blocks, gaps) and are
# noise in a to-do list.
REPORTABLE_KINDS = {0, 4}


def source_line(path, number, cache={}):
    if path not in cache:
        try:
            cache[path] = open(path, errors="replace").read().splitlines()
        except OSError:
            cache[path] = []
    lines = cache[path]
    return lines[number - 1].strip() if 0 < number <= len(lines) else ""


def report_gaps(data, demangled, targets, filenames, limit):
    """The specific regions never entered, as a worklist."""
    rows_all = []
    for fn, dem in zip(data, demangled):
        if not any(owns(dem, t) for t in targets):
            continue
        path = fn["filenames"][0] if fn.get("filenames") else None
        for region in fn["regions"]:
            line, _col, _le, _ce, count, file_id, _exp, kind = region[:8]
            if count or kind not in REPORTABLE_KINDS:
                continue
            rows_all.append((path, line, kind))

    from collections import Counter
    per_line = Counter((p, l) for p, l, _t in rows_all)
    for (path, line), n in sorted(per_line.items(), key=lambda kv: -kv[1])[:limit]:
        where = f"{os.path.basename(path)}:{line}" if path else f"?:{line}"
        text = source_line(path, line)
        print(f"   {where:26s} {n:3d} regions  {text[:62]}")
    print(f"   ({len(per_line)} distinct lines, {sum(per_line.values())} regions)")


def main(profdir):
    data = json.load(open(f"{profdir}/cov.json"))["data"][0]["functions"]
    demangled = [l.rstrip("\n") for l in open(f"{profdir}/demangled.txt")]

    # Per-function line coverage, keyed by mangled name.
    lines_by_fn = {}
    for ln in open(f"{profdir}/perfunc.txt"):
        m = re.match(r"^(\S+)\s+\d+\s+\d+\s+[\d.]+%\s+(\d+)\s+(\d+)\s+", ln)
        if m and m.group(1) != "TOTAL":
            lines_by_fn[m.group(1)] = (int(m.group(2)), int(m.group(3)))

    print()
    print(f"{'':22s} {'lines':>16s}  {'regions':>16s}   gate")
    gaps = []
    for group, (targets, gate) in GROUPS.items():
        reg_tot = reg_miss = ln_tot = ln_miss = 0
        kinds = {}
        for fn, dem in zip(data, demangled):
            hit = next((t for t in targets if owns(dem, t)), None)
            if not hit:
                continue
            # Only regions that can execute on this platform count. llvm-cov
            # also emits kind 2 for preprocessor-excluded blocks and kind 3 for
            # gaps; counting those made the option builder look 13 points short
            # of its gate when 97 of its 105 "uncovered" regions were
            # #if defined(SYS_WINDOWS) code that no test here can ever reach.
            regions = [r for r in fn["regions"] if r[7] in REPORTABLE_KINDS]
            missed = sum(1 for r in regions if r[4] == 0)
            reg_tot += len(regions)
            reg_miss += missed
            for r in regions:
                if r[4] == 0:
                    kinds[r[7]] = kinds.get(r[7], 0) + 1
            if fn["name"] in lines_by_fn:
                t, m_ = lines_by_fn[fn["name"]]
                ln_tot += t
                ln_miss += m_
            if missed:
                gaps.append((missed, hit, len(regions)))

        if not reg_tot:
            continue
        lp = 100 * (ln_tot - ln_miss) / ln_tot if ln_tot else float("nan")
        rp = 100 * (reg_tot - reg_miss) / reg_tot
        verdict = "-" if not gate else ("ok" if rp >= gate else f"UNDER by {gate - rp:.1f}")
        print(f"{group:22s} {lp:6.1f}% ({ln_miss:3d} left)  "
              f"{rp:6.1f}% ({reg_miss:3d} left)   {str(gate) + '%' if gate else '   -':>4}  {verdict}")
        if "--kinds" in sys.argv:
            names = {0: "code", 1: "expansion", 2: "skipped(#if)", 3: "gap", 4: "branch"}
            detail = ", ".join(f"{names.get(k, k)}={v}" for k, v in sorted(kinds.items()))
            reachable = kinds.get(0, 0) + kinds.get(4, 0)
            print(f"{'':22s}   of those unexecuted: {detail}")
            print(f"{'':22s}   reachable on this platform: {reachable}")

    if "--gaps" in sys.argv:
        for group, (targets, _gate) in GROUPS.items():
            print()
            print(f"unexecuted regions in {group}:")
            report_gaps(data, demangled, targets, None, 40)
        return

    print()
    print("largest region gaps:")
    seen = set()
    for missed, name, total in sorted(gaps, reverse=True):
        if name in seen:
            continue
        seen.add(name)
        print(f"   {name:44s} {100 * (total - missed) / total:5.1f}%  "
              f"{missed} of {total} regions")
        if len(seen) >= 8:
            break


if __name__ == "__main__":
    main(sys.argv[1])
