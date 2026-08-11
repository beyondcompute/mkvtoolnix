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

use super::{display_width, elide_start, View};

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

/// The same hint drawn beside the destination rather than in the flow.
///
/// Two cells narrower, and said as a difference from `cost_of` rather than
/// measured again: a hint in the flow carries the gap to the next one, and this
/// one's neighbour is the `→` the output block brings its own space for. Three
/// spaces between "output" and the arrow read as two separate things.
pub(crate) fn cost_beside_the_path(hint: &crate::ui::Hint) -> usize {
    cost_of(hint) - 2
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
    let writes_the_file = |hint: &&crate::ui::Hint| hint.action == Some(crate::app::Action::Mux);

    // Every other key after it, the two about files included. They were drawn in
    // the files pane's bottom border for a while and are not any more: a border is
    // not where anyone looks for a key, and a reader who has not been told looks at
    // the bar and concludes the program cannot open a file. One list, in one place.
    hints
        .iter()
        .filter(|hint| (hint.scope == Scope::Global) && writes_the_file(hint))
        .chain(
            hints
                .iter()
                .filter(|hint| (hint.scope == Scope::Global) && !writes_the_file(hint)),
        )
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

/// Which hints there is room for, chosen by rank rather than by position.
///
/// Answered as a mask over `shown` rather than as a filtered list, so the caller
/// keeps display order: the two are different questions, and letting one decide
/// the other is what made a new binding's place in `keys.rs` able to kill an older
/// key. See `app::Rank`.
///
/// Everything is kept, and then the lowest-ranked is dropped until the rest lay
/// out -- rather than a budget in cells, which the first version of this was.
///
/// A budget cannot answer the question. The bar wraps, so what fits is not
/// `width * rows`: a hint that overruns its row moves to the next one and leaves
/// the tail of the row it came from empty. Counting cells said a set fitted, the
/// drawing then wrapped it, and the last row ran into the destination's room and
/// pushed *quit* off a 44-column terminal. So this asks the same question the
/// drawing asks, with the same wrap, and the two cannot disagree.
fn surviving(
    shown: &[&crate::ui::Hint],
    width: usize,
    rows: usize,
    output_cost: usize,
) -> Vec<bool> {
    let mut kept = vec![true; shown.len()];

    // `Vital` is never dropped, so it is never a candidate. At forty-four columns
    // the destination alone fills the single row, and something has to give: it is
    // the destination, which shortens and then goes, because "I cannot get out" and
    // "I cannot write the file" are worse than not being told where the file goes.
    // The old code said this of quit alone, through a flag; it is a rank now, and
    // mux joins it.
    let mut expendable: Vec<usize> = (0..shown.len())
        .filter(|at| shown[*at].rank != crate::app::Rank::Vital)
        .collect();

    // Worst rank first, and within a rank the one furthest along the bar -- so an
    // earlier hint of equal standing outlives a later one, and the contents do not
    // change when an unrelated binding moves.
    expendable.sort_by_key(|at| (std::cmp::Reverse(shown[*at].rank), std::cmp::Reverse(*at)));

    for at in expendable {
        if fits(shown, &kept, width, rows, output_cost) {
            break;
        }

        kept[at] = false;
    }

    kept
}

/// Whether the kept hints lay out inside the rows, leaving the destination its
/// room on the last one.
///
/// The same walk `render` does, and it has to stay the same: this decides what is
/// drawn, and a second, disagreeing notion of "fits" would show a bar that is
/// missing a hint there was room for -- or worse, keep one there was not.
fn fits(
    shown: &[&crate::ui::Hint],
    kept: &[bool],
    width: usize,
    rows: usize,
    output_cost: usize,
) -> bool {
    let mut used = 1usize;
    let mut row = 0usize;

    for hint in shown
        .iter()
        .enumerate()
        .filter(|(at, _)| kept[*at])
        .map(|(_, hint)| hint)
    {
        let cost = cost_of(hint);

        if used + cost > width {
            // Out of rows and out of room on this one.
            if row + 1 >= rows {
                return false;
            }

            row += 1;
            used = 1;
        }

        used += cost;
    }

    // The destination shares the last row. If the hints stopped before it, that row
    // is the output's alone and there is nothing to share with.
    (row + 1 < rows) || (used + output_cost <= width)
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
    let message = if let Some(confirm) = view.mode.confirming() {
        // On the message row, where anything else that just happened would be:
        // it is the newest fact, and the keys that answer it are named in it
        // rather than left to the bar below.
        Some(Line::from(vec![
            Span::styled(format!(" {}", confirm.question()), view.theme.notice()),
            Span::styled(
                format!("  {}", crate::app::confirm_keys_row()),
                view.theme.dim(),
            ),
        ]))
    } else if view.state.muxing {
        Some(progress_row(view, area.width))
    } else if view.encoding.running() {
        Some(encoding_row(
            view,
            area.width,
            view.encoding.percent(),
            view.elapsed_ms,
        ))
    } else {
        // A space each side, because `notice()` carries a background: one space of
        // colour before the words and none after made the band look shunted left,
        // as though the text had come loose from it.
        view.message
            .as_ref()
            .map(|message| Line::from(Span::styled(format!(" {message} "), view.theme.notice())))
    };

    // The output shares the last row rather than owning it. Owning it cost the
    // hints half their space -- four of them fell off at a hundred columns --
    // and a bar is for both. Room for it is reserved before the hints are laid
    // out, so the hints are what yields.
    //
    // It asks for the whole path, so that a hint is what shortens and not the
    // name. What it *gets* is settled afterwards, against the room actually
    // left: reserving alone made the block all-or-nothing, and a release name at
    // eighty columns cost more than was left, so the destination vanished from
    // the bar entirely -- the opposite of what reserving anything was for. Now it
    // shortens instead, from the front, and only stops being shown when what is
    // left could not hold a recognisable tail of it.
    let editing = view.mode.entering_what(crate::app::Editing::Destination);
    let estimate = projected(view);
    let output_cost = if editing.is_some() {
        width
    } else {
        wanted_room(view, estimate.as_deref())
    };

    let for_hints = rows;
    let mut row: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1usize;

    // The files pane draws its own two when it has a border to draw them in.
    let all = arranged(&view.hints);

    // The key that changes the destination travels with the destination, at the
    // right of the last row, rather than taking its turn in the flow.
    //
    // A hint and the thing it acts on being ten columns apart is a hint you have
    // to hunt for -- and this one had the further oddity of sitting among the
    // program's keys while naming something the bar was already showing. Beside
    // the path it reads as a label on it.
    //
    // Only when the path is there to travel with. On a terminal too narrow for
    // even a tail of it the hint goes back into the flow, because a key with no
    // hint anywhere is worse than a hint in a surprising place.
    let travelling = (!view.state.global.destination.is_empty() && editing.is_none())
        .then(|| {
            all.iter()
                .position(|hint| hint.action == Some(crate::app::Action::EditDestination))
        })
        .flatten();

    let beside_the_path = travelling.map(|at| all[at]);
    let shown: Vec<&crate::ui::Hint> = all
        .iter()
        .enumerate()
        .filter(|(at, _)| Some(*at) != travelling)
        .map(|(_, hint)| *hint)
        .collect();

    // Asked for with the path's room rather than after it, so the hints yield to
    // the pair instead of to the path alone and then finding the hint has nowhere
    // to go.
    let output_cost = output_cost + beside_the_path.map(cost_beside_the_path).unwrap_or(0);

    // Which hints survive is decided *before* any of them is placed, and by rank
    // rather than by position -- then they are drawn in display order, skipping the
    // ones that did not make it.
    //
    // Two questions, and they used to be one. The loop below dropped whatever it
    // reached once the budget ran out, so a hint's place in `keys.rs` decided
    // whether a reader could see it: adding `v view` pushed `e encode` off a
    // hundred-column bar, and reserving room for quit by hand (`quit_cost`, gone
    // now) was the one patch over that. Rank says it once, for every hint.
    let kept = surviving(&shown, width, for_hints, output_cost);

    // Where each hint ended up, recorded as it is placed. The bar decides what
    // wraps and what is dropped while it draws, so this is the only moment those
    // positions exist -- working them out again afterwards would be a second
    // implementation of the layout, disagreeing exactly on the narrow terminals
    // where the first one does something interesting.
    let mut spots: Vec<crate::ui::Spot> = Vec::new();

    for (at, entry) in shown.iter().enumerate() {
        if !kept[at] {
            continue;
        }

        let (hint, label, available) = (&entry.key, entry.label, entry.available);
        let cost = cost_of(entry);

        if used + cost > width && lines.len() + 1 < for_hints {
            lines.push(Line::from(std::mem::replace(
                &mut row,
                vec![Span::raw(" ")],
            )));
            used = 1;
        }

        // The mux key is first and otherwise looks like every other one. Colouring
        // it was tried and dropped: the accent is the progress bar's and the caret's,
        // so a third use of it made the bar read as having something happening on it,
        // and one coloured entry among fifteen grey ones looked like a fault rather
        // than an emphasis. Position is the emphasis.
        let (key_style, label_style) = if available {
            (view.theme.heading(), view.theme.normal())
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

        row.push(Span::styled(*hint, key_style));
        row.push(Span::styled(format!(" {label}  "), label_style));
        used += cost;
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

        if let Some(prompt) = editing {
            *last = destination_prompt(view, prompt, area.width);
        } else {
            // The hint's room comes off the top, so the path is fitted to what is
            // left rather than the two competing for the same columns.
            let travelling = beside_the_path.map(cost_beside_the_path).unwrap_or(0);
            let output = output_block(view, estimate, width.saturating_sub(used + travelling));
            let cost: usize = output.iter().map(|span| display_width(&span.content)).sum();

            if cost > 0 {
                let together = cost + travelling;
                last.spans
                    .push(Span::raw(" ".repeat(width.saturating_sub(used + together))));

                if let Some(hint) = beside_the_path {
                    // Where it ended up, recorded as it is placed -- the same rule
                    // the hints in the flow follow, and for the same reason:
                    // working the position out again elsewhere would be a second
                    // implementation of this layout.
                    spots.push(crate::ui::Spot {
                        area: Rect {
                            x: area.x + (width - together) as u16,
                            y: area.y + last_row as u16,
                            width: cost_beside_the_path(hint) as u16,
                            height: 1,
                        },
                        action: hint.action.expect("the destination hint names one action"),
                    });

                    let (key_style, label_style) = if hint.available {
                        (view.theme.heading(), view.theme.normal())
                    } else {
                        (view.theme.dim(), view.theme.dim())
                    };

                    last.spans.push(Span::styled(hint.key, key_style));
                    last.spans
                        .push(Span::styled(format!(" {}", hint.label), label_style));
                }

                last.spans.extend(output);
            }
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
fn progress_row(view: &View, width: u16) -> Line<'static> {
    let percent = view.progress.unwrap_or(0).min(100);
    let label = format!(" muxing {percent:>3}%  ");

    let left = view.mux_pace.and_then(|pace| pace.remaining());
    let estimate = written_estimate(left);

    // The bar gives up the room rather than the estimate being squeezed in
    // after it: a bar is a shape and reads at any width, where a time that has
    // been elided is a time you cannot use.
    let room =
        (width as usize).saturating_sub(label.chars().count() + 14 + estimate.chars().count());
    let filled = room * percent as usize / 100;

    Line::from(vec![
        Span::styled(label, view.theme.heading()),
        Span::styled(" ".repeat(filled), Style::default().bg(view.theme.accent)),
        Span::styled(
            " ".repeat(room.saturating_sub(filled)),
            view.theme.editable_background(),
        ),
        Span::styled(estimate, Style::default().fg(view.theme.accent)),
        Span::styled("  m stops", view.theme.dim()),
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
/// only that there is an output somewhere, which the destination key already
/// says, and it would be bought with a hint.
const LEAST_PATH: usize = 12;

/// What the output would take if nothing were in its way, which is what the
/// hints are asked to leave clear.
fn wanted_room(view: &View, estimate: Option<&str>) -> usize {
    let destination = &view.state.global.destination;
    if destination.is_empty() {
        return 0;
    }

    3 + display_width(destination) + estimate.map_or(0, display_width)
}

/// The destination, and how big it is going to be, fitted to the room left.
///
/// The two are read in one glance -- what is being written, and how big it will
/// be -- so they are laid out together, and they give way in the order they are
/// wanted in. The path is never dropped while there is room for a tail of it; the
/// estimate is dropped whole rather than shortened, since a cut number is not a
/// number.
///
/// Empty when there is no destination to point at, or when what is left of the
/// row could not hold the least of one.
fn output_block(view: &View, estimate: Option<String>, room: usize) -> Vec<Span<'static>> {
    let destination = &view.state.global.destination;
    if destination.is_empty() {
        return Vec::new();
    }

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
        Span::styled(
            elide_start(destination, for_path),
            Style::default().fg(view.theme.destination),
        ),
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

    let (mark, bytes) = match view.state.projection() {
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

/// The output path being typed, with the caret in it.
///
/// The row is its own while this is open -- it takes the width, and the estimate
/// goes with the path it is an estimate of: the number belongs to the destination
/// that is set, and half a typed path is not one.
fn destination_prompt(view: &View, prompt: &crate::app::Prompt, width: u16) -> Line<'static> {
    let room = (width as usize).saturating_sub(10);

    // The path's own colour, the caret included. Built here from four spans, of
    // which the caret was `Style::default()` reversed -- so the character under
    // it came out in the terminal's colours instead of the destination's, and
    // reverted as the caret moved on. `caret_spans` derives it from the text.
    let path = Style::default().fg(view.theme.destination);
    let mut spans = vec![Span::styled(
        format!(" {}  ", prompt.label()),
        view.theme.heading(),
    )];
    spans.extend(super::caret_spans(
        prompt.value(),
        prompt.caret(),
        room,
        path,
    ));

    Line::from(spans)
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

        serde_json::from_str(&format!(
            r#"{{"global":{{"destination":"{destination}","splitting":{splitting}}},
                 "files":[],"tracks":[{}]}}"#,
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
            label: "日本語音声",
            available: true,
            scope: Scope::Global,
            rank: crate::app::Rank::Working,
            action: None,
        };
        let plain = Hint {
            key: "x",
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
        let bar = bar(
            &bound_for("/media/out.mkv", true, &[(true, Some(2_000_000_000))]),
            100,
        );
        assert!(
            bar.ends_with("~1.86GB total"),
            "the parts are unaccounted for:\n{bar}"
        );
    }

    #[test]
    fn the_path_gives_up_room_to_the_estimate_rather_than_overwriting_it() {
        // Both are wanted and one has to shorten. The path is the one that can:
        // a name cut at the front is still recognisable, where "1.0" is not a
        // size. The reserved room is for the pair, so the hints shorten first
        // and neither of these is dropped.
        let bar = bar(
            &bound_for(
                "/media/archive/a-release-name-that-runs-well-past-the-fold.mkv",
                false,
                &[(true, Some(1_000_000_000))],
            ),
            70,
        );

        assert!(
            bar.ends_with("~954MB"),
            "the estimate was cut short:\n{bar}"
        );
        assert!(
            bar.contains('\u{2026}'),
            "nothing was elided, so this is no longer the case being tested:\n{bar}"
        );
        assert!(
            bar.contains(".mkv"),
            "the end of the name, which is what tells two outputs apart:\n{bar}"
        );
        // On the bar, not necessarily on its last row: which row a hint lands on
        // moves whenever the bar's layout does.
        let whole = whole_bar(
            &bound_for(
                "/media/archive/a-release-name-that-runs-well-past-the-fold.mkv",
                false,
                &[(true, Some(1_000_000_000))],
            ),
            70,
        );
        assert!(
            whole.contains("q quit"),
            "the one hint that has to survive did not:\n{whole}"
        );
    }

    #[test]
    fn a_release_name_still_reaches_the_bar_at_eighty_columns() {
        // What reserving the room for the whole block used to do instead: cost
        // more than the row had left, so the destination was dropped rather than
        // shortened -- at the widths where a release name and a hint bar are
        // both present, which is every one of them. Found by adding the estimate,
        // which made the same arithmetic fail at a width where it had not.
        for width in [70, 80, 100, 120] {
            let bar = bar(
                &bound_for(
                    "/media/archive/Show.S01E01.2160p.WEB-DL.DDP5.1.HDR.x265.mkv",
                    false,
                    &[(true, Some(4_000_000_000))],
                ),
                width,
            );

            assert!(
                bar.contains(".mkv"),
                "no destination at all at {width} columns:\n{bar}"
            );
            assert!(
                bar.ends_with("~3.73GB"),
                "no estimate at {width} columns:\n{bar}"
            );
        }
    }

    fn hint(key: &'static str, scope: Scope, available: bool) -> Hint {
        Hint {
            key,
            label: "does",
            available,
            scope,
            rank: crate::app::Rank::Working,
            action: None,
        }
    }

    #[test]
    fn a_message_is_padded_on_both_sides_of_its_band() {
        // `notice()` carries a background, so the spaces are coloured: one before
        // the words and none after read as the text having come loose from its own
        // band. Checked on the buffer rather than on the text, because what makes
        // this visible is where the background stops.
        let state = bound_for("/media/out.mkv", false, &[(true, Some(1))]);
        let said = "no changes";
        let (buffer, _) = crate::preview::said_with_spots(
            &state,
            &crate::layout::Layout::default(),
            60,
            14,
            Some(said.to_owned()),
        );

        // The row and column the words start at, found by matching them cell by
        // cell: a row of this frame is full of box-drawing glyphs, so a byte offset
        // into the joined text is not a column.
        let letters: Vec<char> = said.chars().collect();
        let at = (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .find(|(x, y)| {
                letters.iter().enumerate().all(|(offset, letter)| {
                    (x + offset as u16) < buffer.area.width
                        && buffer[(x + offset as u16, *y)].symbol() == letter.to_string()
                })
            });

        let (x, y) = at.unwrap_or_else(|| panic!("the message is not on the frame"));
        assert!(
            x > 0,
            "the message starts at the left edge, so there is no space before it"
        );

        let ground = buffer[(x, y)].style().bg;
        let before = &buffer[(x - 1, y)];
        let after = &buffer[(x + letters.len() as u16, y)];

        assert_eq!(
            (before.symbol(), before.style().bg),
            (" ", ground),
            "no space before the words, on the band"
        );
        assert_eq!(
            (after.symbol(), after.style().bg),
            (" ", ground),
            "no space after the words, on the band"
        );
    }

    #[test]
    fn the_destination_key_sits_beside_the_destination() {
        // The key that changes it travels with it, at the right of the last row,
        // rather than taking its turn ten columns away among the program's keys --
        // where it named something the bar was already showing and you had to hunt
        // for the connection.
        for width in [80, 100, 130] {
            let bar = bar(
                &bound_for(
                    "/media/archive/Show.S01E01.mkv",
                    false,
                    &[(true, Some(500_000_000))],
                ),
                width,
            );

            let at = bar
                .find("d output")
                .unwrap_or_else(|| panic!("no destination hint at {width} columns:\n{bar}"));
            let arrow = bar
                .find('→')
                .unwrap_or_else(|| panic!("no destination at {width} columns:\n{bar}"));

            assert!(
                at < arrow,
                "the hint is not before the path at {width} columns:\n{bar}"
            );
            assert_eq!(
                &bar[at..arrow],
                "d output ",
                "something came between the hint and the path at {width} columns:\n{bar}"
            );
        }
    }

    #[test]
    fn the_destination_key_goes_back_into_the_flow_when_there_is_no_path() {
        // Nothing to travel with. A key named nowhere is worse than a key named in
        // a surprising place, so it rejoins the program's keys.
        let bar = whole_bar(&bound_for("", false, &[(true, Some(500_000_000))]), 100);

        assert!(
            bar.contains("d output"),
            "the key lost its hint entirely:\n{bar}"
        );
        assert!(
            !bar.contains('→'),
            "this fixture is supposed to have no destination:\n{bar}"
        );
    }

    #[test]
    fn rank_decides_what_survives_rather_than_position() {
        use crate::app::{Action, Direction};

        // The defect this replaces: the bar dropped whatever it reached once the
        // room ran out, so a hint's place in `keys.rs` decided whether a reader
        // could see it. Adding `v view` pushed `e encode` off a hundred-column bar
        // -- not because view matters more than encode, but because `v` sits
        // earlier in the file.
        //
        // Built from actions with known ranks rather than from the keymap, so what
        // is asserted is the rule and not today's bindings.
        let ranked = |key: &'static str, action: Action| Hint {
            key,
            label: "does",
            available: true,
            scope: Scope::Global,
            rank: action.rank(),
            action: Some(action),
        };

        // Two ranks that are both droppable, and the lower one first. `Vital` is
        // no use here: it is protected separately, so a test that only compared it
        // with navigation would pass whether rank was consulted or not -- the first
        // version of this did, and sabotaging the rank out of the sort left it
        // green.
        let hints = [
            ranked("arrows", Action::MoveCursor(Direction::Up)),
            ranked("u", Action::Undo),
        ];
        let shown: Vec<&Hint> = hints.iter().collect();

        // Room for one of the two. Undo is `Standing` and comes second; the arrows
        // are `Spellable` and come first. Rank keeps undo; position would have kept
        // the arrows.
        assert_eq!(
            surviving(&shown, 20, 1, 0),
            vec![false, true],
            "position decided instead of rank"
        );

        // And with room for both, neither goes -- or the assertion above would also
        // hold for a bar that never keeps more than one hint.
        assert_eq!(
            surviving(&shown, 200, 1, 0),
            vec![true, true],
            "a wide bar dropped something"
        );

        // Within one rank, position does decide, and that is a statement rather
        // than an accident: equal rank means the bar has been told they matter
        // equally, so the earlier one survives and the contents do not shuffle when
        // an unrelated binding moves.
        let equals = [
            ranked("arrows", Action::MoveCursor(Direction::Up)),
            ranked("tab", Action::CyclePane(Direction::Down)),
        ];
        let equals: Vec<&Hint> = equals.iter().collect();

        assert_eq!(
            surviving(&equals, 20, 1, 0),
            vec![true, false],
            "the earlier of two equals did not survive"
        );
    }

    #[test]
    fn what_the_bar_gives_up_last_is_the_way_out_and_the_way_to_mux() {
        use crate::app::Action;

        // Both are `Rank::Vital` and neither is ever dropped: "I cannot get out"
        // and "I cannot write the file" are the two things the bar must not fail to
        // say. What yields instead is the destination, which shortens and then
        // goes -- being told where the file lands matters less than being able to
        // produce it or leave.
        let hints = [
            Hint {
                key: "m",
                label: "mux",
                available: true,
                scope: Scope::Global,
                rank: Action::Mux.rank(),
                action: Some(Action::Mux),
            },
            Hint {
                key: "q",
                label: "quit",
                available: true,
                scope: Scope::Global,
                rank: Action::Quit.rank(),
                action: Some(Action::Quit),
            },
        ];
        let shown: Vec<&Hint> = hints.iter().collect();

        // One row, and a destination asking for more than the whole of it.
        let kept = surviving(&shown, 44, 1, 60);

        assert_eq!(
            kept,
            vec![true, true],
            "the bar gave up the way out to make room for a path"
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
