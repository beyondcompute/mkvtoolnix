//! The one row that is never dropped: what the keys do, and what just happened.
//!
//! Hints come from the keymap, and each is dimmed when its action would do
//! nothing right now -- at the last track, "reorder" is greyed rather than
//! offered. A hint that silently does nothing costs more trust than a missing
//! one.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{display_width, elide_middle, View};

/// Which hints are shown, and in which order.
///
/// Contextual hints that would do nothing are gone rather than greyed. The two
/// kinds earn different treatment: a global key is part of the program --
/// quitting, opening, moving between panes -- so it stays and greys, because
/// its absence would read as a capability having disappeared. A contextual key
/// is about the row under the cursor, and on a row it does not apply to there
/// is nothing to say, so it leaves.
///
/// On a chapters row that is the difference between three bright entries and
/// eleven with eight of them dim, which is a bar that has stopped being read.
///
/// Global first, contextual last, and that order is the reason the split works
/// at all. The global set is the same on every row, so anchoring it at the front
/// means it never moves: `q` is where `q` was, and the eye learns the row once.
/// The contextual set changes as the cursor does, and everything after a thing
/// that comes and goes moves with it -- so it goes at the end, where there is
/// nothing after it to shift.
///
/// Contextual-first was tried and is worse for exactly that reason: the stable
/// keys were pushed around by the unstable ones, which is the opposite of what
/// having two kinds is for. Each group keeps the keymap's order within itself.
/// Which hints the bar shows, in the order it shows them.
///
/// `elsewhere` is the hints drawn somewhere else on screen -- the files pane
/// carries its own two in its bottom border. They leave the bar only when that
/// pane really is drawing them: with no borders there is nowhere to put them, and
/// a key advertised in neither place is a key nobody finds.
/// What one hint takes on the bar: the key, a space, the label, and two more
/// before the next one.
///
/// Cells, not characters. Every key and label is ASCII today, so the two agree --
/// but this file measures the destination, the estimate and the progress bar in
/// cells, and one place counting characters instead is the shape of every width
/// bug this program has had.
pub(crate) fn cost_of(hint: &crate::ui::Hint) -> usize {
    display_width(hint.key) + display_width(hint.label) + 3
}

pub(crate) fn arranged(hints: &[crate::ui::Hint]) -> Vec<&crate::ui::Hint> {
    use crate::app::Scope;

    // The key that writes the file leads.
    //
    // It is what the program is for, and it was sitting in the middle of the
    // navigation keys -- which are the least interesting thing on the bar and were
    // getting the position the eye lands on first. Ordered here rather than by
    // moving the binding, so keys.rs stays grouped by the argument for each key
    // rather than by where it ends up on screen.
    // Quit goes with it. The bar shortens from its end now, so what survives a
    // narrow terminal is whatever is at the front -- and "I cannot get out" and
    // "I cannot write the file" are the two failures worth ordering around.
    // While hints were dropped by rank, `Rank::Vital` said this and position did
    // not have to; cutting the tail makes position the whole of it.
    let leads = |hint: &&crate::ui::Hint| {
        matches!(
            hint.action,
            Some(crate::app::Action::Mux | crate::app::Action::Quit | crate::app::Action::CycleLog)
        )
    };

    // Every other key after it, the two about files included. They were drawn in
    // the files pane's bottom border for a while and are not any more: a border is
    // not where anyone looks for a key, and a reader who has not been told looks at
    // the bar and concludes the program cannot open a file. One list, in one place.
    // A session key sits with the globals rather than after them -- it is about
    // the configuration, not the row -- but leaves when there is no
    // configuration for it to be about. See `Scope::Session`.
    let standing = |hint: &&crate::ui::Hint| match hint.scope {
        Scope::Global => true,
        Scope::Session => hint.available,
        Scope::Contextual => false,
    };

    hints
        .iter()
        .filter(|hint| standing(hint) && leads(hint))
        .chain(hints.iter().filter(|hint| standing(hint) && !leads(hint)))
        // Contextual hints exist only where their target does. In particular,
        // append belongs to the file under the cursor; outside the files pane
        // there is no target and no useful hint to grey out.
        .chain(
            hints
                .iter()
                .filter(|hint| (hint.scope == Scope::Contextual) && hint.available),
        )
        .collect()
}

