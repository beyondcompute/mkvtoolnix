//! Re-encode settings modal dialog surface.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::Encode;

use super::{View, display_width, elide_end, fit};

const MOST: usize = 14;

fn most_in(area: Rect) -> usize {
    const FURNITURE: u16 = 8;

    (area.height.saturating_sub(FURNITURE) as usize).clamp(1, MOST)
}

/// Strips a redundant leading encoder name from an ffmpeg description (e.g. `libopus Opus (codec opus)` -> `Opus (codec opus)`).
fn said(name: &str, description: &str) -> String {
    let Some(rest) = description
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix(' '))
    else {
        return description.to_owned();
    };

    match rest.starts_with('(') || rest.is_empty() {
        true => description.to_owned(),
        false => rest.to_owned(),
    }
}

fn choices(setup: &Encode) -> Vec<(String, String)> {
    setup
        .choices()
        .iter()
        .map(|choice| match &choice.name {
            Some(name) => (name.clone(), said(name, &choice.description)),
            None => (String::new(), choice.description.clone()),
        })
        .collect()
}

fn all_choices(setup: &Encode) -> Vec<(String, String)> {
    setup
        .every()
        .iter()
        .map(|choice| match &choice.name {
            Some(name) => (name.clone(), said(name, &choice.description)),
            None => (String::new(), choice.description.clone()),
        })
        .collect()
}

fn name_column(setup: &Encode) -> usize {
    const GAP: usize = 2;

    setup
        .every()
        .iter()
        .filter_map(|choice| choice.name.as_deref())
        .map(display_width)
        .max()
        .map(|widest| widest + GAP)
        .unwrap_or(0)
}

const NARROWEST: u16 = 46;
const WIDEST: u16 = 78;
const CHOICE_FURNITURE: usize = 4;

/// Measures the box width against every encoder, bitrate rung, and key hint so the dialog never resizes as the cursor moves.
fn wanted(setup: &Encode, area: Rect) -> u16 {
    let names = name_column(setup);

    let rows = all_choices(setup)
        .into_iter()
        .map(|(name, description)| match name.is_empty() {
            true => display_width(&description),
            false => names + display_width(&description),
        })
        .chain(std::iter::once(display_width(&widest_bitrate_row(setup))))
        .chain(std::iter::once(display_width(&widest_keys(setup))))
        .max()
        .unwrap_or(0);

    ((rows + CHOICE_FURNITURE) as u16)
        .clamp(NARROWEST, WIDEST)
        .min(area.width)
}

fn placed(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);

    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) {
    let Some(setup) = view.mode.encoding() else {
        return;
    };

    let most = most_in(area);
    let listed = setup.choices().len().min(most);
    let inner_height = area.height.saturating_sub(2) as usize;
    let headings = inner_height >= 5;
    let air = area.height >= listed as u16 + 8;

    let lines = body(
        setup,
        view,
        wanted(setup, area).saturating_sub(2),
        most,
        inner_height,
        headings,
        air,
    );
    let box_area = placed(area, wanted(setup, area), lines.len() as u16 + 2);

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        Paragraph::new(lines).block(super::titled_block(
            view.layout,
            view.theme,
            Line::from(vec![
                Span::styled(" re-encode ", view.theme.heading()),
                Span::styled(setup.subject().to_owned(), view.theme.normal()),
                Span::raw(" "),
            ]),
            true,
        )),
        box_area,
    );

    if inner_height >= 2 {
        super::scroll_track(
            frame,
            view.layout,
            view.theme,
            box_area,
            u16::from(headings),
            window(setup.at(), setup.choices().len(), most),
            listed,
            setup.choices().len(),
        );
    }
}

fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

fn body(
    setup: &Encode,
    view: &View,
    width: u16,
    most: usize,
    inner_height: usize,
    headings: bool,
    air: bool,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    let listed = choices(setup);
    let from = window(setup.at(), listed.len(), most);
    let names = name_column(setup);

    if headings {
        lines.push(Line::from(Span::styled(" codec", view.theme.dim())));
    }

    if inner_height >= 2 || inner_height == 0 {
        for (offset, (name, description)) in listed.iter().enumerate().skip(from).take(most) {
            let chosen = offset == setup.at();

            let style = match chosen {
                true => view.theme.active_control(),
                false => view.theme.dim(),
            };

            let text = match name.is_empty() {
                true => description.clone(),
                false => format!(
                    "{name}{}{description}",
                    " ".repeat(names.saturating_sub(display_width(name)))
                ),
            };

            lines.push(Line::from(Span::styled(
                fit(&format!("  {text}"), width as usize),
                style,
            )));
        }
    }

    if air {
        lines.push(Line::from(""));
    }

    if headings {
        lines.push(Line::from(Span::styled(" bitrate", view.theme.dim())));
    }

    if inner_height >= 3 {
        lines.push(bitrate_row(setup, view, width));
    }

    if air {
        lines.push(Line::from(""));
    }

    lines.push(Line::from(Span::styled(
        elide_end(
            &format!(" {}", crate::app::encode_keys_row(setup)),
            width as usize,
        ),
        view.theme.dim(),
    )));

    lines
}

