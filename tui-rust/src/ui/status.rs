//! Status and key-hint bar.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::{View, display_width, elide_start};

/// Display-cell width of a hint entry (key + space + label + 2-cell trailing gap).
pub(crate) fn cost_of(hint: &crate::ui::Hint) -> usize {
    display_width(hint.key) + display_width(hint.label) + 3
}

/// Orders visible hints by survival priority (R7): leading lifecycle hints first,
/// then by [`crate::app::Rank`] (`Vital` → `Standing` → `Working` → `Spellable`),
/// keeping global/session hints ahead of contextual ones within the same rank.
pub(crate) fn arranged(hints: &[crate::ui::Hint]) -> Vec<&crate::ui::Hint> {
    use crate::app::Scope;

    let leads = |hint: &&crate::ui::Hint| {
        matches!(
            hint.action,
            Some(
                crate::app::Action::Mux
                    | crate::app::Action::Quit
                    | crate::app::Action::Help
                    | crate::app::Action::CycleLog
            )
        )
    };

    let visible = |hint: &&crate::ui::Hint| match hint.scope {
        Scope::Global => true,
        Scope::Session | Scope::Contextual => hint.available,
    };

    let mut shown: Vec<&crate::ui::Hint> = hints.iter().filter(visible).collect();
    shown.sort_by_key(|hint| (!leads(hint), hint.rank, hint.scope == Scope::Contextual));
    shown
}

fn posted(view: &View, message: &crate::app::Message, width: u16) -> Line<'static> {
    let severity = match message.severity {
        crate::app::Severity::Failed => view.theme.alert_notice(),
        crate::app::Severity::Refused | crate::app::Severity::Warning => view.theme.notice(),
    };

    let first = message.text.lines().next().unwrap_or_default();
    let text = super::fit(first, (width as usize).saturating_sub(2));
    Line::from(Span::styled(format!(" {text} "), severity))
}