/// Shows the latest diagnostic while the log is closed.
fn posted(view: &View, message: &crate::app::Message, width: u16) -> Line<'static> {
    let severity = match message.severity {
        crate::app::Severity::Failed => view.theme.alert_notice(),
        crate::app::Severity::Refused | crate::app::Severity::Warning => view.theme.notice(),
    };

    let first = message.text.lines().next().unwrap_or_default();
    let text = super::fit(first, (width as usize).saturating_sub(2));
    Line::from(Span::styled(format!(" {text} "), severity))
}

pub fn render(frame: &mut Frame, area: Rect, view: &View) -> Vec<crate::ui::Spot> {
    let rows = area.height.max(1) as usize;
    let width = area.width as usize;

    // The output owns the last row. It used to trail off the end of the hints
    // and so was the first thing dropped on a narrow terminal -- which is
    // exactly backwards: it is the one thing you check before pressing the key
    // that writes a file.
    let mut lines: Vec<Line> = Vec::new();

    // A running mux takes the message row. It is the only thing happening, it
    // is minutes long, and the keys that matter while it runs are on the row
    // below.
    // A question is a box of its own now -- see `ui::confirm`. It used to be
    // drawn here, on the row where things that have already happened are
    // reported, which is the wrong tense for asking one.
    let message = if view.state.muxing {
        Some(progress_row(view, area.width, rows == 1))
    } else if view.encoding.running() {
        Some(encoding_row(
            view,
            area.width,
            view.encoding.percent(),
            view.elapsed_ms,
        ))
    } else if let Some(message) = &view.message {
        Some(Line::from(Span::styled(
            format!(" {message} "),
            view.theme.notice(),
        )))
    } else if view.log == crate::app::Log::Line {
        view.messages
            .last()
            .map(|message| posted(view, message, area.width))
    } else {
        None
    };

    // The output shares the last row and takes what the hints leave. It used to
    // reserve its room first, which is what made hints drop to pay for it -- and
    // a key that disappears is worse than a path that shortens, because the path
    // is on screen in the box that sets it and the key is nowhere.
    let estimate = projected(view);

    // A floor, not the whole of what it wants. Reserving its full width made the
    // hints pay for a long path; reserving nothing let them fill every row and
    // the output vanished from a wide bar.
    //
    // The estimate is inside the floor and the path is what shortens. They are
    // not the same kind of thing to lose: the estimate is eight cells and says
    // something no other part of the screen does, while the path is long, is
    // shown in full in the box that sets it, and stays recognisable elided.
    let reserve = match view.facts.destination() {
        Some(_) => 3 + LEAST_PATH + estimate.as_deref().map_or(0, display_width),
        None => 0,
    };

    let for_hints = rows;
    let mut row: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1usize;

    // The files pane draws its own two when it has a border to draw them in.
    let all = arranged(&view.hints);

    let shown = all;

    // Where each hint ended up, recorded as it is placed. The bar decides what
    // wraps and what is dropped while it draws, so this is the only moment those
    // positions exist -- working them out again afterwards would be a second
    // implementation of the layout, disagreeing exactly on the narrow terminals
    // where the first one does something interesting.
    let mut spots: Vec<crate::ui::Spot> = Vec::new();

    // Set when the row ran out mid-list, so the cut is marked rather than simply
    // stopping: a row that ends flush reads as the whole set.
    let mut cut = false;

    for entry in &shown {
        let (hint, label, available) = (&entry.key, entry.label, entry.available);
        let cost = cost_of(entry);

        // The output shares the last row, so only that row holds room back.
        let room = match lines.len() + 1 == for_hints {
            true => width.saturating_sub(reserve),
            false => width,
        };

        if used + cost > room {
            // Onto the next row while there is one.
            if lines.len() + 1 < for_hints {
                lines.push(Line::from(std::mem::replace(
                    &mut row,
                    vec![Span::raw(" ")],
                )));
                used = 1;
            } else {
                // Out of rows: the tail is elided rather than the middle being
                // thinned out, so what is shown is always a prefix of the whole
                // list and never a different selection from it.
                cut = true;
                break;
            }
        }

        // The mux key is first and otherwise looks like every other one. Colouring
        // it was tried and dropped: the accent is the progress bar's and the caret's,
        // so a third use of it made the bar read as having something happening on it,
        // and one coloured entry among fifteen grey ones looked like a fault rather
        // than an emphasis. Position is the emphasis.
        let opens_a_surface = entry
            .action
            .is_some_and(crate::app::Action::opens_a_surface);

        let (key_style, label_style) = if available {
            // A key that hands the row to another program sits on a band of its
            // own. Emphasis on a different axis from the bar's colours, which
            // are already spent on the keys and their words -- see
            // `Theme::handover`.
            match opens_a_surface {
                // No bold on the band. Every key on the bar is bold, so it
                // says nothing here, and the ground is already the difference.
                //
                // The words arrive whole and the ground eases in behind them,
                // so a key that has just become possible is seen becoming
                // possible -- and the bar never changes width for it.
                true => {
                    let arriving = view.theme.handover_arriving(entry.age_ms);

                    (arriving, arriving)
                }
                false => (view.theme.heading(), view.theme.normal()),
            }
        } else {
            // Dimmed, not hidden: the key still exists, it just would not do
            // anything here, and a hint that vanishes and reappears is harder to
            // learn than one that greys out.
            (view.theme.dim(), view.theme.dim())
        };

        // The key and its label together: pressing "open" and pressing "o" are
        // the same intention, and a one-character target is a target you miss.
        // Two of the three trailing columns are the gap to the next hint, so the
        // word ends one short of the cost.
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

        // The gap to the next hint is its own span, unstyled, so that a band
        // ends with the words it is behind. These four are consecutive in the
        // bar, and a band carried through the gaps ran them into one stripe --
        // which says "this region" where the point is "each of these keys".
        row.push(Span::styled(*hint, key_style));
        row.push(Span::styled(format!(" {label}"), label_style));
        row.push(Span::raw("  "));
        used += cost;
    }

    if cut {
        // In the two cells the gap after the last hint was going to use, so the
        // mark costs nothing that was carrying a word.
        while used + 2 > width.saturating_sub(reserve) && row.len() > 1 {
            used -= display_width(
                &row.pop()
                    .map(|span| span.content.into_owned())
                    .unwrap_or_default(),
            );
        }
        row.push(Span::styled("\u{2026}", view.theme.dim()));
    }

    lines.push(Line::from(row));

    // A message displaces the first row of hints rather than the output: it is
    // the newer fact, and the output is the standing one.
    if let Some(message) = message {
        lines.insert(0, message);
        lines.truncate(for_hints);

        // Everything already placed moved down a row with it, and whatever that
        // pushed past the bottom is not on screen at all. Adjusted here rather
        // than predicted above: what the message does to the layout is decided
        // here, and a spot is a claim about where something *is*.
        for spot in &mut spots {
            spot.area.y += 1;
        }

        spots.retain(|spot| spot.area.y < area.y + for_hints as u16);
    }

    // Padded to the bar's height first. The hints only start a second row when
    // they overflow, so on a wide terminal there was one line in a two-line bar:
    // the output went onto the end of the hints and the row below stayed blank.
    // It belongs on the last row of the bar, not the last row the hints happened
    // to need.
    while lines.len() < rows {
        lines.push(Line::from(Span::raw(" ")));
    }

    // Onto the end of that row, or alone on it when it is being edited -- then
    // it wants the width, and the hints have said what they can.
    // Read before the borrow below: the row the output lands on is the last one,
    // and the spot placed there needs to say so.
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

            // The output is a real focus stop, not merely coloured status
            // text. Its whole compact block is a pointer target, just as a
            // table row is, while Enter remains the single editing gesture.
            let path_offset = display_width(&output[0].content);
            let path_width = display_width(&output[1].content);
            spots.push(crate::ui::Spot {
                area: Rect {
                    x: area.x + (width - cost + path_offset) as u16,
                    y: area.y + last_row as u16,
                    width: path_width as u16,
                    height: 1,
                },
                action: crate::app::Action::FocusDestination,
            });

            last.spans.extend(output);
        }
    }

    frame.render_widget(Paragraph::new(lines), area);

    spots
}

