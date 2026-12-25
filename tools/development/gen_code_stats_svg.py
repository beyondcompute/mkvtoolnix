#!/usr/bin/env python3
"""Generate GitHub README light/dark SVG dashboards of MKVToolNix fork code stats."""

from __future__ import annotations

import html
import math
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

EXT_LANG = {
    ".rs": "Rust",
    ".cpp": "C++",
    ".cc": "C++",
    ".cxx": "C++",
    ".c": "C",
    ".h": "C++",
    ".hpp": "C++",
    ".hh": "C++",
    ".rb": "Ruby",
    ".sh": "Shell",
    ".bash": "Shell",
    ".py": "Python",
    ".pl": "Perl",
}
CODE_LANGS = {"Rust", "C++", "C", "Ruby", "Shell", "Python", "Perl"}


def get_lang(path: str) -> str:
    _, ext = os.path.splitext(os.path.basename(path).lower())
    return EXT_LANG.get(ext, "Other")


def count_lines(path: str) -> int:
    with open(path, "rb") as f:
        return sum(1 for _ in f)


def rust_prod_test_split(path: str) -> tuple[int, int]:
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        lines = f.readlines()
    total = len(lines)
    if "/tests/" in path or path.endswith("tests.rs"):
        return 0, total
    for idx, line in enumerate(lines):
        if re.match(r"^\s*#\[cfg\(test\)\]", line):
            nxt = lines[idx + 1] if idx + 1 < total else ""
            if re.match(r"^\s*(pub(\([^)]*\))?\s+)?mod\s+", nxt):
                return idx, total - idx
    return total, 0


def subsystem_of(path: str) -> tuple[str, str]:
    """Return (group_key, subsystem_label) for a fork-added production file."""
    if path.startswith("tui-rust/src/"):
        rel = path.removeprefix("tui-rust/src/")
        if rel == "theme.rs":
            return ("tui", "Theming & terminal probe")
        if rel in ("mouse.rs", "keys.rs", "hints.rs"):
            return ("tui", "Input (mouse, keys, hints)")
        if rel in (
            "layout.rs",
            "ui/mod.rs",
            "ui/tracks.rs",
            "ui/files.rs",
            "ui/status.rs",
            "ui/editor.rs",
            "ui/help.rs",
            "ui/log.rs",
            "ui/confirm.rs",
            "preview.rs",
        ):
            return ("tui", "TUI layout & rendering")
        if rel in (
            "app/opening.rs",
            "app/saving.rs",
            "app/dialogs.rs",
            "ui/open.rs",
            "ui/save.rs",
            "ui/path_box.rs",
            "paths.rs",
        ):
            return ("tui", "Open/Save dialogs & paths")
        if rel in ("app/encoding.rs", "ui/encode.rs", "encoder.rs"):
            return ("tui", "Audio re-encoding (TUI + sidecar)")
        if rel in ("cover_art.rs", "cover_preview.rs", "cover_session.rs", "ui/cover_art.rs"):
            return ("tui", "Cover art (TUI + core)")
        if rel in ("editor.rs", "document.rs", "runtime/external.rs", "viewer.rs"):
            return ("tui", "$EDITOR & external viewer")
        if rel in (
            "model.rs",
            "wire.rs",
            "session.rs",
            "core/client.rs",
            "core/mod.rs",
            "command.rs",
            "pace.rs",
        ):
            return ("tui", "TUI state, model & RPC client")
        return ("tui", "TUI app loop & runtime")
    if path.startswith("encode-rust/") or path.startswith("encode-protocol/"):
        return ("tui", "Audio re-encoding (TUI + sidecar)")
    if path.startswith("rpc-framing/"):
        return ("core", "Core RPC, framing & session")
    if path.startswith("src/mkvtoolnix-core/"):
        bn = os.path.basename(path)
        if bn.startswith(("rpc", "session", "main", "undo", "gui_link")):
            return ("core", "Core RPC, framing & session")
        if bn.startswith(("cover_art",)):
            return ("tui", "Cover art (TUI + core)")
        if bn.startswith(("chapters", "tags", "metadata_files", "attachments", "subtitle_extractor")):
            return ("core", "Core metadata, attachments & extract")
        if bn.startswith(("mux_runner", "job_queue", "destination", "tab_policy", "file_extent", "track_binding")):
            return ("core", "Core mux, queue & safety")
        return ("core", "Core editing & drop rules")
    if path.startswith("src/mkvtoolnix-gui/"):
        return ("core", "Shared Qt/core glue")
    return ("core", "Core other")


