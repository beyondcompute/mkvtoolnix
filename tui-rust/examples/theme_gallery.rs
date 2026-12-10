//! Self-contained HTML gallery rendering real `mtx-tui` frames across Dark, Light, and Plain modes.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::Parser;
use crossterm::event::{KeyCode, KeyModifiers};
use mtx_tui::app::{Action, App, Pane};
use mtx_tui::preview::{self, Preview};
use mtx_tui::theme::{
    self, DARK_GROUND, LIGHT_GROUND, Mode, Theme, contrast_ratio, indexed_rgb_u8,
};
use mtx_tui::ui::Focus;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use tempfile::TempDir;
use unicode_width::UnicodeWidthStr;

#[derive(Parser)]
#[command(about = "Generate a self-contained HTML gallery of mtx-tui frames across themes")]
struct Options {
    /// Destination HTML file path.
    #[arg(long, default_value = "target/theme-gallery.html")]
    out: PathBuf,

    /// Frame dimensions per screen, as WIDTHxHEIGHT.
    #[arg(long, default_value = "96x24")]
    size: String,

    /// Open the generated HTML file in the default browser after writing it.
    #[arg(long)]
    open: bool,
}

struct Scene {
    id: &'static str,
    pill: &'static str,
    title: &'static str,
    summary: &'static str,
    frames: Vec<(&'static str, &'static str, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CellStyle {
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    dim: bool,
    italic: bool,
    underlined: bool,
    reversed: bool,
}

fn main() -> ExitCode {
    let options = Options::parse();
    let (width, height) = parse_size(&options.size);

    let scenes = build_scenes(width, height);
    let html = render_html(&scenes, width, height);

    if let Some(parent) = options.out.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = fs::create_dir_all(parent)
    {
        eprintln!(
            "theme_gallery: could not create {}: {error}",
            parent.display()
        );
        return ExitCode::FAILURE;
    }

    if let Err(error) = fs::write(&options.out, html) {
        eprintln!(
            "theme_gallery: could not write {}: {error}",
            options.out.display()
        );
        return ExitCode::FAILURE;
    }

    let abs = fs::canonicalize(&options.out).unwrap_or_else(|_| options.out.clone());
    println!("wrote {}", options.out.display());
    println!("file://{}", abs.display());

    if options.open {
        open_in_browser(&abs);
    }

    ExitCode::SUCCESS
}

fn parse_size(raw: &str) -> (u16, u16) {
    let (w, h) = raw
        .split_once(['x', 'X'])
        .and_then(|(w, h)| Some((w.parse::<u16>().ok()?, h.parse::<u16>().ok()?)))
        .filter(|&(w, h)| w >= 40 && h >= 12)
        .unwrap_or((96, 24));
    (w, h)
}

fn build_scenes(width: u16, height: u16) -> Vec<Scene> {
    let modes = [
        ("dark", "Dark", Mode::Dark),
        ("light", "Light", Mode::Light),
        ("plain", "Plain (NO_COLOR)", Mode::Plain),
    ];

    let render_modes = |make_preview: &dyn Fn() -> Preview| -> Vec<(&'static str, &'static str, String)> {
        modes
            .into_iter()
            .map(|(class_name, label, mode)| {
                let mut preview = make_preview().theme(Theme::of(mode));
                let rendered = preview.render(width, height);
                (class_name, label, buffer_to_html(&rendered.buffer))
            })
            .collect()
    };

    let open_dir = TempDir::new().expect("temp dir for Open scene");
    for folder in ["Extras", "Season 01"] {
        fs::create_dir(open_dir.path().join(folder)).expect("fixture subdir");
    }
    for file in ["ep01.mkv", "ep02.mkv", "job.mtxcfg", "movie.mkv", "notes.txt"] {
        fs::write(open_dir.path().join(file), []).expect("fixture file");
    }

    let save_dir = TempDir::new().expect("temp dir for Save scene");
    fs::create_dir(save_dir.path().join("Season 01")).expect("fixture subdir");
    fs::write(save_dir.path().join("job.mtxcfg"), []).expect("fixture config");

    vec![
        Scene {
            id: "main-ok",
            pill: "1. Main + done banner",
            title: "1. Main workspace + mint done banner",
            summary: "Tracks focused on track 2 (Surround), clean mux completion via Notice::Ok -> theme.ok_notice().",
            frames: render_modes(&|| {
                let state = preview::sample_state();
                let track_row = preview::row_for_track(&state, 2).unwrap_or(0);
                let mut app = App::new(state);
                app.set_ok("muxing finished".to_owned());
                Preview::from_app(app).row(track_row)
            }),
        },
        Scene {
            id: "open",
            pill: "2. Open dialog",
            title: "2. Open dialog (↑ ../, ■ dirs, ¹✓ marks, .mtxcfg, dim non-media)",
            summary: "Parent directory shows ↑ ../ and subfolders show ocean ■ before regular text; marked files number cleanly in the 3-cell rail.",
            frames: render_modes(&|| {
                let state = preview::sample_state();
                let mut app = App::starting_from(
                    state,
                    Some(format!("{}/", open_dir.path().display())),
                );
                app.knows_media(["mkv"].into_iter().map(str::to_owned).collect());
                app.act(Action::Open);
                // Directories sort first (../, Extras/, Season 01/), so 5 Space presses
                // walk past the 3 directories and mark ep01.mkv + ep02.mkv.
                for _ in 0..5 {
                    app.key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
                }
                app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
                Preview::from_app(app)
            }),
        },
        Scene {
            id: "save",
            pill: "3. Save config",
            title: "3. Save configuration dialog",
            summary: "Directory entries (../ and Season 01/) beside saved .mtxcfg targets with steady action buttons.",
            frames: render_modes(&|| {
                let mut state = preview::sample_state();
                state.global.destination = save_dir
                    .path()
                    .join("out.mkv")
                    .to_string_lossy()
                    .into_owned();
                let mut app = App::starting_from(
                    state,
                    Some(format!("{}/", save_dir.path().display())),
                );
                app.act(Action::Save);
                Preview::from_app(app)
            }),
        },
        Scene {
            id: "warnings",
            pill: "4. Warnings (Files)",
            title: "4. Warnings notice (Files pane focused)",
            summary: "Mux completion with warnings via Notice::Info -> theme.notice(), distinct from clean mint Notice::Ok.",
            frames: render_modes(&|| {
                let mut app = App::new(preview::sample_state());
                app.set_notice("muxing finished with 7569 warnings".to_owned());
                Preview::from_app(app).focus(Focus::Files)
            }),
        },
        Scene {
            id: "alert",
            pill: "5. Error + drag band",
            title: "5. Error alert + dragged row band",
            summary: "Failure banner via Notice::Alert -> theme.alert_notice(), plus held drag row highlight.",
            frames: render_modes(&|| {
                let state = preview::sample_state();
                let track_row = preview::row_for_track(&state, 2).unwrap_or(0);
                let mut app = App::new(state);
                app.set_error("muxing failed: destination is read-only".to_owned());
                Preview::from_app(app)
                    .row(track_row)
                    .dragging(Pane::Tracks, None)
            }),
        },
        Scene {
            id: "muxing",
            pill: "6. Mux progress",
            title: "6. Active mux progress bar",
            summary: "Live destination progress bar and active mux status banner.",
            frames: render_modes(&|| {
                let mut state = preview::sample_state();
                state.muxing = true;
                let mut app = App::new(state);
                app.note_mux_progress(Some(64));
                Preview::from_app(app)
            }),
        },
    ]
}

fn buffer_to_html(buffer: &Buffer) -> String {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum RunKind {
        Ascii,
        HorizontalRule,
    }

    let mut out = String::new();
    let flush_pending = |out: &mut String,
                         kind: Option<RunKind>,
                         style: Option<CellStyle>,
                         cells: usize,
                         text: &str| {
        match (kind, style) {
            (Some(RunKind::HorizontalRule), Some(style)) => {
                if let Some(svg) = box_drawing_svg("─", style.bold) {
                    flush_span(out, Some(style), cells, &svg, true);
                }
            }
            (Some(RunKind::Ascii), style) => {
                flush_span(out, style, cells, text, false);
            }
            _ => {}
        }
    };

    for y in 0..buffer.area.height {
        out.push_str(r#"<div class="row">"#);
        let mut x = 0u16;
        let mut active: Option<CellStyle> = None;
        let mut active_kind: Option<RunKind> = None;
        let mut run = String::new();
        let mut run_cells = 0usize;

        while x < buffer.area.width {
            let cell = &buffer[(x, y)];
            let symbol = cell.symbol();
            let remaining = usize::from(buffer.area.width - x);
            let cell_width = symbol.width().max(1).min(remaining);
            let is_ascii = symbol.len() == 1 && symbol.as_bytes()[0].is_ascii();
            let style = CellStyle {
                fg: normalize_color(cell.fg),
                bg: normalize_color(cell.bg),
                bold: cell.modifier.contains(Modifier::BOLD),
                dim: cell.modifier.contains(Modifier::DIM),
                italic: cell.modifier.contains(Modifier::ITALIC),
                underlined: cell.modifier.contains(Modifier::UNDERLINED),
                reversed: cell.modifier.contains(Modifier::REVERSED),
            };

            if symbol == "─" {
                if active_kind != Some(RunKind::HorizontalRule) || active != Some(style) {
                    flush_pending(&mut out, active_kind, active, run_cells, &run);
                    run.clear();
                    run_cells = 0;
                    active = Some(style);
                    active_kind = Some(RunKind::HorizontalRule);
                }
                run_cells += cell_width;
            } else if is_ascii {
                if active_kind != Some(RunKind::Ascii) || active != Some(style) {
                    flush_pending(&mut out, active_kind, active, run_cells, &run);
                    run.clear();
                    run_cells = 0;
                    active = Some(style);
                    active_kind = Some(RunKind::Ascii);
                }
                push_escaped(&mut run, symbol);
                run_cells += cell_width;
            } else {
                flush_pending(&mut out, active_kind, active, run_cells, &run);
                run.clear();
                run_cells = 0;
                active = None;
                active_kind = None;

                let glyph = match box_drawing_svg(symbol, style.bold) {
                    Some(svg) => svg,
                    None => {
                        let mut escaped = String::new();
                        push_escaped(&mut escaped, symbol);
                        escaped
                    }
                };
                flush_span(&mut out, Some(style), cell_width, &glyph, true);
            }

            x = x.saturating_add(cell_width as u16);
        }
        flush_pending(&mut out, active_kind, active, run_cells, &run);
        out.push_str("</div>");
    }
    out
}

fn box_drawing_svg(symbol: &str, bold: bool) -> Option<String> {
    let w = if bold { "1.8" } else { "1.1" };
    let body = match symbol {
        "─" => format!(r#"<line x1="0" y1="8" x2="10" y2="8" stroke-width="{w}"/>"#),
        "│" => format!(r#"<line x1="5" y1="-0.4" x2="5" y2="16.4" stroke-width="{w}"/>"#),
        "┌" => format!(r#"<path d="M5 16.4V8H10.3" stroke-width="{w}"/>"#),
        "┐" => format!(r#"<path d="M-0.3 8H5V16.4" stroke-width="{w}"/>"#),
        "└" => format!(r#"<path d="M5 -0.4V8H10.3" stroke-width="{w}"/>"#),
        "┘" => format!(r#"<path d="M-0.3 8H5V-0.4" stroke-width="{w}"/>"#),
        "├" => format!(r#"<path d="M5 -0.4V16.4M5 8H10.3" stroke-width="{w}"/>"#),
        "┤" => format!(r#"<path d="M5 -0.4V16.4M-0.3 8H5" stroke-width="{w}"/>"#),
        "┬" => format!(r#"<path d="M-0.3 8H10.3M5 8V16.4" stroke-width="{w}"/>"#),
        "┴" => format!(r#"<path d="M-0.3 8H10.3M5 -0.4V8" stroke-width="{w}"/>"#),
        "┼" => format!(r#"<path d="M-0.3 8H10.3M5 -0.4V16.4" stroke-width="{w}"/>"#),
        "┃" => r#"<line x1="5" y1="-0.4" x2="5" y2="16.4" stroke-width="2.2"/>"#.to_owned(),
        "║" => r#"<path d="M3.2 -0.4V16.4M6.8 -0.4V16.4" stroke-width="1.1"/>"#.to_owned(),
        _ => return None,
    };
    Some(format!(
        r#"<svg class="bx" viewBox="0 0 10 16" preserveAspectRatio="none" aria-hidden="true">{body}</svg>"#
    ))
}

fn normalize_color(color: Color) -> Option<Color> {
    match color {
        Color::Reset => None,
        other => Some(other),
    }
}

fn flush_span(
    out: &mut String,
    style: Option<CellStyle>,
    cells: usize,
    text: &str,
    is_glyph: bool,
) {
    if text.is_empty() || cells == 0 {
        return;
    }
    let Some(style) = style else {
        let class_attr = if is_glyph { r#" class="g""# } else { "" };
        let _ = write!(out, r#"<span{class_attr} style="grid-column:span {cells};">{text}</span>"#);
        return;
    };

    let (fg, bg) = if style.reversed {
        (style.bg.or(Some(Color::Reset)), style.fg.or(Some(Color::Reset)))
    } else {
        (style.fg, style.bg)
    };

    let css_color = |color: Option<Color>, reset_var: &str, flipped_var: &str| -> Option<String> {
        match color {
            None => None,
            Some(Color::Reset) => Some(flipped_var.to_owned()),
            Some(Color::Indexed(idx)) => {
                let (r, g, b) = indexed_rgb_u8(idx);
                Some(format!("rgb({r},{g},{b})"))
            }
            Some(_) => Some(reset_var.to_owned()),
        }
    };

    let fg_css = if style.reversed {
        css_color(fg, "var(--term-bg)", "var(--term-bg)")
    } else {
        css_color(fg, "var(--term-fg)", "var(--term-fg)")
    };
    let bg_css = if style.reversed {
        css_color(bg, "var(--term-fg)", "var(--term-fg)")
    } else {
        css_color(bg, "var(--term-bg)", "var(--term-bg)")
    };

    let mut decls = format!("grid-column:span {cells};");
    if style.dim {
        let fg_base = fg_css.as_deref().unwrap_or("var(--term-fg)");
        let _ = write!(
            decls,
            "color:color-mix(in srgb, {fg_base} 55%, transparent);"
        );
    } else if let Some(fg) = fg_css {
        let _ = write!(decls, "color:{fg};");
    }
    if let Some(bg) = bg_css {
        let _ = write!(decls, "background:{bg};");
    }
    if style.bold {
        decls.push_str("font-weight:700;");
    }
    if style.italic {
        decls.push_str("font-style:italic;");
    }
    if style.underlined {
        decls.push_str("text-decoration:underline;");
    }

    let class_attr = if is_glyph { r#" class="g""# } else { "" };
    let _ = write!(out, r#"<span{class_attr} style="{decls}">{text}</span>"#);
}

fn push_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn swatch_rows() -> String {
    let dark = Theme::dark();
    let light = Theme::light();

    let hex_of = |color: Option<Color>| -> String {
        match color {
            Some(Color::Indexed(idx)) => {
                let (r, g, b) = indexed_rgb_u8(idx);
                format!("#{r:02x}{g:02x}{b:02x} ({idx})")
            }
            _ => "terminal reset".to_owned(),
        }
    };

    let token_row = |name: &str, ds: ratatui::style::Style, ls: ratatui::style::Style| -> String {
        let ratio_str = |style: ratatui::style::Style, ground: Color| -> String {
            match (style.fg, style.bg) {
                (Some(fg @ Color::Indexed(_)), Some(bg @ Color::Indexed(_))) => {
                    format!(
                        "{:.2}:1 (fg/bg)",
                        contrast_ratio(fg, bg).unwrap_or(0.0)
                    )
                }
                (Some(fg @ Color::Indexed(_)), _) => {
                    format!(
                        "{:.2}:1 (vs ground)",
                        contrast_ratio(fg, ground).unwrap_or(0.0)
                    )
                }
                _ => "terminal fg".to_owned(),
            }
        };

        let chip = |style: ratatui::style::Style, bg_fallback: &str| -> String {
            let fg = match style.fg {
                Some(Color::Indexed(i)) => {
                    let (r, g, b) = indexed_rgb_u8(i);
                    format!("rgb({r},{g},{b})")
                }
                _ => "inherit".to_owned(),
            };
            let bg = match style.bg {
                Some(Color::Indexed(i)) => {
                    let (r, g, b) = indexed_rgb_u8(i);
                    format!("rgb({r},{g},{b})")
                }
                _ => bg_fallback.to_owned(),
            };
            format!(
                r#"<span class="chip" style="color:{fg};background:{bg};">Sample</span>"#
            )
        };

        format!(
            "<tr><td>{name}</td><td>{} <code>{}</code> {}</td><td>{} <code>{}</code> {}</td></tr>",
            chip(ds, "#1c1c1c"),
            hex_of(ds.fg),
            ratio_str(ds, DARK_GROUND),
            chip(ls, "#eeeeee"),
            hex_of(ls.fg),
            ratio_str(ls, LIGHT_GROUND),
        )
    };

    let mut rows = String::new();
    let entries = [
        ("accent", dark.accent(), light.accent()),
        ("destination", dark.destination(), light.destination()),
        ("directory (■/↑)", dark.directory(), light.directory()),
        ("configuration (.mtxcfg)", dark.configuration(), light.configuration()),
        ("dim / secondary", dark.dim(), light.dim()),
        ("ok_notice (mint)", dark.ok_notice(), light.ok_notice()),
        ("notice (warn)", dark.notice(), light.notice()),
        ("alert_notice", dark.alert_notice(), light.alert_notice()),
        (
            "kind video",
            dark.track_kind("video", theme::CursorState::None),
            light.track_kind("video", theme::CursorState::None),
        ),
        (
            "kind audio",
            dark.track_kind("audio", theme::CursorState::None),
            light.track_kind("audio", theme::CursorState::None),
        ),
        (
            "kind subtitles",
            dark.track_kind("subtitles", theme::CursorState::None),
            light.track_kind("subtitles", theme::CursorState::None),
        ),
        (
            "kind meta",
            dark.track_kind("chapters", theme::CursorState::None),
            light.track_kind("chapters", theme::CursorState::None),
        ),
        (
            "kind attachment",
            dark.track_kind("attachment", theme::CursorState::None),
            light.track_kind("attachment", theme::CursorState::None),
        ),
    ];

    for (name, ds, ls) in entries {
        rows.push_str(&token_row(name, ds, ls));
    }
    rows
}

fn render_html(scenes: &[Scene], width: u16, height: u16) -> String {
    let mut nav = String::new();
    let mut body = String::new();

    for scene in scenes {
        let _ = write!(
            nav,
            r##"<a href="#{}" title="{}">{}</a>"##,
            scene.id, scene.title, scene.pill
        );
        let _ = write!(
            body,
            r#"<section class="scene" id="{}">
  <div class="scene-head">
    <h2>{}</h2>
    <p>{}</p>
  </div>
  <div class="grid">"#,
            scene.id, scene.title, scene.summary
        );
        for (class_name, label, pre_html) in &scene.frames {
            let _ = write!(
                body,
                r#"<article class="card theme-{class_name}">
  <header><span class="badge">{label}</span><span class="meta">{width}×{height}</span></header>
  <pre class="term">{pre_html}</pre>
</article>"#
            );
        }
        body.push_str("  </div>\n</section>\n");
    }
    nav.push_str(r##"<a href="#palette" title="Semantic Palette & WCAG Contrast">Palette</a>"##);

    let swatches = swatch_rows();

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>mtx-tui Multi-Theme Gallery ({width}×{height})</title>
<style>
  :root {{
    color-scheme: dark light;
    --page-bg: #111317;
    --card-bg: #191c22;
    --card-border: #2b303a;
    --ui-fg: #e6e9ef;
    --ui-dim: #9aa4b2;
    --dark-bg: #1c1c1c;
    --dark-fg: #e4e4e4;
    --light-bg: #eeeeee;
    --light-fg: #1c1c1c;
    --plain-bg: #ffffff;
    --plain-fg: #111111;
    --font-stack: ui-monospace, Menlo, monospace;
    --font-size: 12px;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    background: var(--page-bg);
    color: var(--ui-fg);
    line-height: 1.4;
  }}
  .page-head {{
    padding: 12px 18px 2px;
  }}
  .page-head h1 {{
    margin: 0;
    font-size: 16px;
    font-weight: 600;
  }}
  .toolbar {{
    position: sticky;
    top: 0;
    z-index: 10;
    background: rgba(17, 19, 23, 0.94);
    backdrop-filter: blur(8px);
    border-bottom: 1px solid var(--card-border);
    padding: 8px 18px;
    display: flex;
    flex-wrap: wrap;
    gap: 8px 14px;
    align-items: center;
  }}
  .scene, .palette {{
    scroll-margin-top: 76px;
  }}
  .controls {{
    display: flex;
    flex-wrap: wrap;
    gap: 10px 14px;
    align-items: center;
    font-size: 12px;
    color: var(--ui-dim);
  }}
  label {{
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }}
  select, button {{
    background: var(--card-bg);
    color: var(--ui-fg);
    border: 1px solid var(--card-border);
    border-radius: 6px;
    padding: 4px 8px;
    font-size: 12px;
    cursor: pointer;
  }}
  .nav {{
    width: 100%;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    font-size: 12px;
  }}
  .nav a {{
    flex: 0 1 auto;
    min-width: 80px;
    text-align: center;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--ui-dim);
    text-decoration: none;
    background: var(--card-bg);
    border: 1px solid var(--card-border);
    border-radius: 999px;
    padding: 3px 10px;
  }}
  .nav a:hover {{ color: var(--ui-fg); border-color: #5f87af; }}
  main {{
    padding: 18px;
    display: flex;
    flex-direction: column;
    gap: 28px;
  }}
  .scene-head h2 {{
    margin: 0 0 2px;
    font-size: 16px;
  }}
  .scene-head p {{
    margin: 0 0 10px;
    font-size: 13px;
    color: var(--ui-dim);
  }}
  .grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 660px), 1fr));
    gap: 14px;
  }}
  .card {{
    background: var(--card-bg);
    border: 1px solid var(--card-border);
    border-radius: 10px;
    overflow: hidden;
    width: fit-content;
    max-width: 100%;
  }}
  .card header {{
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 6px 12px;
    border-bottom: 1px solid var(--card-border);
    font-size: 12px;
    color: var(--ui-dim);
  }}
  .badge {{
    font-weight: 600;
    color: var(--ui-fg);
  }}
  .theme-dark {{
    --term-bg: var(--dark-bg);
    --term-fg: var(--dark-fg);
  }}
  .theme-light {{
    --term-bg: var(--light-bg);
    --term-fg: var(--light-fg);
  }}
  .theme-plain {{
    --term-bg: var(--plain-bg);
    --term-fg: var(--plain-fg);
  }}
  pre.term {{
    margin: 0;
    padding: 12px 14px;
    background: var(--term-bg);
    color: var(--term-fg);
    font-family: var(--font-stack);
    font-size: var(--font-size);
    line-height: 1.18;
    text-underline-offset: 2px;
    overflow-x: auto;
    font-variant-ligatures: none;
  }}
  .row {{
    display: grid;
    grid-template-columns: repeat({width}, 1ch);
    grid-template-rows: 1.18em;
    height: 1.18em;
    line-height: 1.18em;
    white-space: pre;
  }}
  .row > span {{
    height: 1.18em;
    min-height: 0;
    overflow: visible;
  }}
  .row > span.g {{
    text-align: center;
  }}
  .bx {{
    display: block;
    width: 100%;
    height: 1.18em;
    overflow: visible;
    fill: none;
    stroke: currentColor;
    stroke-linecap: butt;
    stroke-linejoin: miter;
  }}
  .bx line, .bx path {{
    vector-effect: non-scaling-stroke;
  }}
  .palette {{
    background: var(--card-bg);
    border: 1px solid var(--card-border);
    border-radius: 10px;
    padding: 14px 16px;
    max-width: 1100px;
  }}
  .palette h2 {{ margin: 0 0 8px; font-size: 16px; }}
  .palette p {{ margin: 0 0 12px; font-size: 13px; color: var(--ui-dim); }}
  table {{ width: 100%; border-collapse: collapse; font-size: 12px; }}
  th, td {{
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--card-border);
  }}
  th {{ color: var(--ui-dim); font-weight: 600; }}
  .chip {{
    display: inline-block;
    padding: 1px 6px;
    border-radius: 4px;
    font-family: var(--font-stack);
    font-size: 11px;
    border: 1px solid rgba(128, 128, 128, 0.35);
  }}
</style>
</head>
<body>
<div class="page-head">
  <h1>mtx-tui multi-theme gallery</h1>
</div>
<header class="toolbar">
  <div class="controls">
    <label>Dark surface
      <select id="darkGround">
        <option value="#1c1c1c|#e4e4e4" selected>WCAG ref (234 #1c1c1c)</option>
        <option value="#000000|#f2f2f2">Terminal.app Pro (#000000)</option>
        <option value="#002b36|#839496">Solarized Dark (#002b36)</option>
        <option value="#282a36|#f8f8f2">Dracula (#282a36)</option>
      </select>
    </label>
    <label>Light surface
      <select id="lightGround">
        <option value="#eeeeee|#1c1c1c" selected>WCAG ref (255 #eeeeee)</option>
        <option value="#ffffff|#000000">Terminal.app Basic (#ffffff)</option>
        <option value="#fdf6e3|#657b83">Solarized Light (#fdf6e3)</option>
        <option value="#f7f3eb|#222222">Warm Paper (#f7f3eb)</option>
      </select>
    </label>
    <label>Plain surface
      <select id="plainGround">
        <option value="#ffffff|#111111" selected>Light (#ffffff)</option>
        <option value="#000000|#eeeeee">Dark (#000000)</option>
      </select>
    </label>
    <label>Size
      <select id="fontSize">
        <option value="11px">11px</option>
        <option value="12px" selected>12px</option>
        <option value="13px">13px</option>
        <option value="14px">14px</option>
      </select>
    </label>
  </div>
  <nav class="nav">{nav}</nav>
</header>
<main>
{body}
<section class="palette" id="palette">
  <h2>Semantic Palette &amp; WCAG Contrast</h2>
  <p>Computed directly from <code>Theme::dark()</code> and <code>Theme::light()</code> using <code>contrast_ratio</code> and conservative grounds (Dark <code>Indexed(234)</code>, Light <code>Indexed(255)</code>). Fixed xterm-256 colors remain exact across terminals; only <code>Color::Reset</code> shifts with the terminal surface selectors above.</p>
  <table>
    <thead><tr><th>Token</th><th>Dark</th><th>Light</th></tr></thead>
    <tbody>{swatches}</tbody>
  </table>
</section>
</main>
<script>
  const root = document.documentElement;
  function bindPair(id, bgVar, fgVar) {{
    document.getElementById(id).addEventListener('change', (e) => {{
      const [bg, fg] = e.target.value.split('|');
      root.style.setProperty(bgVar, bg);
      root.style.setProperty(fgVar, fg);
    }});
  }}
  bindPair('darkGround', '--dark-bg', '--dark-fg');
  bindPair('lightGround', '--light-bg', '--light-fg');
  bindPair('plainGround', '--plain-bg', '--plain-fg');
  document.getElementById('fontSize').addEventListener('change', (e) => {{
    root.style.setProperty('--font-size', e.target.value);
  }});
</script>
</body>
</html>
"##
    )
}

fn open_in_browser(path: &Path) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(error) = Command::new(opener).arg(path).spawn() {
        eprintln!("theme_gallery: could not launch {opener}: {error}");
    }
}
