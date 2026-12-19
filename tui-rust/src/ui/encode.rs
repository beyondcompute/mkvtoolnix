//! Re-encode settings modal dialog surface.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::app::{Encode, EncodeAlert, EncodePanel, EncoderRateMode, SelectedPlan};

use super::{View, display_width, elide_end, fit};

const MOST: usize = 12;
const NARROWEST: u16 = 46;
const WIDEST: u16 = 92;

/// Geometry of a single column panel inside the re-encode modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnDrawn {
    pub area: Rect,
    pub body: Rect,
    pub offset: usize,
    pub count: usize,
    pub enabled: bool,
}

/// Interactive pointer target inside the re-encode modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Panel(EncodePanel),
    Row(EncodePanel, usize),
}

/// Rendered geometry of the three-column re-encode modal for mouse hit-testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub area: Rect,
    pub codec: Option<ColumnDrawn>,
    pub bitrate: Option<ColumnDrawn>,
    pub channels: Option<ColumnDrawn>,
}

impl Rendered {
    pub fn contains(&self, x: u16, y: u16) -> bool {
        rect_contains(self.area, x, y)
    }

    pub fn panel_at(&self, x: u16, y: u16) -> Option<EncodePanel> {
        self.panels()
            .into_iter()
            .flatten()
            .find(|(_, col)| col.enabled && rect_contains(col.area, x, y))
            .map(|(panel, _)| panel)
    }

    pub fn hit(&self, x: u16, y: u16) -> Option<Hit> {
        for (panel, col) in self.panels().into_iter().flatten() {
            if !col.enabled || !rect_contains(col.area, x, y) {
                continue;
            }
            if rect_contains(col.body, x, y) {
                let rel = (y - col.body.y) as usize;
                if rel < col.count {
                    return Some(Hit::Row(panel, col.offset + rel));
                }
            }
            return Some(Hit::Panel(panel));
        }
        None
    }

    fn panels(&self) -> [Option<(EncodePanel, ColumnDrawn)>; 3] {
        [
            self.codec.map(|col| (EncodePanel::Codec, col)),
            self.bitrate.map(|col| (EncodePanel::Bitrate, col)),
            self.channels.map(|col| (EncodePanel::Channels, col)),
        ]
    }
}

fn rect_contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

/// Returns a concise display label for common encoders and strips redundant
/// FFmpeg wrapper noise (`<name> ...` and trailing `(codec <id>)`) on the rest.
fn said(name: &str, description: &str) -> String {
    let curated = match name {
        "libopus" => Some("Opus"),
        "flac" => Some("FLAC (lossless)"),
        "libfdk_aac" => Some("AAC (Fraunhofer FDK)"),
        "aac_at" => Some("AAC (AudioToolbox)"),
        "aac" => Some("AAC (FFmpeg native)"),
        "libmp3lame" => Some("MP3 (LAME)"),
        "alac" => Some("ALAC (Apple Lossless)"),
        "ac3" => Some("AC-3 (Dolby Digital)"),
        "eac3" => Some("E-AC-3 (Dolby Digital Plus)"),
        "libvorbis" => Some("Vorbis"),
        "wavpack" => Some("WavPack (lossless)"),
        "pcm_s16le" => Some("PCM 16-bit (lossless)"),
        "pcm_s24le" => Some("PCM 24-bit (lossless)"),
        _ => None,
    };
    if let Some(label) = curated {
        return label.to_owned();
    }

    let cleaned = match description
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix(' '))
    {
        Some(rest) if !rest.is_empty() && !rest.starts_with('(') => rest,
        _ => description,
    };

    if let Some(without_paren) = cleaned.strip_suffix(')')
        && let Some((head, codec_id)) = without_paren.rsplit_once(" (codec ")
        && !codec_id.is_empty()
    {
        let codec_lower = codec_id.to_ascii_lowercase();
        if name.to_ascii_lowercase().contains(&codec_lower)
            || head.to_ascii_lowercase().contains(&codec_lower)
        {
            return head.to_owned();
        }
    }

    cleaned.to_owned()
}

fn lossless_start(choices: &[crate::app::Encoder]) -> Option<usize> {
    let first = choices
        .iter()
        .position(|c| c.rate_mode() == EncoderRateMode::Lossless)?;
    if first > 0
        && choices[..first]
            .iter()
            .any(|c| c.rate_mode() == EncoderRateMode::VariableBitrate)
        && choices[first..]
            .iter()
            .all(|c| c.rate_mode() == EncoderRateMode::Lossless)
    {
        Some(first)
    } else {
        None
    }
}

fn choices(setup: &Encode) -> Vec<(String, String)> {
    setup
        .choices()
        .iter()
        .map(|choice| match choice.name() {
            Some(name) => (name.to_owned(), said(name, choice.description())),
            None => (String::new(), choice.description().to_owned()),
        })
        .collect()
}

fn name_column_in(list: &[crate::app::Encoder]) -> usize {
    const GAP: usize = 2;

    list.iter()
        .filter_map(|choice| choice.name())
        .map(display_width)
        .max()
        .map(|widest| widest + GAP)
        .unwrap_or(0)
}