enum Banner<'a> {
    Pending(&'a str),
    Alert(&'a str),
    Ok(&'a str),
    Notice(&'a str),
    Muxing,
    Extracting,
    Encoding,
    LastPosted(&'a crate::app::Message),
    None,
}

impl<'a> Banner<'a> {
    fn from_view(view: &'a View<'a>) -> Self {
        if let Some(pending) = view.pending {
            Self::Pending(pending)
        } else if view.interrupt_armed
            && let Some(notice) = &view.notice
        {
            Self::Alert(notice.text())
        } else if let Some(crate::app::Notice::Alert(text)) = &view.notice {
            Self::Alert(text)
        } else if view.state.muxing {
            Self::Muxing
        } else if view.state.extracting || view.extracting.running() {
            Self::Extracting
        } else if view.encoding.running() {
            Self::Encoding
        } else if let Some(crate::app::Notice::Ok(text)) = &view.notice {
            Self::Ok(text)
        } else if let Some(crate::app::Notice::Info(text)) = &view.notice {
            Self::Notice(text)
        } else if view.log == crate::app::Log::Line
            && let Some(last) = view.messages.last()
        {
            Self::LastPosted(last)
        } else {
            Self::None
        }
    }
}

fn banner_line(text: &str, width: u16, style: ratatui::style::Style) -> Line<'static> {
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let fitted = super::fit(first, (width as usize).saturating_sub(2));
    Line::from(Span::styled(format!(" {fitted} "), style))
}

fn pending_row(view: &View, label: &str, width: u16) -> Line<'static> {
    let spin = format!(" {} ", super::spinner_frame(view.elapsed_ms));
    let room = (width as usize).saturating_sub(display_width(&spin) + 1);
    let fitted = super::fit(label, room);
    Line::from(vec![
        Span::styled(spin, view.theme.accent()),
        Span::styled(format!("{fitted} "), view.theme.heading()),
    ])
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Vec<crate::ui::Spot> {
    if area.height == 0 || area.width == 0 {
        return Vec::new();
    }
    let rows = area.height.max(1) as usize;
    let width = area.width as usize;

    let mut lines: Vec<Line> = Vec::new();

    let message = match Banner::from_view(view) {
        Banner::Pending(label) => Some(pending_row(view, label, area.width)),
        Banner::Alert(text) => Some(banner_line(text, area.width, view.theme.alert_notice())),
        Banner::Ok(text) => Some(banner_line(text, area.width, view.theme.ok_notice())),
        Banner::Notice(text) => Some(banner_line(text, area.width, view.theme.notice())),
        Banner::Muxing => Some(progress_row(view, area.width, rows == 1)),
        Banner::Extracting => Some(extracting_row(view, area.width, rows == 1)),
        Banner::Encoding => Some(encoding_row(
            view,
            area.width,
            view.encoding.percent(),
            view.elapsed_ms,
        )),
        Banner::LastPosted(last) => Some(posted(view, last, area.width)),
        Banner::None => None,
    };

    let estimate = projected(view);

    // Reserve a minimum floor for the output destination and size projection on the last row.
    let has_output = view
        .facts
        .destination()
        .is_some_and(|destination| !destination.is_empty() || view.focus == crate::app::Focus::Destination);
    let reserve = match has_output {
        true => 3 + LEAST_PATH + estimate.as_deref().map_or(0, display_width),
        false => 0,
    };

    let for_hints = rows.saturating_sub(usize::from(message.is_some()));
    let mut spots: Vec<crate::ui::Spot> = Vec::new();

    if for_hints > 0 && view.mode.entering().is_some() {
        let prompt_hints = [("enter", "save"), ("ctrl+u", "clear"), ("esc", "cancel")];
        let mut row: Vec<Span> = vec![Span::raw(" ")];
        let mut used = 1usize;
        let room = width.saturating_sub(reserve);
        for (key, label) in prompt_hints {
            let cost = display_width(key) + 1 + display_width(label) + 2;
            if used + cost > room {
                break;
            }
            row.push(Span::styled(key, view.theme.heading()));
            row.push(Span::styled(format!(" {label}"), view.theme.normal()));
            row.push(Span::raw("  "));
            used += cost;
        }
        lines.push(Line::from(row));
    } else if for_hints > 0 {
        let mut row: Vec<Span> = vec![Span::raw(" ")];
        let mut used = 1usize;
        let shown = arranged(&view.hints);
        let mut cut = false;

        for entry in &shown {
            let (hint, label, available) = (&entry.key, entry.label, entry.available);
            let cost = cost_of(entry);

            let room = match lines.len() + 1 == for_hints {
                true => width.saturating_sub(reserve),
                false => width,
            };

            if used + cost > room {
                if lines.len() + 1 < for_hints {
                    lines.push(Line::from(std::mem::replace(
                        &mut row,
                        vec![Span::raw(" ")],
                    )));
                    used = 1;
                    let next_room = match lines.len() + 1 == for_hints {
                        true => width.saturating_sub(reserve),
                        false => width,
                    };
                    if used + cost > next_room {
                        cut = true;
                        break;
                    }
                } else {
                    cut = true;
                    break;
                }
            }

            let (key_style, label_style) = if available {
                match entry.handover {
                    true => {
                        let handover = view.theme.handover();
                        (handover, handover)
                    }
                    false => (view.theme.heading(), view.theme.normal()),
                }
            } else {
                (view.theme.dim(), view.theme.dim())
            };

            if let Some(action) = available.then_some(entry.action).flatten() {
                spots.push(crate::ui::Spot {
                    area: Rect {
                        x: area.x + used as u16,
                        y: area.y + lines.len() as u16,
                        width: (cost - 2) as u16,
                        height: 1,
                    },
                    action,
                });
            }

            row.push(Span::styled(*hint, key_style));
            row.push(Span::styled(format!(" {label}"), label_style));
            row.push(Span::raw("  "));
            used += cost;
        }

        if cut {
            let room = width.saturating_sub(reserve);
            // Pop complete 3-span hints so we never leave a half-hint or glue `…` onto a label.
            while used + 1 > room && row.len() >= 4 {
                for _ in 0..3 {
                    used -= display_width(
                        &row.pop()
                            .map(|span| span.content.into_owned())
                            .unwrap_or_default(),
                    );
                }
            }
            let current_y = area.y + lines.len() as u16;
            spots.retain(|spot| {
                if spot.area.y == current_y {
                    (spot.area.x + spot.area.width) <= area.x + used as u16
                } else {
                    true
                }
            });
            row.push(Span::styled("\u{2026}", view.theme.dim()));
        }

        lines.push(Line::from(row));
    }

    if let Some(message) = message {
        lines.insert(0, message);
        lines.truncate(rows);

        for spot in &mut spots {
            spot.area.y += 1;
        }

        spots.retain(|spot| spot.area.y < area.y + rows as u16);
    }

    while lines.len() < rows {
        lines.push(Line::from(Span::raw(" ")));
    }

    let last_row = lines.len().saturating_sub(1);

    if let Some(last) = lines.last_mut() {
        let used: usize = last
            .spans
            .iter()
            .map(|span| display_width(&span.content))
            .sum();

        let output = output_block(view, estimate, width.saturating_sub(used));
        let cost: usize = output.iter().map(|span| display_width(&span.content)).sum();

        if cost > 0 {
            last.spans
                .push(Span::raw(" ".repeat(width.saturating_sub(used + cost))));

            let path_offset = display_width(&output[0].content);
            let path_width = display_width(&output[1].content);
            spots.push(crate::ui::Spot {
                area: Rect {
                    x: area.x + (width - cost + path_offset) as u16,
                    y: area.y + last_row as u16,
                    width: path_width as u16,
                    height: 1,
                },
                action: if view.focus == crate::app::Focus::Destination {
                    crate::app::Action::EditDestination
                } else {
                    crate::app::Action::FocusDestination
                },
            });

            last.spans.extend(output);
        }
    }

    frame.render_widget(Paragraph::new(lines), area);

    spots
}

fn key_hint(action: crate::app::Action, verb: &str) -> String {
    match crate::keys::key_for(action) {
        Some(key) => format!("  {key} {verb}"),
        None => String::new(),
    }
}

fn progress_row(view: &View, width: u16, single_row: bool) -> Line<'static> {
    let stop = key_hint(crate::app::Action::Mux, "stop");
    status_progress_row(view, width, single_row, view.muxing, "muxing", &stop)
}

fn extracting_row(view: &View, width: u16, single_row: bool) -> Line<'static> {
    let stop = key_hint(crate::app::Action::Extract, "stop");
    status_progress_row(view, width, single_row, view.extracting, "extracting", &stop)
}

fn status_progress_row(
    view: &View,
    width: u16,
    single_row: bool,
    progress: crate::app::Muxing,
    verb: &str,
    stop: &str,
) -> Line<'static> {
    let percent = progress.percent().unwrap_or(0).min(100);
    let spin = format!(" {} ", super::spinner_frame(view.elapsed_ms));
    let label = format!("{verb} {percent:>3}%  ");

    let estimate = written_estimate(progress.remaining());
    let log = if single_row
        && !view.messages.is_empty()
        && !matches!(view.log, crate::app::Log::Viewer { .. })
    {
        key_hint(crate::app::Action::CycleLog, "show log")
    } else {
        String::new()
    };
    let room = (width as usize).saturating_sub(
        display_width(&spin)
            + display_width(&label)
            + 5
            + display_width(stop)
            + display_width(&log)
            + display_width(&estimate),
    );
    let filled = room * percent as usize / 100;

    let unfilled_bg = view.theme.editable_background();
    let unfilled_char = if unfilled_bg.bg.is_none() {
        "\u{2591}"
    } else {
        " "
    };

    Line::from(vec![
        Span::styled(spin, view.theme.accent()),
        Span::styled(label, view.theme.heading()),
        Span::styled(" ".repeat(filled), view.theme.progress_fill()),
        Span::styled(
            unfilled_char.repeat(room.saturating_sub(filled)),
            unfilled_bg,
        ),
        Span::styled(estimate, view.theme.accent()),
        Span::styled(stop.to_owned(), view.theme.dim()),
        Span::styled(log, view.theme.dim()),
    ])
}

fn written_estimate(left: Option<std::time::Duration>) -> String {
    match left {
        Some(left) => format!("  {} left", crate::pace::written(left)),
        None => String::new(),
    }
}

