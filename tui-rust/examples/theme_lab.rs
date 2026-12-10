//! Lightweight theme & icon lab sharing `mtx_tui::theme` and WCAG contrast math.

use clap::Parser;
use mtx_tui::theme::{self, Mode, Theme, contrast_ratio, ground_for, indexed_rgb_u8};
use ratatui::style::{Color, Modifier, Style};

#[derive(Parser)]
#[command(about = "Preview directory icons, folder blues, and status banners using mtx-tui theme math")]
struct Options {
    /// Override terminal theme detection (dark, light, or plain).
    #[arg(long, value_enum)]
    theme: Option<Mode>,
}

fn main() {
    let options = Options::parse();
    let (reason, mode) = match options.theme {
        Some(mode) => ("--theme flag", mode),
        None => theme::detected(),
    };
    let theme = Theme::of(mode);
    let ground = ground_for(mode);

    println!(
        "{}",
        paint(
            &format!("mtx-tui theme lab  •  mode: {mode:?}  ({reason})"),
            theme.normal().add_modifier(Modifier::BOLD),
        )
    );
    let ground_note = match ground {
        Some(bg) => format!("WCAG reference ground: {} ({})", color_label(bg), hex_of(bg)),
        None => "Plain mode: no ANSI colours emitted; contrast is carried by modifiers".to_owned(),
    };
    println!("{}", paint(&ground_note, theme.dim()));
    println!();

    print_icon_cards(&theme);
    println!();
    print_folder_colors(&theme, mode, ground);
    println!();
    print_banners(&theme, mode, ground);
}

fn paint(text: &str, style: Style) -> String {
    let mut codes: Vec<String> = Vec::new();
    if style.add_modifier.contains(Modifier::BOLD) {
        codes.push("1".into());
    }
    if style.add_modifier.contains(Modifier::DIM) {
        codes.push("2".into());
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        codes.push("3".into());
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        codes.push("4".into());
    }
    if style.add_modifier.contains(Modifier::REVERSED) {
        codes.push("7".into());
    }
    if let Some(Color::Indexed(idx)) = style.fg {
        codes.push(format!("38;5;{idx}"));
    }
    if let Some(Color::Indexed(idx)) = style.bg {
        codes.push(format!("48;5;{idx}"));
    }

    if codes.is_empty() {
        text.to_owned()
    } else {
        format!("\x1b[{}m{}\x1b[0m", codes.join(";"), text)
    }
}

fn hex_of(color: Color) -> String {
    match color {
        Color::Indexed(index) => {
            let (r, g, b) = indexed_rgb_u8(index);
            format!("#{r:02x}{g:02x}{b:02x}")
        }
        _ => "default".to_owned(),
    }
}

fn color_label(color: Color) -> String {
    match color {
        Color::Indexed(index) => format!("{index:>3}"),
        _ => "rst".to_owned(),
    }
}

fn grade(ratio: f64) -> &'static str {
    if ratio >= 4.5 {
        "AA >=4.5"
    } else if ratio >= 3.0 {
        "UI >=3.0"
    } else {
        "low <3.0"
    }
}

fn print_icon_cards(theme: &Theme) {
    println!(
        "{}",
        paint(
            "1. FOLDER GUTTER ICONS (3-cell lane, Open-box alignment)",
            theme.heading().add_modifier(Modifier::BOLD),
        )
    );

    struct Card {
        title: &'static str,
        parent_mark: &'static str,
        dir_mark: &'static str,
    }

    let cards = [
        Card {
            title: "square ■ (U+25A0)",
            parent_mark: " \u{25a0} ",
            dir_mark: " \u{25a0} ",
        },
        Card {
            title: "horiz rect ▬ (U+25AC)",
            parent_mark: " \u{25ac} ",
            dir_mark: " \u{25ac} ",
        },
        Card {
            title: "1-cell folder ▙ (U+2599)",
            parent_mark: " \u{2599} ",
            dir_mark: " \u{2599} ",
        },
        Card {
            title: "2-cell folder ▙▄",
            parent_mark: "\u{2599}\u{2584} ",
            dir_mark: "\u{2599}\u{2584} ",
        },
        Card {
            title: "lower block ▄ (U+2584)",
            parent_mark: " \u{2584} ",
            dir_mark: " \u{2584} ",
        },
        Card {
            title: "small square ▪ (U+25AA)",
            parent_mark: " \u{25aa} ",
            dir_mark: " \u{25aa} ",
        },
        Card {
            title: "vertical bar ▍ (U+258D)",
            parent_mark: " \u{258d} ",
            dir_mark: " \u{258d} ",
        },
        Card {
            title: "↑ parent + ■ child [live]",
            parent_mark: " \u{2191} ",
            dir_mark: " \u{25a0} ",
        },
    ];

    let inner_w = 33usize;
    let border = theme.border(false);
    let dir_style = theme.directory();
    let normal = theme.normal();
    let dim = theme.dim();

    let render_card = |card: &Card| -> Vec<String> {
        let title_w = card.title.chars().count();
        let top_dashes = inner_w.saturating_sub(title_w + 2);
        let top = format!(
            "{}{}{}{}",
            paint("┌─ ", border),
            paint(card.title, theme.heading()),
            paint(&"─".repeat(top_dashes), border),
            paint("┐", border),
        );

        let row = |mark: &str, mark_style: Style, name: &str, name_style: Style| -> String {
            let name_pad = inner_w.saturating_sub(3 + name.chars().count());
            format!(
                "{}{}{}{}{}",
                paint("│", border),
                paint(mark, mark_style),
                paint(name, name_style),
                " ".repeat(name_pad),
                paint("│", border),
            )
        };

        let bottom = paint(&format!("└{}┘", "─".repeat(inner_w)), border);
        vec![
            top,
            row(card.parent_mark, dir_style, "../", normal),
            row(card.dir_mark, dir_style, "Season 01/", normal),
            row("   ", normal, "movie.mkv", normal),
            row("\u{00b9}\u{2713} ", normal, "ep01.mkv", normal),
            row("   ", dim, "notes.txt (dim)", dim),
            bottom,
        ]
    };

    for pair in cards.chunks(2) {
        let left = render_card(&pair[0]);
        let right = render_card(&pair[1]);
        for (l, r) in left.into_iter().zip(right) {
            println!("  {l}  {r}");
        }
    }
}