/// A bar for the mux in progress.
///
/// Filled with spaces on the accent rather than drawn with block characters:
/// the blocks tile badly between cells in plenty of fonts, which is the same
/// reason the scrollbar's thumb is a box-drawing character rather than a block.
fn progress_row(view: &View, width: u16, single_row: bool) -> Line<'static> {
    let percent = view.progress.unwrap_or(0).min(100);
    let label = format!(" muxing {percent:>3}%  ");

    let left = view.mux_pace.and_then(|pace| pace.remaining());
    let estimate = written_estimate(left);

    // The bar gives up the room rather than the estimate being squeezed in
    // after it: a bar is a shape and reads at any width, where a time that has
    // been elided is a time you cannot use.
    let stop = "  m stop";
    let log = if single_row
        && !view.messages.is_empty()
        && !matches!(view.log, crate::app::Log::Viewer { .. })
    {
        "  l show log"
    } else {
        ""
    };
    let room =
        (width as usize).saturating_sub(label.len() + 5 + stop.len() + log.len() + estimate.len());
    let filled = room * percent as usize / 100;

    Line::from(vec![
        Span::styled(label, view.theme.heading()),
        Span::styled(" ".repeat(filled), Style::default().bg(view.theme.accent)),
        Span::styled(
            " ".repeat(room.saturating_sub(filled)),
            view.theme.editable_background(),
        ),
        Span::styled(estimate, Style::default().fg(view.theme.accent)),
        Span::styled(stop, view.theme.dim()),
        Span::styled(log, view.theme.dim()),
    ])
}