/// Stippled progress bar in `theme.destination` for background audio re-encoding.
fn encoding_row(view: &View, width: u16, percent: Option<u8>, elapsed_ms: u128) -> Line<'static> {
    let spin = format!(" {} ", super::spinner_frame(elapsed_ms));
    let label = match percent {
        Some(percent) => format!("encoding {:>3}%  ", percent.min(100)),
        None => "encoding       ".to_owned(),
    };

    let stop = key_hint(crate::app::Action::Encode, "stop");
    let estimate = written_estimate(view.encoding.remaining());
    let room = (width as usize).saturating_sub(
        display_width(&spin)
            + display_width(&label)
            + display_width(&stop)
            + 5
            + display_width(&estimate),
    );

    let filled = percent.map_or(0, |percent| room * (percent.min(100)) as usize / 100);
    let bar = [
        Span::styled("\u{2593}".repeat(filled), view.theme.destination()),
        Span::styled(
            "\u{2591}".repeat(room.saturating_sub(filled)),
            view.theme.read_only(),
        ),
    ];

    let mut spans = vec![
        Span::styled(spin, view.theme.destination()),
        Span::styled(label, view.theme.destination().add_modifier(Modifier::BOLD)),
    ];
    spans.extend(bar);
    spans.push(Span::styled(estimate, view.theme.destination()));
    spans.push(Span::styled(stop, view.theme.dim()));

    Line::from(spans)
}

const LEAST_PATH: usize = 12;

fn output_block(view: &View, estimate: Option<String>, room: usize) -> Vec<Span<'static>> {
    let Some(destination) = view.facts.destination() else {
        return Vec::new();
    };
    let empty_focused = destination.is_empty() && view.focus == crate::app::Focus::Destination;
    if destination.is_empty() && !empty_focused {
        return Vec::new();
    }
    let shown = if empty_focused { "output" } else { destination };

    let estimate = estimate.filter(|text| room >= 3 + LEAST_PATH + display_width(text));
    let for_path = room.saturating_sub(3 + estimate.as_ref().map_or(0, |text| display_width(text)));

    if for_path < LEAST_PATH {
        return Vec::new();
    }

    let mut spans = vec![
        Span::styled(" \u{2192} ", view.theme.dim()),
        Span::styled(elide_start(shown, for_path), {
            let path = view.theme.destination();
            if view.focus == crate::app::Focus::Destination {
                view.theme.cursor_cell(path, false)
            } else {
                path
            }
        }),
    ];

    if let Some(estimate) = estimate {
        spans.push(Span::styled(estimate, view.theme.destination()));
    }

    spans
}