fn print_folder_colors(theme: &Theme, mode: Mode, ground: Option<Color>) {
    println!(
        "{}",
        paint(
            "2. FOLDER MARKER BLUES (with .mtxcfg beside, checked against reference ground)",
            theme.heading().add_modifier(Modifier::BOLD),
        )
    );

    if mode == Mode::Plain {
        let normal = theme.normal();
        let bold = theme.directory();
        println!(
            "  {}  |  {}  (Plain uses Modifier::BOLD, no color)",
            paint(" ■ Season 01/", normal),
            paint(" ■ ", bold) + &paint("Season 01/", normal),
        );
        return;
    }

    let ground = ground.expect("colour theme has reference ground");
    let current = theme.directory().fg;

    let candidates: &[(u8, &str)] = match mode {
        Mode::Dark => &[
            (39, "old kind_meta (bright cyan-blue)"),
            (75, "soft sky"),
            (74, "muted sky"),
            (68, "slate cornflower (configuration text)"),
            (67, "steel blue"),
            (33, "azure/royal"),
            (37, "teal"),
            (31, "current directory (ocean, UI >=3.0)"),
            (61, "quiet slate (UI-only >=3.0)"),
        ],
        Mode::Light => &[
            (19, "old kind_meta (deep navy)"),
            (23, "border teal"),
            (24, "steel teal"),
            (25, "calm blue (configuration text)"),
            (60, "cool slate"),
            (26, "royal medium"),
            (61, "muted blue"),
            (31, "current directory (ocean, UI >=3.0)"),
            (67, "steel (UI-only >=3.0)"),
        ],
        Mode::Plain => &[],
    };

    for &(idx, note) in candidates {
        let fg = Color::Indexed(idx);
        let style = Style::default().fg(fg);
        let r = contrast_ratio(fg, ground).unwrap_or(0.0);
        let tag = if Some(fg) == current { "*" } else { " " };
        let glyphs = format!(
            "{} {} {} {}  {}",
            paint(" \u{2584} ", style) + &paint("Dir/", theme.normal()),
            paint(" \u{25a0} ", style) + &paint("Dir/", theme.normal()),
            paint(" \u{25ac} ", style) + &paint("Dir/", theme.normal()),
            paint(" \u{2599} ", style) + &paint("Dir/", theme.normal()),
            paint("job.mtxcfg", style),
        );
        println!(
            " {tag} idx {:>3} {}  {:>5.2}:1 {:<8} | {}  {}",
            idx,
            hex_of(fg),
            r,
            grade(r),
            glyphs,
            paint(note, theme.dim()),
        );
    }
}