/// The estimate as it is written beside a bar, or nothing at all.
///
/// Empty rather than a placeholder when there is no estimate: a bar with a gap
/// where a time will appear is a bar that looks broken until it does.
///
/// It wears its own bar's colour -- the accent for a mux, the destination's hue for
/// an encode -- because it is part of that bar rather than a note beside it, and
/// the two bars are told apart by colour in the first place. Grey made both
/// estimates the same grey, which is the one thing the two rows were designed not
/// to be.
fn written_estimate(left: Option<std::time::Duration>) -> String {
    match left {
        Some(left) => format!("  {} left", crate::pace::written(left)),
        None => String::new(),
    }
}

/// The encoder's progress, told apart from the mux's on sight.
///
/// Two things that run in the background, take minutes, and report a
/// percentage. A bar that looked the same for both would need to be read to
/// know which one you were waiting for -- and they can be waited on in the same
/// session, one after the other, which is when the confusion costs something.
///
/// Two differences rather than one, because either alone is a colour: the hue
/// is the destination's, not the frame's, and the bar is stippled rather than
/// solid. The stipple also survives a terminal that renders our two greens
/// alike, which is a thing terminals do.
fn encoding_row(view: &View, width: u16, percent: Option<u8>, elapsed_ms: u128) -> Line<'static> {
    let label = match percent {
        Some(percent) => format!(" encoding {:>3}%  ", percent.min(100)),
        // No fraction rather than a wrong one. ffmpeg does not always know how
        // long a source is, and inventing a number is worse than admitting to
        // the one thing that is certain: it is running.
        None => " encoding       ".to_owned(),
    };

    let estimate = written_estimate(view.encoding.remaining());
    let room =
        (width as usize).saturating_sub(label.chars().count() + 14 + estimate.chars().count());

    let bar = match percent {
        Some(percent) => {
            let filled = room * (percent.min(100)) as usize / 100;
            vec![
                // U+2593, three-quarter shade. A block rather than a
                // background, so the bar carries its colour in the glyph and
                // reads as woven rather than painted.
                Span::styled(
                    "\u{2593}".repeat(filled),
                    Style::default().fg(view.theme.destination),
                ),
                Span::styled(
                    "\u{2591}".repeat(room.saturating_sub(filled)),
                    view.theme.read_only(),
                ),
            ]
        }
        // A block sliding along an empty track. It says the same thing a
        // fraction says -- something is happening -- without claiming to know
        // how much is left.
        None => {
            const WIDE: usize = 8;
            let travel = room.saturating_sub(WIDE).max(1);
            let at = ((elapsed_ms / 60) as usize) % (travel * 2);
            let at = if at < travel { at } else { travel * 2 - at };

            vec![
                Span::styled("\u{2591}".repeat(at), view.theme.read_only()),
                Span::styled(
                    "\u{2593}".repeat(WIDE.min(room)),
                    Style::default().fg(view.theme.destination),
                ),
                Span::styled(
                    "\u{2591}".repeat(room.saturating_sub(at + WIDE)),
                    view.theme.read_only(),
                ),
            ]
        }
    };

    let mut spans = vec![Span::styled(
        label,
        Style::default()
            .fg(view.theme.destination)
            .add_modifier(Modifier::BOLD),
    )];
    spans.extend(bar);
    spans.push(Span::styled(
        estimate,
        Style::default().fg(view.theme.destination),
    ));
    spans.push(Span::styled("  e stops", view.theme.dim()));

    Line::from(spans)
}