/// Computes outer dialog width across all three columns, warning, and key hints
/// so the box never resizes while moving between codecs, bitrates, or channels.
fn wanted_width(setup: &Encode, area: Rect) -> u16 {
    let names = name_column_in(setup.choices());
    let codec_row_w = choices(setup)
        .into_iter()
        .map(|(name, description)| match name.is_empty() {
            true => display_width(&description),
            false => names + display_width(&description),
        })
        .max()
        .unwrap_or(16);
    let codec_pref = (codec_row_w + 3).max(16);
    let bitrate_pref = 17usize;
    let channels_pref = channels_pref_width(setup) as usize;

    let three_col = codec_pref + bitrate_pref + channels_pref + 10;
    let wide_line = display_width(&widest_keys(setup))
        .max(display_width(&setup.widest_summary_line()))
        .max(display_width(&setup.widest_alert()))
        + 4;

    three_col
        .max(wide_line)
        .clamp(NARROWEST as usize, WIDEST as usize)
        .min(area.width as usize) as u16
}

fn channels_pref_width(setup: &Encode) -> u16 {
    (setup.widest_channels_width() + 3).clamp(13, 16) as u16
}

fn split_columns(setup: &Encode, cols_area: Rect) -> (Option<Rect>, Option<Rect>, Option<Rect>) {
    let w = cols_area.width;
    let ch_pref = channels_pref_width(setup);

    let (cd_w, br_w, ch_w) = if w >= 60 {
        let br = 17u16;
        let ch = ch_pref;
        (w - br - ch - 6, br, ch)
    } else if w >= 48 {
        let br = 11u16;
        let ch = ch_pref.min(13);
        (w - br - ch - 6, br, ch)
    } else if w >= 38 {
        let br = 9u16;
        let ch = 11u16;
        (w - br - ch - 6, br, ch)
    } else {
        let full = Some(cols_area);
        return match setup.panel() {
            EncodePanel::Codec => (full, None, None),
            EncodePanel::Bitrate => (None, full, None),
            EncodePanel::Channels => (None, None, full),
        };
    };

    let h = cols_area.height;
    let cd = Rect::new(cols_area.x, cols_area.y, cd_w, h);
    let br = Rect::new(cols_area.x + cd_w + 3, cols_area.y, br_w, h);
    let ch = Rect::new(cols_area.x + cd_w + 3 + br_w + 3, cols_area.y, ch_w, h);
    (Some(cd), Some(br), Some(ch))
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

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Option<Rendered> {
    let setup = view.mode.encoding()?;
    if area.width < 4 || area.height < 3 {
        return None;
    }

    let area_inner_h = area.height.saturating_sub(2) as usize;
    let show_summary = area_inner_h >= 5;
    let show_alert = setup.has_any_alert() && area_inner_h >= 6;
    let show_sep = show_summary && area_inner_h >= 6 + usize::from(show_alert);
    let extra_h = 1 + usize::from(show_summary) + usize::from(show_alert) + usize::from(show_sep);
    let avail_panels_h = area_inner_h.saturating_sub(extra_h);
    let desired_rows = setup.choices().len().clamp(8, MOST);

    let panel_h = if avail_panels_h >= 3 {
        (desired_rows + 2).min(avail_panels_h) as u16
    } else {
        avail_panels_h as u16
    };
    let box_h = (2 + panel_h + extra_h as u16).min(area.height);
    let box_area = placed(area, wanted_width(setup, area), box_h);

    let title = if setup.subject().is_empty() {
        Line::from(Span::styled("re-encode", view.theme.heading()))
    } else {
        Line::from(vec![
            Span::styled("re-encode ", view.theme.heading()),
            Span::styled(
                format!("{} \u{2192}", setup.subject()),
                view.theme.normal().remove_modifier(Modifier::BOLD),
            ),
        ])
    };

    frame.render_widget(Clear, box_area);
    frame.render_widget(
        super::titled_block(view.layout, view.theme, title, true),
        box_area,
    );

    let inner_w = box_area.width.saturating_sub(4);
    let content_x = box_area.x + 2;

    let (codec, bitrate, channels) = if panel_h >= 3 && inner_w > 0 {
        let cols_area = Rect::new(content_x, box_area.y + 1, inner_w, panel_h);
        let (cd_area, br_area, ch_area) = split_columns(setup, cols_area);
        let three = cd_area.is_some() && br_area.is_some() && ch_area.is_some();
        if let (Some(cd), Some(br)) = (cd_area, br_area)
            && three
        {
            let divider_style = view.theme.border(false);
            let div1_x = cd.x + cd.width + 1;
            let div2_x = br.x + br.width + 1;
            for y in cols_area.y..cols_area.y + cols_area.height {
                frame.buffer_mut().set_string(div1_x, y, "\u{2502}", divider_style);
                frame.buffer_mut().set_string(div2_x, y, "\u{2502}", divider_style);
            }
        }
        let right_border_x = box_area.x + box_area.width - 1;
        let cd_scroll_x = cd_area
            .filter(|_| three)
            .map_or(right_border_x, |r| r.x + r.width + 1);
        let br_scroll_x = br_area
            .filter(|_| three)
            .map_or(right_border_x, |r| r.x + r.width + 1);
        (
            cd_area.map(|r| render_codec_column(frame, view, setup, r, cd_scroll_x)),
            br_area.map(|r| render_bitrate_column(frame, view, setup, r, br_scroll_x)),
            ch_area.map(|r| render_channels_column(frame, view, setup, r)),
        )
    } else {
        if avail_panels_h >= 1 && inner_w > 0 {
            let line = Line::from(Span::styled(
                elide_end(&setup.summary(), inner_w as usize),
                view.theme.active_control(),
            ));
            frame.render_widget(
                Paragraph::new(vec![line]),
                Rect::new(content_x, box_area.y + 1, inner_w, 1),
            );
        }
        (None, None, None)
    };

    if show_sep && inner_w > 0 {
        let sep_y = box_area.y + 1 + panel_h;
        frame.render_widget(
            Paragraph::new(vec![super::rule(view.theme, false, inner_w)]),
            Rect::new(content_x, sep_y, inner_w, 1),
        );
    }

    if show_summary && inner_w > 0 {
        let sum_y = box_area.y + 1 + panel_h + u16::from(show_sep);
        frame.render_widget(
            Paragraph::new(vec![summary_row(setup, view, inner_w, !show_alert)]),
            Rect::new(content_x, sum_y, inner_w, 1),
        );
        if show_alert && let Some(alert) = setup.alert() {
            let style = match alert {
                EncodeAlert::Warning(_) => view.theme.notice(),
                EncodeAlert::Note(_) => view.theme.dim(),
            };
            frame.render_widget(
                Paragraph::new(vec![Line::from(Span::styled(
                    elide_end(alert.text(), inner_w as usize),
                    style,
                ))]),
                Rect::new(content_x, sum_y + 1, inner_w, 1),
            );
        }
    }

    if box_area.height >= 3 && inner_w > 0 {
        let footer_y = box_area.y + box_area.height - 2;
        let footer_text = crate::app::encode_keys_row_within(setup, inner_w as usize);
        let footer = Line::from(Span::styled(
            elide_end(&footer_text, inner_w as usize),
            view.theme.dim(),
        ));
        frame.render_widget(
            Paragraph::new(vec![footer]),
            Rect::new(content_x, footer_y, inner_w, 1),
        );
    }

    Some(Rendered {
        area: box_area,
        codec,
        bitrate,
        channels,
    })
}

fn window(at: usize, total: usize, most: usize) -> usize {
    let listed = total.min(most);
    at.saturating_sub(listed.saturating_sub(1))
        .min(total.saturating_sub(listed))
}

fn row_prefix_and_style(
    view: &View,
    chosen: bool,
    focused_panel: bool,
) -> (&'static str, ratatui::style::Style) {
    match (chosen, focused_panel) {
        (true, true) => ("  ", view.theme.active_control()),
        (true, false) => ("\u{25b8} ", view.theme.normal()),
        (false, _) => ("  ", view.theme.dim()),
    }
}

fn render_column_header(
    frame: &mut Frame,
    view: &View,
    area: Rect,
    title: &str,
    focused: bool,
    enabled: bool,
) -> Rect {
    let style = match (focused, enabled) {
        (true, _) => view.theme.heading(),
        (false, true) => view.theme.dim(),
        (false, false) => view.theme.read_only(),
    };
    if area.height >= 1 && area.width >= 1 {
        frame.render_widget(
            Paragraph::new(vec![Line::from(Span::styled(
                elide_end(title, area.width as usize),
                style,
            ))]),
            Rect::new(area.x, area.y, area.width, 1),
        );
    }
    if area.height >= 2 && area.width >= 1 {
        let rule_line = if enabled {
            super::rule(view.theme, focused, area.width)
        } else {
            Line::from(Span::styled(
                "\u{2500}".repeat(area.width as usize),
                view.theme.read_only(),
            ))
        };
        frame.render_widget(
            Paragraph::new(vec![rule_line]),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
    Rect::new(
        area.x,
        area.y + 2,
        area.width,
        area.height.saturating_sub(2),
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_column_scroll(
    frame: &mut Frame,
    view: &View,
    scroll_x: u16,
    body: Rect,
    from: usize,
    count: usize,
    total: usize,
    focused: bool,
) {
    if body.height > 0 && total > body.height as usize {
        super::scroll_track(
            frame,
            view.layout,
            view.theme,
            Rect::new(scroll_x, body.y.saturating_sub(1), 1, body.height + 1),
            0,
            from,
            count,
            total,
            focused,
        );
    }
}

fn render_codec_column(
    frame: &mut Frame,
    view: &View,
    setup: &Encode,
    area: Rect,
    scroll_x: u16,
) -> ColumnDrawn {
    let focused = setup.panel() == EncodePanel::Codec;
    let body = render_column_header(frame, view, area, "codec", focused, true);
    let body_h = body.height as usize;
    let listed = choices(setup);
    let total = listed.len();
    let count = total.min(body_h);
    let from = if body_h > 0 {
        window(setup.at(), total, body_h)
    } else {
        0
    };
    let names = name_column_in(setup.choices());
    let width = body.width as usize;

    let lines: Vec<Line> = listed
        .iter()
        .enumerate()
        .skip(from)
        .take(body_h)
        .map(|(offset, (name, description))| {
            let (prefix, style) = row_prefix_and_style(view, offset == setup.at(), focused);
            let text = match name.is_empty() {
                true => description.clone(),
                false => {
                    let head = format!(
                        "{name}{}",
                        " ".repeat(names.saturating_sub(display_width(name)))
                    );
                    format!("{head}{description}")
                }
            };
            Line::from(Span::styled(fit(&format!("{prefix}{text}"), width), style))
        })
        .collect();

    if body.height > 0 && body.width > 0 {
        frame.render_widget(Paragraph::new(lines), body);
    }
    if let Some(first) = lossless_start(setup.choices())
        && first >= from
        && first < from + count
    {
        let y = body.y + (first - from) as u16;
        super::stamp(frame, scroll_x, y, "\u{2524}");
    }
    draw_column_scroll(frame, view, scroll_x, body, from, count, total, focused);

    ColumnDrawn {
        area,
        body,
        offset: from,
        count,
        enabled: true,
    }
}

fn render_bitrate_column(
    frame: &mut Frame,
    view: &View,
    setup: &Encode,
    area: Rect,
    scroll_x: u16,
) -> ColumnDrawn {
    let enabled = setup.takes_bitrate();
    let focused = enabled && setup.panel() == EncodePanel::Bitrate;
    let width = area.width as usize;
    let title = if width >= 15 {
        "bitrate (kb/s)"
    } else {
        "bitrate"
    };
    let body = render_column_header(frame, view, area, title, focused, enabled);
    let body_h = body.height as usize;

    if !enabled {
        let rate_mode = setup
            .choices()
            .get(setup.at())
            .map(|c| c.rate_mode())
            .unwrap_or(EncoderRateMode::Copy);
        let label = match (setup.selected_plan(), rate_mode) {
            (SelectedPlan::Unavailable, _) | (_, EncoderRateMode::Copy) => "  \u{2014}",
            (_, EncoderRateMode::Lossless) => "  lossless",
            (_, EncoderRateMode::VariableBitrate) => "  \u{2014}",
        };
        let lines = vec![Line::from(Span::styled(
            fit(label, width),
            view.theme.read_only(),
        ))];
        if body.height > 0 && body.width > 0 {
            frame.render_widget(Paragraph::new(lines), body);
        }
        return ColumnDrawn {
            area,
            body,
            offset: 0,
            count: 0,
            enabled: false,
        };
    }

    let rungs = setup.rungs();
    let total = rungs.len();
    let count = total.min(body_h);
    let from = if body_h > 0 {
        window(setup.rung_at(), total, body_h)
    } else {
        0
    };
    let effective_ch = setup.effective_channels();

    let mut lines: Vec<Line> = rungs
        .iter()
        .enumerate()
        .skip(from)
        .take(body_h)
        .map(|(offset, rung)| {
            let (prefix, style) =
                row_prefix_and_style(view, offset == setup.rung_at(), focused);
            let text = if width >= 15
                && let Some(ch) = effective_ch
            {
                format!(
                    "{prefix}{rung:>4}  {}k/ch",
                    crate::app::per_channel_kbps(*rung, ch)
                )
            } else if width >= 8 {
                format!("{prefix}{rung:>4}")
            } else {
                format!("{prefix}{rung}")
            };
            Line::from(Span::styled(fit(&text, width), style))
        })
        .collect();

    let footnote = setup.bitrate_footnote_lines();
    let spare = body_h.saturating_sub(count);
    if spare > 0 && !footnote.is_empty() {
        if spare > footnote.len() {
            lines.push(Line::from(""));
            for line in &footnote {
                lines.push(Line::from(Span::styled(
                    elide_end(&format!("  {line}"), width),
                    view.theme.dim(),
                )));
            }
        } else if spare >= footnote.len() {
            for line in &footnote {
                lines.push(Line::from(Span::styled(
                    elide_end(&format!("  {line}"), width),
                    view.theme.dim(),
                )));
            }
        } else if let Some(last) = footnote.last() {
            lines.push(Line::from(Span::styled(
                elide_end(&format!("  {last}"), width),
                view.theme.dim(),
            )));
        }
    }

    if body.height > 0 && body.width > 0 {
        frame.render_widget(Paragraph::new(lines), body);
    }
    draw_column_scroll(frame, view, scroll_x, body, from, count, total, focused);

    ColumnDrawn {
        area,
        body,
        offset: from,
        count,
        enabled: true,
    }
}

fn render_channels_column(
    frame: &mut Frame,
    view: &View,
    setup: &Encode,
    area: Rect,
) -> ColumnDrawn {
    let opts = setup.active_channel_options();
    let enabled = opts.len() > 1;
    let focused = enabled && setup.panel() == EncodePanel::Channels;
    let body = render_column_header(frame, view, area, "channels", focused, enabled);
    let body_h = body.height as usize;
    let width = body.width as usize;

    if !enabled {
        let label = match setup.selected_plan() {
            SelectedPlan::Copy => "  \u{2014}".to_owned(),
            SelectedPlan::Unavailable => "  unavailable".to_owned(),
            SelectedPlan::Plan(opt) => format!("  {}", setup.channel_option_label(opt)),
        };
        let lines = vec![Line::from(Span::styled(
            fit(&label, width),
            view.theme.read_only(),
        ))];
        if body.height > 0 && body.width > 0 {
            frame.render_widget(Paragraph::new(lines), body);
        }
        return ColumnDrawn {
            area,
            body,
            offset: 0,
            count: 0,
            enabled: false,
        };
    }

    let total = opts.len();
    let count = total.min(body_h);
    let from = if body_h > 0 {
        window(setup.channel_at(), total, body_h)
    } else {
        0
    };

    let lines: Vec<Line> = opts
        .iter()
        .enumerate()
        .skip(from)
        .take(body_h)
        .map(|(offset, opt)| {
            let (prefix, style) =
                row_prefix_and_style(view, offset == setup.channel_at(), focused);
            let label = if width < 13 {
                match opt {
                    encode_protocol::ChannelPlan::Keep => match setup.source().channels {
                        Some(n) => format!("{n} ch"),
                        None => "keep".to_owned(),
                    },
                    encode_protocol::ChannelPlan::Downmix(
                        encode_protocol::DownmixTarget::Surround51,
                    ) => "5.1".to_owned(),
                    encode_protocol::ChannelPlan::Downmix(
                        encode_protocol::DownmixTarget::Stereo,
                    ) => "2 ch".to_owned(),
                    encode_protocol::ChannelPlan::Downmix(
                        encode_protocol::DownmixTarget::Mono,
                    ) => "mono".to_owned(),
                }
            } else {
                setup.channel_option_label(*opt)
            };
            Line::from(Span::styled(fit(&format!("{prefix}{label}"), width), style))
        })
        .collect();

    if body.height > 0 && body.width > 0 {
        frame.render_widget(Paragraph::new(lines), body);
    }

    ColumnDrawn {
        area,
        body,
        offset: from,
        count,
        enabled: true,
    }
}

fn summary_row(setup: &Encode, view: &View, width: u16, inline_alert: bool) -> Line<'static> {
    let w = width as usize;
    if inline_alert && let Some(alert) = setup.alert() {
        let style = match alert {
            EncodeAlert::Warning(_) => view.theme.notice(),
            EncodeAlert::Note(_) => view.theme.dim(),
        };
        let text = alert.text().to_owned();
        let summary = setup.summary();
        let alert_w = display_width(&text);
        let sum_w = display_width(&summary);
        if sum_w + 2 + alert_w <= w {
            return Line::from(vec![
                Span::styled(summary, view.theme.normal()),
                Span::raw("  "),
                Span::styled(text, style),
            ]);
        } else if alert_w + 4 <= w {
            let room = w - alert_w - 2;
            return Line::from(vec![
                Span::styled(elide_end(&summary, room), view.theme.normal()),
                Span::raw("  "),
                Span::styled(text, style),
            ]);
        }
        return Line::from(Span::styled(elide_end(&text, w), style));
    }

    let from = setup.source_summary();
    let to = setup.target_summary();
    let arrow = "  \u{2192}  ";
    let from_w = display_width(&from);
    let arrow_w = display_width(arrow);
    let to_w = display_width(&to);

    if from_w + arrow_w + to_w <= w {
        Line::from(vec![
            Span::styled(from, view.theme.dim()),
            Span::styled(arrow, view.theme.dim()),
            Span::styled(to, view.theme.normal()),
        ])
    } else if arrow_w + to_w + 4 <= w {
        let room = w - arrow_w - to_w;
        Line::from(vec![
            Span::styled(elide_end(&from, room), view.theme.dim()),
            Span::styled(arrow, view.theme.dim()),
            Span::styled(to, view.theme.normal()),
        ])
    } else {
        Line::from(Span::styled(elide_end(&to, w), view.theme.normal()))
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
        for (name, raw, expected) in [
            ("libopus", "libopus Opus (codec opus)", "Opus"),
            ("flac", "FLAC (Free Lossless Audio Codec)", "FLAC (lossless)"),
            ("libfdk_aac", "Fraunhofer FDK AAC (codec aac)", "AAC (Fraunhofer FDK)"),
            ("aac_at", "aac (AudioToolbox) (codec aac)", "AAC (AudioToolbox)"),
            ("aac", "AAC (Advanced Audio Coding)", "AAC (FFmpeg native)"),
            ("libmp3lame", "libmp3lame MP3 (MPEG audio layer 3) (codec mp3)", "MP3 (LAME)"),
            ("alac", "ALAC (Apple Lossless Audio Codec)", "ALAC (Apple Lossless)"),
            ("ac3", "ATSC A/52A (AC-3)", "AC-3 (Dolby Digital)"),
            ("eac3", "ATSC A/52 E-AC-3", "E-AC-3 (Dolby Digital Plus)"),
            ("libvorbis", "Vorbis (codec vorbis)", "Vorbis"),
            ("wavpack", "WavPack", "WavPack (lossless)"),
            ("pcm_s16le", "PCM signed 16-bit little-endian", "PCM 16-bit (lossless)"),
            ("pcm_s24le", "PCM signed 24-bit little-endian", "PCM 24-bit (lossless)"),
        ] {
            assert_eq!(said(name, raw), expected, "{name}");
        }

        // Generic leading-name cleanup for non-curated encoders.
        assert_eq!(said("opus", "opus (native)"), "opus (native)");
        assert_eq!(said("opus", "opus"), "opus");
        assert_eq!(said("mp2", "mp2plus something"), "mp2plus something");
        assert_eq!(
            said("libtwolame", "libtwolame MP2 (MPEG audio layer 2)"),
            "MP2 (MPEG audio layer 2)"
        );

        // Trailing `(codec <id>)` cleanup when redundant vs informative.
        assert_eq!(
            said("mp2fixed", "MP2 fixed point (MPEG audio layer 2) (codec mp2)"),
            "MP2 fixed point (MPEG audio layer 2)"
        );
        assert_eq!(
            said("pcm_alaw_at", "pcm_alaw (AudioToolbox) (codec pcm_alaw)"),
            "pcm_alaw (AudioToolbox)"
        );
        assert_eq!(
            said("dca", "DCA (DTS Coherent Acoustics) (codec dts)"),
            "DCA (DTS Coherent Acoustics)"
        );
        assert_eq!(
            said("foo", "Legacy Audio (codec bar)"),
            "Legacy Audio (codec bar)"
        );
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
        app.learn_encoders(crate::app::Encoders::Ready(
            (0..6)
                .map(|n| {
                    crate::app::Encoder::codec(
                        format!("enc{n}"),
                        format!("encoder {n}"),
                        true,
                        false,
                        None,
                    )
                })
                .collect(),
        ));
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(2),
            bitrate_bps: Some(448_000),
            ..crate::app::Source::default()
        });

        let layout = crate::layout::Layout::default();
        let mut preview = crate::preview::Preview::from_app(app).layout(layout);

        for width in [46u16, 60] {
            for height in 3u16..=12 {
                let text = preview.render(width, height).text();
                assert!(
                    text.contains("esc cancel"),
                    "key-hints footer was clipped at {width}x{height}:\n{text}"
                );
            }
        }
    }

    #[test]
    fn hit_testing_covers_all_three_panels_and_ignores_footnotes() {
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
            crate::app::Encoder::codec("libopus", "Opus", true, false, None),
            crate::app::Encoder::codec("flac", "FLAC", true, true, None),
        ]));
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..crate::app::Source::default()
        });

        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::plain();
        let facts = app.facts();
        let mode = app.mode();
        let backend = ratatui::backend::TestBackend::new(100, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        let mut rendered = None;
        terminal
            .draw(|frame| {
                rendered = render(
                    frame,
                    frame.area(),
                    &crate::ui::View::test_default(&app.state, facts, &layout, &theme, mode),
                );
            })
            .expect("draw");
        let rendered = rendered.expect("rendered encode dialog");

        let codec = rendered.codec.expect("codec column");
        let bitrate = rendered.bitrate.expect("bitrate column");
        let channels = rendered.channels.expect("channels column");
        assert!(codec.enabled && bitrate.enabled && channels.enabled);

        assert_eq!(
            rendered.hit(codec.body.x, codec.body.y + 1),
            Some(Hit::Row(EncodePanel::Codec, 1))
        );
        assert_eq!(
            rendered.hit(bitrate.body.x, bitrate.body.y),
            Some(Hit::Row(EncodePanel::Bitrate, 0))
        );
        // Bitrate footnote row below rungs hits the panel itself, not a row.
        assert_eq!(
            rendered.hit(bitrate.body.x, bitrate.body.y + bitrate.count as u16 + 1),
            Some(Hit::Panel(EncodePanel::Bitrate))
        );
        assert_eq!(
            rendered.hit(channels.body.x, channels.body.y + 1),
            Some(Hit::Row(EncodePanel::Channels, 1))
        );
    }

    #[test]
    fn codec_column_groups_lossless_uses_tight_name_column_drops_lang_and_shows_per_channel_bitrate() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/film.mkv"}],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "codec": "AAC",
                    "file": "f0",
                    "language": "ja",
                    "name": "",
                    "copy": true,
                    "properties": { "codec_id": "A_AAC/MPEG4/LC", "audio_channels": 2 }
                }
            ]
        }))
        .expect("parse state");

        let mut app = crate::app::App::starting_from(state, Some("/tmp".to_owned()));
        app.learn_encoders(crate::app::Encoders::Ready(vec![
            crate::app::Encoder::codec(
                "aac_at",
                "aac (AudioToolbox) (codec aac)",
                true,
                false,
                None,
            ),
            crate::app::Encoder::codec("aac", "AAC (Advanced Audio Coding)", true, false, None),
            crate::app::Encoder::codec(
                "libmp3lame",
                "libmp3lame MP3 (MPEG audio layer 3) (codec mp3)",
                true,
                false,
                None,
            ),
            crate::app::Encoder::codec(
                "pcm_s24le",
                "PCM signed 24-bit little-endian",
                false,
                true,
                None,
            ),
        ]));
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            bitrate_bps: Some(192_000),
            ..crate::app::Source::default()
        });

        let layout = crate::layout::Layout::default();
        let text = crate::preview::Preview::from_app(app)
            .layout(layout)
            .render(100, 24)
            .text();

        let title_line = text
            .lines()
            .find(|line| line.contains("re-encode"))
            .expect("title line");
        assert!(
            title_line.contains("\u{250c} re-encode AAC \u{2192} \u{2500}"),
            "{title_line}"
        );
        assert!(!title_line.contains("  re-encode"), "{title_line}");
        assert!(!title_line.contains("\u{2192}  "), "{title_line}");
        assert!(!text.contains("ja \u{b7}"), "{text}");
        assert!(text.contains("aac         AAC (FFmpeg native)"), "{text}");
        assert!(text.contains("pcm_s24le   PCM 24-bit (lossless)"), "{text}");
        assert!(text.contains("192  96k/ch"), "{text}");
        assert!(
            text.contains(
                "AAC \u{b7} 192k (96k/ch) \u{b7} 2 ch  \u{2192}  aac_at \u{b7} 192k (96k/ch) \u{b7} 2 ch"
            ),
            "{text}"
        );
        assert!(!text.contains('\u{2190}'), "{text}");
    }

    #[test]
    fn modal_wears_active_outer_border_and_header_rules_track_focus() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/film.mkv"}],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "codec": "AC-3",
                    "file": "f0",
                    "trackId": 1,
                    "copy": true,
                    "properties": { "codec_id": "A_AC3", "audio_channels": 6 }
                }
            ]
        }))
        .expect("parse state");

        let mut app = crate::app::App::starting_from(state, Some("/tmp".to_owned()));
        app.learn_encoders(crate::app::Encoders::Ready(vec![crate::app::Encoder::codec(
            "libopus", "Opus", true, false, None,
        )]));
        app.act(crate::app::Action::Encode);
        app.open_encode(crate::app::Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..crate::app::Source::default()
        });

        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::light();
        let backend = ratatui::backend::TestBackend::new(100, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        let mut rendered = None;
        terminal
            .draw(|frame| {
                rendered = render(
                    frame,
                    frame.area(),
                    &crate::ui::View::test_default(
                        &app.state,
                        app.facts(),
                        &layout,
                        &theme,
                        app.mode(),
                    ),
                );
            })
            .expect("draw");
        let rendered = rendered.expect("rendered encode dialog");
        let buf = terminal.backend().buffer();

        let border_style = buf[(rendered.area.x, rendered.area.y)].style();
        assert_eq!(border_style.fg, theme.border(true).fg);
        assert_eq!(border_style.add_modifier, theme.border(true).add_modifier);
        let codec = rendered.codec.expect("codec column");
        let bitrate = rendered.bitrate.expect("bitrate column");
        assert_eq!(buf[(codec.area.x, codec.area.y + 1)].symbol(), "\u{2500}");
        let focused_rule = buf[(codec.area.x, codec.area.y + 1)].style();
        assert_eq!(focused_rule.fg, theme.rule(true).fg);
        assert_eq!(focused_rule.add_modifier, theme.rule(true).add_modifier);
        assert_eq!(
            buf[(bitrate.area.x, bitrate.area.y + 1)].symbol(),
            "\u{2500}"
        );
        let idle_rule = buf[(bitrate.area.x, bitrate.area.y + 1)].style();
        assert_eq!(idle_rule.fg, theme.rule(false).fg);
        assert_eq!(idle_rule.add_modifier, theme.rule(false).add_modifier);
    }

    #[test]
    fn renders_fixed_label_hides_unknown_per_channel_marks_unavailable_and_styles_alerts() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/film.mkv"}],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "codec": "PCM",
                    "file": "f0",
                    "trackId": 1,
                    "copy": true
                }
            ]
        }))
        .expect("parse state");

        let mut app = crate::app::App::starting_from(state, Some("/tmp".to_owned()));
        app.learn_encoders(crate::app::Encoders::Ready(vec![
            crate::app::Encoder::codec("flac", "FLAC", true, true, None),
            crate::app::Encoder::codec(
                "libopus",
                "Opus",
                true,
                false,
                Some(encode_protocol::EncoderCapabilities {
                    layouts: Vec::new(),
                    sample_rates: vec![48_000, 24_000, 16_000, 12_000, 8_000],
                    sample_formats: Vec::new(),
                }),
            ),
            crate::app::Encoder::codec(
                "mp2",
                "MP2",
                true,
                false,
                Some(encode_protocol::EncoderCapabilities {
                    layouts: vec!["stereo".to_owned()],
                    sample_rates: vec![48_000],
                    sample_formats: Vec::new(),
                }),
            ),
            crate::app::Encoder::codec(
                "aac_at",
                "AAC (AudioToolbox)",
                true,
                false,
                Some(encode_protocol::EncoderCapabilities {
                    layouts: vec!["mono".to_owned(), "stereo".to_owned()],
                    sample_rates: encode_protocol::AAC_AT_SAMPLE_RATES.to_vec(),
                    sample_formats: Vec::new(),
                }),
            ),
        ]));

        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::light();
        let render_buf = |app: &crate::app::App, theme: &crate::theme::Theme| {
            let backend = ratatui::backend::TestBackend::new(100, 24);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            terminal
                .draw(|frame| {
                    render(
                        frame,
                        frame.area(),
                        &crate::ui::View::test_default(
                            &app.state,
                            app.facts(),
                            &layout,
                            theme,
                            app.mode(),
                        ),
                    );
                })
                .expect("draw");
            terminal.backend().buffer().clone()
        };
        let buf_text = |buf: &ratatui::buffer::Buffer| -> String {
            (0..buf.area.height)
                .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };

        // Lossless encoder renders "lossless".
        app.open_encode(crate::app::Source {
            channels: Some(1),
            layout: Some("mono".to_owned()),
            sample_rate_hz: Some(44_100),
            ..crate::app::Source::default()
        });
        let text = buf_text(&render_buf(&app, &theme));
        assert!(text.contains("  lossless"), "expected lossless label:\n{text}");

        // E4: libopus 44.1 kHz -> 48 kHz renders soft Note styled with theme.dim().
        app.click_encode(EncodePanel::Codec, 1);
        let buf = render_buf(&app, &theme);
        let note_row = (0..buf.area.height)
            .find(|&y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.contains("resamples 44.1 kHz \u{2192} 48 kHz")
            })
            .expect("note row");
        let note_x = (0..buf.area.width)
            .find(|&x| buf[(x, note_row)].symbol() == "r")
            .expect("start of note");
        assert_eq!(buf[(note_x, note_row)].style().fg, theme.dim().fg);
        let note_text: String = (0..buf.area.width).map(|x| buf[(x, note_row)].symbol()).collect();
        assert!(!note_text.contains('\u{25b2}'), "upsample note must not show triangle: {note_text}");

        // T4: mono + stereo-only mp2 renders "unavailable".
        app.click_encode(EncodePanel::Codec, 2);
        let mp2_text = buf_text(&render_buf(&app, &theme));
        assert!(mp2_text.contains("unavailable"), "expected unavailable label:\n{mp2_text}");

        // E4: downsampling 96 kHz -> 48 kHz renders Warning styled with theme.notice().
        app.open_encode(crate::app::Source {
            channels: Some(2),
            layout: Some("stereo".to_owned()),
            sample_rate_hz: Some(96_000),
            ..crate::app::Source::default()
        });
        app.click_encode(EncodePanel::Codec, 3);
        let buf2 = render_buf(&app, &theme);
        let warn_row = (0..buf2.area.height)
            .find(|&y| {
                let row: String = (0..buf2.area.width).map(|x| buf2[(x, y)].symbol()).collect();
                row.contains("\u{25b2} resamples 96 kHz \u{2192} 48 kHz")
            })
            .expect("warning row");
        let warn_x = (0..buf2.area.width)
            .find(|&x| buf2[(x, warn_row)].symbol() == "\u{25b2}")
            .expect("start of warning");
        assert_eq!(buf2[(warn_x, warn_row)].style().fg, theme.notice().fg);

        // T2: unknown channel count omits k/ch in bitrate column.
        app.open_encode(crate::app::Source::default());
        app.click_encode(EncodePanel::Codec, 3);
        let unknown_text = buf_text(&render_buf(&app, &theme));
        assert!(!unknown_text.contains("k/ch"), "unknown channels must omit k/ch:\n{unknown_text}");
    }

    #[test]
    fn codec_right_divider_stamps_tee_on_first_lossless_row_only_when_both_groups_exist() {
        let state: crate::model::State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/film.mkv"}],
            "tracks": [
                {
                    "id": "t0",
                    "type": "audio",
                    "codec": "AC-3",
                    "file": "f0",
                    "trackId": 1,
                    "copy": true,
                    "properties": { "codec_id": "A_AC3", "audio_channels": 6 }
                }
            ]
        }))
        .expect("parse state");

        let layout = crate::layout::Layout::default();
        let theme = crate::theme::Theme::light();
        let draw = |encoders: Vec<crate::app::Encoder>| {
            let mut app = crate::app::App::starting_from(state.clone(), Some("/tmp".to_owned()));
            app.learn_encoders(crate::app::Encoders::Ready(encoders));
            app.act(crate::app::Action::Encode);
            app.open_encode(crate::app::Source {
                channels: Some(6),
                layout: Some("5.1".to_owned()),
                bitrate_bps: Some(448_000),
                ..crate::app::Source::default()
            });
            let backend = ratatui::backend::TestBackend::new(100, 24);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            let mut rendered = None;
            terminal
                .draw(|frame| {
                    rendered = render(
                        frame,
                        frame.area(),
                        &crate::ui::View::test_default(
                            &app.state,
                            app.facts(),
                            &layout,
                            &theme,
                            app.mode(),
                        ),
                    );
                })
                .expect("draw");
            (rendered.expect("rendered"), terminal.backend().buffer().clone())
        };

        // Grouped lossy + lossless stamps `┤` on the right divider and leaves the left border plain.
        let (rendered, buf) = draw(vec![
            crate::app::Encoder::codec("libopus", "Opus", true, false, None),
            crate::app::Encoder::codec("aac", "AAC", true, false, None),
            crate::app::Encoder::codec("flac", "FLAC", true, true, None),
            crate::app::Encoder::codec("alac", "ALAC", true, true, None),
        ]);
        let codec = rendered.codec.expect("codec column");
        let div1_x = codec.area.x + codec.area.width + 1;
        let tee_y = codec.body.y + 2;
        for row in 0..codec.count as u16 {
            let y = codec.body.y + row;
            assert_eq!(buf[(rendered.area.x, y)].symbol(), "\u{2502}");
            let right = &buf[(div1_x, y)];
            if y == tee_y {
                assert_eq!(right.symbol(), "\u{2524}");
                assert_eq!(right.style().fg, theme.border(false).fg);
                assert_eq!(right.style().add_modifier, theme.border(false).add_modifier);
            } else {
                assert_eq!(right.symbol(), "\u{2502}");
            }
        }

        // Lossy-only and lossless-only lists stamp neither tee.
        for list in [
            vec![
                crate::app::Encoder::codec("libopus", "Opus", true, false, None),
                crate::app::Encoder::codec("aac", "AAC", true, false, None),
            ],
            vec![
                crate::app::Encoder::codec("flac", "FLAC", true, true, None),
                crate::app::Encoder::codec("alac", "ALAC", true, true, None),
            ],
        ] {
            let (rendered, buf) = draw(list);
            let codec = rendered.codec.expect("codec column");
            let div1_x = codec.area.x + codec.area.width + 1;
            for row in 0..codec.count as u16 {
                let y = codec.body.y + row;
                assert_eq!(buf[(rendered.area.x, y)].symbol(), "\u{2502}");
                assert_eq!(buf[(div1_x, y)].symbol(), "\u{2502}");
            }
        }
    }
}