fn print_banners(theme: &Theme, mode: Mode, ground: Option<Color>) {
    println!(
        "{}",
        paint(
            "3. STATUS BANNERS: \"done\" vs \"info\" vs \"warnings\" vs \"failed\"",
            theme.heading().add_modifier(Modifier::BOLD),
        )
    );

    let show_row = |kind: &str, text: &str, style: Style, note: &str| {
        let padded = format!(" {text:<38}");
        let banner = paint(&padded, style);
        let metrics = match (style.fg, style.bg) {
            (Some(fg), Some(bg)) if fg != Color::Reset && bg != Color::Reset => {
                let fg_bg = contrast_ratio(fg, bg).unwrap_or(0.0);
                let bg_g = ground
                    .and_then(|g| contrast_ratio(bg, g))
                    .map(|v| format!("  bg/grd {v:>4.2}:1"))
                    .unwrap_or_default();
                format!(
                    "fg {} {}  bg {} {}  fg/bg {:>5.2}:1{}",
                    color_label(fg),
                    hex_of(fg),
                    color_label(bg),
                    hex_of(bg),
                    fg_bg,
                    bg_g,
                )
            }
            _ => format!("modifiers: {:?}", style.add_modifier),
        };
        println!(
            "  {} {}  {}  {}",
            paint(&format!("{kind:<20}"), theme.dim()),
            banner,
            metrics,
            paint(note, theme.dim()),
        );
    };

    show_row(
        "CURRENT ok",
        "muxing finished",
        theme.ok_notice(),
        "uses Notice::Ok -> ok_notice()",
    );
    show_row(
        "CURRENT warn",
        "muxing finished with 7569 warnings",
        theme.notice(),
        "also uses Notice::Info -> notice()",
    );
    show_row(
        "CURRENT failed",
        "muxing failed: see the mux log",
        theme.alert_notice(),
        "uses Notice::Alert -> alert_notice()",
    );

    println!();
    println!("  {}", paint("Candidate split styles:", theme.dim()));

    match mode {
        Mode::Dark => {
            show_row(
                "done (mint/forest)",
                "muxing finished",
                Style::default()
                    .fg(Color::Indexed(194))
                    .bg(Color::Indexed(22)),
                "calm green done",
            );
            show_row(
                "done (white/forest)",
                "muxing finished",
                Style::default()
                    .fg(Color::Indexed(231))
                    .bg(Color::Indexed(22)),
                "crisp green done",
            );
            show_row(
                "info (neutral grey)",
                "saved configuration",
                Style::default()
                    .fg(Color::Indexed(231))
                    .bg(Color::Indexed(239)),
                "quiet neutral info",
            );
            show_row(
                "info (slate blue)",
                "saved configuration",
                Style::default()
                    .fg(Color::Indexed(231))
                    .bg(Color::Indexed(24)),
                "cool blue info",
            );
            show_row(
                "warn (cream/amber)",
                "muxing finished with 7569 warnings",
                Style::default()
                    .fg(Color::Indexed(229))
                    .bg(Color::Indexed(94)),
                "warm amber warning",
            );
            show_row(
                "warn (gold)",
                "muxing finished with 7569 warnings",
                Style::default()
                    .fg(Color::Indexed(232))
                    .bg(Color::Indexed(178)),
                "muted gold warning",
            );
        }
        Mode::Light => {
            show_row(
                "done (mint)",
                "muxing finished",
                Style::default()
                    .fg(Color::Indexed(22))
                    .bg(Color::Indexed(194)),
                "soft mint done",
            );
            show_row(
                "done (sage)",
                "muxing finished",
                Style::default()
                    .fg(Color::Indexed(22))
                    .bg(Color::Indexed(151)),
                "clear sage done",
            );
            show_row(
                "info (grey)",
                "saved configuration",
                Style::default()
                    .fg(Color::Indexed(232))
                    .bg(Color::Indexed(253)),
                "neutral grey info",
            );
            show_row(
                "info (ice teal)",
                "saved configuration",
                Style::default()
                    .fg(Color::Indexed(23))
                    .bg(Color::Indexed(195)),
                "cool ice info",
            );
            show_row(
                "warn (cream/amber)",
                "muxing finished with 7569 warnings",
                Style::default()
                    .fg(Color::Indexed(94))
                    .bg(Color::Indexed(229)),
                "soft yellow warning",
            );
            show_row(
                "warn (warm sand)",
                "muxing finished with 7569 warnings",
                Style::default()
                    .fg(Color::Indexed(58))
                    .bg(Color::Indexed(222)),
                "warm amber warning",
            );
        }
        Mode::Plain => {
            show_row(
                "info (dim)",
                "saved configuration",
                Style::default().add_modifier(Modifier::DIM),
                "plain modifier",
            );
            show_row(
                "done (bold)",
                "muxing finished",
                Style::default().add_modifier(Modifier::BOLD),
                "plain modifier",
            );
            show_row(
                "warn (reversed)",
                "muxing finished with 7569 warnings",
                Style::default().add_modifier(Modifier::REVERSED),
                "plain modifier",
            );
            show_row(
                "failed (bold+rev)",
                "muxing failed: see the mux log",
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::REVERSED),
                "plain modifier",
            );
        }
    }
}