/// The least a destination is worth showing at all: the arrow, and enough of the
/// name to recognise it by.
///
/// Below this the row is better off without it. An arrow pointing at "…v" says
/// only that there is an output somewhere, and it would be bought with a hint.
const LEAST_PATH: usize = 12;

fn output_block(view: &View, estimate: Option<String>, room: usize) -> Vec<Span<'static>> {
    // The one answer the focus ring and the edit key also use. Asking the raw
    // string instead is what left this pointing at the output of a session with
    // nothing open -- see `Facts`.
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
        // An arrow rather than the word. It points at the file that is about to
        // be written, which is all the word was saying, and it buys back six
        // columns on the row that runs out of them first.
        Span::styled(" \u{2192} ", view.theme.dim()),
        // Its own hue, not the frame's: this is what you check before pressing
        // the key that writes a file, and sharing a colour with "which pane am I
        // in" made it read as more of that.
        // Middle, not front. A path cut at the front loses which directory it
        // is going to, which is half of what the row is for -- and the two ends
        // together are what tells two outputs apart.
        Span::styled(elide_middle(shown, for_path), {
            let path = Style::default().fg(view.theme.destination);
            if view.focus == crate::app::Focus::Destination {
                view.theme.cursor_cell(path, false)
            } else {
                path
            }
        }),
    ];

    // Grey, where the path is coloured. They are not the same kind of fact: the
    // path is a decision, and this is a note about it.
    if let Some(estimate) = estimate {
        spans.push(Span::styled(
            estimate,
            Style::default().fg(view.theme.destination),
        ));
    }

    spans
}