/// Formats projected output size (`~` when all copied streams are measured, `≥` when unmeasured streams exist).
fn projected(view: &View) -> Option<String> {
    use crate::model::Projection;

    let (mark, bytes) = match view.facts.projection() {
        Projection::Unknown => return None,
        Projection::Whole { bytes } => ("~", bytes),
        Projection::Floor { bytes, .. } => ("\u{2265}", bytes),
    };

    let across = if view.state.global.splitting {
        " total"
    } else {
        ""
    };

    let size = crate::model::human_bytes(bytes.get()).replace(' ', "");
    Some(format!(" {mark}{size}{across}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Scope;
    use crate::ui::Hint;

    fn bound_for(
        destination: &str,
        splitting: bool,
        streams: &[(bool, Option<u64>)],
    ) -> crate::model::State {
        let tracks: Vec<String> = streams
            .iter()
            .enumerate()
            .map(|(index, (copy, size))| {
                let properties = match size {
                    Some(bytes) => format!(r#"{{"tag_number_of_bytes":"{bytes}"}}"#),
                    None => "{}".to_owned(),
                };
                format!(
                    r#"{{"id":"t{index}","type":"audio","copy":{copy},"properties":{properties}}}"#
                )
            })
            .collect();

        serde_json::from_str(&format!(
            r#"{{"global":{{"destination":"{destination}","splitting":{splitting}}},
                 "files":[{{"id":"f0","fileName":"/x/a.mkv"}}],"tracks":[{}]}}"#,
            tracks.join(",")
        ))
        .expect("the fixture should deserialise")
    }

    fn whole_bar(state: &crate::model::State, width: u16) -> String {
        let text =
            crate::preview::render_to_text(state, &crate::layout::Layout::default(), width, 14);
        let rows: Vec<&str> = text.lines().collect();

        rows[rows.len().saturating_sub(2)..].join("\n")
    }

    fn bar(state: &crate::model::State, width: u16) -> String {
        let text =
            crate::preview::render_to_text(state, &crate::layout::Layout::default(), width, 14);
        text.lines()
            .last()
            .expect("a frame has a last row")
            .to_owned()
    }

    fn estimate_colour(buffer: &ratatui::buffer::Buffer) -> Option<ratatui::style::Color> {
        let word = ["l", "e", "f", "t"];

        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width.saturating_sub(word.len() as u16) {
                let matched = word
                    .iter()
                    .enumerate()
                    .all(|(offset, letter)| buffer[(x + offset as u16, y)].symbol() == *letter);

                if matched {
                    return buffer[(x, y)].style().fg;
                }
            }
        }

        None
    }

    #[test]
    fn a_hint_is_measured_in_cells_not_characters() {
        let wide = Hint {
            key: "x",
            label: "日本語音声",
            available: true,
            scope: Scope::Global,
            rank: crate::app::Rank::Working,
            handover: false,
            action: None,
        };
        let plain = Hint {
            key: "x",
            label: "abcde",
            available: true,
            scope: Scope::Global,
            rank: crate::app::Rank::Working,
            handover: false,
            action: None,
        };

        assert_eq!(
            cost_of(&plain),
            9,
            "an ASCII hint is its characters plus the spacing"
        );
        assert_eq!(
            cost_of(&wide),
            14,
            "five wide characters are ten cells, not five"
        );
        assert_eq!(
            wide.label.chars().count(),
            5,
            "and counting characters would have said nine"
        );
    }

    #[test]
    fn an_estimate_wears_the_colour_of_its_own_bar() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);

        let paced = || {
            let mut pace = crate::pace::Pace::began_ms_ago(3_000);
            pace.observe(Some(20));
            pace
        };

        let mut muxing = state.clone();
        muxing.muxing = true;
        let mut mux_app = crate::app::App::new(muxing);
        mux_app.set_mux_progress_for_test(crate::app::RunProgress {
            percent: Some(20),
            pace: paced(),
        });
        let bar = crate::preview::Preview::from_app(mux_app)
            .layout(layout.clone())
            .render(120, 20)
            .buffer;

        assert_eq!(
            estimate_colour(&bar),
            theme.accent().fg,
            "the mux estimate is not its bar's accent"
        );

        let mut enc_app = crate::app::App::new(state);
        enc_app.set_encode_progress_for_test(
            "t0".to_owned(),
            "/media/out.eng.0.mka".to_owned(),
            crate::app::RunProgress {
                percent: Some(20),
                pace: paced(),
            },
        );
        let bar = crate::preview::Preview::from_app(enc_app)
            .layout(layout)
            .render(120, 20)
            .buffer;

        assert_eq!(
            estimate_colour(&bar),
            theme.destination().fg,
            "the encode estimate is not the hue its own bar is drawn in"
        );
    }

    #[test]
    fn a_complete_sum_and_a_floor_are_told_apart_by_the_glyph() {
        let whole = bar(
            &bound_for(
                "/media/out.mkv",
                false,
                &[(true, Some(1_000_000_000)), (true, Some(100_000_000))],
            ),
            100,
        );
        assert!(
            whole.ends_with("~1.02GB"),
            "not the whole-sum mark and total:\n{whole}"
        );

        let floor = bar(
            &bound_for(
                "/media/out.mkv",
                false,
                &[
                    (true, Some(1_000_000_000)),
                    (true, Some(100_000_000)),
                    (true, None),
                ],
            ),
            100,
        );
        assert!(floor.ends_with("\u{2265}1.02GB"), "not a floor:\n{floor}");
    }

    #[test]
    fn nothing_to_say_is_said_by_saying_nothing() {
        let bar = bar(
            &bound_for(
                "/media/out.mkv",
                false,
                &[(true, None), (false, Some(500_000_000))],
            ),
            160,
        );

        assert!(
            bar.contains("/media/out.mkv"),
            "the destination went with it:\n{bar}"
        );
        assert!(
            !bar.contains('~') && !bar.contains('\u{2265}'),
            "an estimate of nothing:\n{bar}"
        );
        assert!(
            !bar.contains("0B"),
            "a sum of zero rendered as a real, empty file:\n{bar}"
        );
    }

    #[test]
    fn splitting_makes_the_number_a_total_rather_than_a_file_size() {
        let bar = bar(
            &bound_for("/media/out.mkv", true, &[(true, Some(2_000_000_000))]),
            200,
        );
        assert!(
            bar.ends_with("~1.86GB total"),
            "the parts are unaccounted for:\n{bar}"
        );
    }

    #[test]
    fn range_cuts_hide_output_size_estimate_in_status_bar() {
        let mut parts = bound_for("/media/out.mkv", true, &[(true, Some(1_920_000))]);
        parts.global.discards_footage = true;
        let shown = bar(&parts, 200);
        assert!(
            shown.ends_with("out.mkv"),
            "parts range cut must suppress size estimate:\n{shown}"
        );

        let mut parts_unmeasured =
            bound_for("/media/out.mkv", true, &[(true, Some(1_920_000)), (true, None)]);
        parts_unmeasured.global.discards_footage = true;
        let shown_unmeasured = bar(&parts_unmeasured, 200);
        assert!(
            shown_unmeasured.ends_with("out.mkv"),
            "parts-frames with unmeasured streams must suppress >= bound:\n{shown_unmeasured}"
        );
    }

    #[test]
    fn a_session_key_leaves_when_there_is_no_session() {
        let keys =
            |shown: &[&Hint]| -> Vec<&'static str> { shown.iter().map(|hint| hint.key).collect() };

        let empty = [
            hint("o", Scope::Global, false),
            hint("s", Scope::Session, false),
            hint("x", Scope::Contextual, false),
        ];
        assert_eq!(keys(&arranged(&empty)), vec!["o"]);

        let open = [
            hint("o", Scope::Global, true),
            hint("s", Scope::Session, true),
            hint("x", Scope::Contextual, true),
        ];
        assert_eq!(keys(&arranged(&open)), vec!["o", "s", "x"]);
    }

    #[test]
    fn open_attach_and_save_stay_in_keymap_order_and_hide_when_unavailable() {
        let keymap = crate::keys::default_keymap();
        let keys_of = |state: crate::model::State| -> Vec<&'static str> {
            let app = crate::app::App::new(state);
            let hints = crate::hints::bar_hints(&app, &keymap);
            arranged(&hints).iter().map(|hint| hint.key).collect()
        };

        let open = keys_of(crate::preview::sample_state());
        let open_at = open
            .iter()
            .position(|key| *key == "o")
            .expect("open hint must be present");
        assert_eq!(
            &open[open_at..open_at + 3],
            &["o", "ctrl+o", "s"],
            "open, attach and save must stay in keymap order: {open:?}"
        );

        let empty = keys_of(crate::model::State::default());
        assert!(empty.contains(&"o"), "open must remain visible when empty: {empty:?}");
        assert!(
            !empty.contains(&"ctrl+o") && !empty.contains(&"s"),
            "attach and save must hide when empty: {empty:?}"
        );

        let mut webm_state = crate::preview::sample_state();
        webm_state.global.webm = true;
        let webm = keys_of(webm_state);
        assert!(
            !webm.contains(&"ctrl+o"),
            "attach must hide in WebM mode: {webm:?}"
        );
        let o_pos = webm.iter().position(|key| *key == "o").expect("open hint");
        let s_pos = webm.iter().position(|key| *key == "s").expect("save hint");
        assert!(o_pos < s_pos, "open must precede save in WebM mode: {webm:?}");
    }

    #[test]
    fn append_and_toggle_appended_stay_adjacent_after_reorder_on_files() {
        let pairs_for = |appended: bool| -> Vec<(&'static str, &'static str)> {
            let state: crate::model::State = serde_json::from_str(&format!(
                r#"{{"files":[{{"id":"f0","fileName":"/tmp/part1.mkv"}},{{"id":"f1","fileName":"/tmp/part2.mkv","appended":{appended}}}],
                    "tracks":[{{"id":"t0","type":"video","file":"f0","copy":true}},{{"id":"t1","type":"video","file":"f1","copy":true}}]}}"#
            ))
            .expect("a state");
            let mut app = crate::app::App::new(state);
            app.set_viewport(10, 10, 10, 10);
            app.act(crate::app::Action::Focus(crate::app::Pane::Files));
            app.act(crate::app::Action::MoveCursor(crate::app::Direction::Down));

            let keymap = crate::keys::default_keymap();
            let hints = crate::hints::bar_hints(&app, &keymap);
            arranged(&hints)
                .iter()
                .map(|hint| (hint.key, hint.label))
                .collect()
        };

        let unappended = pairs_for(false);
        let reorder_at = unappended
            .iter()
            .position(|(key, _)| *key == "< >")
            .expect("reorder hint must be present on second file");
        let a_at = unappended
            .iter()
            .position(|(key, _)| *key == "a")
            .expect("append hint must be present on Files");
        assert!(
            reorder_at < a_at,
            "reorder must precede append rather than splitting a and ctrl+a: {unappended:?}"
        );
        assert_eq!(
            &unappended[a_at..a_at + 2],
            &[("a", "append"), ("ctrl+a", "append up")],
            "a and ctrl+a must stay adjacent with distinct labels: {unappended:?}"
        );

        let appended = pairs_for(true);
        let a_at = appended
            .iter()
            .position(|(key, _)| *key == "a")
            .expect("append hint must be present on appended file");
        assert_eq!(
            &appended[a_at..a_at + 2],
            &[("a", "append"), ("ctrl+a", "un-append")],
            "appended file must label ctrl+a as un-append right after a: {appended:?}"
        );
    }

    #[test]
    fn cover_art_stays_in_row_tier_beside_view_on_image_attachment() {
        let state: crate::model::State = serde_json::from_str(
            r#"{"global":{"destination":"/tmp/out.mkv","webm":false,"effectiveWebm":false},
                "files":[{"id":"f0","fileName":"/tmp/movie.mkv"}],
                "tracks":[{"id":"a0","type":"attachment","file":"f0","codec":"image/jpeg","name":"poster.jpg","originalName":"poster.jpg","copy":true}]}"#,
        )
        .expect("a state");
        let mut app = crate::app::App::new(state);
        app.learn_desktop(true);
        app.set_viewport(10, 10, 10, 10);
        let row_at = app
            .rows()
            .iter()
            .position(|row| {
                row.track()
                    .and_then(|track| app.state.track(track))
                    .is_some_and(|track| track.id == "a0")
            })
            .expect("attachment row must exist");
        app.tracks.move_to(row_at, 10, 10);

        let keymap = crate::keys::default_keymap();
        let hints = crate::hints::bar_hints(&app, &keymap);
        let keys: Vec<&'static str> = arranged(&hints).iter().map(|hint| hint.key).collect();

        let space_at = keys
            .iter()
            .position(|key| *key == "space")
            .expect("space hint must be present on attachment");
        let v_at = keys
            .iter()
            .position(|key| *key == "v")
            .expect("view hint must be present on attachment");
        assert!(
            space_at < v_at,
            "space must precede view and cover art: {keys:?}"
        );
        assert_eq!(
            &keys[v_at..v_at + 2],
            &["v", "c"],
            "cover art must sit in the row tier right after view: {keys:?}"
        );
    }

    #[test]
    fn tags_header_row_pairs_space_enter_and_labels_clear() {
        let keymap = crate::keys::default_keymap();
        let arranged_for = |copy: bool| -> Vec<Hint> {
            let state: crate::model::State = serde_json::from_str(&format!(
                r#"{{"files":[{{"id":"f0","fileName":"/tmp/a.mkv"}}],
                    "tracks":[{{"id":"t0","type":"audio","file":"f0","codec":"AC-3","copy":true}},
                              {{"id":"t1","type":"tags","file":"f0","for":"t0","copy":{copy}}}]}}"#
            ))
            .expect("a state");
            let mut app = crate::app::App::new(state);
            app.set_viewport(10, 10, 10, 10);
            let captions = app
                .rows()
                .iter()
                .position(|row| matches!(row, crate::app::Row::TagsCaptions))
                .expect("captions row must exist");
            app.tracks.move_to(captions, 10, 10);

            let hints = crate::hints::bar_hints(&app, &keymap);
            arranged(&hints).into_iter().cloned().collect()
        };

        let checked = arranged_for(true);
        let pair = checked
            .iter()
            .find(|hint| hint.key == "space/enter")
            .expect("space/enter hint must be present on tags header");
        assert_eq!(pair.label, "all tags");
        assert_eq!(pair.action, Some(crate::app::Action::ToggleCopy));
        assert!(
            !checked.iter().any(|hint| matches!(hint.key, "space" | "enter")),
            "space and enter must not appear separately: {checked:?}"
        );
        let clear = checked
            .iter()
            .find(|hint| hint.key == "ctrl+u")
            .expect("ctrl+u hint must be present when tags are checked");
        assert_eq!(clear.label, "clear");

        let unchecked = arranged_for(false);
        assert!(
            unchecked
                .iter()
                .any(|hint| hint.key == "space/enter" && hint.label == "all tags"),
            "space/enter all tags must remain when tags are unchecked: {unchecked:?}"
        );
        assert!(
            !unchecked.iter().any(|hint| hint.key == "ctrl+u"),
            "ctrl+u must hide when no tags are checked: {unchecked:?}"
        );
    }

    #[test]
    fn the_keys_that_hand_the_row_elsewhere_are_the_emphasised_ones() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);
        let facts = crate::app::Facts::of(&state);
        let browsing = crate::app::Mode::Browsing;
        let hints = crate::keys::hints(&crate::keys::default_keymap())
            .into_iter()
            .filter(|(_, actions)| actions != &[crate::app::Action::CycleLog])
            .map(|(key, actions)| Hint {
                key,
                label: actions[0].label(),
                available: true,
                scope: actions[0].scope(),
                rank: actions[0].rank(),
                handover: actions.len() == 1 && actions[0].opens_a_surface(),
                action: (actions.len() == 1).then(|| actions[0]),
            })
            .collect();
        let view = super::super::View {
            hints,
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 2)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, Rect::new(0, 0, 200, 2), &view);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();

        let emphasised = |label: &str| -> bool {
            (0..buffer.area.height).any(|y| {
                let line: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect();
                let Some(before) = line.split(label).next().filter(|_| line.contains(label)) else {
                    return false;
                };
                let at = before.chars().count() as u16;

                buffer[(at, y)].bg != ratatui::style::Color::Reset
            })
        };

        for label in ["edit track", "edit column", "view", "re-encode", "append"] {
            assert!(emphasised(label), "{label} is not emphasised");
        }

        for label in ["mux", "copy", "change", "un-append", "clear"] {
            assert!(!emphasised(label), "{label} is emphasised too");
        }

        let banded_run = (buffer.area.height.saturating_sub(2)..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].bg != ratatui::style::Color::Reset)
                    .fold((0usize, 0usize), |(longest, run), banded| match banded {
                        true => (longest.max(run + 1), run + 1),
                        false => (longest, 0),
                    })
                    .0
            })
            .max()
            .unwrap_or_default();

        assert!(
            banded_run < "ctrl+x edit column".len() + 2,
            "the bands ran into one another: {banded_run} cells"
        );
    }

    fn hint(key: &'static str, scope: Scope, available: bool) -> Hint {
        Hint {
            key,
            label: "does",
            available,
            scope,
            rank: crate::app::Rank::Working,
            handover: false,
            action: None,
        }
    }

    #[test]
    fn narrowing_the_bar_shortens_it_from_the_end_and_says_so() {
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);

        let wide = whole_bar(&state, 200);
        let narrow = whole_bar(&state, 40);

        let words = |bar: &str| -> Vec<String> {
            bar.split_whitespace()
                .take_while(|word| !word.contains('\u{2026}') && !word.contains('\u{2192}'))
                .map(str::to_owned)
                .collect()
        };
        let (wide, narrow) = (words(&wide), words(&narrow));

        assert!(
            !narrow.is_empty() && narrow.len() < wide.len(),
            "the narrow bar did not shorten: {narrow:?}"
        );
        assert_eq!(
            wide[..narrow.len()],
            narrow[..],
            "the narrow bar is a different selection, not a prefix"
        );
        assert_eq!(narrow.first().map(String::as_str), Some("m"));
    }

    #[test]
    fn the_output_yields_before_any_key_does() {
        let state = bound_for("/media/archive/a-very-long-release-name.mkv", false, &[]);

        let narrow = whole_bar(&state, 44);
        assert!(
            narrow.contains("m mux") && narrow.contains("q quit"),
            "the bar gave up a key to make room for a path:\n{narrow}"
        );
        assert!(
            !narrow.contains("a-very-long-release-name"),
            "the path kept its room while keys were cut:\n{narrow}"
        );
    }

    #[test]
    fn a_contextual_hint_leaves_and_a_global_one_greys() {
        let hints = vec![
            hint("space", Scope::Contextual, false),
            hint("enter", Scope::Contextual, true),
            hint("u", Scope::Global, false),
            hint("q", Scope::Global, true),
        ];

        let shown: Vec<&str> = arranged(&hints).iter().map(|hint| hint.key).collect();

        assert_eq!(
            shown,
            vec!["u", "q", "enter"],
            "the wrong ones survived, or in the wrong order"
        );
        assert!(
            !shown.contains(&"space"),
            "an unavailable contextual hint stayed"
        );
        assert!(shown.contains(&"u"), "an unavailable global hint left");
    }

    #[test]
    fn the_two_kinds_are_not_interleaved() {
        let hints = vec![
            hint("g1", Scope::Global, true),
            hint("c1", Scope::Contextual, true),
            hint("g2", Scope::Global, true),
            hint("c2", Scope::Contextual, true),
        ];

        let shown: Vec<&str> = arranged(&hints).iter().map(|hint| hint.key).collect();
        assert_eq!(shown, vec!["g1", "g2", "c1", "c2"]);
    }

    #[test]
    fn a_row_with_nothing_to_offer_shows_only_the_program() {
        let hints = vec![
            hint("space", Scope::Contextual, false),
            hint("enter", Scope::Contextual, false),
            hint("e", Scope::Contextual, false),
            hint("q", Scope::Global, true),
        ];

        assert_eq!(arranged(&hints).len(), 1, "the dead keys are still there");
    }

    #[test]
    fn narrow_bars_evict_spellable_hints_before_working_ones() {
        use crate::app::Rank;

        let mut spellable = hint("arrows", Scope::Global, true);
        spellable.rank = Rank::Spellable;
        let mut standing = hint("o", Scope::Global, true);
        standing.rank = Rank::Standing;
        let mut working = hint("space", Scope::Contextual, true);
        working.rank = Rank::Working;
        let mut vital = hint("q", Scope::Global, true);
        vital.rank = Rank::Vital;

        let hints = vec![spellable, working, standing, vital];
        let shown: Vec<&str> = arranged(&hints).iter().map(|hint| hint.key).collect();

        assert_eq!(
            shown,
            vec!["q", "o", "space", "arrows"],
            "R7: survival order must follow Action::rank, not declaration order"
        );
    }

    #[test]
    fn zero_height_emits_no_spots() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/out.mkv", false, &[]);
        let facts = crate::app::Facts::of(&state);
        let browsing = crate::app::Mode::Browsing;
        let view = super::super::View {
            hints: vec![hint("q", Scope::Global, true)],
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                let spots = render(frame, Rect::new(0, 0, 80, 0), &view);
                assert!(spots.is_empty(), "area.height == 0 must emit no spots");
            })
            .unwrap();
    }

    #[test]
    fn indeterminate_encode_bar_fits_tight_room_without_wobble_or_overflow() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/out.mkv", false, &[]);
        let facts = crate::app::Facts::of(&state);
        let browsing = crate::app::Mode::Browsing;
        let view = super::super::View {
            elapsed_ms: 120,
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };

        // Test widths where room == 0 and tight positive room across elapsed times
        for width in [10, 15, 20, 26, 30, 35, 40] {
            for elapsed in [0, 60, 120, 180, 240, 300] {
                let line = encoding_row(&view, width, None, elapsed);
                let total_width: usize = line.spans.iter().map(|s| display_width(&s.content)).sum();
                assert!(
                    total_width <= width as usize || width < 26,
                    "width {width} elapsed {elapsed} produced line width {total_width}"
                );
                assert!(
                    line.spans.iter().all(|s| !s.content.contains('\u{2593}')),
                    "indeterminate encode bar should render empty stippled track without filled block"
                );
            }
        }
    }

    #[test]
    fn two_row_status_with_message_preserves_destination_and_ellipsis() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/archive/output.mkv", false, &[(true, Some(1_000_000))]);
        let facts = crate::app::Facts::of(&state);
        let hints = vec![
            hint("m", Scope::Global, true),
            hint("q", Scope::Global, true),
            hint("o", Scope::Global, true),
            hint("s", Scope::Global, true),
            hint("u", Scope::Global, true),
            hint("?", Scope::Global, true),
            hint("space", Scope::Global, true),
            hint("enter", Scope::Global, true),
        ];
        let browsing = crate::app::Mode::Browsing;
        let view = super::super::View {
            hints,
            notice: Some(crate::app::Notice::Info("saved configuration".to_owned())),
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };

        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 2)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, Rect::new(0, 0, 60, 2), &view);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let row0: String = (0..60).map(|x| buf[(x, 0)].symbol()).collect();
        let row1: String = (0..60).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(row0.contains("saved configuration"), "row 0 lost message: {row0}");
        assert!(row1.contains("→"), "row 1 squeezed out destination arrow: {row1}");
        assert!(row1.contains(".mkv"), "row 1 squeezed out destination path: {row1}");
        assert!(row1.contains("~977kB"), "row 1 squeezed out size projection: {row1}");
        assert!(row1.contains('…'), "row 1 lost truncation ellipsis: {row1}");
    }

    #[test]
    fn armed_interrupt_warning_overrides_active_mux_or_encode_bar() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let mut state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);
        let facts = crate::app::Facts::of(&state);
        let prompt = "operation in progress — press Ctrl+C again to stop and quit";

        let render_row0 = |s: &crate::model::State, encoding, interrupt_armed| {
            let browsing = crate::app::Mode::Browsing;
            let view = super::super::View {
                notice: Some(crate::app::Notice::Info(prompt.to_owned())),
                interrupt_armed,
                muxing: crate::app::Muxing::Running(crate::app::RunProgress::started(Some(25))),
                encoding,
                ..super::super::View::test_default(s, &facts, &layout, &theme, &browsing)
            };
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 2)).unwrap();
            terminal
                .draw(|frame| {
                    render(frame, Rect::new(0, 0, 90, 2), &view);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            (0..90).map(|x| buf[(x, 0)].symbol()).collect::<String>()
        };

        let encoding = crate::app::Encoding::Running(crate::app::RunProgress::started(Some(15)));
        // Armed Ctrl+C prompt surfaces over encoding bar; unarmed stale message stays hidden.
        assert!(render_row0(&state, encoding, true).contains("Ctrl+C again"));
        let hidden = render_row0(&state, encoding, false);
        assert!(!hidden.contains("Ctrl+C again") && hidden.contains("encoding"));

        // Same while muxing.
        state.muxing = true;
        assert!(render_row0(&state, crate::app::Encoding::Idle, true).contains("Ctrl+C again"));
        let hidden_mux = render_row0(&state, crate::app::Encoding::Idle, false);
        assert!(!hidden_mux.contains("Ctrl+C again") && hidden_mux.contains("muxing"));
    }

    #[test]
    fn banner_prioritizes_alerts_over_active_bars_and_bars_over_notices() {
        let state = crate::model::State {
            muxing: true,
            ..Default::default()
        };
        let facts = crate::app::Facts::of(&state);
        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::dark();
        let browsing = crate::app::Mode::Browsing;
        let messages = [crate::app::Message {
            at: 0,
            severity: crate::app::Severity::Warning,
            text: "posted".to_owned(),
        }];

        let mut view = crate::ui::View {
            state: &state,
            facts: &facts,
            layout: &layout,
            theme: &theme,
            mode: &browsing,
            messages: &messages,
            log: crate::app::Log::Line,
            notice: Some(crate::app::Notice::Alert("notice".to_owned())),
            ..crate::ui::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };
        assert!(matches!(Banner::from_view(&view), Banner::Alert("notice")));

        view.notice = Some(crate::app::Notice::Ok("done".to_owned()));
        assert!(matches!(Banner::from_view(&view), Banner::Muxing));

        view.notice = Some(crate::app::Notice::Info("notice".to_owned()));
        assert!(matches!(Banner::from_view(&view), Banner::Muxing));

        let idle = crate::model::State {
            muxing: false,
            ..Default::default()
        };
        view.state = &idle;
        assert!(matches!(Banner::from_view(&view), Banner::Notice("notice")));

        view.notice = Some(crate::app::Notice::Ok("done".to_owned()));
        assert!(matches!(Banner::from_view(&view), Banner::Ok("done")));

        view.notice = None;
        assert!(matches!(Banner::from_view(&view), Banner::LastPosted(_)));
    }

    #[test]
    fn active_progress_bars_render_bound_stop_keys_that_dispatch_abort() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let browsing = crate::app::Mode::Browsing;
        let keymap = crate::keys::default_keymap();

        let extract_stop_key = |row: &str| -> String {
            let stop_at = row.find(" stop").unwrap_or_else(|| panic!("missing stop hint: {row}"));
            row[..stop_at]
                .split_whitespace()
                .last()
                .unwrap_or_else(|| panic!("missing key before stop hint: {row}"))
                .to_owned()
        };

        let parse_char = |token: &str| -> KeyEvent {
            let mut chars = token.chars();
            let ch = chars.next().expect("non-empty stop key");
            assert!(chars.next().is_none(), "expected single-char key, got {token:?}");
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)
        };

        let render_row0 = |s: &crate::model::State, muxing, extracting, encoding, width: u16| {
            let facts = crate::app::Facts::of(s);
            let view = super::super::View {
                muxing,
                extracting,
                encoding,
                ..super::super::View::test_default(s, &facts, &layout, &theme, &browsing)
            };
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 2)).unwrap();
            terminal
                .draw(|frame| {
                    render(frame, Rect::new(0, 0, width, 2), &view);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            (0..width).map(|x| buf[(x, 0)].symbol()).collect::<String>()
        };

        let audio_state: crate::model::State = serde_json::from_value(serde_json::json!({
            "files": [{"id": "f0", "fileName": "/media/Solo.wav", "container": "WAV"}],
            "tracks": [{"id": "t0", "type": "audio", "file": "f0", "trackId": 0, "codec": "PCM", "copy": true}],
            "global": {"destination": "/media/Solo.mka"}
        }))
        .expect("state");

        for width in [80u16, 100, 150] {
            let enc_row = render_row0(
                &audio_state,
                crate::app::Muxing::Idle,
                crate::app::Muxing::Idle,
                crate::app::Encoding::Running(crate::app::RunProgress::started(Some(15))),
                width,
            );
            assert!(
                !enc_row.contains("e stop") && !enc_row.contains("e stops"),
                "width {width} still showed stale 'e stop(s)': {enc_row}"
            );
            let enc_key = extract_stop_key(&enc_row);
            assert_eq!(Some(enc_key.as_str()), crate::keys::key_for(crate::app::Action::Encode));

            let mut enc_app = crate::app::App::starting_from(audio_state.clone(), None);
            enc_app.start_encode("t0".to_owned(), "/tmp/out.mka".to_owned(), false);
            let enc_action = crate::keys::action_for(&keymap, parse_char(&enc_key)).expect("encode action");
            assert_eq!(enc_app.act(enc_action), Some(crate::command::Request::AbortEncode));
            let wrong_enc = crate::keys::action_for(&keymap, KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)).expect("e action");
            assert_eq!(enc_app.act(wrong_enc), None);

            let ext_row = render_row0(
                &audio_state,
                crate::app::Muxing::Idle,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(35))),
                crate::app::Encoding::Idle,
                width,
            );
            let ext_key = extract_stop_key(&ext_row);
            assert_eq!(Some(ext_key.as_str()), crate::keys::key_for(crate::app::Action::Extract));

            let mut ext_app = crate::app::App::starting_from(audio_state.clone(), None);
            ext_app.start_extract("/tmp/out.srt".to_owned(), crate::command::AfterExtract::Nothing);
            let ext_action = crate::keys::action_for(&keymap, parse_char(&ext_key)).expect("extract action");
            assert_eq!(ext_app.act(ext_action), Some(crate::command::Request::AbortExtract));
            let wrong_ext = crate::keys::action_for(&keymap, KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).expect("r action");
            assert_eq!(ext_app.act(wrong_ext), None);

            let mut mux_state = audio_state.clone();
            mux_state.muxing = true;
            let mux_row = render_row0(
                &mux_state,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(50))),
                crate::app::Muxing::Idle,
                crate::app::Encoding::Idle,
                width,
            );
            let mux_key = extract_stop_key(&mux_row);
            assert_eq!(Some(mux_key.as_str()), crate::keys::key_for(crate::app::Action::Mux));

            let mut mux_app = crate::app::App::starting_from(mux_state, None);
            let mux_action = crate::keys::action_for(&keymap, parse_char(&mux_key)).expect("mux action");
            assert_eq!(mux_app.act(mux_action), Some(crate::command::Request::Abort));
        }
    }

    #[test]
    fn active_progress_rows_render_and_advance_spinner_frames() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let browsing = crate::app::Mode::Browsing;
        let state = bound_for("/media/out.mkv", false, &[]);
        let facts = crate::app::Facts::of(&state);

        let spin0 = crate::ui::spinner_frame(0);
        let spin90 = crate::ui::spinner_frame(90);
        assert_ne!(spin0, spin90);

        let view_at = |elapsed_ms, muxing, extracting, encoding| super::super::View {
            elapsed_ms,
            muxing,
            extracting,
            encoding,
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };

        let mux0 = progress_row(
            &view_at(
                0,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(0))),
                crate::app::Muxing::Idle,
                crate::app::Encoding::Idle,
            ),
            80,
            false,
        );
        let mux90 = progress_row(
            &view_at(
                90,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(0))),
                crate::app::Muxing::Idle,
                crate::app::Encoding::Idle,
            ),
            80,
            false,
        );
        assert!(mux0.spans[0].content.contains(spin0));
        assert!(mux90.spans[0].content.contains(spin90));

        let ext0 = extracting_row(
            &view_at(
                0,
                crate::app::Muxing::Idle,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(0))),
                crate::app::Encoding::Idle,
            ),
            80,
            false,
        );
        let ext90 = extracting_row(
            &view_at(
                90,
                crate::app::Muxing::Idle,
                crate::app::Muxing::Running(crate::app::RunProgress::started(Some(0))),
                crate::app::Encoding::Idle,
            ),
            80,
            false,
        );
        assert!(ext0.spans[0].content.contains(spin0));
        assert!(ext90.spans[0].content.contains(spin90));

        let enc_view = view_at(
            0,
            crate::app::Muxing::Idle,
            crate::app::Muxing::Idle,
            crate::app::Encoding::Idle,
        );
        for pct in [Some(0), None] {
            let line0 = encoding_row(&enc_view, 80, pct, 0);
            let line90 = encoding_row(&enc_view, 80, pct, 90);
            assert!(line0.spans[0].content.contains(spin0), "pct={pct:?}");
            assert!(line90.spans[0].content.contains(spin90), "pct={pct:?}");
        }
    }

    #[test]
    fn pending_banner_overrides_stale_alerts_without_warning_background() {
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let browsing = crate::app::Mode::Browsing;
        let state = bound_for("/media/out.mkv", false, &[]);
        let facts = crate::app::Facts::of(&state);
        let view = super::super::View {
            elapsed_ms: 90,
            notice: Some(crate::app::Notice::Alert("stale error".to_owned())),
            pending: Some("starting encode\u{2026}"),
            ..super::super::View::test_default(&state, &facts, &layout, &theme, &browsing)
        };

        assert!(matches!(Banner::from_view(&view), Banner::Pending("starting encode\u{2026}")));

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 2)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, Rect::new(0, 0, 60, 2), &view);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let row0: String = (0..60).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(row0.contains(crate::ui::spinner_frame(90)), "missing spinner: {row0}");
        assert!(row0.contains("starting encode\u{2026}"), "missing pending label: {row0}");
        assert!(!row0.contains("stale error"), "stale alert leaked: {row0}");
        assert_ne!(
            buf[(1, 0)].style().bg,
            theme.notice().bg,
            "pending row must not wear warning yellow background"
        );
    }
}