fn ladder(setup: &Encode) -> Option<&[u32]> {
    setup.takes_bitrate().then(|| setup.rungs())
}

fn bitrate_row(setup: &Encode, view: &View, width: u16) -> Line<'static> {
    let Some(rungs) = ladder(setup) else {
        return Line::from(Span::styled(
            fit("  \u{2014}", width as usize),
            view.theme.read_only(),
        ));
    };

    let mut text = String::from(" ");
    for (at, rung) in rungs.iter().enumerate() {
        let marked = at == setup.rung_at();
        text.push_str(&match marked {
            true => format!("\u{2039}{rung}\u{203a}"),
            false => format!(" {rung} "),
        });
    }

    let note = format!("   {}", setup.bitrate_note());
    let room = (width as usize).saturating_sub(display_width(&text));

    Line::from(vec![
        Span::styled(text, view.theme.normal()),
        Span::styled(elide_end(&note, room), view.theme.dim()),
    ])
}

fn widest_bitrate_row(setup: &Encode) -> String {
    let Some(rungs) = ladder_of(setup) else {
        return " bitrate  \u{2014}".to_owned();
    };

    let ribbon: String = rungs
        .iter()
        .map(|rung| format!(" {rung} "))
        .collect::<Vec<_>>()
        .join("");

    let note = rungs
        .iter()
        .map(|rung| setup.note_for(*rung))
        .max_by_key(|note| display_width(note))
        .unwrap_or_default();

    format!(" {ribbon}   {note}")
}

fn ladder_of(setup: &Encode) -> Option<&[u32]> {
    match setup.rungs().is_empty() {
        true => None,
        false => Some(setup.rungs()),
    }
}

fn widest_keys(_setup: &Encode) -> String {
    crate::app::widest_encode_keys_row()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_loses_only_a_repeat_of_the_name_beside_it() {
        assert_eq!(
            said("libopus", "libopus Opus (codec opus)"),
            "Opus (codec opus)"
        );
        assert_eq!(
            said("libmp3lame", "libmp3lame MP3 (MPEG audio layer 3)"),
            "MP3 (MPEG audio layer 3)"
        );
        assert_eq!(
            said("flac", "FLAC (Free Lossless Audio Codec)"),
            "FLAC (Free Lossless Audio Codec)"
        );
        assert_eq!(
            said("aac", "AAC (Advanced Audio Coding)"),
            "AAC (Advanced Audio Coding)"
        );
        assert_eq!(
            said("aac_at", "aac (AudioToolbox) (codec aac)"),
            "aac (AudioToolbox) (codec aac)"
        );
        assert_eq!(said("opus", "opus (native)"), "opus (native)");
        assert_eq!(said("opus", "opus"), "opus");
        assert_eq!(said("aac", "aacplus something"), "aacplus something");
    }

    #[test]
    fn the_window_always_contains_the_choice() {
        for most in [1usize, 2, 4, MOST] {
            for total in 1..20usize {
                for at in 0..total {
                    let from = window(at, total, most);
                    let listed = total.min(most);
                    assert!(
                        at >= from,
                        "choice {at} of {total} is above the window at {from}"
                    );
                    assert!(
                        at < from + listed,
                        "choice {at} of {total} is below the window at {from}"
                    );
                }
            }
        }
    }

    #[test]
    fn footer_stays_visible_in_short_terminals() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/film.mkv"}],
            "tracks": [
                {"id": "t0", "type": "audio", "codec": "AC-3", "file": "f0", "language": "en", "name": "", "copy": true}
            ]
        }))
        .expect("parse state");

        let mut app = crate::app::App::starting_from(state, Some("/tmp".to_owned()));
        app.learn_encoders(crate::app::Encoders::Ready(vec![
            crate::app::Encoder {
                name: Some("libopus".to_owned()),
                description: "libopus Opus (codec opus)".to_owned(),
                common: true,
                lossless: false,
            },
            crate::app::Encoder {
                name: Some("flac".to_owned()),
                description: "FLAC (Free Lossless Audio Codec)".to_owned(),
                common: true,
                lossless: true,
            },
        ]));
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(2),
            bitrate_bps: Some(448_000),
        });

        let layout = crate::layout::Layout::default();

        for height in 3u16..=8 {
            let text =
                crate::preview::render_mode_to_text(&app.state, &layout, 60, height, app.mode());
            assert!(
                text.contains("esc cancel"),
                "key-hints footer was clipped at height {height}:\n{text}"
            );
        }
    }
}