/// How big the output is going to be, or nothing when the state cannot say.
///
/// Two marks, one distinction, and it is the only thing this row can get badly
/// wrong. `~` is every stream that goes in, counted, so it is short only by what
/// writing a container costs -- 0.24% on a real file. `≥` says a stream that goes
/// in does not report a size, and an unmeasured video track is most of a file, so
/// the number is a floor and nothing more.
///
/// A mark rather than a shade or a word, because it has to survive being glanced
/// at: this is read in the same moment as the path, right before the key that
/// writes the file.
fn projected(view: &View) -> Option<String> {
    use crate::model::Projection;

    let (mark, bytes) = match view.facts.projection() {
        Projection::Unknown => return None,
        Projection::Whole { bytes } => ("~", bytes),
        Projection::Floor { bytes, .. } => ("\u{2265}", bytes),
    };

    // Splitting makes the sum a total over the parts rather than the size of the
    // file named beside it: mkvmerge writes `<base>-001.<suffix>` and as many
    // more as it needs, so without the word the number would read as the size of
    // a file that is never written.
    let across = if view.state.global.splitting {
        " total"
    } else {
        ""
    };

    // Tight, where a size in the table or the pane keeps its space. This one is
    // read as a single token at the end of a row of words -- mark, number, unit --
    // and the space let the unit read as the next word along.
    let size = crate::model::human_bytes(bytes.get()).replace(' ', "");

    // One space, not two. Two read as a gap between two things; the path and the
    // size it is about are one statement.
    Some(format!(" {mark}{size}{across}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Scope;
    use crate::ui::Hint;

    /// A state with a destination and the given streams, `(copy, size)`.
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

        // With a file, because a track without one is a state no core sends --
        // and because "is there an output" is answered off the file list, so a
        // fixture with none was quietly testing the closed-session case.
        serde_json::from_str(&format!(
            r#"{{"global":{{"destination":"{destination}","splitting":{splitting}}},
                 "files":[{{"id":"f0","fileName":"/x/a.mkv"}}],"tracks":[{}]}}"#,
            tracks.join(",")
        ))
        .expect("the fixture should deserialise")
    }

    /// Both rows of the bar, for a claim about something that may be on either.
    ///
    /// Which row a hint lands on is the layout's business and changes when
    /// anything about the bar does -- so a test that means "this is somewhere on
    /// the bar" has to ask the bar rather than its last line. Two assertions here
    /// were reading the last line and passing by luck.
    fn whole_bar(state: &crate::model::State, width: u16) -> String {
        let text =
            crate::preview::render_to_text(state, &crate::layout::Layout::default(), width, 14);
        let rows: Vec<&str> = text.lines().collect();

        rows[rows.len().saturating_sub(2)..].join("\n")
    }

    /// The bar as it is drawn, which is where the estimate has to be read.
    fn bar(state: &crate::model::State, width: u16) -> String {
        let text =
            crate::preview::render_to_text(state, &crate::layout::Layout::default(), width, 14);
        text.lines()
            .last()
            .expect("a frame has a last row")
            .to_owned()
    }

    /// The colour of the estimate on a rendered frame, found by the word beside it.
    ///
    /// Scanned cell by cell rather than by searching the joined row: a row of this
    /// frame is full of box-drawing glyphs, and a byte offset into that string is
    /// not a column.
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
        // Every key and label is ASCII today, so the two agree and nothing on
        // screen is wrong. They stop agreeing the moment one is not: a label of
        // four CJK characters is eight cells wide, and a bar that budgeted four
        // would run its last hint under the destination.
        //
        // The rest of this file measures in cells -- the path, the estimate, the
        // progress bar -- and one place counting characters instead is the shape
        // of every width bug this program has had.
        let wide = Hint {
            key: "x",
            age_ms: u128::MAX,
            label: "日本語音声",
            available: true,
            scope: Scope::Global,
            rank: crate::app::Rank::Working,
            action: None,
        };
        let plain = Hint {
            key: "x",
            age_ms: u128::MAX,
            label: "abcde",
            available: true,
            scope: Scope::Global,
            rank: crate::app::Rank::Working,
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
        // The two rows are told apart by colour in the first place -- a mux wears
        // the accent, an encode the destination's hue, and both bars are drawn in
        // it. The estimates beside them were the same grey, which made the one
        // thing those rows were designed not to be: alike.
        //
        // A golden cannot catch this. `render_to_text` throws styling away, which
        // is how two colour regressions reached commits before this.
        let theme = crate::theme::Theme::dark();
        let layout = crate::layout::Layout::default();
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);

        // Three seconds in and a fifth done: past the deciding moment, and slow
        // enough to be worth an estimate.
        let paced = || {
            let mut pace = crate::pace::Pace::began_ms_ago(3_000);
            pace.observe(Some(20));
            pace
        };

        let mut muxing = state.clone();
        muxing.muxing = true;
        let bar = crate::preview::render_running(
            &muxing,
            &layout,
            120,
            20,
            Some(20),
            Some(paced()),
            crate::app::Encoding::Idle,
        );

        assert_eq!(
            estimate_colour(&bar),
            Some(theme.accent),
            "the mux estimate is not its bar's accent"
        );

        let encoding = crate::app::Encoding::Running {
            percent: Some(20),
            pace: paced(),
        };
        let bar = crate::preview::render_running(&state, &layout, 120, 20, None, None, encoding);

        assert_eq!(
            estimate_colour(&bar),
            Some(theme.destination),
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

        // The same bytes, with a track that reports none beside them. The number
        // is the same and what it means is not.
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
            100,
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
        // mkvmerge writes `<base>-001.mkv` and as many more as it needs, so the
        // sum is not the size of the path it sits beside.
        //
        // Wide, because the estimate is the first thing the output gives up: the
        // hints keep their place now and the block shortens to a path alone
        // before any key is cut. What that costs is checked separately; this is
        // about the word.
        let bar = bar(
            &bound_for("/media/out.mkv", true, &[(true, Some(2_000_000_000))]),
            200,
        );
        assert!(
            bar.ends_with("~1.86GB total"),
            "the parts are unaccounted for:\n{bar}"
        );
    }

    /// With nothing open there is no output, whatever the last one was called.
    ///
    /// The core derives a destination when files are added and never unsets it,
    /// so `global.destination` still holds the old path after the last file is
    /// closed. Every other part of the program reads "is there an output" off
    /// the file list -- the focus ring skips it, the edit key is dark -- and the
    /// bar alone read it off the string, so it went on pointing at a file this
    /// A session key leaves when there is no session, and keeps its place when
    /// there is.
    ///
    /// Saving a configuration with nothing open is an act with no subject, not
    /// a capability that has gone missing -- so it goes rather than greying.
    /// Muxing looks like the same case and is not: it is what the program is
    /// for, so it stays and greys. See `Scope::Session`.
    #[test]
    fn a_session_key_leaves_when_there_is_no_session() {
        let keys =
            |shown: &[&Hint]| -> Vec<&'static str> { shown.iter().map(|hint| hint.key).collect() };

        // Nothing open: the global greys and stays, the session key and the
        // contextual one both leave.
        let empty = [
            hint("o", Scope::Global, false),
            hint("s", Scope::Session, false),
            hint("x", Scope::Contextual, false),
        ];
        assert_eq!(keys(&arranged(&empty)), vec!["o"]);

        // A session, and it is back -- among the globals, where it was, rather
        // than after the row keys. Moving as well as appearing would be two
        // changes to notice instead of one.
        let open = [
            hint("o", Scope::Global, true),
            hint("s", Scope::Session, true),
            hint("x", Scope::Contextual, true),
        ];
        assert_eq!(keys(&arranged(&open)), vec!["o", "s", "x"]);
    }

    /// A key that hands the row to another program says so before it is
    /// pressed, by wearing the key's own emphasis across its whole entry.
    ///
    /// `x` and `ctrl+x` open `$EDITOR`, `v` hands an attachment to the desktop,
    /// `e` opens the re-encode box and `a` the open box. The rest of the
    /// contextual set changes the table you are looking at, where you see the
    /// result without going anywhere.
    ///
    /// A band rather than a hue: the bar's colours are spent on the keys and
    /// their words, and a sixteenth among fifteen read as a fault when it was
    /// tried on `m`. A ground is a different axis, so it emphasises without
    /// competing.
    #[test]
    fn the_keys_that_hand_the_row_elsewhere_are_the_emphasised_ones() {
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);
        let buffer =
            crate::preview::render_to_buffer(&state, &crate::layout::Layout::default(), 200, 14);

        // Whether a hint's *label* sits on a band, found by its own words so the
        // check does not depend on where the bar wrapped.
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

        for label in ["edit track", "edit column", "view", "encode", "append"] {
            assert!(emphasised(label), "{label} is not emphasised");
        }

        // And the ordinary ones are not, or the emphasis would say nothing.
        for label in ["mux", "copy", "change", "un-append", "clear"] {
            assert!(!emphasised(label), "{label} is emphasised too");
        }

        // The band stops with the words. These four are consecutive, and one
        // carried through the gaps between them would be a single stripe --
        // which says "this region" where the point is "each of these keys".
        // The bar's own rows only: the table above it has an editable lane, which
        // is banded for its own reasons and is not what this is about.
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

    /// A band arrives rather than appearing whole, and settles.
    ///
    /// The words are there from the first frame -- only the ground eases in --
    /// so the bar never changes width for it and nothing moves. What a reader
    /// sees is a key becoming possible, at the moment it becomes possible.
    ///
    /// Both themes, and not with the same number of stops: a light page is
    /// `255` and a band subtle enough to sit on it is `253`, so there is one
    /// grey in between. The arrival is coarser there and the terminal's palette
    /// is why -- no amount of time buys past it.
    #[test]
    fn a_band_eases_in_and_then_stops_changing() {
        use crate::theme::Theme;

        for (which, theme) in [("dark", Theme::dark()), ("light", Theme::light())] {
            let at = |age| theme.handover_arriving(age).bg;

            // It starts on the page -- no ground at all -- so the first frame
            // after a key becomes possible looks like the bar around it.
            assert_eq!(at(0), None, "{which}: the band is there on the first frame");

            // It settles on the band proper and stays, however long it has
            // been: something that never stops is an alert, not a hint.
            let settled = theme.handover().bg;
            for age in [Theme::ARRIVAL_MS, Theme::ARRIVAL_MS * 4, u128::MAX] {
                assert_eq!(at(age), settled, "{which}: still moving at {age}");
            }

            // And it gets there through at least one stop that is neither the
            // page nor the end, or it is a pop rather than an arrival.
            let between: Vec<Option<ratatui::style::Color>> = (1..20)
                .map(|n| at(Theme::ARRIVAL_MS * n / 20))
                .filter(|ground| ground.is_some() && *ground != settled)
                .collect();

            assert!(
                !between.is_empty(),
                "{which}: the band appears whole rather than arriving"
            );

            // Monotonic in time: a stop never comes back once it is passed.
            let walked: Vec<Option<ratatui::style::Color>> =
                (0..=20).map(|n| at(Theme::ARRIVAL_MS * n / 20)).collect();
            let mut seen = Vec::new();
            for ground in walked {
                if seen.last() != Some(&ground) {
                    assert!(!seen.contains(&ground), "{which}: {ground:?} came back");
                    seen.push(ground);
                }
            }
        }
    }

    fn hint(key: &'static str, scope: Scope, available: bool) -> Hint {
        Hint {
            key,
            age_ms: u128::MAX,
            label: "does",
            available,
            scope,
            rank: crate::app::Rank::Working,
            action: None,
        }
    }

    /// The bar keeps a prefix of its hints and marks where it cut.
    ///
    /// It used to drop them by rank until the rest fitted, so narrowing the
    /// terminal removed hints from the middle: the set changed as you resized,
    /// and a key you had just learned vanished with nothing to say it had been
    /// there. Now the row only gets shorter from its end.
    #[test]
    fn narrowing_the_bar_shortens_it_from_the_end_and_says_so() {
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1_000))]);

        let wide = whole_bar(&state, 200);
        let narrow = whole_bar(&state, 40);

        // Whatever survives is a prefix of what a wide bar shows -- not a
        // different selection from it. Read up to the cut mark, which fuses to
        // the word it truncated, and stopping before the output block.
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

        // And the first thing on it is still the key the program is for.
        assert_eq!(narrow.first().map(String::as_str), Some("m"));
    }

    /// What the bar gives up first is the output, not a key.
    ///
    /// Being told where the file lands matters less than being able to produce
    /// it or leave, and the path is on screen in the box that sets it while a
    /// key that has gone is nowhere.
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
        // The keymap orders them by binding, which puts contextual and global
        // keys next to each other -- so a contextual key appearing shifts every
        // global key after it. Sorting them apart, global first, is what keeps
        // the stable half stable.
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
        // A chapters row: no copy, no name, no language, nothing to encode. The
        // bar should be short rather than mostly grey.
        let hints = vec![
            hint("space", Scope::Contextual, false),
            hint("enter", Scope::Contextual, false),
            hint("e", Scope::Contextual, false),
            hint("q", Scope::Global, true),
        ];

        assert_eq!(arranged(&hints).len(), 1, "the dead keys are still there");
    }
}