def resolve_upstream_base(repo_root: Path) -> str:
    candidates = (
        "release-104.0",
        "upstream/main",
        "2836ac01aa18cabf13fb37b9d2fc1afc5fb5408a",
    )
    for ref in candidates:
        res = subprocess.run(
            ["git", "merge-base", ref, "HEAD"],
            cwd=repo_root,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        if res.returncode == 0 and res.stdout.strip():
            return res.stdout.strip()
    raise RuntimeError(
        f"could not resolve upstream merge-base from any of: {', '.join(candidates)}"
    )


def compute_stats(repo_root: Path) -> dict:
    base = resolve_upstream_base(repo_root)
    head_short = subprocess.check_output(
        ["git", "rev-parse", "--short", "HEAD"], cwd=repo_root, text=True
    ).strip()
    head_date = subprocess.check_output(
        ["git", "show", "-s", "--format=%cs", "HEAD"], cwd=repo_root, text=True
    ).strip()
    tracked = subprocess.check_output(["git", "ls-files"], cwd=repo_root, text=True).splitlines()
    diff_lines = subprocess.check_output(
        ["git", "diff", "--name-status", base], cwd=repo_root, text=True
    ).splitlines()
    status_map = {line.split("\t")[-1]: line.split("\t")[0][0] for line in diff_lines}

    # Include this generator before it is staged/committed so `just code-stats` gives
    # identical counts before and after commit while ignoring untracked scratch files.
    try:
        self_rel = Path(__file__).resolve().relative_to(repo_root.resolve()).as_posix()
    except ValueError:
        self_rel = None
    if self_rel and self_rel not in status_map:
        tracked.append(self_rel)
        status_map[self_rel] = "A"

    numstat = subprocess.check_output(
        ["git", "diff", "--numstat", "--diff-filter=M", base], cwd=repo_root, text=True
    ).splitlines()
    mod_code_files = mod_ins = mod_dels = 0
    for line in numstat:
        a, d, p = line.split("\t", 2)
        if a == "-" or get_lang(p) not in CODE_LANGS:
            continue
        mod_code_files += 1
        mod_ins += int(a)
        mod_dels += int(d)

    repo_footprint = Counter()
    fork_langs = Counter()
    prod_vs_tests = Counter()
    tui_subsystems = Counter()
    core_subsystems = Counter()

    for rel in tracked:
        full = repo_root / rel
        if not full.is_file():
            continue
        lang = get_lang(rel)
        if lang not in CODE_LANGS:
            continue
        n = count_lines(str(full))
        st = status_map.get(rel)

        if rel.startswith("lib/"):
            repo_footprint["Vendored upstream (lib/)"] += n
        elif st == "A":
            repo_footprint["Fork-added code"] += n
        elif st == "M":
            repo_footprint["Modified upstream files"] += n
        else:
            repo_footprint["Untouched upstream"] += n

        if st == "A":
            fork_langs[lang] += n
            if lang == "Rust":
                if "/examples/" in rel:
                    prod_vs_tests["Tools & examples"] += n
                    continue
                pr, te = rust_prod_test_split(str(full))
                prod_vs_tests["Prod (Rust)"] += pr
                if "/tests/" in rel:
                    prod_vs_tests["Tests (Rust integ)"] += te
                else:
                    prod_vs_tests["Tests (Rust unit)"] += te
                if pr > 0:
                    grp, label = subsystem_of(rel)
                    (tui_subsystems if grp == "tui" else core_subsystems)[label] += pr
            elif rel.startswith("tests/") or rel.startswith("src/model-harness/"):
                prod_vs_tests["Tests (RPC, corpus & Qt)"] += n
            elif rel.startswith("tools/") or rel.startswith("rake.d/"):
                prod_vs_tests["Tools & examples"] += n
            else:
                prod_vs_tests["Prod (C++)"] += n
                grp, label = subsystem_of(rel)
                (tui_subsystems if grp == "tui" else core_subsystems)[label] += n

    return {
        "head_short": head_short,
        "head_date": head_date,
        "repo_footprint": repo_footprint,
        "mod_code_files": mod_code_files,
        "mod_ins": mod_ins,
        "mod_dels": mod_dels,
        "fork_langs": fork_langs,
        "prod_vs_tests": prod_vs_tests,
        "tui_subsystems": tui_subsystems,
        "core_subsystems": core_subsystems,
    }


THEMES = {
    "light": {
        "bg": "#ffffff",
        "card_bg": "#f6f8fa",
        "card_border": "#d0d7de",
        "text": "#1f2328",
        "muted": "#59636e",
        "track": "#e6ebf1",
        "slice_stroke": "#f6f8fa",
        "label_on_slice": "#ffffff",
        # (a) Repo footprint
        "a": ["#8c959f", "#bfc7d0", "#0969da", "#cf222e"],
        # (b) Languages
        "b": ["#0969da", "#bc4c00", "#cf222e", "#1a7f37"],
        # (d) Prod vs Tests
        "d": ["#0969da", "#1a7f37", "#8250df", "#9a6700"],
        # (c) Subsystems: TUI cools & Core warms
        "tui": [
            "#0550ae",
            "#0969da",
            "#218bff",
            "#0e8a8a",
            "#1b7c83",
            "#3192aa",
            "#54aeff",
            "#58a6ff",
            "#79c0ff",
        ],
        "core": ["#a40e26", "#cf222e", "#d44b00", "#e16f24", "#e89b3c"],
        "tui_group": "#0969da",
        "core_group": "#cf222e",
    },
    "dark": {
        "bg": "#0d1117",
        "card_bg": "#161b22",
        "card_border": "#30363d",
        "text": "#e6edf3",
        "muted": "#8b949e",
        "track": "#262c36",
        "slice_stroke": "#161b22",
        "label_on_slice": "#ffffff",
        "a": ["#484f58", "#6e7681", "#2f81f7", "#f85149"],
        "b": ["#2f81f7", "#db6d28", "#f85149", "#3fb950"],
        "d": ["#2f81f7", "#3fb950", "#a371f7", "#d29922"],
        "tui": [
            "#1f6feb",
            "#388bfd",
            "#58a6ff",
            "#1b8a8f",
            "#2ea8a0",
            "#39c5cf",
            "#6cb6ff",
            "#79c0ff",
            "#a5d6ff",
        ],
        "core": ["#da3633", "#f85149", "#db6d28", "#f0883e", "#d29922"],
        "tui_group": "#58a6ff",
        "core_group": "#f85149",
    },
}

FONT_SANS = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif"
FONT_MONO = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"


def fmt_k(n: int) -> str:
    if n >= 100_000:
        return f"{n / 1000:.0f}k"
    if n >= 10_000:
        return f"{n / 1000:.1f}k"
    return f"{n:,}"


def polar(cx: float, cy: float, r: float, deg: float) -> tuple[float, float]:
    rad = math.radians(deg)
    return cx + r * math.cos(rad), cy + r * math.sin(rad)


def pie_slice_path(
    cx: float, cy: float, r: float, start_deg: float, end_deg: float
) -> str:
    sweep = end_deg - start_deg
    if sweep >= 359.999:
        mid = start_deg + 180.0
        x1, y1 = polar(cx, cy, r, start_deg)
        x2, y2 = polar(cx, cy, r, mid)
        return (
            f"M {x1:.2f} {y1:.2f} "
            f"A {r:.2f} {r:.2f} 0 1 1 {x2:.2f} {y2:.2f} "
            f"A {r:.2f} {r:.2f} 0 1 1 {x1:.2f} {y1:.2f} Z"
        )
    x1, y1 = polar(cx, cy, r, start_deg)
    x2, y2 = polar(cx, cy, r, end_deg)
    large = 1 if sweep > 180.0 else 0
    return (
        f"M {cx:.2f} {cy:.2f} "
        f"L {x1:.2f} {y1:.2f} "
        f"A {r:.2f} {r:.2f} 0 {large} 1 {x2:.2f} {y2:.2f} Z"
    )


def arc_stroke_path(cx: float, cy: float, r: float, start_deg: float, end_deg: float) -> str:
    x1, y1 = polar(cx, cy, r, start_deg)
    x2, y2 = polar(cx, cy, r, end_deg)
    large = 1 if (end_deg - start_deg) > 180.0 else 0
    return f"M {x1:.2f} {y1:.2f} A {r:.2f} {r:.2f} 0 {large} 1 {x2:.2f} {y2:.2f}"


def esc(text: str) -> str:
    return html.escape(text, quote=True)


def render_small_card(
    x: float,
    y: float,
    w: float,
    h: float,
    title: str,
    slices: list[tuple[str, int, str]],  # (label, value, color)
    footnote: str,
    pal: dict,
) -> list[str]:
    total = sum(v for _, v, _ in slices)
    out = [
        f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" fill="{pal["card_bg"]}" stroke="{pal["card_border"]}" stroke-width="1"/>',
        f'<text x="{x + 20}" y="{y + 30}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="15" font-weight="600">{esc(title)}</text>',
        f'<text x="{x + w - 20}" y="{y + 30}" text-anchor="end" fill="{pal["muted"]}" font-family="{FONT_MONO}" font-size="12" font-weight="600">{esc(fmt_k(total))} LOC</text>',
    ]
    cx = x + w / 2
    cy = y + 150
    r_out = 50.0

    angle = -90.0
    callouts: list[dict] = []
    for label, val, color in slices:
        if val <= 0:
            continue
        sweep = 360.0 * val / total
        d = pie_slice_path(cx, cy, r_out, angle, angle + sweep)
        out.append(
            f'<path d="{d}" fill="{color}" stroke="{pal["slice_stroke"]}" stroke-width="1.5" stroke-linejoin="round"/>'
        )
        pct = 100.0 * val / total
        mid_deg = ((angle + sweep / 2.0 + 90.0) % 360.0) - 90.0
        callouts.append(
            {
                "label": label,
                "val": val,
                "pct": pct,
                "color": color,
                "mid_deg": mid_deg,
            }
        )
        angle += sweep

    has_upper_right = any(-90.0 <= c["mid_deg"] <= -25.0 for c in callouts)
    sides: dict[str, list[dict]] = {"left": [], "right": []}
    for c in callouts:
        mid_deg = c["mid_deg"]
        routed_top_sliver = mid_deg > 255.0 and not has_upper_right
        side = "right" if (math.cos(math.radians(mid_deg)) >= 0 or routed_top_sliver) else "left"
        if routed_top_sliver:
            ex = cx + 10.0
            ey = cy - r_out - 17.0
        else:
            rad = math.radians(mid_deg)
            r_elbow = r_out + 10.0 + 7.0 * (math.sin(rad) ** 2)
            ex, ey = polar(cx, cy, r_elbow, mid_deg)
        n_lines = len(c["label"].split("\n")) + 1
        c["side"] = side
        c["ex"] = ex
        c["ey"] = ey
        c["block_h"] = n_lines * 13.5 + 6.0
        sides[side].append(c)

    y_min = y + 68.0
    y_max = y + h - 54.0
    for items in sides.values():
        if not items:
            continue
        items.sort(key=lambda c: c["ey"])
        items[0]["ey"] = max(items[0]["ey"], y_min)
        for i in range(1, len(items)):
            min_gap = (items[i - 1]["block_h"] + items[i]["block_h"]) / 2.0 + 4.0
            if items[i]["ey"] - items[i - 1]["ey"] < min_gap:
                items[i]["ey"] = items[i - 1]["ey"] + min_gap
        items[-1]["ey"] = min(items[-1]["ey"], y_max)
        for i in range(len(items) - 2, -1, -1):
            min_gap = (items[i]["block_h"] + items[i + 1]["block_h"]) / 2.0 + 4.0
            if items[i + 1]["ey"] - items[i]["ey"] < min_gap:
                items[i]["ey"] = items[i + 1]["ey"] - min_gap
        items[0]["ey"] = max(items[0]["ey"], y_min)

    for c in callouts:
        mid_deg = c["mid_deg"]
        x0, y0 = polar(cx, cy, r_out, mid_deg)
        ex, ey = c["ex"], c["ey"]
        if c["side"] == "right":
            sx = max(ex + 6.0, cx + 22.0) if abs(ey - cy) > r_out else ex + 6.0
            tx = sx + 4.0
            anchor = "start"
        else:
            sx = min(ex - 6.0, cx - 22.0) if abs(ey - cy) > r_out else ex - 6.0
            tx = sx - 4.0
            anchor = "end"
        stroke_col = "#8c959f" if c["color"].lower() == "#bfc7d0" else c["color"]
        out.append(
            f'<polyline points="{x0:.1f},{y0:.1f} {ex:.1f},{ey:.1f} {sx:.1f},{ey:.1f}" fill="none" stroke="{stroke_col}" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>'
        )
        name_lines = c["label"].split("\n")
        n_lines = len(name_lines) + 1
        lh = 13.5
        first_y = ey - ((n_lines - 1) * lh) / 2.0 + 3.5
        for li, name_line in enumerate(name_lines):
            out.append(
                f'<text x="{tx:.1f}" y="{first_y + li * lh:.1f}" text-anchor="{anchor}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="11.5" font-weight="600">{esc(name_line)}</text>'
            )
        stats_y = first_y + len(name_lines) * lh
        out.append(
            f'<text x="{tx:.1f}" y="{stats_y:.1f}" text-anchor="{anchor}" fill="{pal["muted"]}" font-family="{FONT_MONO}" font-size="9.8">'
            f'<tspan fill="{pal["text"]}" font-weight="700">{c["pct"]:.1f}%</tspan> · {c["val"]:,}</text>'
        )

    out.append(
        f'<line x1="{x + 20}" y1="{y + h - 34}" x2="{x + w - 20}" y2="{y + h - 34}" stroke="{pal["card_border"]}" stroke-width="1"/>'
    )
    out.append(
        f'<text x="{x + 20}" y="{y + h - 14}" fill="{pal["muted"]}" font-family="{FONT_SANS}" font-size="11">{esc(footnote)}</text>'
    )
    return out


def render_svg(stats: dict, theme_name: str) -> str:
    pal = THEMES[theme_name]
    w, h = 1200, 870
    elems: list[str] = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">',
        f'<rect width="{w}" height="{h}" rx="14" fill="{pal["bg"]}"/>',
        f'<text x="28" y="42" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="22" font-weight="700">MKVToolNix Fork — Codebase Anatomy</text>',
        f'<text x="28" y="64" fill="{pal["muted"]}" font-family="{FONT_SANS}" font-size="13">Code lines vs upstream release-104.0 (excludes translations, docs, XML fixtures &amp; JSON)</text>',
        f'<text x="{w - 28}" y="42" text-anchor="end" fill="{pal["muted"]}" font-family="{FONT_MONO}" font-size="12">release-104.0..{esc(stats["head_short"])} · {esc(stats["head_date"])}</text>',
    ]

    # (a) Repository Code Footprint (with vendored lib/ right after untouched upstream)
    rf = stats["repo_footprint"]
    slices_a = [
        ("Untouched\nupstream", rf["Untouched upstream"], pal["a"][0]),
        ("Vendored (lib/)", rf["Vendored upstream (lib/)"], pal["a"][1]),
        ("Fork-added\ncode", rf["Fork-added code"], pal["a"][2]),
        ("Modified upstream", rf["Modified upstream files"], pal["a"][3]),
    ]
    elems.extend(
        render_small_card(
            24,
            84,
            368,
            282,
            "(a) Repository Code Footprint",
            slices_a,
            f"{stats['mod_code_files']} modified files diff: +{stats['mod_ins']:,} / -{stats['mod_dels']:,} LOC",
            pal,
        )
    )

    # (b) Fork-Added Languages
    fl = stats["fork_langs"]
    slices_b = [
        ("Rust", fl["Rust"], pal["b"][0]),
        ("C++", fl["C++"], pal["b"][1]),
        ("Ruby (tests)", fl["Ruby"], pal["b"][2]),
        ("Shell & Python", fl["Shell"] + fl["Python"], pal["b"][3]),
    ]
    elems.extend(
        render_small_card(
            416,
            84,
            368,
            282,
            "(b) Fork-Added Languages",
            slices_b,
            "Ruby covers RPC/corpus tests & release scripts",
            pal,
        )
    )

    # (d) Fork Code: Production vs Tests
    pt = stats["prod_vs_tests"]
    prod_total = pt["Prod (Rust)"] + pt["Prod (C++)"]
    rust_test_total = pt["Tests (Rust integ)"] + pt["Tests (Rust unit)"]
    slices_d = [
        ("Production\n(Rust + C++)", prod_total, pal["d"][0]),
        ("Rust tests", rust_test_total, pal["d"][1]),
        ("RPC, corpus\n& Qt tests", pt["Tests (RPC, corpus & Qt)"], pal["d"][2]),
        ("Tools & examples", pt["Tools & examples"], pal["d"][3]),
    ]
    elems.extend(
        render_small_card(
            808,
            84,
            368,
            282,
            "(d) Fork Code: Prod vs Tests",
            slices_d,
            f"Prod {fmt_k(pt['Prod (Rust)'])} Rust + {fmt_k(pt['Prod (C++)'])} C++ · Rust integ/unit {fmt_k(pt['Tests (Rust integ)'])}/{fmt_k(pt['Tests (Rust unit)'])}",
            pal,
        )
    )

    # (c) Large Hero Card: Fork Production Subsystems (TUI + Core united)
    hx, hy, hw, hh = 24, 386, 1152, 460
    elems.append(
        f'<rect x="{hx}" y="{hy}" width="{hw}" height="{hh}" rx="12" fill="{pal["card_bg"]}" stroke="{pal["card_border"]}" stroke-width="1"/>'
    )
    tui_items = sorted(stats["tui_subsystems"].items(), key=lambda kv: -kv[1])
    core_items = sorted(stats["core_subsystems"].items(), key=lambda kv: -kv[1])
    tui_sum = sum(v for _, v in tui_items)
    core_sum = sum(v for _, v in core_items)
    sub_total = tui_sum + core_sum

    elems.append(
        f'<text x="{hx + 24}" y="{hy + 32}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="16" font-weight="600">(c) Fork Production Subsystems (TUI + Core)</text>'
    )
    elems.append(
        f'<text x="{hx + hw - 24}" y="{hy + 32}" text-anchor="end" fill="{pal["muted"]}" font-family="{FONT_SANS}" font-size="12.5">{sub_total:,} production LOC (excludes inline #[cfg(test)] &amp; test suites)</text>'
    )

    # Large Pie on the left
    cx, cy = hx + 215.0, hy + 250.0
    r_out = 150.0

    tui_colored = [(k, v, pal["tui"][i % len(pal["tui"])]) for i, (k, v) in enumerate(tui_items)]
    core_colored = [(k, v, pal["core"][i % len(pal["core"])]) for i, (k, v) in enumerate(core_items)]
    all_slices = tui_colored + core_colored

    angle = -90.0
    tui_start = angle
    for _, val, color in tui_colored:
        sweep = 360.0 * val / sub_total
        d = pie_slice_path(cx, cy, r_out, angle, angle + sweep)
        elems.append(
            f'<path d="{d}" fill="{color}" stroke="{pal["slice_stroke"]}" stroke-width="1.5" stroke-linejoin="round"/>'
        )
        pct = 100.0 * val / sub_total
        if pct >= 5.5:
            lx, ly = polar(cx, cy, r_out * 0.68, angle + sweep / 2)
            elems.append(
                f'<text x="{lx:.1f}" y="{ly + 4:.1f}" text-anchor="middle" fill="{pal["label_on_slice"]}" font-family="{FONT_MONO}" font-size="11.5" font-weight="700">{pct:.1f}%</text>'
            )
        angle += sweep
    tui_end = angle

    core_start = angle
    for _, val, color in core_colored:
        sweep = 360.0 * val / sub_total
        d = pie_slice_path(cx, cy, r_out, angle, angle + sweep)
        elems.append(
            f'<path d="{d}" fill="{color}" stroke="{pal["slice_stroke"]}" stroke-width="1.5" stroke-linejoin="round"/>'
        )
        pct = 100.0 * val / sub_total
        if pct >= 5.5:
            lx, ly = polar(cx, cy, r_out * 0.68, angle + sweep / 2)
            elems.append(
                f'<text x="{lx:.1f}" y="{ly + 4:.1f}" text-anchor="middle" fill="{pal["label_on_slice"]}" font-family="{FONT_MONO}" font-size="11.5" font-weight="700">{pct:.1f}%</text>'
            )
        angle += sweep
    core_end = angle

    # Subtle outer group bracket arcs around the pie
    gap = 2.0
    elems.append(
        f'<path d="{arc_stroke_path(cx, cy, r_out + 11, tui_start + gap, tui_end - gap)}" fill="none" stroke="{pal["tui_group"]}" stroke-width="4" stroke-linecap="round"/>'
    )
    elems.append(
        f'<path d="{arc_stroke_path(cx, cy, r_out + 11, core_start + gap, core_end - gap)}" fill="none" stroke="{pal["core_group"]}" stroke-width="4" stroke-linecap="round"/>'
    )

    # Group summary pills centered directly below the pie
    elems.append(
        f'<rect x="{cx - 162}" y="{cy + r_out + 24}" width="10" height="10" rx="2.5" fill="{pal["core_group"]}"/>'
    )
    elems.append(
        f'<text x="{cx - 146}" y="{cy + r_out + 33}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="12" font-weight="600">Core &amp; Glue {100 * core_sum / sub_total:.1f}%</text>'
    )
    elems.append(
        f'<rect x="{cx - 8}" y="{cy + r_out + 24}" width="10" height="10" rx="2.5" fill="{pal["tui_group"]}"/>'
    )
    elems.append(
        f'<text x="{cx + 8}" y="{cy + r_out + 33}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="12" font-weight="600">TUI &amp; Features {100 * tui_sum / sub_total:.1f}%</text>'
    )

    # Right-hand structured subsystem table with mini horizontal bars
    rx = hx + 430
    rw = hw - 454  # 698px
    bar_x = rx + 265
    bar_w = 270
    max_sub = max(v for _, v, _ in all_slices)

    def draw_group(title: str, group_sum: int, group_color: str, items: list[tuple[str, int, str]], top_y: float) -> float:
        elems.append(
            f'<text x="{rx}" y="{top_y}" fill="{group_color}" font-family="{FONT_SANS}" font-size="12.5" font-weight="700">{esc(title)}</text>'
        )
        elems.append(
            f'<text x="{rx + rw}" y="{top_y}" text-anchor="end" fill="{pal["muted"]}" font-family="{FONT_MONO}" font-size="12">{group_sum:,} LOC ({100 * group_sum / sub_total:.1f}%)</text>'
        )
        elems.append(
            f'<line x1="{rx}" y1="{top_y + 6}" x2="{rx + rw}" y2="{top_y + 6}" stroke="{pal["card_border"]}" stroke-width="1"/>'
        )
        cur_y = top_y + 24
        for name, val, color in items:
            pct = 100.0 * val / sub_total
            fill_w = max(3.0, bar_w * val / max_sub)
            elems.append(
                f'<rect x="{rx}" y="{cur_y - 9}" width="10" height="10" rx="2.5" fill="{color}"/>'
            )
            elems.append(
                f'<text x="{rx + 17}" y="{cur_y}" fill="{pal["text"]}" font-family="{FONT_SANS}" font-size="12.5">{esc(name)}</text>'
            )
            elems.append(
                f'<rect x="{bar_x}" y="{cur_y - 8}" width="{bar_w}" height="8" rx="4" fill="{pal["track"]}"/>'
            )
            elems.append(
                f'<rect x="{bar_x}" y="{cur_y - 8}" width="{fill_w:.1f}" height="8" rx="4" fill="{color}"/>'
            )
            elems.append(
                f'<text x="{rx + rw}" y="{cur_y}" text-anchor="end" fill="{pal["muted"]}" font-family="{FONT_MONO}" font-size="12">{val:,} ({pct:4.1f}%)</text>'
            )
            cur_y += 22.5
        return cur_y

    next_y = draw_group(
        "TUI & Features",
        tui_sum,
        pal["tui_group"],
        tui_colored,
        hy + 70,
    )
    draw_group(
        "Core Daemon & Glue",
        core_sum,
        pal["core_group"],
        core_colored,
        next_y + 12,
    )

    elems.append("</svg>")
    return "\n".join(elems) + "\n"


def main() -> int:
    repo_root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[2]
    out_dir = Path(sys.argv[2]) if len(sys.argv) > 2 else repo_root / "doc" / "frontend-decoupling"
    out_dir.mkdir(parents=True, exist_ok=True)
    stats = compute_stats(repo_root)
    for theme in ("light", "dark"):
        svg = render_svg(stats, theme)
        svg_path = out_dir / f"code-stats-{theme}.svg"
        svg_path.write_text(svg, encoding="utf-8")
        print(f"wrote {svg_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
