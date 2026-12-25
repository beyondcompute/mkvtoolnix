//! UI and layout rendering snapshot tests.

use proptest::prelude::*;
use mkvtui::app::{Direction, Pane};
use mkvtui::layout::{HeaderStyle, Layout};
use mkvtui::model::State;
use mkvtui::preview::{Preview, row_for_track, sample_state};
use mkvtui::theme::{CursorState, Theme};
use mkvtui::ui::Focus;

/// The chosen answer is highlighted, and neither is when the box opens.
///
/// The footer follows: Enter is named only once an arrow has given it
/// something to do, so the row never offers a key that would do nothing.
#[test]
fn the_reached_answer_is_the_highlighted_one() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let root = tempfile::tempdir().expect("a temporary parent");
    std::fs::write(root.path().join("done.mtxcfg"), "{}").expect("an existing configuration");
    let state = sample_state();

    let mut app = mkvtui::app::App::starting_from(
        state.clone(),
        Some(format!("{}/", root.path().display())),
    );
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::Save);
    app.key_in_saving(KeyCode::End, KeyModifiers::NONE);
    let len = app.saving().expect("saving").name().chars().count();
    for _ in 0..len {
        app.key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
    }
    for character in "done.mtxcfg".chars() {
        app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
    }
    app.key_in_saving(KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        app.mode().saving().is_none(),
        "the box that raised the question is still open under it"
    );

    let mut preview = Preview::from_app(app);

    // Box chrome, buttons, no Enter inside the dialog, and no leftover message in the status bar.
    {
        let text = preview.render(100, 26).lines();
        assert!(text.iter().any(|line| line.contains("confirm")));
        assert!(text.iter().any(|line| line.contains("already exists")));
        let buttons = text
            .iter()
            .find(|line| line.contains("[ y  yes ]"))
            .unwrap_or_else(|| panic!("no yes button in:\n{}", text.join("\n")));
        assert!(buttons.contains("[ n  no ]"), "{buttons}");
        let top = text
            .iter()
            .position(|line| line.contains(" confirm "))
            .expect("the box");
        let inside: Vec<&String> = text[top..]
            .iter()
            .take_while(|line| !line.contains('\u{2514}'))
            .collect();
        assert!(
            !inside.iter().any(|line| line.contains("enter")),
            "the question offers enter:\n{}",
            text.join("\n")
        );
        let bar = text.last().expect("a bar");
        assert!(!bar.contains("already exists"), "{bar}");
    }

    // The background behind each answer, and what the footer offers.
    let look = |preview: &mut Preview| -> (bool, bool, bool) {
        let rendered = preview.render(90, 20);
        let text = rendered.lines();
        let buffer = &rendered.buffer;
        let banded = |needle: &str| {
            text.iter().enumerate().any(|(y, line)| {
                line.contains("yes") && {
                    let col = line.split(needle).next().unwrap().chars().count() as u16;
                    buffer[(col, y as u16)].bg != ratatui::style::Color::Reset
                }
            })
        };
        let (yes, no) = (banded("yes"), banded("no"));
        let offers_enter = text.iter().any(|line| line.contains("enter confirm"));

        (yes, no, offers_enter)
    };

    assert_eq!(
        look(&mut preview),
        (false, false, false),
        "the box opened with an answer already highlighted"
    );

    preview.app_mut().key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(look(&mut preview), (true, false, true));

    preview.app_mut().key_in_confirm(KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(look(&mut preview), (false, true, true));
}

/// A tags row whose values could not be read says why.
///
/// The count and the values come from different places: mkvmerge counts the
/// tags of every container it understands, while the core reads the values
/// back with a Matroska parser. So an MP4 reports a number and yields
/// nothing -- and the reason for that was discarded, which made a whole
/// category of container look like a fault in one file.
#[test]
fn a_tags_row_that_could_not_be_read_says_why() {
    let state: mkvtui::model::State = serde_json::from_value(serde_json::json!({
        "global": {},
        "files": [{"id": "f0", "fileName": "/x/film.mp4"}],
        "tracks": [{
            "id": "t0",
            "type": "global-tags",
            "file": "f0",
            "entries": 1,
            "metadataValues": [],
            "metadataUnread": "is not a Matroska file this can read",
        }],
    }))
    .expect("a state");

    // The row itself, not the captions above it: the pane describes what the
    // cursor is on, and a captions row belongs to no track.
    let layout = Layout::default();
    let at = mkvtui::app::rows_of(&state)
        .iter()
        .position(|row| matches!(row, mkvtui::app::Row::Tags(_)))
        .expect("a tags row");

    let text = Preview::new(state).layout(layout).row(at).render(120, 24).lines();
    let joined = text.join("\n");

    assert!(
        joined.contains("not a Matroska file"),
        "the row does not say why its values are missing:\n{joined}"
    );
    assert!(
        !joined.contains("tag values are unavailable"),
        "it fell back to the reasonless wording:\n{joined}"
    );
}

/// The chosen row is a band of one length, whatever name it lands on.
///
/// The highlight was as wide as the row's text, so moving the cursor down a
/// listing of mixed names changed its width on every step -- which reads as
/// the rows changing rather than the cursor moving.
#[test]
fn the_chosen_row_is_the_same_width_wherever_it_is() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let directory = tempfile::tempdir().expect("a temporary directory");
    for name in ["A.mkv", "a-considerably-longer-name.mkv"] {
        std::fs::write(directory.path().join(name), "x").expect("a file");
    }

    let state = sample_state();
    let mut app = mkvtui::app::App::new(state.clone());
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::Open);
    app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
    for character in format!("{}/", directory.path().display()).chars() {
        app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
    }

    let mut preview = Preview::from_app(app);

    // How many cells the highlighted row paints, wherever the cursor is.
    let band = |preview: &mut Preview| -> usize {
        let buffer = preview.render(62, 15).buffer;
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .filter(|x| buffer[(*x, y)].bg != ratatui::style::Color::Reset)
                    .count()
            })
            .max()
            .unwrap_or_default()
    };

    let mut widths = vec![band(&mut preview)];
    for _ in 0..2 {
        preview.app_mut().key_in_opening(KeyCode::Down, KeyModifiers::NONE);
        widths.push(band(&mut preview));
    }

    assert!(widths[0] > 0, "no row is highlighted at all");
    assert!(
        widths.iter().all(|width| *width == widths[0]),
        "the highlight changes width as the cursor moves: {widths:?}"
    );
}

/// A configuration is drawn apart from the media beside it.
///
/// Opening one replaces everything open rather than joining it, which is why
/// it asks first -- but it looked exactly like the files around it, so the
/// one row in the list whose Enter means something else said so only after
/// it had been pressed.
#[test]
fn a_configuration_is_not_drawn_like_the_media_beside_it() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let directory = tempfile::tempdir().expect("a temporary directory");
    let long_name = "Show.S01E01.2160p.WEB-DL.DDP5.1.Atmos.HDR.HEVC-GROUP.eng.forced.srt";
    for name in ["movie.mkv", "job.mtxcfg", "notes.nfo", long_name] {
        std::fs::write(directory.path().join(name), "x").expect("a file");
    }

    let theme = Theme::dark();
    let state = sample_state();
    let mut app = mkvtui::app::App::new(state.clone());
    app.knows_media(["mkv"].iter().map(|e| e.to_string()).collect());
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::Open);
    app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
    for character in format!("{}/", directory.path().display()).chars() {
        app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
    }

    let mut preview = Preview::from_app(app);
    let rendered = preview.render(80, 24);
    let text = rendered.lines();
    let buffer = rendered.buffer;

    let hue = |wanted: &str| {
        text.iter().enumerate().find_map(|(y, line)| {
            let before = line.split(wanted).next()?;
            line.contains(wanted)
                .then(|| buffer[(before.chars().count() as u16, y as u16)].fg)
        })
    };

    let media = hue("movie.mkv").expect("the media row");
    let configuration = hue("job.mtxcfg").expect("the configuration row");
    let unreadable = hue("notes.nfo").expect("the unreadable row");

    assert_eq!(
        Some(media),
        theme.normal().fg,
        "a file the core reads should be at full strength"
    );
    assert_eq!(
        Some(unreadable),
        theme.dim().fg,
        "a file it cannot read should be dimmed"
    );
    assert_ne!(unreadable, media, "unreadable and media read alike");
    assert_ne!(
        configuration, media,
        "a configuration is drawn like the media beside it"
    );

    // Narrow width keeps the meaningful extension via middle elision.
    let narrow = preview.render(52, 24).lines();
    let listed = narrow
        .iter()
        .find(|line| line.contains("Show.S01E01"))
        .expect("the release name");
    assert!(
        listed.contains('\u{2026}'),
        "nothing was elided:\n{listed}"
    );
    assert!(
        listed.contains("forced.srt"),
        "the end went, which is the end that says what it is:\n{listed}"
    );
}

/// Marked files say what order they will be added in.
#[test]
fn marks_in_the_open_box_number_themselves_and_renumber() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let directory = tempfile::tempdir().expect("a temporary directory");
    for name in ["A.mkv", "B.mkv", "C.mkv"] {
        std::fs::write(directory.path().join(name), "x").expect("a file");
    }

    let state = sample_state();
    let mut app = mkvtui::app::App::new(state.clone());
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::Open);
    app.key_in_opening(KeyCode::Char('u'), KeyModifiers::CONTROL);
    for character in format!("{}/", directory.path().display()).chars() {
        app.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
    }

    let mut preview = Preview::from_app(app);

    // The three cells before the name, whole: the pair steps left when there
    // is an order to show, so a fixed offset would describe one state only.
    let marks = |text: &[String]| -> Vec<(String, String)> {
        text.iter()
            .filter_map(|line| {
                let cells: Vec<char> = line.chars().collect();
                let name = ["A.mkv", "B.mkv", "C.mkv"]
                    .into_iter()
                    .find(|name| line.contains(name))?;
                let at = line.split(name).next()?.chars().count();

                Some((name.to_owned(), cells[at - 3..at].iter().collect()))
            })
            .collect()
    };

    // Step off `..` onto `A.mkv`: nothing marked, no ticks, and the footer offers `space mark` rather than a count.
    preview
        .app_mut()
        .key_in_opening(KeyCode::Down, KeyModifiers::NONE);
    let initial_text = preview.render(80, 24).lines();
    assert!(
        initial_text.iter().any(|line| line.contains("space mark")),
        "the key is not offered"
    );
    assert_eq!(
        marks(&initial_text),
        vec![
            ("A.mkv".to_owned(), "   ".to_owned()),
            ("B.mkv".to_owned(), "   ".to_owned()),
            ("C.mkv".to_owned(), "   ".to_owned()),
        ],
        "something is ticked already"
    );

    let space = |preview: &mut Preview| {
        preview
            .app_mut()
            .key_in_opening(KeyCode::Char(' '), KeyModifiers::NONE);
    };

    // One marked is a tick and nothing beside it: a set of one has no order.
    space(&mut preview);
    let one_marked = preview.render(80, 24).lines();
    assert_eq!(
        marks(&one_marked),
        vec![
            ("A.mkv".to_owned(), " \u{2713} ".to_owned()),
            ("B.mkv".to_owned(), "   ".to_owned()),
            ("C.mkv".to_owned(), "   ".to_owned()),
        ]
    );
    assert!(
        one_marked
            .iter()
            .any(|line| line.contains("1 media") && line.contains("esc clear")),
        "the count and what esc now means are not both said:\n{}",
        one_marked.join("\n")
    );

    // A second and third keep every tick where it is and put the position
    // to its left, in the blank the column already had.
    space(&mut preview);
    space(&mut preview);
    let three_marked = preview.render(80, 24).lines();
    assert_eq!(
        marks(&three_marked),
        vec![
            ("A.mkv".to_owned(), "\u{b9}\u{2713} ".to_owned()),
            ("B.mkv".to_owned(), "\u{b2}\u{2713} ".to_owned()),
            ("C.mkv".to_owned(), "\u{b3}\u{2713} ".to_owned()),
        ]
    );

    // Back onto `A`, which marking stepped away from, to unmark it.
    while preview
        .app()
        .mode()
        .opening()
        .and_then(mkvtui::app::Opening::chosen)
        .is_some_and(|entry| entry.name != "A.mkv")
    {
        preview
            .app_mut()
            .key_in_opening(KeyCode::Up, KeyModifiers::NONE);
    }

    // Unmarking the first renumbers what is left rather than leaving a gap.
    space(&mut preview);
    let unmarked = preview.render(80, 24).lines();
    assert_eq!(
        marks(&unmarked),
        vec![
            ("A.mkv".to_owned(), "   ".to_owned()),
            ("B.mkv".to_owned(), "\u{b9}\u{2713} ".to_owned()),
            ("C.mkv".to_owned(), "\u{b2}\u{2713} ".to_owned()),
        ]
    );
}


#[test]
fn the_pane_omits_read_only_rows_that_have_nothing_in_them() {
    // A track with nothing on the read-only side: no codec, no resolution,
    // no sample rate. Labelling each of those against a blank asks a
    // question rather than answering one.
    //
    // Built here rather than taken from the sample, which grew a codec
    // substitute for chapters and quietly stopped being an example of this.
    let state: State = serde_json::from_str(
        r#"{"global":{},"files":[],"tracks":[
             {"id":"t0","type":"chapters","codec":"","language":"","name":"","copy":true,"properties":{}}]}"#,
    )
    .expect("the fixture should parse");

    let text = Preview::new(state).render(100, 24).text();

    assert!(
        !text.contains("Codec  "),
        "a blank Codec row survived:\n{text}"
    );
    // The glyph rides the right edge of the label column, one space clear of
    // the value, so this row's value starts where every other row's does.
    assert!(
        text.contains("Type       § chapters"),
        "the type it does have should still show, with the table's glyph:\n{text}"
    );
    assert!(
        !text.contains("Resolution"),
        "a blank Resolution row survived:\n{text}"
    );
}

#[test]
fn a_list_that_runs_past_its_pane_says_so_on_the_edge_it_runs_past() {
    let state = sample_state();
    let layout = Layout::default();

    // A pane with room for six rows, and more tracks than that. Derived
    // from the state rather than written down, so growing the sample does
    // not silently turn this into a test of something else.
    let rows = 6usize;
    let total = mkvtui::app::rows_of(&state).len();
    assert!(
        total > rows,
        "the sample needs more tracks than the pane shows"
    );
    let last = total - rows;

    // The tracks pane's own borders, found per render: the files pane above
    // it has marks of its own, and searching the whole frame would test
    // whichever pane happened to overflow.
    let tracks_edges = |lines: &[String]| -> (usize, usize) {
        let top = lines
            .iter()
            .position(|line| line.contains("Tracks ("))
            .expect("a tracks pane");
        // Found by the bottom-right corner rather than the bottom-left: the
        // focused pane's left edge is a rail, so every one of its rows
        // begins with the same character its bottom border does.
        let bottom = lines[top..]
            .iter()
            .position(|line| line.contains('┘'))
            .expect("its bottom")
            + top;
        (top, bottom)
    };

    let tracks_bar = |drawn: &mkvtui::ui::Drawn| {
        drawn
            .bars
            .iter()
            .find(|bar| bar.pane == mkvtui::app::Pane::Tracks)
            .copied()
    };

    let top = Preview::new(state.clone()).layout(layout.clone()).render(100, 18);
    let top_lines = top.lines();
    let (tracks_top, tracks_bottom) = tracks_edges(&top_lines);
    let bar = tracks_bar(&top.drawn).expect("tracks scrollbar at top");
    assert!(!top_lines[tracks_top..=tracks_bottom].iter().any(|l| l.contains(['\u{2303}', '\u{2304}'])), "no passive overflow teeth:\n{}", top_lines.join("\n"));
    assert_eq!(top.buffer[(bar.area.x, bar.area.y)].symbol(), "\u{2551}");
    assert_ne!(top.buffer[(bar.area.x, bar.area.y + bar.area.height - 1)].symbol(), "\u{2551}");

    // Scrolled to the end: the thumb moves to the bottom of the right border.
    let end = Preview::new(state.clone())
        .layout(layout.clone())
        .scroll(total - 1, last)
        .render(100, 18);
    let end_lines = end.lines();
    let (end_top, end_bottom) = tracks_edges(&end_lines);
    let end_bar = tracks_bar(&end.drawn).expect("tracks scrollbar at end");
    assert!(!end_lines[end_top..=end_bottom].iter().any(|l| l.contains(['\u{2303}', '\u{2304}'])));
    assert_ne!(end.buffer[(end_bar.area.x, end_bar.area.y)].symbol(), "\u{2551}");
    assert_eq!(
        end.buffer[(end_bar.area.x, end_bar.area.y + end_bar.area.height - 1)].symbol(),
        "\u{2551}"
    );

    // And a pane with room for everything has neither thumb nor marks.
    let roomy = Preview::new(state)
        .layout(layout)
        .render(100, (total + 12) as u16);
    assert!(tracks_bar(&roomy.drawn).is_none(), "no scrollbar when everything fits");
    let roomy_lines = roomy.lines();
    let (roomy_top, roomy_bottom) = tracks_edges(&roomy_lines);
    assert!(
        !roomy_lines[roomy_top..=roomy_bottom]
            .iter()
            .any(|line| line.contains(['\u{2303}', '\u{2304}'])),
        "a list that fits should carry no marks:\n{}",
        roomy_lines[roomy_top..=roomy_bottom].join("\n")
    );
}

#[test]
fn a_section_heading_is_joined_to_the_frame() {
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    let tagged = state
        .tracks
        .iter()
        .position(|track| track.is_tags_row())
        .expect("the sample has one");
    let at = row_for_track(&state, tagged).expect("the track is on some row");
    let buffer = Preview::new(state.clone())
        .layout(layout.clone())
        .row(at)
        .render(100, 24)
        .buffer;

    let tees: Vec<(u16, u16)> = (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| buffer[(x, y)].symbol() == "├")
        .collect();

    assert_eq!(tees.len(), 1, "one heading, one tee");
    let (x, y) = tees[0];
    let editor = layout.split(buffer.area).editor.expect("the pane");
    assert_eq!(x, editor.x, "in the pane's left border");
    let row: String = (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol().to_owned())
        .collect();
    assert!(row.contains("Tags:"), "beside the heading itself: {row}");

    // Heading lights up with the properties pane focus and dims elsewhere.
    let heading_colour = |focus: Focus| -> Option<ratatui::style::Color> {
        let buffer = Preview::new(state.clone())
            .layout(layout.clone())
            .row(at)
            .focus(focus)
            .render(130, 30)
            .buffer;
        let pane_left = properties_pane_left(&buffer);
        (0..buffer.area.height)
            .flat_map(|y| (pane_left..buffer.area.width).map(move |x| (x, y)))
            .find(|&(x, y)| {
                buffer[(x, y)].symbol() == "T"
                    && (x + 4 < buffer.area.width)
                    && buffer[(x + 4, y)].symbol() == ":"
            })
            .map(|(x, y)| buffer[(x, y)].fg)
    };
    assert_eq!(
        heading_colour(Focus::Properties),
        theme.accent().fg,
        "awake in the focused pane"
    );
    assert_eq!(
        heading_colour(Focus::Tracks),
        theme.dim().fg,
        "and dim when the focus is elsewhere"
    );
}

#[test]
fn the_captions_row_shows_the_cursor_on_its_one_control() {
    // A stop that draws nothing when you reach it reads as a keypress that
    // did nothing, and then as one that moved two rows.
    //
    // On the tick rather than across the row: this line is captions plus one
    // control, and the control is the only thing the cursor can act on.
    // Banding the whole row said "all of this is selected" about a line that
    // is mostly labels. Text goldens cannot see either, so it is asserted
    // against the buffer.
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    let rows = mkvtui::app::rows_of(&state);
    let captions = rows
        .iter()
        .position(|row| *row == mkvtui::app::Row::TagsCaptions)
        .expect("a captions row");

    let buffer = Preview::new(state)
        .layout(layout)
        .row(captions)
        .cell(mkvtui::layout::Column::Copy)
        .render(130, 30)
        .buffer;

    let reversed: Vec<(u16, u16)> = (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            buffer[(x, y)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::REVERSED)
        })
        .collect();

    assert!(!reversed.is_empty(), "the cursor is somewhere");

    let rows_marked: std::collections::BTreeSet<u16> =
        reversed.iter().map(|(_, y)| *y).collect();
    assert_eq!(rows_marked.len(), 1, "on exactly one row");

    let y = *rows_marked.iter().next().expect("a row");
    let line: String = (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect();
    assert!(
        line.contains("for track"),
        "and it is the captions row: {line}"
    );

    // Three columns of it -- the tick and its padding -- not the whole row.
    assert_eq!(
        reversed.len(),
        3,
        "the cursor is on the tick, not across the line: {line}"
    );

    // Reversed as the table above does it, but with the cursor lane's fixed
    // pair. The terminal foreground is only safe on its own background; the
    // lane is ours, so both halves of the reversed pair have to be ours too.
    for (x, y) in reversed {
        assert_eq!(
            buffer[(x, y)].style().fg,
            theme.editable_cell(CursorState::Focused).fg,
            "the cursor reverses the checked lane pair"
        );
    }
}

#[test]
fn the_keep_all_control_is_stronger_than_the_captions_around_it() {
    // It is the one thing on that row you can press, and the captions' grey
    // is light enough to read as furniture. The editable lane's full-strength
    // text and bold weight make the control an action rather than another
    // word in the caption.
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();
    let buffer = Preview::new(state).layout(layout).render(130, 30).buffer;

    // Found by what it says rather than by arithmetic over pane offsets,
    // which is a second model of the layout and would rot.
    let text: Vec<String> = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect()
        })
        .collect();
    let y = text
        .iter()
        .position(|line| line.contains("for track"))
        .expect("the captions row") as u16;

    let tick = (0..buffer.area.width)
        .find(|&x| buffer[(x, y)].symbol() == "\u{2713}")
        .expect("its tick");
    assert_eq!(
        buffer[(tick, y)].style().fg,
        theme.editable_cell(CursorState::None).fg,
        "the tick uses the editable pair"
    );
    assert!(
        buffer[(tick, y)]
            .style()
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD),
        "the tick is stronger than the caption"
    );

    let word = (0..buffer.area.width)
        .find(|&x| buffer[(x, y)].symbol() == "f")
        .expect("the word \"for\"");
    assert_eq!(
        buffer[(word, y)].style().fg,
        theme.dim().fg,
        "the captions keep theirs"
    );
}

#[test]
fn a_chapters_row_is_not_told_about_tags() {
    // It carries an entry count, as a tags row does, and that was enough to
    // earn it a "Tags:" heading over a sentence about tags -- on a row that
    // has none and never could. The count it carries is chapters.
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    let chapters = state
        .tracks
        .iter()
        .position(|track| track.kind == "chapters")
        .expect("the sample has one");
    let lines = mkvtui::ui::editor::lines_for(
        &state,
        &[],
        &layout,
        &theme,
        state.tracks.get(chapters),
        1,
        28,
        false,
    );
    let text: Vec<String> = lines
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();

    assert!(
        text.iter()
            .any(|line| line.starts_with("Entries") && line.contains("12")),
        "it still says how many: {text:?}"
    );
    assert!(
        !text.iter().any(|line| line.contains("Tags:")),
        "but nothing about tags: {text:?}"
    );

    // A global-tags row is the case that sentence is for, and keeps it.
    let global = state
        .tracks
        .iter()
        .position(|track| track.kind == "global-tags")
        .expect("the sample has one");
    let lines = mkvtui::ui::editor::lines_for(
        &state,
        &[],
        &layout,
        &theme,
        state.tracks.get(global),
        1,
        28,
        false,
    );
    let text: Vec<String> = lines
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();

    assert!(
        text.iter().any(|line| line.contains("Tags:")),
        "global tags keep the heading: {text:?}"
    );

    let at = state
        .tracks
        .iter()
        .position(|track| track.kind == "tags")
        .or_else(|| state.tracks.iter().position(|track| track.is_tags_row()))
        .expect("the sample has a tags row");
    let tag_lines: Vec<String> = mkvtui::ui::editor::lines_for(
        &state,
        &[],
        &layout,
        &theme,
        state.tracks.get(at),
        1,
        30,
        false,
    )
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
    assert!(
        tag_lines.iter().any(|line| line.starts_with("Entries")),
        "labelled as what it is: {tag_lines:?}"
    );
    assert!(
        !tag_lines.iter().any(|line| line.starts_with("Codec")),
        "and not as a codec: {tag_lines:?}"
    );

    // Every tag on a track or tags row is listed in the properties pane.
    for track in &state.tracks {
        let expected = state.tags_of(track);
        if expected.is_empty() {
            continue;
        }
        let lines: Vec<String> = mkvtui::ui::editor::lines_for(
            &state,
            &[],
            &layout,
            &theme,
            Some(track),
            1,
            40,
            false,
        )
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
        for (name, _) in &expected {
            let head: String = name.chars().take(8).collect();
            assert!(
                lines.iter().any(|line| line.starts_with(&head)),
                "{name} is missing from the pane for {}: {lines:?}",
                track.id
            );
        }
    }
}

#[test]
fn a_row_in_the_hand_wears_a_band_of_its_own() {
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    // Drag marks appear only in the pane holding the drag.
    let panes_of = |rendered: &mkvtui::preview::Rendered| {
        let text = rendered.lines();
        let boundary = text
            .iter()
            .position(|line| line.contains("Tracks ("))
            .expect("a tracks pane");
        let marked: Vec<usize> = text
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains('↕'))
            .map(|(y, _)| y)
            .collect();
        marked.into_iter().partition::<Vec<_>, _>(|y| *y < boundary)
    };
    let (files, tracks) = panes_of(
        &Preview::new(state.clone())
            .layout(layout.clone())
            .focus(Focus::Files)
            .file_row(0)
            .dragging(Pane::Files, None)
            .render(100, 24),
    );
    assert!(!files.is_empty(), "the dragged file should be marked");
    assert!(
        tracks.is_empty(),
        "a file drag marked the track table at rows {tracks:?}"
    );
    let (files, tracks) = panes_of(
        &Preview::new(state.clone())
            .layout(layout.clone())
            .row(1)
            .dragging(Pane::Tracks, None)
            .render(100, 24),
    );
    assert!(!tracks.is_empty(), "the dragged track should be marked");
    assert!(
        files.is_empty(),
        "a track drag marked the files pane at rows {files:?}"
    );

    let ground = |buffer: &ratatui::buffer::Buffer, y: u16| {
        (1..40)
            .map(|x| buffer[(x, y)].style().bg)
            .collect::<Vec<_>>()
    };

    // The files pane, dragging its second row.
    let dragged = Preview::new(state.clone())
        .layout(layout.clone())
        .focus(Focus::Files)
        .file_row(1)
        .dragging(Pane::Files, None)
        .render(100, 12);
    let text = dragged.lines();
    let dragged = dragged.buffer;
    let row = text
        .iter()
        .position(|line| line.contains("part2.mkv"))
        .expect("the dragged row") as u16;

    let held = theme.held_row().bg;
    let cursor = theme.row(CursorState::Focused).bg;

    assert_ne!(
        held, cursor,
        "the two bands are the same colour, so one of them says nothing"
    );
    assert_ne!(
        held,
        Some(ratatui::style::Color::Reset),
        "the held band is the page"
    );

    let bands = ground(&dragged, row);
    assert!(
        bands.iter().all(|bg| *bg == held),
        "the row is not one band: {bands:?}"
    );

    // And the table's held row uses the same full-width held band.
    let dragged = Preview::new(state)
        .layout(layout)
        .row(4)
        .dragging(Pane::Tracks, None)
        .render(100, 20);
    let text = dragged.lines();
    let dragged = dragged.buffer;
    let row = text
        .iter()
        .position(|line| line.starts_with("\u{2502}\u{2195}"))
        .expect("the held row") as u16;

    let bands = ground(&dragged, row);
    assert!(
        bands.iter().all(|bg| *bg == held),
        "the table's held row is not one band: {bands:?}"
    );
}

#[test]
fn an_appended_file_keeps_its_mark_however_narrow_the_pane() {
    // The `+` is the whole of what tells a file joined onto the one above
    // from a file muxed beside it. It was part of the label being elided, and
    // a long name at a narrow width ate the mark and left two very different
    // things looking identical. A basename now keeps its meaningful front
    // and extension as well as keeping the separate mark.
    let state: State = serde_json::from_str(
        r#"{
          "global": {"destination":"/x/out.mkv"},
          "files": [
            {"id":"f0","fileName":"/m/Show.mkv","container":"Matroska","appended":false,"size":100,"properties":{}},
            {"id":"f1","fileName":"/m/Show.S01E01.2160p.WEB-DL.DDP5.1.Atmos.HDR.HEVC-GROUP.part2.mkv",
             "container":"Matroska","appended":true,"appendedTo":"f0","size":100,"properties":{}}
          ],
          "tracks": []
        }"#,
    )
    .expect("the fixture should deserialise");

    for width in [110u16, 100, 90, 80, 70, 60, 55] {
        let text = Preview::new(state.clone()).render(width, 12).lines();
        let row = text
            .iter()
            .find(|line| line.contains('+'))
            .unwrap_or_else(|| panic!("{width}: no row"));

        assert!(
            row.contains('+'),
            "at {width} the appended file lost its mark: {row}"
        );
        assert!(
            row.contains("Show") && row.contains(".mkv"),
            "at {width} it did not keep both ends of the basename: {row}"
        );
    }
}

#[test]
fn the_match_list_stands_above_the_cell_with_the_best_one_against_it() {
    // Above, and reading upwards: the answer nearest the question. Up walks
    // into the list from the cell and down comes back out of it, so the entry
    // the arrows reach first is the one they should reach first.
    let state = sample_state();
    let matches: Vec<mkvtui::model::Language> =
        ["fin Finnish", "fij Fijian", "fil Filipino", "fra French"]
            .iter()
            .map(|entry| {
                let (tag, name) = entry.split_once(' ').expect("a tag and a name");
                mkvtui::model::Language {
                    tag: tag.to_owned(),
                    name: name.to_owned(),
                    common: false,
                }
            })
            .collect();

    let layout = Layout::default();
    let cursor = row_for_track(&state, 4).expect("the track is on some row");
    let mut preview = Preview::new(state.clone())
        .layout(layout.clone())
        .row(cursor)
        .cell(mkvtui::layout::Column::Language);
    assert!(preview.app_mut().type_into_cell("fi".to_owned(), matches));
    let text = preview.render(110, 22).lines();

    let at = |needle: &str| {
        text.iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no {needle}"))
    };

    // The cell being typed into, and the list over it.
    let cell = at("fi\u{258f}");
    let (first, last) = (at("Finnish"), at("French"));

    assert!(
        first < cell,
        "the list is not above the cell: {first} against {cell}"
    );
    assert_eq!(
        first,
        cell - 1,
        "the best match is not the one against the cell"
    );
    assert!(
        last < first,
        "the list does not read upwards: French at {last}, Finnish at {first}"
    );

    // Contiguous, and in order away from the cell.
    assert_eq!(at("Fijian"), first - 1);
    assert_eq!(at("Filipino"), first - 2);
    assert_eq!(last, first - 3);

    // Stepping down to item 7 keeps the chosen match visible inside the window.
    let window_matches: Vec<mkvtui::model::Language> = (0..10)
        .map(|index| mkvtui::model::Language {
            tag: format!("q{index}"),
            name: format!("Choice {index}"),
            common: false,
        })
        .collect();
    let mut stepped_preview = Preview::new(state.clone())
        .layout(layout.clone())
        .row(cursor)
        .cell(mkvtui::layout::Column::Language);
    assert!(stepped_preview.app_mut().type_into_cell(String::new(), window_matches));
    for _ in 0..7 {
        stepped_preview.app_mut().step_match(true);
    }
    assert_eq!(
        stepped_preview
            .app()
            .typing()
            .and_then(|field| field.chosen())
            .map(|choice| choice.tag.as_str()),
        Some("q7")
    );
    let shown = stepped_preview.render(110, 30).lines();
    assert!(
        shown.iter().any(|line| line.contains("q7")),
        "hid the selected match"
    );
}

#[test]
fn the_pane_describes_the_row_the_cursor_is_on() {
    let state = sample_state();
    let layout = Layout::default();
    let rows = mkvtui::app::rows_of(&state);

    for (at, row) in rows.iter().enumerate() {
        let Some(index) = row.track() else { continue };
        let text = Preview::new(state.clone()).layout(layout.clone()).row(at).render(130, 30).lines();
        let track = state.track(index).expect("the row names a track");

        let described = text
            .iter()
            .find_map(|line| {
                line.split("Type ")
                    .nth(1)
                    .map(|rest| rest.trim().to_owned())
            })
            .expect("the pane names a type");

        assert!(
            described.contains(&track.kind),
            "row {at} is a {} but the pane describes {described:?}",
            track.kind
        );
    }

    // Named rows show Name before Codec; unnamed rows omit Name.
    let pane_text = |track_idx: usize| {
        let rendered = Preview::new(state.clone())
            .layout(layout.clone())
            .row(row_for_track(&state, track_idx).expect("track row"))
            .render(120, 30);
        let buffer = &rendered.buffer;
        let pane_left = properties_pane_left(buffer).saturating_sub(1);
        (0..buffer.area.height)
            .map(|y| {
                (pane_left..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    let named = state
        .tracks
        .iter()
        .position(|t| t.stream().is_some_and(|s| s.name() == "Surround"))
        .expect("a named track");
    let named_lines = pane_text(named);
    let name_pos = find_row(&named_lines, "Name");
    let codec_pos = find_row(&named_lines, "Codec");
    assert!(named_lines[name_pos].contains("Surround"));
    assert!(
        name_pos < codec_pos,
        "the name comes first:\n{}",
        named_lines.join("\n")
    );

    let unnamed = state
        .tracks
        .iter()
        .position(|t| t.stream().is_some_and(|s| s.name().is_empty()))
        .expect("an unnamed track");
    let unnamed_lines = pane_text(unnamed);
    assert!(
        !unnamed_lines.iter().any(|line| line.contains("Name")),
        "no name, no row:\n{}",
        unnamed_lines.join("\n")
    );
}

#[test]
fn an_edited_tags_table_draws_the_active_values_and_marks_its_count() {
    let state: State = serde_json::from_str(
        r#"{"files":[{"id":"f0","fileName":"/x/tagged.mkv"}],"tracks":[
             {"id":"a0","type":"audio","file":"f0","trackId":0,"codec":"FLAC","copy":true,
              "properties":{"tag_title":"Source title","tag_artist":"Source artist"}},
             {"id":"x0","type":"tags","file":"f0","trackId":0,"entries":2,"copy":true,
              "overridden":true,"replacement":"/x/edited.xml","metadataValues":[
                {"name":"TITLE","value":"Edited title"},{"name":"ARTIST","value":"Edited artist"}]}]}"#,
    )
    .expect("a state");
    let layout = Layout::default();
    let theme = Theme::dark();
    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(120, 20);
    let text = rendered.lines();
    let buffer = &rendered.buffer;

    assert!(
        text.iter().any(|line| line.contains("Edited title")),
        "the active edit is absent:\n{}",
        text.join("\n")
    );
    let (row, line) = text
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains('⌗') && line.contains("Edited title"))
        .expect("the edited tags row");
    let tracks = layout.split(buffer.area).tracks;
    let table_line = (tracks.x..tracks.x + tracks.width)
        .map(|x| buffer[(x, row as u16)].symbol())
        .collect::<String>();
    assert!(
        table_line.contains('✓'),
        "the active edit is visibly unchecked: {table_line}"
    );
    assert!(
        !table_line.contains("Source title"),
        "the tags table mixes source and edited values: {table_line}"
    );
    let count = column_of(line, "2").expect("the effective count") as u16;
    let style = buffer[(count, row as u16)].style();
    assert_eq!(style.fg, theme.accent().fg, "the count is not accented");
    assert!(
        style.add_modifier.contains(ratatui::style::Modifier::BOLD),
        "the count is not bold"
    );

    // And when the tags row itself drives the properties pane, that pane
    // resolves through the same active-values rule.
    let on_tags = Preview::new(state).layout(layout).row(2).render(120, 20).lines();
    assert!(on_tags.iter().any(|line| line.contains("Edited title")));
    assert!(
        !on_tags.iter().any(|line| line.contains("Source title")),
        "the tags row's details fell back to the source:\n{}",
        on_tags.join("\n")
    );
}

/// Which *column* a piece of text starts at.
///
/// Not `str::find`, which answers in bytes: a rendered row starts with │ and
/// may contain ▲, so byte offsets and columns diverge -- and a test that
/// indexes the buffer with a byte offset is looking at the wrong cell. It
/// passed for a while because the cell it was checking is seventeen columns
/// wide and being two out still landed inside it.
fn column_of(line: &str, needle: &str) -> Option<usize> {
    let haystack: Vec<char> = line.chars().collect();
    let needle: Vec<char> = needle.chars().collect();

    haystack
        .windows(needle.len())
        .position(|window| window == needle.as_slice())
}

#[test]
fn a_file_that_changed_underneath_us_is_marked_apart_from_an_incomplete_one() {
    let mut state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    // 1. Stale file carries '≠' (alert hue) rather than '▲', unlike unchanged files.
    state.files[0].stale = true;
    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(130, 30);
    let text = rendered.lines();
    let buffer = &rendered.buffer;
    let row = find_row(&text, "part1.mkv");
    let name_end = column_of(&text[row], "part1.mkv").expect("the name") + "part1.mkv".len();
    assert_eq!(text[row].chars().skip(name_end).take(2).collect::<String>(), " ≠");
    assert!(!text[row].contains('▲'));
    let mark_at = column_of(&text[row], "≠").expect("the mark") as u16;
    assert_eq!(
        buffer[(mark_at, row as u16)].style().fg,
        theme.alert_mark(CursorState::None).fg
    );
    let whole = find_row(&text, "commentary.eng.ac3");
    assert!(!text[whole].contains('≠'));

    // 2. Stale wins over incomplete ('short') when both hold.
    state.files[0].completeness = mkvtui::model::FileCompleteness::Short;
    state.files[0].declared_size = Some(4_000_000_000);
    let text = Preview::new(state.clone()).layout(layout.clone()).render(130, 30).lines();
    let row = find_row(&text, "part1.mkv");
    assert!(text[row].contains('≠') && !text[row].contains('▲'));

    // 3. Incomplete ('short') alone shows present/declared size on alert ground, aligned with complete files.
    state.files[0].stale = false;
    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(130, 30);
    let text = rendered.lines();
    let buffer = &rendered.buffer;
    let row = find_row(&text, "part1.mkv");
    assert!(text[row].contains("2.31 GB / 3.73 GB"));
    assert_eq!(text[row].matches("2.31 GB").count(), 1);
    let at = column_of(&text[row], "2.31 GB / 3.73 GB").expect("the cell") as u16;
    let cell = buffer[(at, row as u16)].style();
    assert_eq!(cell.bg, theme.alert_notice().bg);
    assert_eq!(cell.fg, theme.alert_notice().fg);
    let mark_at = column_of(&text[row], "▲").expect("the mark") as u16;
    assert_eq!(
        buffer[(mark_at, row as u16)].style().fg,
        theme.alert_mark(CursorState::None).fg
    );
    let name_end = column_of(&text[row], "part1.mkv").expect("the name") + "part1.mkv".len();
    assert_eq!(text[row].chars().skip(name_end).take(2).collect::<String>(), " ▲");
    let whole = find_row(&text, "commentary.eng.ac3");
    assert!(!text[whole].contains('▲'));
    let plain_at = column_of(&text[whole], "176 MB").expect("its size") as u16;
    assert_ne!(buffer[(plain_at, whole as u16)].style().bg, theme.alert_notice().bg);
    let ends_at = |line: &str| {
        line.trim_end()
            .trim_end_matches('│')
            .trim_end()
            .chars()
            .count()
    };
    assert_eq!(ends_at(&text[whole]), ends_at(&text[row]));

    // 4. Sparse file leads with allocated bytes over apparent size and is marked '▲'.
    state.files[0].completeness = mkvtui::model::FileCompleteness::Sparse;
    state.files[0].allocated_size = Some(100_000_000);
    let text = Preview::new(state).layout(layout).render(130, 30).lines();
    let row = find_row(&text, "part1.mkv");
    assert!(text[row].contains("95.4 MB / 2.31 GB"));
    assert!(text[row].contains('▲'));
}

#[test]
fn a_held_row_is_marked_at_both_ends() {
    let state = sample_state();
    let layout = Layout::default();
    let held = 2usize;

    let dragging = Preview::new(state.clone())
        .layout(layout.clone())
        .row(held)
        .dragging(Pane::Tracks, None)
        .render(100, 24)
        .lines();
    let marked: Vec<&String> = dragging.iter().filter(|line| line.contains('↕')).collect();
    assert_eq!(marked.len(), 1, "one row, not several:\n{}", dragging.join("\n"));

    let row = marked[0];
    assert_eq!(row.matches('↕').count(), 2, "one at each end: {row}");
    assert!(row.trim_start_matches(['│', ' ']).starts_with('↕'));
    assert!(dragging.iter().any(|line| line.contains('⋮')));

    let still = Preview::new(state.clone())
        .layout(layout.clone())
        .row(held)
        .render(100, 24)
        .lines();
    assert!(!still.iter().any(|line| line.contains('↕')));
    let held_file = Preview::new(state.clone())
        .layout(layout.clone())
        .focus(Focus::Files)
        .file_row(1)
        .dragging(Pane::Files, None)
        .render(100, 20)
        .lines();
    assert!(held_file[find_row(&held_file, "part2.mkv")].contains('↕'));
    let still_files = Preview::new(state.clone())
        .layout(layout.clone())
        .focus(Focus::Files)
        .render(100, 20)
        .lines();
    assert!(!still_files.iter().any(|line| line.contains('↕')));

    for (direction, mark) in [
        (Direction::Up, "↑"),
        (Direction::Down, "↓"),
    ] {
        let tracks = Preview::new(state.clone())
            .layout(layout.clone())
            .row(2)
            .dragging(Pane::Tracks, Some(direction))
            .render(100, 24)
            .lines()
            .join("\n");
        assert_eq!(tracks.matches(mark).count(), 2, "track edge feedback");

        let file_cursor = if direction == Direction::Up { 2 } else { 0 };
        let files = Preview::new(state.clone())
            .layout(layout.clone())
            .focus(Focus::Files)
            .file_row(file_cursor)
            .dragging(Pane::Files, Some(direction))
            .render(100, 24)
            .lines()
            .join("\n");
        assert_eq!(files.matches(mark).count(), 1, "file edge feedback");
    }

    let last_stream = mkvtui::app::rows_of(&state)
        .iter()
        .rposition(|row| matches!(row, mkvtui::app::Row::Stream(_)))
        .expect("a stream row");
    let tracks = Preview::new(state.clone())
        .layout(layout.clone())
        .row(last_stream)
        .dragging(Pane::Tracks, Some(Direction::Down))
        .render(100, 24)
        .lines()
        .join("\n");
    let files = Preview::new(state)
        .layout(layout)
        .focus(Focus::Files)
        .file_row(2)
        .dragging(Pane::Files, Some(Direction::Down))
        .render(100, 24)
        .lines()
        .join("\n");
    assert_eq!(tracks.matches('×').count(), 2, "blocked track drag");
    assert_eq!(files.matches('×').count(), 1, "blocked file drag");
}

/// Nothing the cursor lands on is faded by the row it lands in, and column
/// dividers (`┃`) on cursor rows keep their colour without reversing.
#[test]
fn no_state_survives_a_cursor_cell() {
    use ratatui::style::Modifier;

    let mut state = sample_state();
    let theme = Theme::dark();

    // Something dropped in each table, since the fade is what collides with
    // the cursor and a sample where everything is kept cannot show it.
    for track in state.tracks.iter_mut() {
        if track.is_tags_row() || track.kind == "audio" {
            track.copy = false;
        }
    }

    let layout = Layout::default();
    let rows = mkvtui::app::rows_of(&state);

    // Every cell the cursor can be on, on every row, with the table focused.
    let columns = [
        mkvtui::layout::Column::Copy,
        mkvtui::layout::Column::Name,
        mkvtui::layout::Column::Language,
        mkvtui::layout::Column::Default,
        mkvtui::layout::Column::Forced,
        mkvtui::layout::Column::Enabled,
    ];

    let mut marked = 0usize;
    let mut dividers_seen = 0usize;

    for (row, kind) in rows.iter().enumerate() {
        if !kind.is_selectable() {
            continue;
        }
        for column in columns {
            let buffer = Preview::new(state.clone())
                .layout(layout.clone())
                .row(row)
                .cell(column)
                .render(100, 24)
                .buffer;

            for y in 0..buffer.area.height {
                let row_has_cursor = (0..buffer.area.width)
                    .any(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED));
                if !row_has_cursor {
                    continue;
                }
                for x in 0..buffer.area.width {
                    let cell = &buffer[(x, y)];
                    if cell.symbol() == "┃" {
                        dividers_seen += 1;
                        assert_eq!(
                            cell.style().fg,
                            theme.divider().fg,
                            "the divider at ({x},{y}) on cursor row {row} ({column:?}) should keep its colour"
                        );
                        assert!(
                            !cell.modifier.contains(Modifier::REVERSED),
                            "the divider at ({x},{y}) on cursor row {row} ({column:?}) should not be reversed"
                        );
                    }
                    if !cell.modifier.contains(Modifier::REVERSED) {
                        continue;
                    }
                    marked += 1;

                    assert!(
                        !cell.modifier.contains(Modifier::DIM),
                        "the reversed cell at ({x}, {y}) is also faded, on row {row} \
                         with {column:?} under the cursor"
                    );
                }
            }
        }
    }

    assert!(
        marked > 0,
        "no cursor cell was drawn, so nothing was tested"
    );
    assert!(
        dividers_seen > 0,
        "no '┃' divider was drawn on any cursor row, so dividers were not tested"
    );

    // Focused text-entry cells (e.g. `Language`) keep their accent fill inside the cell
    // without spilling that background onto the trailing `┃` column divider.
    for theme in [Theme::dark(), Theme::light()] {
        let mut preview = Preview::new(state.clone())
            .layout(layout.clone())
            .theme(theme)
            .row(0)
            .cell(mkvtui::layout::Column::Language);
        let buffer = preview.render(100, 24).buffer;
        let expected_bg = theme
            .editable_cell(mkvtui::theme::CursorState::Focused)
            .bg
            .expect("editable bg");
        let accent_bg = theme.text_entry().bg.expect("accent bg");
        assert_ne!(expected_bg, accent_bg);
        let lang_y = (0..buffer.area.height)
            .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].bg == accent_bg))
            .expect("focused Language cell row");
        let dividers: Vec<_> = (0..buffer.area.width)
            .filter(|&x| buffer[(x, lang_y)].symbol() == "┃")
            .collect();
        assert!(!dividers.is_empty(), "expected dividers on Language row");
        for x in dividers {
            assert_eq!(
                buffer[(x, lang_y)].bg,
                expected_bg,
                "divider at ({x}, {lang_y}) inherited text_entry background"
            );
        }
    }
}

/// The bitrate ladder's rungs stand in the same columns whichever is marked.
///
/// The marker takes a cell either side of the rung it is on, replacing the
/// padding an unmarked rung carries rather than adding to it. Widening the
/// marked rung instead would shuffle its neighbours sideways on every
/// keypress -- the frame-breathing defect one scale down, and the easiest way
/// for a control built to answer "the keys feel wrong" to feel wrong itself.
///
/// Measured in cells. The chevrons are three bytes each, so byte offsets say
/// the columns move when they do not, which is what the first run of this
/// reported.
fn encoder(
    name: &str,
    description: &str,
    lossless: bool,
    common: bool,
) -> mkvtui::app::Encoder {
    mkvtui::app::Encoder::codec(name, description, common, lossless, None)
}

fn encoding_app_with(encoders: mkvtui::app::Encoders) -> mkvtui::app::App {
    let mut app = mkvtui::app::App::new(sample_state());
    app.learn_encoders(encoders);
    let rows = app.rows().len();
    let at = app
        .rows()
        .iter()
        .position(|row| {
            row.track()
                .and_then(|at| app.state.track(at))
                .is_some_and(|track| track.kind == "audio")
        })
        .expect("an audio track in the sample");
    app.tracks.move_to(at, rows, rows);
    app.act(mkvtui::app::Action::Encode);
    app.open_encode(mkvtui::app::Source {
        channels: Some(6),
        layout: Some("5.1".to_owned()),
        bitrate_bps: Some(448_000),
        ..mkvtui::app::Source::default()
    });
    app
}

fn default_encoders() -> mkvtui::app::Encoders {
    mkvtui::app::Encoders::Ready(vec![
        encoder("libopus", "libopus Opus (codec opus)", false, true),
        encoder("aac", "AAC (Advanced Audio Coding)", false, true),
        encoder("flac", "FLAC (Free Lossless Audio Codec)", true, true),
    ])
}

#[test]
fn the_bitrate_ladder_holds_its_columns() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let layout = Layout::default();
    let mut seen: std::collections::BTreeSet<Vec<usize>> = Default::default();

    let mut preview = Preview::from_app(encoding_app_with(default_encoders())).layout(layout.clone());
    // Enter Bitrate panel and walk across three vertical rungs without shifting columns.
    preview
        .app_mut()
        .key_in_encode(KeyCode::Right, KeyModifiers::NONE);
    for step in 0..3 {
        if step > 0 {
            preview
                .app_mut()
                .key_in_encode(KeyCode::Up, KeyModifiers::NONE);
        }

        let text = preview.render(100, 24).text();
        let columns: Vec<usize> = ["192", "288", "384"]
            .iter()
            .map(|rung| {
                let line = text
                    .lines()
                    .find(|line| line.contains(rung))
                    .unwrap_or_else(|| panic!("{rung} is on the bitrate panel:\n{text}"));
                let cells: Vec<char> = line.chars().collect();
                let want: Vec<char> = rung.chars().collect();
                (0..cells.len())
                    .find(|at| cells[*at..].starts_with(&want[..]))
                    .unwrap_or_else(|| panic!("{rung} column not found in: {line}"))
            })
            .collect();
        seen.insert(columns);
    }

    assert_eq!(
        seen.len(),
        1,
        "the bitrate numbers shifted horizontally under selection: {seen:?}"
    );

    let footer = Preview::from_app(encoding_app_with(default_encoders()))
        .layout(layout)
        .render(100, 24)
        .text()
        .lines()
        .find(|line| line.contains("arrows move"))
        .expect("a keys row")
        .to_owned();
    assert!(footer.contains("tab panel"), "panel hint missing: {footer}");
    assert!(
        !footer.contains("all codecs"),
        "the widening key is named with nothing behind it: {footer}"
    );
    assert!(footer.contains("esc cancel"), "no way out named: {footer}");
}

#[test]
fn the_re_encode_box_never_changes_size_under_the_cursor() {
    let long = mkvtui::app::Encoders::Ready(vec![
        encoder("libopus", "libopus Opus (codec opus)", false, true),
        encoder("aac_at", "aac (AudioToolbox) (codec aac)", false, true),
        encoder("libmp3lame", "libmp3lame MP3 (MPEG audio layer 3)", false, true),
        encoder(
            "libtwolame",
            "libtwolame MP2 (MPEG audio layer 2, as the TwoLAME encoder writes it)",
            false,
            true,
        ),
        encoder("flac", "FLAC (Free Lossless Audio Codec)", true, true),
    ]);
    let short = mkvtui::app::Encoders::Ready(vec![
        encoder("opus", "Opus", false, true),
        encoder("aac", "AAC", false, true),
        encoder("mp3", "MP3", false, true),
        encoder("flac", "FLAC", true, true),
    ]);

    for encoders in [long, short] {
        check_the_box_holds_still(encoders);
    }
}

fn box_frame(text: &str) -> (usize, usize, usize, usize) {
    let top = text
        .lines()
        .position(|line| line.contains("re-encode"))
        .expect("the box top border is on screen");
    let line = text.lines().nth(top).expect("top border line");
    let cells: Vec<char> = line.chars().collect();
    let title = line
        .find("re-encode")
        .map(|byte| line[..byte].chars().count())
        .expect("a title");
    let left = (0..title)
        .rev()
        .find(|at| cells[*at] == '┌')
        .expect("a left corner");
    let right = (left..cells.len())
        .find(|at| cells[*at] == '┐')
        .expect("a right corner");
    let bottom = text
        .lines()
        .enumerate()
        .skip(top + 1)
        .find(|(_, row)| row.chars().nth(left) == Some('└'))
        .map(|(idx, _)| idx)
        .expect("the box bottom border is on screen");
    (left, right - left + 1, top, bottom - top + 1)
}

fn check_the_box_holds_still(encoders: mkvtui::app::Encoders) {
    use crossterm::event::{KeyCode, KeyModifiers};

    let layout = Layout::default();

    for width in [100u16, 80u16] {
        let mut seen: std::collections::BTreeSet<(usize, usize, usize, usize)> = Default::default();
        for step in 0..5 {
            let mut app = encoding_app_with(encoders.clone());
            for _ in 0..step {
                app.step_encode(true);
            }

            let mut preview = Preview::from_app(app).layout(layout.clone());
            for panel_step in 0..3 {
                if panel_step > 0 {
                    preview
                        .app_mut()
                        .key_in_encode(KeyCode::Tab, KeyModifiers::NONE);
                }
                for vert in 0..2 {
                    if vert > 0 {
                        preview
                            .app_mut()
                            .key_in_encode(KeyCode::Down, KeyModifiers::NONE);
                    }
                    let text = preview.render(width, 24).text();
                    seen.insert(box_frame(&text));
                }
            }
        }
        assert_eq!(
            seen.len(),
            1,
            "the box moved or resized at width={width}: {seen:?}"
        );
    }
}

#[test]
fn re_encode_dialog_renders_downmix_and_lossy_warning_cleanly() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let track_dialog = |codec: &str, codec_id: &str| -> Preview {
        let state: mkvtui::model::State = serde_json::from_value(serde_json::json!({
            "files": [{ "id": "f0", "fileName": "/tmp/film.mkv", "container": "Matroska" }],
            "tracks": [{
                "id": "t0",
                "type": "audio",
                "file": "f0",
                "trackId": 1,
                "codec": codec,
                "copy": true,
                "properties": { "codec_id": codec_id, "audio_channels": 6 }
            }]
        }))
        .expect("state");
        let mut app = mkvtui::app::App::new(state);
        app.learn_encoders(default_encoders());
        app.open_encode(mkvtui::app::Source {
            channels: Some(6),
            layout: Some("5.1".to_owned()),
            bitrate_bps: Some(448_000),
            ..mkvtui::app::Source::default()
        });
        Preview::from_app(app).layout(Layout::default())
    };

    // Lossy 5.1 AAC opens directly on matching `aac` (`448k`), shows `re-encode AAC → ` in title
    // with single-space border padding, `from → to` summary with per-channel rates and a dedicated
    // alert row reserved below, and NO lossy->lossy warning.
    let mut lossy = track_dialog("AAC", "A_AAC/MPEG4/LC");
    let aac_text = lossy.render(100, 24).text();
    let keep_frame = box_frame(&aac_text);
    let title_line = aac_text
        .lines()
        .find(|line| line.contains("re-encode"))
        .expect("title line");
    assert!(
        title_line.contains("\u{250c} re-encode AAC \u{2192} \u{2500}"),
        "{title_line}"
    );
    assert!(!title_line.contains("  re-encode"), "{title_line}");
    assert!(!title_line.contains("\u{2192}  "), "{title_line}");
    assert!(!aac_text.contains("und \u{b7}"), "{aac_text}");
    assert!(aac_text.contains("codec"), "{aac_text}");
    assert!(aac_text.contains("bitrate (kb/s)"), "{aac_text}");
    assert!(aac_text.contains("channels"), "{aac_text}");
    assert!(aac_text.contains("capped at"), "{aac_text}");
    assert!(aac_text.contains("source 448k"), "{aac_text}");
    assert!(aac_text.contains("448  75k/ch"), "{aac_text}");
    assert!(!aac_text.contains('\u{2190}'), "{aac_text}");
    assert!(aac_text.contains("keep (6 ch)"), "{aac_text}");
    assert!(aac_text.contains("stereo"), "{aac_text}");
    assert!(aac_text.contains("mono"), "{aac_text}");
    assert!(aac_text.contains("tab panel"), "{aac_text}");
    assert!(
        aac_text.contains(
            "AAC \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  aac \u{b7} 448k (75k/ch) \u{b7} 6 ch"
        ),
        "{aac_text}"
    );
    assert!(!aac_text.contains('\u{25b2}'), "{aac_text}");

    // Stepping Down to lossless (flac) shows padded size-inflation warning on its own dedicated row
    // below the `from → to` summary line without moving/resizing the box.
    lossy.app_mut().step_encode(true);
    let flac_text = lossy.render(100, 24).text();
    assert_eq!(box_frame(&flac_text), keep_frame);
    assert!(flac_text.contains("lossless"), "{flac_text}");
    let flac_summary_line = flac_text
        .lines()
        .find(|line| {
            line.contains(
                "AAC \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  flac \u{b7} lossless \u{b7} 6 ch",
            )
        })
        .expect("flac summary line");
    assert!(!flac_summary_line.contains('\u{25b2}'), "{flac_summary_line}");
    assert!(
        flac_text.lines().any(|line| {
            line.contains(
                " \u{25b2} lossy \u{2192} lossless inflates size without recovering quality ",
            ) && !line.contains("flac \u{b7}")
        }),
        "{flac_text}"
    );

    // Stepping Up twice to `libopus` shows `384k (64k/ch)` without `\u{25b2}` warning.
    lossy.app_mut().step_encode(false);
    lossy.app_mut().step_encode(false);
    let opus_text = lossy.render(100, 24).text();
    assert_eq!(box_frame(&opus_text), keep_frame);
    assert!(
        opus_text.contains(
            "AAC \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  libopus \u{b7} 384k (64k/ch) \u{b7} 6 ch"
        ),
        "{opus_text}"
    );
    assert!(!opus_text.contains('\u{25b2}'), "{opus_text}");

    // Navigate into Channels (`Right` x2) and pick stereo (`Down`, 128k):
    // stereo downmix uses standard rungs up to 256k (no raw 448k / capped footnote) and holds frame.
    lossy
        .app_mut()
        .key_in_encode(KeyCode::Right, KeyModifiers::NONE);
    lossy
        .app_mut()
        .key_in_encode(KeyCode::Right, KeyModifiers::NONE);
    lossy
        .app_mut()
        .key_in_encode(KeyCode::Down, KeyModifiers::NONE);
    let stereo_text = lossy.render(100, 24).text();
    assert_eq!(box_frame(&stereo_text), keep_frame);
    assert!(!stereo_text.contains("448  224k/ch"), "{stereo_text}");
    assert!(!stereo_text.contains("capped at"), "{stereo_text}");
    assert!(!stereo_text.contains('\u{2190}'), "{stereo_text}");
    assert!(
        stereo_text.contains(
            "AAC \u{b7} 448k (75k/ch) \u{b7} 6 ch  \u{2192}  libopus \u{b7} 128k (64k/ch) \u{b7} 2 ch"
        ),
        "{stereo_text}"
    );
    assert!(!stereo_text.contains('\u{25b2}'), "{stereo_text}");

    // DTS-HD Master Audio (A_DTS) is lossless and shows NO warning even on flac (and omits per-ch on lossless source).
    let mut ma = track_dialog("DTS-HD Master Audio", "A_DTS");
    ma.app_mut().step_encode(true);
    ma.app_mut().step_encode(true);
    let ma_text = ma.render(100, 24).text();
    assert!(
        ma_text.contains(
            "DTS-HD Master Audio \u{b7} 448k \u{b7} 6 ch  \u{2192}  flac \u{b7} lossless \u{b7} 6 ch"
        ),
        "{ma_text}"
    );
    assert!(!ma_text.contains('\u{25b2}'), "{ma_text}");
}

/// A pane's side frame is one colour from top to bottom, whatever is cut
/// into it.
///
/// Three things write into a border after the pane has drawn: the scrollbar,
/// active drag-autoscroll edge marks, and the tee that joins a section heading to
/// the frame. Each used to work out the border's colour for itself, and each was a
/// copy of `border_style` that had to be kept in step by hand -- the copy in
/// `drag_edge_marks` was not, and put grey marks in a lit rule.
///
/// They now stamp the symbol and leave the styling alone, so this holds by
/// construction. It is asserted anyway, because the next thing drawn into a
/// border will be written by someone who has not read `stamp`, and a border
/// that goes two colours is the one outcome nobody notices in a golden.
///
/// The thumb is the exception, and the only one: it is meant to differ from
/// the line it sits in, which is what makes it findable.
#[test]
fn nothing_cut_into_a_frame_changes_its_colour() {
    let state = sample_state();
    let layout = Layout::default();

    // A cursor on a tags row, so the properties pane carries a heading and
    // its tee; scrolled by one, so what overflows carries marks and a thumb.
    let tagged = state
        .tracks
        .iter()
        .position(|track| track.is_tags_row())
        .expect("the sample has one");
    let row = row_for_track(&state, tagged).expect("the track is on some row");

    // Two heights, because the interesting cuts do not coexist at one. A
    // roomy terminal has the headings and no scrollbar -- `scrollbar` draws
    // nothing when everything fits -- and a short one has the thumb. Written
    // at 24 only, this test passed happily while the scrollbar painted its
    // track a colour of its own, having never drawn one.
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for height in [18, 24] {
        for focus in [Focus::Tracks, Focus::Files, Focus::Properties] {
            let buffer = Preview::new(state.clone())
                .layout(layout.clone())
                .scroll(row, 1)
                .focus(focus)
                .render(100, height)
                .buffer;
            let panes = layout.split(buffer.area);

            for (name, pane) in [
                ("files", panes.files),
                ("tracks", Some(panes.tracks)),
                ("properties", panes.editor),
            ] {
                let Some(pane) = pane else { continue };

                // The sides only. The top border carries the title and the
                // column captions, which are text in a frame rather than frame,
                // and are meant to read differently.
                let sides = [pane.x, pane.x + pane.width - 1];
                let rows = (pane.y + 1)..(pane.y + pane.height - 1);

                let mut styles: Vec<(u16, u16, String, ratatui::style::Style)> = Vec::new();
                for x in sides {
                    for y in rows.clone() {
                        let cell = &buffer[(x, y)];
                        seen.insert(cell.symbol().to_owned());

                        // The thumb, which is deliberately not the frame.
                        if cell.symbol() == "║" {
                            continue;
                        }
                        styles.push((x, y, cell.symbol().to_owned(), cell.style()));
                    }
                }

                let Some((_, _, _, first)) = styles.first().cloned() else {
                    continue;
                };
                for (x, y, symbol, style) in &styles {
                    assert_eq!(
                    *style, first,
                    "the {symbol:?} at ({x}, {y}) is a different colour from the rest of the {name} pane's frame, \
                     at {height} rows with {focus:?} focused"
                );
                }
            }
        }
    }

    // The cuts this is about were actually drawn. Without this the test is
    // an assertion that plain borders are plain, which nothing threatens.
    for cut in ["║", "├"] {
        assert!(
            seen.contains(cut),
            "no {cut} was drawn, so nothing was tested: {seen:?}"
        );
    }

    // Idle scrolled frames omit passive teeth; active drag-autoscroll marks wear
    // the exact style of the line they interrupt.
    let idle_scrolled = Preview::new(state.clone())
        .layout(layout.clone())
        .scroll(1, 1)
        .render(100, 18)
        .buffer;
    for y in 0..idle_scrolled.area.height {
        for x in 0..idle_scrolled.area.width {
            assert!(
                !matches!(idle_scrolled[(x, y)].symbol(), "⌃" | "⌄"),
                "unexpected passive overflow mark at ({x}, {y})"
            );
        }
    }

    let mut drag_seen = std::collections::BTreeSet::new();
    for (dir, target_sym) in [
        (mkvtui::app::Direction::Up, "↑"),
        (mkvtui::app::Direction::Down, "↓"),
    ] {
        let drag_buf = Preview::new(state.clone())
            .layout(layout.clone())
            .scroll(2, 1)
            .dragging(mkvtui::app::Pane::Tracks, Some(dir))
            .render(100, 18)
            .buffer;
        let tracks_area = layout.split(drag_buf.area).tracks;
        let edge_rows = [
            tracks_area.y + layout.tracks_header.height(),
            tracks_area.y + tracks_area.height - 1,
        ];
        for y in edge_rows {
            for x in 1..drag_buf.area.width {
                let mark = &drag_buf[(x, y)];
                if mark.symbol() != target_sym {
                    continue;
                }
                drag_seen.insert(mark.symbol().to_owned());
                let line = &drag_buf[(x - 1, y)];
                if line.symbol() == target_sym {
                    continue;
                }
                assert_eq!(
                    mark.style(),
                    line.style(),
                    "the {} at ({x}, {y}) does not wear the {:?} it interrupts",
                    mark.symbol(),
                    line.symbol()
                );
            }
        }
    }
    assert_eq!(
        drag_seen.len(),
        2,
        "drag frames should carry both edge marks: {drag_seen:?}"
    );
}

fn find_row(lines: &[String], needle: &str) -> usize {
    lines
        .iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in:\n{}", lines.join("\n")))
}

#[test]
fn the_captions_do_not_move_when_a_scan_starts() {
    let state = sample_state();
    let file = state.files.first().expect("a file").id.clone();
    let layout = Layout::default();

    for width in [120u16, 140, 160] {
        let still = Preview::new(state.clone()).layout(layout.clone()).render(width, 30).lines();
        let scanning = Preview::new(state.clone())
            .layout(layout.clone())
            .measuring(vec![file.clone()])
            .render(width, 30)
            .lines();

        let captions = |rows: &[String]| {
            rows.iter()
                .find(|line| line.contains("codec") && line.contains("lang"))
                .expect("the captions row")
                .clone()
        };

        let (before, during) = (captions(&still), captions(&scanning));

        // The spinner is somewhere on the row during a scan and nowhere before it.
        assert_ne!(
            before, during,
            "no spinner appeared at {width} columns, so this proves nothing"
        );

        // And every caption is where it was: the same row with the spinner blanked
        // back out is the row without it.
        let blanked: String = during
            .chars()
            .map(|glyph| if mkvtui::ui::spinner_frame(0).starts_with(glyph) || "\u{283f}\u{287f}\u{28bf}\u{28fb}\u{28fd}\u{28fe}\u{28f7}\u{28ef}\u{28df}\u{287f}".contains(glyph) { ' ' } else { glyph })
            .collect();

        assert_eq!(
            blanked.trim_end(),
            before.trim_end(),
            "the captions moved when a scan started, at {width} columns\n{before}\n{during}"
        );
    }
}

#[test]
fn the_cursor_band_reaches_the_edge_of_its_pane_on_every_kind_of_row() {
    // The band says "this is the row you are on", and one that stops short says it
    // about part of a row. A tags row's band was two cells shy of the border while
    // a track's reached it, because the tags line's fixed width was written down
    // as 12 -- right only while the table above spends six columns on its grip and
    // copy cells, and it spends four.
    //
    // Not catchable by a golden, and that is the point of putting it here:
    // `render_to_text` throws styling away, so a band is invisible to every
    // recorded frame. Two colour regressions reached commits the same way.
    let state = sample_state();
    let layout = Layout::default();
    let rows = mkvtui::app::rows_of(&state);

    let kinds = [
        (
            "a track",
            rows.iter()
                .position(|row| matches!(row, mkvtui::app::Row::Stream(_))),
        ),
        (
            "a tags row",
            rows.iter()
                .position(|row| matches!(row, mkvtui::app::Row::Tags(_))),
        ),
    ];

    // Tall enough that the tags section is on screen at every width: at
    // twenty-two rows the tags rows are below the fold on a narrow terminal, and
    // a band nobody can see is not the thing being claimed about.
    for width in [80u16, 100, 120] {
        let mut widths = Vec::new();

        for (what, at) in kinds {
            let at = at.unwrap_or_else(|| panic!("the sample should have {what}"));
            let buffer = Preview::new(state.clone())
                .layout(layout.clone())
                .row(at)
                .render(width, 34)
                .buffer;

            // The band is the one long unbroken run of coloured background.
            let band = (0..buffer.area.height)
                .filter_map(|y| {
                    let lit: Vec<u16> = (0..buffer.area.width)
                        .filter(|x| {
                            !matches!(
                                buffer[(*x, y)].style().bg,
                                Some(ratatui::style::Color::Reset) | None
                            )
                        })
                        .collect();

                    let unbroken = lit.len() >= 40
                        && ((lit[lit.len() - 1] - lit[0]) as usize + 1 == lit.len());
                    unbroken.then_some(lit.len())
                })
                .max()
                .unwrap_or_else(|| panic!("no cursor band on {what} at {width} columns"));

            widths.push((what, band));
        }

        let (_, track) = widths[0];
        let (what, tags) = widths[1];

        assert_eq!(
            tags, track,
            "{what}'s band is {tags} cells where a track's is {track}, at {width} columns"
        );
    }
}

#[test]
fn a_thumb_is_one_run_of_cells_and_never_touches_a_border() {
    // Written to answer a ghost: a stray thumb cell was seen sitting on the
    // bottom border of the tracks pane after scrolling, and the first
    // question is whether we drew it. We do not -- and this is what says so
    // whenever it is asked again, rather than the question being re-derived.
    //
    // Two laws, and each one is a real failure if broken. A thumb outside the
    // rows it measures is a mark on the frame; a thumb in two pieces is two
    // answers to "where am I in this list". The way to get either is a caller
    // passing a row count that is not the pane's own -- the bar's rectangle is
    // built from that number, so it is the one thing `ui::scrollbar` cannot
    // check for itself.
    let state = sample_state();
    let mut seen = 0;

    for header in [HeaderStyle::Rule, HeaderStyle::Underline] {
        let layout = Layout {
            tracks_header: header,
            ..Layout::default()
        };
        let total = mkvtui::app::rows_of(&state).len();

        for height in [10u16, 20] {
            for width in [60u16, 130] {
                for offset in 0..total {
                    let buffer = Preview::new(state.clone())
                        .layout(layout.clone())
                        .scroll(offset.min(total - 1), offset)
                        .render(width, height)
                        .buffer;
                    let panes = layout
                        .fitted(&state)
                        .split(ratatui::layout::Rect::new(0, 0, width, height));

                    for (name, area) in
                        [("tracks", Some(panes.tracks)), ("files", panes.files)]
                    {
                        let Some(area) = area else { continue };
                        if area.height < 3 || area.width < 2 {
                            continue;
                        }

                        let x = area.x + area.width - 1;
                        let thumb: Vec<u16> = (area.y..area.y + area.height)
                            .filter(|&y| buffer[(x, y)].symbol() == "\u{2551}")
                            .collect();

                        let (Some(&first), Some(&last)) = (thumb.first(), thumb.last())
                        else {
                            continue;
                        };
                        seen += 1;

                        let where_ = format!(
                            "{name} {width}x{height} {header:?} offset {offset}"
                        );
                        assert_eq!(
                            thumb.len() as u16,
                            last - first + 1,
                            "{where_}: the thumb is in pieces at {thumb:?}"
                        );
                        assert!(first > area.y, "{where_}: a thumb cell on the top border");
                        assert!(
                            last < area.y + area.height - 1,
                            "{where_}: a thumb cell on the bottom border"
                        );
                    }
                }
            }
        }
    }

    assert!(
        seen > 40,
        "only {seen} scrollbars were drawn -- this stopped covering anything"
    );
}

/// A state whose one file lives in `directory`, with the open field over it.
///
/// It touches the filesystem because the box does: what it lists is what is
/// there, which is also why it had no picture until it grew a bug.
fn opened_over(directory: &std::path::Path) -> (State, mkvtui::app::App) {
    opened_knowing(directory, std::collections::HashSet::new())
}

/// The same, with the core's answer about what it reads.
fn opened_knowing(
    directory: &std::path::Path,
    media: std::collections::HashSet<String>,
) -> (State, mkvtui::app::App) {
    for name in [
        "A.mkv",
        "B.mka",
        "C.srt",
        // A release name, for the elision: longer than any box, and the part
        // that says what it is lives at the end.
        "Show.S01E01.2160p.WEB-DL.DDP5.1.Atmos.HDR.HEVC-GROUP.eng.forced.srt",
    ] {
        std::fs::write(directory.join(name), []).expect("a fixture file");
    }

    let state: State = serde_json::from_str(&format!(
        r#"{{"global":{{}},"files":[{{"id":"f0","fileName":"{}/A.mkv"}}],"tracks":[]}}"#,
        directory.display()
    ))
    .expect("the fixture should parse");

    let mut application = mkvtui::app::App::starting_from(
        state.clone(),
        Some(format!("{}/", directory.display())),
    );
    application.knows_media(media);
    application.act(mkvtui::app::Action::Open);
    assert!(application.mode().opening().is_some(), "the field should be open");

    (state, application)
}

#[test]
fn the_open_box_stays_in_place_during_navigation_and_filtering() {
    use mkvtui::app::{Action, App};
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::layout::Rect;

    let layout = Layout::default();
    let area = Rect::new(0, 0, 80, 24);

    // Non-empty vs unmatched empty listing end on the same footer row above the bottom border.
    let list_dir = tempfile::tempdir().expect("a scratch directory");
    let (state, listing_app) = opened_over(list_dir.path());
    let empty_app = {
        let mut application = App::starting_from(state.clone(), Some("/".to_owned()));
        application.act(Action::Open);
        for character in "zzzz-not-here".chars() {
            application.key_in_opening(KeyCode::Char(character), KeyModifiers::NONE);
        }
        application
    };
    let footers = [("a list", listing_app), ("nothing to list", empty_app)].map(|(what, app)| {
        let mut preview = Preview::from_app(app).layout(layout.clone());
        let rendered = preview.render(area.width, area.height);
        let text = rendered.lines();
        let footer = find_row(&text, "esc cancel");
        let below = &text[footer + 1];
        assert!(
            below.contains('\u{2570}') || below.contains('\u{2518}'),
            "{what}: something sits between the keys and the frame:\n{below}"
        );
        let field = preview.app().opening().expect("still open");
        if field.matches().is_empty() {
            let message = find_row(&text, "nothing here by that name");
            assert_eq!(
                mkvtui::ui::open::hit(area, field, &state, 40, message as u16),
                Some(None)
            );
        }
        footer
    });
    assert_eq!(footers[0], footers[1]);

    // Navigation & filtering keep title, path, parent, and footer positions fixed.
    let root = tempfile::tempdir().expect("a temporary directory");
    let busy = root.path().join("busy");
    std::fs::create_dir(&busy).expect("a busy directory");
    std::fs::create_dir(root.path().join("empty")).expect("an empty directory");
    for index in 0..30 {
        std::fs::write(busy.join(format!("take-{index:02}.mkv")), []).expect("a fixture file");
    }
    let state = sample_state();
    let mut app = App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
    app.act(Action::Open);

    let directory_name = format!("{}/", root.path().file_name().unwrap().to_string_lossy());
    let mut preview = Preview::from_app(app).layout(layout);
    let positions = |preview: &mut Preview| {
        let text = preview.render(area.width, area.height).lines();
        [
            find_row(&text, " open "),
            find_row(&text, &directory_name),
            find_row(&text, "../"),
            find_row(&text, "esc cancel"),
        ]
    };
    let initial = positions(&mut preview);

    for (directory, matches) in [
        ("busy", 31),
        ("..", 3),
        ("empty", 1),
        ("..", 3),
        ("busy", 31),
    ] {
        let index = preview
            .app()
            .opening()
            .expect("the open box")
            .matches()
            .iter()
            .position(|entry| entry.directory && entry.name == directory)
            .expect("a directory to enter");
        assert!(preview.app_mut().point_in_opening(index));
        assert!(preview
            .app_mut()
            .key_in_opening(KeyCode::Enter, KeyModifiers::NONE)
            .is_none());
        assert_eq!(
            preview.app().opening().expect("the open box").matches().len(),
            matches
        );
        assert_eq!(positions(&mut preview), initial, "after entering {directory}");
    }

    preview
        .app_mut()
        .key_in_opening(KeyCode::Char('z'), KeyModifiers::NONE);
    let filtered = preview.app().opening().expect("the filtered list");
    assert_eq!(filtered.matches().len(), 1, "only the parent entry");
    assert_eq!(
        mkvtui::ui::open::hit(area, filtered, &state, 40, initial[2] as u16 + 1),
        Some(None),
        "a click below the entries lands inside the box"
    );
    assert_eq!(positions(&mut preview), initial);
    preview
        .app_mut()
        .key_in_opening(KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(
        preview.app().opening().expect("the restored list").matches().len(),
        31
    );
    assert_eq!(positions(&mut preview), initial);
}

#[test]
fn saving_buttons_stay_in_place_as_directory_errors_appear_and_clear() {
    use mkvtui::app::{Action, App};
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::layout::Rect;

    let layout = Layout::default();
    for (action, title, button) in [
        (Action::Save, "save configuration", "[ Save ]"),
        (
            Action::EditDestination,
            " destination ",
            "[ Use destination ]",
        ),
    ] {
        let root = tempfile::tempdir().expect("a temporary directory");
        let empty = root.path().join("empty");
        std::fs::create_dir(&empty).expect("an empty directory");
        for name in ["a.mtxcfg", "b.mtxcfg", "a.mkv", "b.mkv"] {
            std::fs::write(root.path().join(name), []).expect("a fixture file");
        }
        let mut state = sample_state();
        state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();
        let mut app =
            App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
        app.act(action);

        let mut preview = Preview::from_app(app).layout(layout.clone());
        let positions = |preview: &mut Preview| {
            let area = Rect::new(0, 0, 80, 24);
            let text = preview.render(area.width, area.height).lines();
            let field = preview.app().saving().expect("a save box");
            if action == Action::Save {
                assert!(text.iter().any(|line| line.contains("../")), "missing parent dir");
                let footer = find_row(&text, "enter save");
                assert!(text[footer].contains("tab move"), "{}", text[footer]);
                assert!(text[footer].contains("ctrl+n new dir"), "{}", text[footer]);
            }
            let button_y = find_row(&text, button);
            let button_x = column_of(&text[button_y], button).expect("the button column");
            assert_eq!(
                mkvtui::ui::save::hit(area, field, button_x as u16, button_y as u16),
                Some(Some(field.save_at()))
            );
            assert_eq!(
                text[button_y - 1].contains("directory does not exist"),
                field.directory_error().is_some()
            );
            [find_row(&text, title), button_y, find_row(&text, "esc cancel")]
        };
        let initial = positions(&mut preview);

        assert!(preview.app_mut().point_in_saving(1));
        assert!(preview
            .app_mut()
            .key_in_saving(KeyCode::Enter, KeyModifiers::NONE)
            .is_none());
        assert_eq!(positions(&mut preview), initial);

        std::fs::remove_dir(&empty).expect("remove the directory being listed");
        preview
            .app_mut()
            .key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(
            preview
                .app()
                .saving()
                .expect("the missing directory")
                .directory_error(),
            Some("directory does not exist")
        );
        assert_eq!(positions(&mut preview), initial);

        std::fs::create_dir(&empty).expect("restore the directory");
        preview
            .app_mut()
            .key_in_saving(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(
            preview
                .app()
                .saving()
                .expect("the restored directory")
                .directory_error(),
            None
        );
        assert_eq!(positions(&mut preview), initial);
    }
}

/// Labelled values share one column, taken from the widest label.
///
/// Indenting each value by its own label put the new-directory sub-box's
/// pair -- `in` and `directory name` -- eleven cells apart, so the directory
/// you were creating in and the name you were typing did not line up.
#[test]
fn the_new_directory_box_lines_its_two_values_up() {
    use crossterm::event::{KeyCode, KeyModifiers};

    // A directory that exists: creating one inside a directory that does not
    // is refused, and the sub-box this is about would never open.
    let root = tempfile::tempdir().expect("a temporary parent");
    let mut state = sample_state();
    state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();

    let mut app = mkvtui::app::App::new(state.clone());
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::EditDestination);
    app.key_in_saving(KeyCode::Char('n'), KeyModifiers::CONTROL);
    for character in "finished".chars() {
        app.key_in_saving(KeyCode::Char(character), KeyModifiers::NONE);
    }

    let text = Preview::from_app(app).render(100, 30).lines();

    // Counted in characters throughout: the frame behind the box is full of
    // multi-byte glyphs, so a byte offset into one of these lines is not the
    // column the eye sees.
    let column = |label: &str| {
        let anchor = format!("│ {label}");
        let line = text
            .iter()
            .find(|line| line.contains(&anchor))
            .unwrap_or_else(|| panic!("no {label} row:\n{}", text.join("\n")));
        let cells: Vec<char> = line.chars().collect();
        let after = line
            .char_indices()
            .position(|(at, _)| line[at..].starts_with(&anchor))
            .expect("the label")
            + anchor.chars().count();
        (after..cells.len())
            .find(|at| !cells[*at].is_whitespace())
            .expect("a value after the label")
    };

    assert_eq!(
        column("in"),
        column("directory name"),
        "the two values start in different columns:\n{}",
        text.join("\n")
    );
    assert!(
        !text.iter().any(|line| line.contains("space mark")),
        "saving offered open's multi-file control:\n{}",
        text.join("\n")
    );
}

#[test]
fn a_row_says_which_file_it_came_from_beside_its_type() {
    let state = sample_state();
    let layout = Layout::default();
    let text = Preview::new(state).layout(layout).render(130, 30).lines();

    let after_the_glyph = |needle: &str, glyph: char| -> Option<char> {
        let line = text.iter().find(|line| line.contains(needle))?;
        let at = line.chars().position(|character| character == glyph)?;
        line.chars().nth(at + 1)
    };

    assert_eq!(
        after_the_glyph("\u{21b3}video", '\u{25a3}'),
        Some('\u{b2}'),
        "the appended part is the second file"
    );
    assert_eq!(
        after_the_glyph("Director", '\u{266a}'),
        Some('\u{b3}'),
        "the commentary is the third"
    );

    let first = text
        .iter()
        .find(|line| line.contains("1920x1080") && !line.contains('\u{21b3}'))
        .expect("the first file's video row");
    let at = first
        .chars()
        .position(|character| character == '\u{25a3}')
        .expect("its glyph");
    assert_eq!(
        first.chars().nth(at + 1),
        Some(' '),
        "the first file was marked: {first}"
    );

    // Tags rows carry the same file-index superscript beside their glyph.
    let tags: Vec<&String> = text.iter().filter(|line| line.contains("global")).collect();
    assert_eq!(tags.len(), 2, "expected two global-tags rows: {tags:#?}");
    let after_tags_glyph = |line: &str| -> Option<char> {
        let at = line.chars().position(|character| character == '\u{2317}')?;
        line.chars().nth(at + 1)
    };
    assert_eq!(after_tags_glyph(tags[0]), Some(' '));
    assert_eq!(after_tags_glyph(tags[1]), Some('\u{b3}'));
}

#[test]
fn a_dragged_thumb_ends_up_under_the_pointer() {
    let state = sample_state();
    let layout = Layout::default();

    // Short, so the list really does scroll.
    let mut preview = Preview::new(state.clone()).layout(layout.clone());
    let rendered_before = preview.render(100, 14);
    let (before, drawn) = (&rendered_before.buffer, &rendered_before.drawn);
    let bar = drawn
        .bars
        .iter()
        .find(|bar| bar.pane == mkvtui::app::Pane::Tracks)
        .expect("a tracks scrollbar");

    let thumb = bar.thumb();
    let cell = |buffer: &ratatui::buffer::Buffer, row: usize| {
        buffer[(bar.area.x, bar.area.y + row as u16)]
            .symbol()
            .to_owned()
    };

    assert_eq!(
        cell(before, thumb.start),
        "\u{2551}",
        "the thumb is not where the bar says"
    );
    assert_eq!(
        cell(before, thumb.end),
        "\u{2502}",
        "the thumb runs past what the bar says"
    );

    let bottom = bar.area.y + bar.area.height - 1;
    let offset = bar.offset_at(bottom, 0);
    preview.app_mut().act(mkvtui::app::Action::ScrollTo(
        mkvtui::app::Pane::Tracks,
        offset,
    ));

    let rendered_after = preview.render(100, 14);
    let (after, again) = (&rendered_after.buffer, &rendered_after.drawn);
    let moved = again
        .bars
        .iter()
        .find(|bar| bar.pane == mkvtui::app::Pane::Tracks)
        .expect("a tracks scrollbar");

    assert_eq!(
        moved.thumb().end,
        moved.rows,
        "dragged to the bottom, the thumb stopped at {:?} of {}",
        moved.thumb(),
        moved.rows
    );
    assert_eq!(
        after[(moved.area.x, bottom)].symbol(),
        "\u{2551}",
        "the last cell of the track is not the thumb"
    );
}

#[test]
fn a_hint_can_be_pressed_where_it_is_drawn() {
    for (width, height) in [(130u16, 24u16), (100, 20), (80, 18)] {
        let rendered = Preview::new(sample_state()).render(width, height);
        let (text, drawn) = (rendered.lines(), rendered.drawn);
        assert!(!drawn.hints.is_empty(), "{width}: no hints");

        for spot in &drawn.hints {
            let line = &text[spot.area.y as usize];
            let under: String = line
                .chars()
                .skip(spot.area.x as usize)
                .take(spot.area.width as usize)
                .collect();
            assert!(!under.trim().is_empty(), "{width}: spot on blank: {line:?}");
            assert!(!under.contains('\u{2500}'), "{width}: spot on frame: {line:?}");
            assert!(!under.starts_with(' ') && !under.ends_with(' '), "{width}: slack: {under:?}");
        }

        let mut actions: Vec<String> = drawn
            .hints
            .iter()
            .map(|spot| format!("{:?}", spot.action))
            .collect();
        actions.sort();
        let count = actions.len();
        actions.dedup();
        assert_eq!(actions.len(), count, "{width}: duplicate key spot");
    }

    // Message row shifts hint spots down cleanly without overlap.
    let rendered = Preview::new(sample_state())
        .notice("something happened")
        .render(100, 20);
    let (text, drawn) = (rendered.lines(), rendered.drawn);
    assert!(text.iter().any(|line| line.contains("something happened")));
    assert!(!drawn.hints.is_empty());
    for spot in &drawn.hints {
        let line = &text[spot.area.y as usize];
        let under: String = line
            .chars()
            .skip(spot.area.x as usize)
            .take(spot.area.width as usize)
            .collect();
        assert!(!under.contains("something"));
        assert!(!under.trim().is_empty());
    }

    // Narrow bar omits overflowing hints and keeps every emitted spot inside the frame.
    let wide = Preview::new(sample_state()).render(130, 24).drawn;
    let narrow = Preview::new(sample_state()).render(60, 20).drawn;
    assert!(narrow.hints.len() < wide.hints.len());
    for spot in &narrow.hints {
        assert!(spot.area.y < 20 && spot.area.x + spot.area.width <= 60);
    }

    // `o open` lives in the status bar, never in the files pane border.
    let text = Preview::new(sample_state()).render(100, 20).lines();
    let bar = text[text.len() - 2..].join(" ");
    assert!(bar.contains("o open"), "the open key is not in the bar:\n{bar}");
    let files_border = text
        .iter()
        .position(|line| line.starts_with('\u{2514}'))
        .expect("the files pane's bottom border");
    assert!(!text[files_border].contains("o open"));
}

#[test]
fn a_click_in_the_open_box_lands_on_the_name_it_is_over() {
    let layout = Layout::default();
    let directory = tempfile::tempdir().expect("a scratch directory");
    let (state, app) = opened_over(directory.path());
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let mut preview = Preview::from_app(app).layout(layout.clone());
    let text = preview.render(area.width, area.height).lines();
    let field = preview.app().opening().expect("the open box");

    for wanted in ["../", "A.mkv", "B.mka", "C.srt"] {
        let y = text
            .iter()
            .rposition(|line| line.contains(wanted))
            .unwrap_or_else(|| panic!("no row for {wanted}"));
        let x = column_of(&text[y], wanted).expect("the name's column") as u16;
        let entry = mkvtui::ui::open::hit(area, field, &state, x, y as u16)
            .expect("inside box")
            .expect("entry row");
        assert_eq!(field.matches()[entry].shown(), wanted);
    }

    let names: Vec<u16> = (0..area.height)
        .filter(|y| {
            let line = &text[*y as usize];
            ["../", "A.mkv", "B.mka", "C.srt", "GROUP.eng.forced.srt"]
                .iter()
                .any(|name| line.contains(name))
        })
        .filter(|y| *y > 2)
        .collect();
    let entries: Vec<u16> = (0..area.height)
        .filter(|y| matches!(mkvtui::ui::open::hit(area, field, &state, 40, *y), Some(Some(_))))
        .collect();
    assert_eq!(entries, names);
    assert_eq!(mkvtui::ui::open::hit(area, field, &state, 0, 0), None);

    // Scrolled long list hits track relative to the visible window at varying terminal heights.
    let scrolled_dir = tempfile::tempdir().expect("a temporary directory");
    for index in 0..30 {
        std::fs::write(scrolled_dir.path().join(format!("take-{index:02}.mkv")), [])
            .expect("a fixture file");
    }
    let mut application = mkvtui::app::App::starting_from(
        state.clone(),
        Some(format!("{}/", scrolled_dir.path().display())),
    );
    application.act(mkvtui::app::Action::Open);
    for _ in 0..30 {
        application.step_opening(true);
    }
    let field = application.opening().expect("still open").clone();
    assert_eq!(field.chosen().map(|entry| entry.name.as_str()), Some("take-29.mkv"));
    let chosen = field.matches()[field.at()].shown();
    let mut preview = Preview::from_app(application).layout(layout);
    for (height, visible) in [(30, 18), (24, 15), (8, 4)] {
        let area = ratatui::layout::Rect::new(0, 0, 80, height);
        let text = preview.render(area.width, area.height).lines();
        assert_eq!(text.iter().filter(|line| line.contains("take-")).count(), visible);
        let y = text.iter().rposition(|line| line.contains(&chosen)).expect("the chosen row") as u16;
        assert_eq!(mkvtui::ui::open::hit(area, &field, &state, 40, y), Some(Some(field.at())));
        assert_eq!(mkvtui::ui::open::hit(area, &field, &state, 40, y - 1), Some(Some(field.at() - 1)));
        assert!(text[y as usize + 1].contains("esc cancel"));
    }
}

#[test]
fn the_tick_that_sticks_to_the_top_is_where_a_click_finds_it() {
    let state = sample_state();
    let layout = Layout::default();

    let rows = mkvtui::app::rows_of(&state);
    let captions = rows
        .iter()
        .position(|row| *row == mkvtui::app::Row::TagsCaptions)
        .expect("a captions row");

    // Scrolled one past them, which is the least that sticks them.
    let offset = captions + 1;
    assert!(
        mkvtui::app::tags_captions_stuck(&rows, offset),
        "the fixture does not stick the captions"
    );

    // Short enough that the tags section really does scroll: the renderer
    // clamps the offset to what the pane cannot show, so a tall pane shows
    // everything and nothing ever sticks.
    let area = ratatui::layout::Rect::new(0, 0, 130, 12);
    let text = Preview::new(state)
        .layout(layout.clone())
        .scroll(offset, offset)
        .render(area.width, area.height)
        .lines();

    // The header's caption line: the first line inside the pane's frame.
    let body = mkvtui::ui::inner(&layout, layout.split(area).tracks);
    let line = &text[body.y as usize];

    assert!(
        line.contains("for track"),
        "the header is not the tags captions: {line}"
    );

    let tick = line
        .chars()
        .position(|character| character == '\u{2713}')
        .expect("a tick in the header");
    let landed = mkvtui::mouse::hit(
        &layout,
        area,
        mkvtui::mouse::Offsets::default(),
        tick as u16,
        body.y,
    )
    .expect("the pointer is in a pane");

    assert!(
        landed.header,
        "a click on the caption line was not read as the header"
    );
    assert_eq!(landed.row, None, "the header named a row of the list");
    assert_eq!(
        landed.column,
        Some(mkvtui::layout::Column::Copy),
        "the tick is not in the copy column: {line}"
    );
}

#[test]
fn an_attachment_row_says_what_it_is_and_counts_towards_the_output() {
    let layout = Layout::default();

    // 1. Named attachment shows filename, MIME detail, byte size, and destination projection.
    let font_state: State = serde_json::from_str(
        r#"{
          "global": {"destination":"/media/archive/Show.mkv"},
          "files": [{"id":"f0","fileName":"/media/incoming/Show.mkv","container":"Matroska","size":4542975,"properties":{}}],
          "tracks": [
            {"id":"t0","type":"audio","codec":"PCM","copy":true,"file":"f0",
             "properties":{"tag_number_of_bytes":"960000","audio_channels":2}},
            {"id":"t1","type":"attachment","codec":"font/ttf","name":"subs.ttf","copy":true,"file":"f0",
             "bytes":3000000,"properties":{}}
          ]
        }"#,
    )
    .expect("the fixture should deserialise");
    let rendered = Preview::new(font_state).layout(layout.clone()).render(130, 24);
    let text = rendered.lines();
    let row = &text[find_row(&text, "subs.ttf")];
    assert!(row.contains("font/ttf"), "missing MIME type:\n{row}");
    assert!(row.contains("2.86 MB"), "missing size:\n{row}");
    let status = text.last().expect("the status bar");
    assert!(status.contains("~3.78MB"), "projection missing attachment:\n{status}");

    // 2. Hairline, embedded (@ ), and external (@+ with BOLD off-cursor), plus tiny-width plain rule.
    let state: State = serde_json::from_str(
        r#"{
          "global": {"destination":"/media/archive/Show.mkv"},
          "files": [{"id":"f0","fileName":"/media/incoming/Show.mkv","container":"Matroska","size":4542975,"properties":{}}],
          "tracks": [
            {"id":"t0","type":"audio","codec":"PCM","copy":true,"file":"f0",
             "properties":{"tag_number_of_bytes":"960000","audio_channels":2}},
            {"id":"t1","type":"attachment","codec":"image/png","name":"embedded.png","copy":true,"file":"f0",
             "bytes":100000,"properties":{}},
            {"id":"a0","type":"attachment","codec":"image/jpeg","name":"cover.jpg","copy":true,
             "bytes":200000,"path":"/tmp/cover.jpg","properties":{}}
          ]
        }"#,
    )
    .expect("the fixture should deserialise");

    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(100, 24);
    let lines = rendered.lines();
    let buffer = rendered.buffer;
    assert!(lines.iter().any(|line| line.contains("── attachments ──")));
    let embedded_row = &lines[find_row(&lines, "embedded")];
    assert!(embedded_row.contains("@ ") && !embedded_row.contains("@+"));
    let external_row = &lines[find_row(&lines, "cover.jpg")];
    assert!(external_row.contains("@+"));

    let cover_y = find_row(&lines, "cover.jpg") as u16;
    let plus_x = (1..buffer.area.width)
        .find(|&x| buffer[(x - 1, cover_y)].symbol() == "@" && buffer[(x, cover_y)].symbol() == "+")
        .expect("expected '@+' on cover.jpg row");
    assert!(buffer[(plus_x, cover_y)].modifier.contains(ratatui::style::Modifier::BOLD));

    let focused_lines = Preview::new(state.clone())
        .layout(layout.clone())
        .row(3)
        .render(100, 24)
        .lines();
    assert!(focused_lines[find_row(&focused_lines, "@+attachment")].contains("cover.jpg"));

    let narrow_lines = Preview::new(state).layout(layout).render(14, 24).lines();
    assert!(!narrow_lines.iter().any(|line| line.contains("attachments")));
    assert!(narrow_lines.iter().any(|line| line.contains("───")));
}

#[test]
fn the_file_a_row_came_from_is_marked_in_the_files_pane() {
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    // Multi-file session: source row's file gets an accent '▸' in its own lane; other files stay unmarked.
    let row = row_for_track(&state, 9).expect("the global-tags row");
    let rendered = Preview::new(state.clone())
        .layout(layout.clone())
        .row(row)
        .render(130, 30);
    let text = rendered.lines();
    let buffer = rendered.buffer;
    let marked = find_row(&text, "commentary.eng.ac3");
    let other = find_row(&text, "part1.mkv");
    assert!(text[marked].contains('\u{25b8}'));
    assert!(!text[other].contains('\u{25b8}'));
    let at = column_of(&text[marked], "\u{25b8}").expect("the mark") as u16;
    assert_eq!(buffer[(at, marked as u16)].style().fg, theme.accent().fg);
    assert_eq!(
        column_of(&text[marked], "commentary.eng.ac3"),
        column_of(&text[other], "Show.S01E01.part1.mkv"),
        "a marked name shifted column"
    );

    // Focused cursor band on the marked file wins the foreground colour while keeping '▸'.
    let rendered = Preview::new(state)
        .layout(layout.clone())
        .focus(Focus::Files)
        .render(130, 30);
    let text = rendered.lines();
    let buffer = rendered.buffer;
    let row = find_row(&text, "part1.mkv");
    assert!(text[row].contains('\u{25b8}'));
    let name_x = column_of(&text[row], "Show.S01E01.part1.mkv").expect("the name") as u16;
    let style = buffer[(name_x, row as u16)].style();
    assert_eq!(style.bg, theme.row(CursorState::Focused).bg);
    assert_ne!(style.fg, theme.accent().fg);

    // Single-file session needs no mark.
    let single: State = serde_json::from_str(
        r#"{"global":{"destination":"/tmp/out.mkv"},
            "files":[{"id":"f0","fileName":"/tmp/only.mkv","container":"Matroska","size":1048576,"properties":{}}],
            "tracks":[{"id":"t0","type":"audio","codec":"AC-3","copy":true,"file":"f0","properties":{}}]}"#,
    )
    .expect("the fixture should parse");
    let single_text = Preview::new(single).layout(layout).render(100, 20).text();
    assert!(single_text.contains("only.mkv"));
    assert!(!single_text.contains('\u{25b8}'));
}

#[test]
fn the_cursor_row_stays_marked_when_its_pane_is_not_focused() {
    // The properties pane describes whichever row the cursor is on, so
    // reading that pane while the row it describes is invisible is reading
    // an answer with the question missing.
    use ratatui::style::{Modifier, Style};

    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    let row_style = |focus: Focus| -> Style {
        let buffer = Preview::new(state.clone())
            .layout(layout.clone())
            .focus(focus)
            .render(100, 24)
            .buffer;
        // Found by the grip, which only the table draws. Looking for the
        // type glyph finds the properties pane first -- it shows one too.
        let y = (0..buffer.area.height)
            .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "⋮"))
            .expect("a row with a grip");
        // Sampled in the type column, which is plain text. The columns to
        // its left are toggles, and a toggle paints its own lane -- so
        // reading the row's band there reads the cell's colour instead.
        let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);
        let shown = layout.fitted(&state).columns_for(body.width);
        let starts = mkvtui::layout::starts_of(&shown);
        let x = body.x
            + starts[shown
                .iter()
                .position(|(column, _)| *column == mkvtui::layout::Column::Kind)
                .expect("a type column")];

        buffer[(x, y)].style()
    };

    // A band in both states, differing only in how loud it is. Reversing
    // was tried and rejected: it turned the row's text into the background
    // colour, so the one row you are working on was the one row written in
    // a different colour from every other.
    let looking_at_it = row_style(Focus::Tracks);
    assert_eq!(
        looking_at_it.bg,
        theme.row(CursorState::Focused).bg,
        "the focused cursor is a band"
    );
    assert_eq!(
        looking_at_it.fg,
        theme.row(CursorState::Focused).fg,
        "with the foreground paired to that band"
    );
    assert!(
        !looking_at_it.add_modifier.contains(Modifier::REVERSED),
        "and never a reverse"
    );

    let looking_elsewhere = row_style(Focus::Properties);
    assert_eq!(
        looking_elsewhere.bg,
        theme.row(CursorState::Idle).bg,
        "still a band when the focus is elsewhere: the row must not vanish"
    );
    assert_eq!(
        looking_elsewhere.fg,
        theme.row(CursorState::Idle).fg,
        "and keeps the idle band's checked foreground"
    );
    assert_ne!(
        theme.row(CursorState::Focused).bg,
        theme.row(CursorState::Idle).bg,
        "and the two are told apart by shade"
    );

    // The glyph is still there on the band, but in the band's own checked
    // foreground: a type hue is only guaranteed to clear 4.5:1 on the plain
    // ground, and a hue patched onto the cursor band did not (the shape of
    // the glyph still says which type it is). The hue stays on every other row.
    let buffer = Preview::new(state.clone())
        .layout(layout.clone())
        .focus(Focus::Properties)
        .render(100, 24)
        .buffer;
    let cursor_row = (0..buffer.area.height)
        .find(|&y| (0..buffer.area.width).any(|x| buffer[(x, y)].symbol() == "⋮"))
        .expect("a row with a grip");
    let glyph_x = (0..buffer.area.width)
        .find(|&x| buffer[(x, cursor_row)].symbol() == "▣")
        .expect("the cursor row's type glyph");

    assert_eq!(
        buffer[(glyph_x, cursor_row)].fg,
        theme
            .track_kind("video", CursorState::Idle)
            .fg
            .expect("a foreground"),
        "the glyph is drawn in the band's own foreground"
    );
    assert_ne!(
        buffer[(glyph_x, cursor_row)].fg,
        theme
            .track_kind("video", CursorState::None)
            .fg
            .expect("a hue"),
        "not in a hue that was never checked against the band"
    );
    assert_eq!(
        buffer[(glyph_x, cursor_row)].style().bg,
        theme.row(CursorState::Idle).bg,
        "and still sits on it"
    );

    // Focused pane owns the accent border while unfocused panes recede.
    let pane_borders = |focus: Focus| {
        let rendered = Preview::new(state.clone())
            .layout(layout.clone())
            .focus(focus)
            .render(110, 24);
        let text = rendered.lines();
        let buffer = rendered.buffer;
        let at = |needle: &str| {
            let y = find_row(&text, needle) + 1;
            (
                buffer[(0, y as u16)].symbol().to_owned(),
                buffer[(0, y as u16)].style().fg,
            )
        };
        (at("Files ("), at("Tracks ("))
    };
    let live = ("│".to_owned(), theme.accent().fg);
    let quiet = ("│".to_owned(), theme.border(false).fg);
    assert_eq!(pane_borders(Focus::Tracks), (quiet.clone(), live.clone()));
    assert_eq!(pane_borders(Focus::Files), (live, quiet));
    assert_ne!(theme.border(false).fg, theme.dim().fg);
}

#[test]
fn the_type_glyph_carries_its_types_colour() {
    // Golden frames compare symbols only, so this is the one test that would
    // notice the colour going away -- as it did when the glyph stopped
    // having a column of its own and inherited the read-only grey.
    use ratatui::style::Color;

    let state = sample_state();
    let layout = Layout::default();

    // Every hue is an indexed palette entry from the theme, never one of the
    // sixteen the user's terminal profile may remap into something unreadable.
    let theme = Theme::dark();
    let expected_for = |kind: &str| match theme.track_kind(kind, CursorState::None).fg {
        Some(colour @ Color::Indexed(_)) => colour,
        other => panic!("{kind} should have an indexed hue, not {other:?}"),
    };

    // The pane, once per track. Checked separately from the table because an
    // earlier version searched the whole frame and took the first match, so
    // a pane that had stopped colouring anything passed on the table's
    // evidence -- which is the bug that prompted this.
    for (index, track) in state.tracks.iter().enumerate() {
        let buffer = Preview::new(state.clone())
            .layout(layout.clone())
            .row(row_for_track(&state, index).expect("the track is on some row"))
            .render(120, 30)
            .buffer;
        let pane_left = properties_pane_left(&buffer);
        let glyph = track.glyph();

        let in_pane = (0..buffer.area.height)
            .flat_map(|y| (pane_left..buffer.area.width).map(move |x| (x, y)))
            .find(|&(x, y)| buffer[(x, y)].symbol() == glyph)
            .map(|(x, y)| buffer[(x, y)].fg);

        assert_eq!(
            in_pane,
            Some(expected_for(&track.kind)),
            "the pane's {glyph} for a {} track",
            track.kind
        );
    }

    // The table, with the cursor parked on the first track. Its own row is
    // drawn as a single span so that the highlight wins over the cell
    // colours, which is why one occurrence is allowed to be Reset.
    //
    // A dropped track's glyph desaturates into ordinary text rather than keeping
    // its hue, so "not going into the output" quiets the kind glyph cleanly.
    let buffer = Preview::new(state).layout(layout.clone()).render(120, 30).buffer;
    let pane_left = properties_pane_left(&buffer);

    for glyph in ["▣", "♪", "¶", "§", "⌗"] {
        let expected = expected_for(match glyph {
            "▣" => "video",
            "♪" => "audio",
            "¶" => "subtitles",
            _ => "tags",
        });

        let found: Vec<Color> = (0..buffer.area.height)
            .flat_map(|y| (0..pane_left).map(move |x| (x, y)))
            .filter(|&(x, y)| buffer[(x, y)].symbol() == glyph)
            .map(|(x, y)| buffer[(x, y)].fg)
            .collect();

        // The cursor row's glyph is in the band's own foreground instead, and
        // an excluded row's glyph desaturates into ordinary text.
        let allowed = [
            Some(expected),
            theme.row(CursorState::Idle).fg,
            theme.row(CursorState::Focused).fg,
            theme.normal().fg,
        ];

        assert!(!found.is_empty(), "no {glyph} in the table at all");
        assert!(
            found
                .iter()
                .all(|colour| allowed.contains(&Some(*colour))),
            "the table's {glyph} is not {expected:?} everywhere: {found:?}"
        );
        assert!(
            glyph == "▣" || found.contains(&expected),
            "no {glyph} off the cursor row carries its hue: {found:?}"
        );
        assert!(
            !found.contains(&Color::DarkGray),
            "{glyph} was greyed out -- the read-only patch reached it: {found:?}"
        );
    }
}

/// Where the properties pane starts, found by its title.
fn properties_pane_left(buffer: &ratatui::buffer::Buffer) -> u16 {
    let title: Vec<char> = "Properties".chars().collect();

    (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .find(|&(x, y)| {
            x + title.len() as u16 <= buffer.area.width
                && title
                    .iter()
                    .enumerate()
                    .all(|(i, c)| buffer[(x + i as u16, y)].symbol() == c.to_string())
        })
        .map(|(x, _)| x)
        .expect("a properties pane")
}

proptest! {
    /// Resizing crosses nearly every arithmetic path in the renderer. A
    /// frame may become sparse at an impractically small size, but it must
    /// remain a valid frame and must never panic while the terminal is in
    /// the middle of a resize.
    #[test]
    fn every_layout_variant_renders_at_every_terminal_size(
        width in 1u16..241,
        height in 1u16..81,
        tracks_header in 0u8..2,
        header in 0u8..2,
    ) {
        let layout = Layout {
            tracks_header: [HeaderStyle::Underline, HeaderStyle::Rule][tracks_header as usize],
            header: [HeaderStyle::Underline, HeaderStyle::Rule][header as usize],
            ..Layout::default()
        };

        let buffer = Preview::new(sample_state()).layout(layout).render(width, height).buffer;
        prop_assert_eq!(buffer.area, ratatui::layout::Rect::new(0, 0, width, height));
    }

    /// Whatever is being scanned, the names stay where they are.
    ///
    /// The reason the spinner is in the gutter rather than in front of the
    /// name, and the failure it exists to prevent: a mark that takes room on
    /// the row shifts every name it appears beside, so a list of files
    /// twitches sideways as scans start and finish. The lane is always there,
    /// so nothing in it can move anything.
    ///
    /// Over subsets rather than one case, because the interesting inputs are
    /// combinations -- a scan on the file the cursor points at, on two at
    /// once, on none, and on an id that names no open file, which is what a
    /// state fetched between a file closing and its scan stopping looks like.
    #[test]
    fn a_scan_never_moves_a_file_name(
        scanning in proptest::collection::vec(proptest::sample::select(vec!["f0", "f1", "f2", "f9"]), 0..5),
    ) {
        let state = sample_state();
        let layout = Layout::default();
        let scanning = scanning.iter().map(|id| (*id).to_owned()).collect();

        let still = Preview::new(state.clone()).layout(layout.clone()).render(130, 30).lines();
        let scanned = Preview::new(state).layout(layout).measuring(scanning).render(130, 30).lines();

        for name in ["Show.S01E01.part1.mkv", "Show.S01E01.part2.mkv", "commentary.eng.ac3"] {
            let at = |text: &[String]| text.iter().find_map(|line| column_of(line, name));

            prop_assert_eq!(at(&scanned), at(&still), "{} moved", name);
        }
    }
}

#[test]
fn the_way_out_survives_every_width() {
    // "I cannot get out" is the one thing a terminal program must never be,
    // so quit is the hint whose room is reserved before the others are laid
    // out -- by asking which is essential rather than taking whichever
    // happens to be last, which was quit only because the keymap ended with
    // it until the bar was reordered.
    //
    // Tested as the requirement rather than as the mechanism: at any width,
    // the bar says how to leave.
    for (width, height) in [(44, 10), (60, 10), (80, 24), (120, 40), (200, 60)] {
        let text = Preview::new(sample_state()).render(width, height).text();
        assert!(
            text.contains("quit"),
            "no way out at {width}x{height}:\n{text}"
        );
    }

    // And it is not vacuous: at the narrowest of those, quit is nearly the
    // only hint that fits, so the drop path is what this walks through.
    let wide = Preview::new(sample_state()).render(120, 40).text();
    assert!(wide.contains("undo"), "120 columns should show undo:\n{wide}");
    let narrow = Preview::new(sample_state()).render(44, 10).text();
    assert!(
        !narrow.contains("undo"),
        "44 columns fit more than expected; the drop path is untested"
    );
}

#[test]
fn the_grip_marks_only_rows_that_can_be_reordered() {
    let state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();
    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(130, 30);
    let text = rendered.lines();
    let buffer = rendered.buffer;

    // 1. Grip only appears on reorderable stream rows, not chapters.
    let gutter = |line: &str| line.trim_start_matches(['│', '▌', ' ']).starts_with('⋮');
    assert!(gutter(&text[find_row(&text, "Surround")]));
    assert!(!gutter(&text[find_row(&text, "chapters")]));

    // 2. Captions keep uniform non-bold weight across all columns.
    let caption_y = find_row(&text, "⋮") as u16 - 2;
    let symbols: Vec<String> = (0..buffer.area.width)
        .map(|x| buffer[(x, caption_y)].symbol().to_owned())
        .collect();
    for caption in [
        "cp", "type", "codec", "detail", "size", "def", "frc", "lang", "name",
    ] {
        let wanted: Vec<String> = caption.chars().map(|c| c.to_string()).collect();
        let at = symbols
            .windows(wanted.len())
            .position(|window| window == wanted.as_slice())
            .unwrap_or_else(|| panic!("{caption:?} in {}", symbols.concat()));
        assert!(
            !buffer[(at as u16, caption_y)]
                .style()
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD),
            "{caption} is bold"
        );
    }

    // 3. Editable lanes & '┃' dividers appear only where actions exist.
    let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);
    let shown = layout.fitted(&state).columns_for(body.width);
    let starts = mkvtui::layout::starts_of(&shown);
    let ground = |y: u16, wanted: mkvtui::layout::Column| {
        let index = shown
            .iter()
            .position(|(column, _)| *column == wanted)
            .expect("a shown column");
        buffer[(body.x + starts[index], y)].style().bg
    };
    use mkvtui::layout::Column;
    let stream_y = find_row(&text, "Surround") as u16;
    assert_eq!(ground(stream_y, Column::Language), theme.editable_cell(CursorState::None).bg);
    assert_eq!(ground(stream_y, Column::Copy), theme.editable_cell(CursorState::None).bg);
    let chapters_y = find_row(&text, "12 entries") as u16;
    assert_eq!(ground(chapters_y, Column::Copy), theme.editable_cell(CursorState::None).bg);
    assert_ne!(ground(chapters_y, Column::Language), theme.editable_cell(CursorState::None).bg);
    assert!(text[find_row(&text, "Forced")].contains('┃'));
    assert!(!text[chapters_y as usize].contains('┃'));

    // 4. Dropped tracks dim and desaturate every cell without italics, while kept tracks keep colour.
    use ratatui::style::Modifier;
    let dropped_y = find_row(&text, "Director") as u16;
    let cell_style = |y: u16, want: &str| -> ratatui::style::Style {
        let at = column_of(&text[y as usize], want).expect("the cell") as u16;
        buffer[(at, y)].style()
    };
    for want in ["\u{266a}", "AC-3", "Director"] {
        let style = cell_style(dropped_y, want);
        assert!(style.add_modifier.contains(Modifier::DIM));
        assert!(!style.add_modifier.contains(Modifier::ITALIC));
    }
    assert_eq!(cell_style(dropped_y, "\u{266a}").fg, cell_style(dropped_y, "AC-3").fg);
    for want in ["\u{266a}", "AC-3", "Surround"] {
        let style = cell_style(stream_y, want);
        assert!(!style.add_modifier.contains(Modifier::DIM) && !style.add_modifier.contains(Modifier::ITALIC));
    }
    assert_ne!(cell_style(stream_y, "\u{266a}").fg, cell_style(stream_y, "AC-3").fg);
}

#[test]
fn a_long_type_word_spills_into_an_empty_codec_cell() {
    // "chapters" is three columns longer than any word a stream carries.
    // Sizing the column for it spends those three on every row to spell out
    // the one row that says it -- and that row's codec cell is empty, so the
    // space is there to borrow.
    let json = r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
                   "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AC-3","language":"en"},
                             {"id":"c0","type":"chapters","file":"f0","entries":34}]}"#;
    let state: State = serde_json::from_str(json).expect("a state");
    let layout = Layout::default();

    assert_eq!(
        layout.fitted(&state).columns.kind,
        5,
        "sized for the words a stream carries"
    );

    let buffer = Preview::new(state.clone()).layout(layout.clone()).render(120, 20).buffer;
    let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);
    let shown = layout.fitted(&state).columns_for(body.width);
    let starts = mkvtui::layout::starts_of(&shown);

    // Sliced to the table's own width, so the properties pane beside it
    // cannot answer for it.
    let table: Vec<(u16, String)> = (0..buffer.area.height)
        .map(|y| {
            (
                y,
                (body.x..body.x + body.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>(),
            )
        })
        .collect();

    let audio = table
        .iter()
        .find(|(_, line)| line.contains("AC-3"))
        .expect("an audio row");
    let chapters = table
        .iter()
        .find(|(_, line)| line.contains("34 entries"))
        .expect("a chapters row");

    assert!(
        audio.1.contains("audio AC-3"),
        "a stream keeps its spacer: {}",
        audio.1
    );
    assert!(
        chapters.1.contains("chapters"),
        "and the long word is not elided: {}",
        chapters.1
    );

    // The two cells still total what they did, so what follows them is in
    // the same column on both rows.
    let detail = starts[shown
        .iter()
        .position(|(column, _)| *column == mkvtui::layout::Column::Detail)
        .expect("a detail column")] as usize;
    assert_eq!(
        chapters.1.chars().skip(detail).take(10).collect::<String>(),
        "34 entries",
        "the detail column is where it is on every other row: {}",
        chapters.1
    );

    // Sample state's chapters row likewise sits in Detail and leaves Codec blank.
    let sample = sample_state();
    let rendered = Preview::new(sample.clone()).layout(layout.clone()).render(130, 30);
    let stext = rendered.lines();
    let sbuf = rendered.buffer;
    let sbody = mkvtui::ui::inner(&layout, layout.split(sbuf.area).tracks);
    let sshown = layout.fitted(&sample).columns_for(sbody.width);
    let sstarts = mkvtui::layout::starts_of(&sshown);
    let sy = find_row(&stext, "12 entries") as u16;
    let scell = |wanted: mkvtui::layout::Column| {
        let index = sshown
            .iter()
            .position(|(column, _)| *column == wanted)
            .expect("a shown column");
        (0..sshown[index].1)
            .map(|offset| sbuf[(sbody.x + sstarts[index] + offset, sy)].symbol())
            .collect::<String>()
    };
    assert!(scell(mkvtui::layout::Column::Detail).starts_with("12 entries"));
    assert_eq!(scell(mkvtui::layout::Column::Codec).trim(), "");
}

#[test]
fn the_tags_table_stands_in_the_same_columns_as_the_table_above() {
    let mut state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();
    let rendered = Preview::new(state.clone()).layout(layout.clone()).render(130, 30);
    let text = rendered.lines();
    let buffer = rendered.buffer;

    let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);
    let shown = layout.fitted(&state).columns_for(body.width);
    let starts = mkvtui::layout::starts_of(&shown);
    let at = |wanted: mkvtui::layout::Column| {
        body.x as usize
            + starts[shown
                .iter()
                .position(|(column, _)| *column == wanted)
                .expect("the column")] as usize
    };

    // 1. Glyph, type word, and captions align with the stream table above.
    let tags = &text[find_row(&text, "\u{2317}")];
    assert_eq!(tags.chars().position(|c| c == '\u{2317}'), Some(at(mkvtui::layout::Column::Glyph)));
    let kind = at(mkvtui::layout::Column::Kind);
    let kind_text: String = tags.chars().skip(kind).collect();
    assert!(kind_text.starts_with("global") || kind_text.starts_with("tags"));
    let captions = &text[find_row(&text, "for track")];
    assert!(captions.chars().skip(kind).collect::<String>().starts_with("type"));

    // 2. Tags row facts are read-only grey while its copy tick is editable, and both copy ticks sit on the lane.
    let tags_y = find_row(&text, "\u{2317}") as u16;
    let glyph_x = column_of(&text[tags_y as usize], "\u{2317}").expect("glyph") as u16;
    assert_eq!(buffer[(glyph_x + 2, tags_y)].style().fg, theme.read_only().fg);
    let tick_x = column_of(&text[tags_y as usize], "\u{2713}").expect("tick") as u16;
    assert_ne!(buffer[(tick_x, tags_y)].style().fg, theme.read_only().fg);

    let copy_x = at(mkvtui::layout::Column::Copy) as u16;
    for (what, y) in [
        ("the captions", find_row(&text, "for track") as u16),
        ("a tags row", tags_y),
    ] {
        for offset in 0..3 {
            assert_eq!(
                buffer[(copy_x + offset, y)].style().bg,
                theme.editable_cell(CursorState::None).bg,
                "{what}: column {offset}"
            );
        }
    }

    // 3. Dropping all tags rows keeps every column in place.
    let cols_of = |s: &State| -> Vec<usize> {
        Preview::new(s.clone())
            .layout(layout.clone())
            .render(130, 30)
            .text()
            .lines()
            .filter(|line| line.contains('⌗'))
            .map(|line| line.chars().position(|c| c == '⌗').unwrap_or_default())
            .collect()
    };
    let kept = cols_of(&state);
    for track in state.tracks.iter_mut().filter(|track| track.is_tags_row()) {
        track.copy = false;
    }
    assert_eq!(cols_of(&state), kept);
}

#[test]
fn tags_for_track_column_fits_content_and_stays_aligned_when_scrolled() {
    let layout = Layout::default();

    let compact_state: State = serde_json::from_value(serde_json::json!({
        "files": [{"id": "f0", "fileName": "/tmp/clip.mkv"}],
        "tracks": [
            {"id": "a0", "type": "audio", "file": "f0", "trackId": 0, "codec": "Vorbis", "copy": true},
            {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 5, "copy": true,
             "metadataValues": [{"name": "ARTIST", "value": "Blender Foundation"}]}
        ]
    }))
    .expect("compact state");
    let compact_lines = Preview::new(compact_state)
        .layout(layout.clone())
        .render(92, 18)
        .lines();
    let compact_header = compact_lines
        .iter()
        .find(|line| line.contains("for track"))
        .expect("compact tags header");
    let compact_row = compact_lines
        .iter()
        .find(|line| line.contains('\u{2317}') && line.contains("audio"))
        .expect("compact tags row");
    assert!(
        compact_header.contains("for track  qty values"),
        "expected floor width header:\n{compact_header}"
    );
    assert_eq!(
        column_of(compact_header, "qty"),
        column_of(compact_row, "5").map(|col| col.saturating_sub(2)),
        "qty header and right-aligned value must share a column:\n{compact_header}\n{compact_row}"
    );

    let wide_state: State = serde_json::from_value(serde_json::json!({
        "files": [{"id": "f0", "fileName": "/tmp/clip.mkv"}],
        "tracks": [
            {"id": "a0", "type": "audio", "file": "f0", "trackId": 0, "codec": "Vorbis",
             "name": "Director's commentary", "copy": true},
            {"id": "a1", "type": "audio", "file": "f0", "trackId": 1, "codec": "AAC", "copy": true},
            {"id": "s0", "type": "subtitles", "file": "f0", "trackId": 2, "codec": "SRT", "copy": true},
            {"id": "s1", "type": "subtitles", "file": "f0", "trackId": 3, "codec": "SRT", "copy": true},
            {"id": "x0", "type": "tags", "file": "f0", "trackId": 0, "entries": 123, "copy": true,
             "metadataValues": [{"name": "ARTIST", "value": "Blender Foundation"}]},
            {"id": "x1", "type": "tags", "file": "f0", "trackId": 1, "entries": 5, "copy": true,
             "metadataValues": [{"name": "ARTIST", "value": "Blender Foundation"}]}
        ]
    }))
    .expect("wide state");
    let wide_lines = Preview::new(wide_state.clone())
        .layout(layout.clone())
        .render(92, 18)
        .lines();
    let wide_row = wide_lines
        .iter()
        .find(|line| line.contains('\u{2317}') && line.contains("123"))
        .expect("wide tags row");
    assert!(
        wide_row.contains("…  123 "),
        "long description should elide with a 2-cell gap:\n{wide_row}"
    );
    let compact_value_len = compact_row
        .split("Artist:")
        .nth(1)
        .expect("compact Artist value")
        .trim_end_matches([' ', '│'])
        .chars()
        .count();
    let wide_value_len = wide_row
        .split("Artist:")
        .nth(1)
        .expect("wide Artist value")
        .trim_end_matches([' ', '│'])
        .chars()
        .count();
    assert!(
        compact_value_len > wide_value_len,
        "compact for-track column should reveal more values ({compact_value_len} vs {wide_value_len}):\n{compact_row}\n{wide_row}"
    );

    // Scrolled past `x0` so the sticky header is active and only the narrower `x1` row is visible.
    let rows = mkvtui::app::rows_of(&wide_state);
    let x1_index = rows
        .iter()
        .position(|row| matches!(row, mkvtui::app::Row::Tags(at) if at.0 == 5))
        .expect("x1 row index");
    assert!(mkvtui::app::tags_captions_stuck(&rows, x1_index));
    // Height 6 gives 1 visible row in Tracks, so scrolling to `x1` pushes both
    // `TagsCaptions` and the wider `x0` row out of view.
    let area = ratatui::layout::Rect::new(0, 0, 92, 6);
    let scrolled_lines = Preview::new(wide_state)
        .layout(layout.clone())
        .scroll(x1_index, x1_index)
        .render(area.width, area.height)
        .lines();
    let body = mkvtui::ui::inner(&layout, layout.split(area).tracks);
    let sticky_header = &scrolled_lines[body.y as usize];
    let visible_x1 = scrolled_lines
        .iter()
        .find(|line| line.contains('\u{2317}') && line.contains("audio"))
        .expect("visible x1 row");
    assert!(
        sticky_header.contains("for track"),
        "expected sticky tags header:\n{sticky_header}"
    );
    let wide_header = wide_lines
        .iter()
        .find(|line| line.contains("for track"))
        .expect("unscrolled wide header");
    assert_eq!(
        column_of(sticky_header, "qty"),
        column_of(wide_header, "qty"),
        "sticky header must not shift horizontally when wider row scrolls out:\n{sticky_header}\n{wide_header}"
    );
    assert_eq!(
        column_of(sticky_header, "qty"),
        column_of(visible_x1, "5").map(|col| col.saturating_sub(2)),
        "sticky header and visible tags row must align qty:\n{sticky_header}\n{visible_x1}"
    );
}

#[test]
fn files_container_widens_when_filenames_leave_slack_and_reverts_when_long() {
    let layout = Layout::default();

    let short_state: State = serde_json::from_value(serde_json::json!({
        "files": [
            {"id": "f0", "fileName": "/tmp/a.mkv", "container": "Matroska", "size": 1048576},
            {"id": "f1", "fileName": "/tmp/b.srt", "container": "SRT subtitles", "size": 4096},
            {"id": "f2", "fileName": "/tmp/c.m1v", "container": "MPEG-1/2 video elementary stream", "size": 2097152}
        ],
        "tracks": []
    }))
    .expect("short state");
    let short_lines = Preview::new(short_state)
        .layout(layout.clone())
        .render(100, 14)
        .lines();
    let short_border = &short_lines[0];
    let short_srt = short_lines
        .iter()
        .find(|line| line.contains("b.srt"))
        .expect("short srt row");
    let short_elem = short_lines
        .iter()
        .find(|line| line.contains("c.m1v"))
        .expect("short elementary stream row");
    assert!(
        short_srt.contains("SRT subtitles"),
        "expected full SRT label:\n{short_srt}"
    );
    assert!(
        short_elem.contains("MPEG-1/2 video elementary stream"),
        "expected full elementary stream label:\n{short_elem}"
    );
    assert_eq!(
        column_of(short_border, "container"),
        column_of(short_srt, "SRT subtitles"),
        "container caption must align with widened column:\n{short_border}\n{short_srt}"
    );

    let long_name = format!("{}.mkv", "very_long_release_name_".repeat(4));
    let long_state: State = serde_json::from_value(serde_json::json!({
        "files": [
            {"id": "f0", "fileName": format!("/tmp/{long_name}"), "container": "Matroska", "size": 1048576},
            {"id": "f1", "fileName": "/tmp/b.srt", "container": "SRT subtitles", "size": 4096},
            {"id": "f2", "fileName": "/tmp/c.m1v", "container": "MPEG-1/2 video elementary stream", "size": 2097152}
        ],
        "tracks": []
    }))
    .expect("long state");
    let long_lines = Preview::new(long_state)
        .layout(layout)
        .render(100, 14)
        .lines();
    let long_border = &long_lines[0];
    let long_srt = long_lines
        .iter()
        .find(|line| line.contains("b.srt"))
        .expect("long srt row");
    assert!(
        long_srt.contains("SRT subti…"),
        "long filename must push container back to 10 cells:\n{long_srt}"
    );
    assert_eq!(
        column_of(long_border, "container"),
        column_of(long_srt, "SRT subti…"),
        "container caption must align with reverted 10-cell column:\n{long_border}\n{long_srt}"
    );
    assert_eq!(
        column_of(long_border, "size"),
        column_of(short_border, "size"),
        "size caption must stay pinned to the right edge:\n{short_border}\n{long_border}"
    );
}

#[test]
fn a_running_scan_says_so_in_the_column_it_is_filling() {
    let mut state = sample_state();
    let layout = Layout::default();
    let theme = Theme::dark();

    let idle = Preview::new(state.clone()).layout(layout.clone()).render(130, 24).buffer;
    let scanned = Preview::new(state.clone())
        .layout(layout.clone())
        .measuring(vec!["f0".to_owned()])
        .render(130, 24);
    let text = scanned.lines();
    let scanning = scanned.buffer;

    let spinner = mkvtui::ui::spinner_frame(0);
    let all = |buffer: &ratatui::buffer::Buffer| {
        (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| buffer[(x, y)].symbol() == spinner)
            .collect::<Vec<_>>()
    };
    assert!(all(&idle).is_empty(), "nothing spins when idle");

    let spinning = all(&scanning);
    assert_eq!(spinning.len(), 2, "expected header + file spinner, got {spinning:?}");

    let (x, y) = spinning
        .iter()
        .copied()
        .find(|&(_, y)| text[y as usize].contains("size"))
        .expect("spinner on size caption");
    let style = scanning[(x, y)].style();
    assert_eq!(style.fg, theme.accent().fg);
    assert!(style.add_modifier.contains(ratatui::style::Modifier::BOLD));

    let (_, other) = spinning.iter().copied().find(|&(_, at)| at != y).expect("file spinner");
    assert!(text[other as usize].contains("part1.mkv"));

    // Specific file row carries spinner right after its name in accent+bold; non-scanned / unknown IDs stay still.
    let f2_rendered = Preview::new(state.clone())
        .layout(layout.clone())
        .measuring(vec!["f2".to_owned()])
        .render(130, 30);
    let f2_text = f2_rendered.lines();
    let f2_buf = f2_rendered.buffer;
    let f2_row = find_row(&f2_text, "commentary.eng.ac3");
    let name_end = column_of(&f2_text[f2_row], "commentary.eng.ac3").unwrap()
        + "commentary.eng.ac3".chars().count();
    assert_eq!(
        f2_text[f2_row].chars().skip(name_end).take(2).collect::<String>(),
        format!(" {spinner}")
    );
    let spin_x = column_of(&f2_text[f2_row], spinner).unwrap() as u16;
    assert_eq!(f2_buf[(spin_x, f2_row as u16)].style().fg, theme.accent().fg);
    assert!(f2_buf[(spin_x, f2_row as u16)].style().add_modifier.contains(ratatui::style::Modifier::BOLD));
    assert!(f2_text
        .iter()
        .enumerate()
        .filter(|&(i, line)| i != f2_row && line.contains(".mkv"))
        .all(|(_, line)| !line.contains(spinner)));
    assert!(Preview::new(state.clone())
        .layout(layout.clone())
        .measuring(vec!["f9".to_owned()])
        .render(130, 30)
        .lines()
        .iter()
        .take(6)
        .all(|line| !line.contains(spinner)));

    // Completeness alert wins the file lane over a running scan spinner.
    state.files[2].completeness = mkvtui::model::FileCompleteness::Short;
    state.files[2].declared_size = Some(4_000_000_000);
    let partial = Preview::new(state)
        .layout(layout)
        .measuring(vec!["f2".to_owned()])
        .render(130, 30)
        .lines();
    let row = find_row(&partial, "commentary.eng.ac3");
    assert!(partial[row].contains('\u{25b2}') && !partial[row].contains(spinner));
}

#[test]
fn a_caret_wears_the_colours_of_the_text_it_sits_in() {
    let mut state = sample_state();
    state.global.destination = "/x/ZZZQ.mkv".to_owned();

    let layout = Layout::default();

    let mut app = mkvtui::app::App::new(state);
    app.set_viewport(20, 20, 20, 20);
    app.act(mkvtui::app::Action::EditDestination);

    // Into the middle of the stem, so the caret is on a character with field text on both sides.
    for _ in 0..2 {
        app.key_in_saving(
            crossterm::event::KeyCode::Left,
            crossterm::event::KeyModifiers::NONE,
        );
    }
    let rendered = Preview::from_app(app).layout(layout).render(100, 24);
    let text = rendered.lines();
    let buffer = rendered.buffer;
    let row = text
        .iter()
        .position(|line| line.contains("ZZZQ"))
        .expect("the path is on screen") as u16;

    let at = (0..buffer.area.width)
        .find(|&x| {
            buffer[(x, row)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        })
        .expect("a caret in it");

    let caret = &buffer[(at, row)];
    assert_ne!(caret.symbol(), " ", "the caret should be on a character");

    // Its neighbours are the same field, so they are what it has to match.
    for beside in [at - 1, at + 1] {
        let text = &buffer[(beside, row)];
        assert_eq!(
            (caret.fg, caret.bg),
            (text.fg, text.bg),
            "the caret at ({at}, {row}) is a different colour from the {:?} beside it",
            text.symbol()
        );
    }
}

#[test]
fn a_name_is_typed_in_its_own_cell_and_the_caret_stays_visible() {
    use ratatui::style::Modifier;

    let state = sample_state();
    let layout = Layout::default();

    // Non-text cell cursor is REVERSED on one row (<= 8 cols), and disappears when table lacks focus.
    let cell_buf = Preview::new(state.clone())
        .layout(layout.clone())
        .cell(mkvtui::layout::Column::Copy)
        .render(130, 30)
        .buffer;
    let reversed: Vec<u16> = (0..cell_buf.area.height)
        .filter(|&y| {
            (0..cell_buf.area.width)
                .any(|x| cell_buf[(x, y)].style().add_modifier.contains(Modifier::REVERSED))
        })
        .collect();
    assert_eq!(reversed.len(), 1, "one row carries the mark");
    let marked = (0..cell_buf.area.width)
        .filter(|&x| cell_buf[(x, reversed[0])].style().add_modifier.contains(Modifier::REVERSED))
        .count();
    assert!(marked > 0 && marked <= 8, "a cell, not a row: {marked} columns");
    let idle = Preview::new(state.clone())
        .layout(layout.clone())
        .focus(Focus::Properties)
        .cell(mkvtui::layout::Column::Language)
        .render(130, 30)
        .buffer;
    assert!(!(0..idle.area.height).any(|y| {
        (0..idle.area.width).any(|x| idle[(x, y)].style().add_modifier.contains(Modifier::REVERSED))
    }));

    let mut app = mkvtui::app::App::new(state);
    app.set_viewport(20, 20, 20, 20);
    app.set_editable_columns(vec![mkvtui::layout::Column::Name]);

    let named = mkvtui::app::rows_of(&app.state)
        .iter()
        .position(|row| {
            row.track()
                .and_then(|at| app.state.track(at))
                .is_some_and(|t| t.stream().is_some_and(|s| s.name() == "Surround"))
        })
        .expect("a named track");

    for _ in 0..named {
        app.act(mkvtui::app::Action::MoveCursor(mkvtui::app::Direction::Down));
    }
    app.act(mkvtui::app::Action::Edit);

    // Sliced to the table's own width: the properties pane shares these
    // rows and answers for the wrong thing otherwise.
    let mut preview = Preview::from_app(app).layout(layout.clone());
    let line = |preview: &mut Preview| {
        let buffer = preview.render(100, 24).buffer;
        let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);

        (0..buffer.area.height)
            .map(|y| {
                (body.x..body.x + body.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
            })
            // By its codec and its name rather than by a bar. The audio row
            // has no bar now: forced is offered where it means something, so
            // `def` is the last cell of its group and has no seam to draw.
            // By what does not change while a name is being typed: the codec
            // and the detail. It used to be the bar, and the audio row has
            // none now -- forced is offered where it means something, so
            // `def` is the last cell of its group and has no seam to draw.
            // The name itself is no good either: it windows around the caret,
            // so by the second render neither the old name nor the new one is
            // necessarily on screen.
            .find(|row| row.contains("AC-3") && row.contains("5.1 48k"))
            .expect("the track's row")
    };

    let initial_line = line(&mut preview);
    assert!(
        initial_line.contains("Surround"),
        "it opens on what is there: {initial_line}",
    );

    // Typed past the end of the column: the tail stays in view, because the
    // caret is what you are looking at.
    let field = preview.app_mut().prompt_mut().expect("a prompt");
    for character in " remastered in a very long name".chars() {
        field.insert(character);
    }

    let shown = line(&mut preview);

    // The tail, not a fixed number of characters of it: how much fits depends on
    // what the name column was left, and this is a claim about the window
    // following the caret rather than about the width. It said "long name" and
    // broke when a gap was added before the flags, which is the assertion being
    // about the wrong thing.
    assert!(
        shown.contains("name"),
        "the window follows the caret: {shown}"
    );
    assert!(
        !shown.contains("Surround"),
        "and the start has scrolled off: {shown}"
    );

    // Back to the beginning and the window follows there too.
    preview.app_mut().prompt_mut().expect("a prompt").jump(false);
    let shown = line(&mut preview);
    assert!(shown.contains("Surround"), "home brings it back: {shown}");
}

#[test]
fn the_language_cell_gives_up_its_leading_blank_first() {
    // Four columns of content at its narrowest, so a two-letter tag sits in air.
    // A three-letter one no longer fits with both blanks, and the one it gives up
    // is the leading one.
    //
    // Five wide in all, because this is the last cell of the editable run and the
    // seam that separates it from the name takes a column of its own. It used to
    // take the tag's last column instead, which turned `pt-BR` into `pt-B`.
    let state = sample_state();
    let layout = Layout::default();
    let buffer = Preview::new(state.clone()).layout(layout.clone()).render(130, 24).buffer;

    let body = mkvtui::ui::inner(&layout, layout.split(buffer.area).tracks);
    let shown = layout.fitted(&state).columns_for(body.width);
    let index = shown
        .iter()
        .position(|(column, _)| *column == mkvtui::layout::Column::Language)
        .expect("a language column");
    let start = body.x + mkvtui::layout::starts_of(&shown)[index];
    let width = shown[index].1;

    assert_eq!(
        width, 5,
        "the narrowest the column goes: four of content and the seam"
    );

    // What the tag itself gets, which is the part the assertions below are about.
    let content = width - 1;

    let cell = |needle: &str| {
        let y = (0..buffer.area.height)
            .find(|&y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .unwrap_or_else(|| panic!("a row containing {needle:?}"));

        (0..content)
            .map(|offset| buffer[(start + offset, y)].symbol())
            .collect::<String>()
    };

    assert_eq!(cell("Surround"), " en ", "two letters keep both blanks");

    // A regular editable track with a three-letter tag keeps its seam bar and
    // gives up the leading blank so all three letters stay intact.
    let three: mkvtui::model::State = serde_json::from_str(
        r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
            "tracks":[{"id":"t0","type":"audio","file":"f0","codec":"AAC","language":"und","name":"Track"}]}"#,
    )
    .expect("a state");
    let three_buf = Preview::new(three.clone()).layout(layout.clone()).render(130, 14).buffer;
    let three_body = mkvtui::ui::inner(&layout, layout.split(three_buf.area).tracks);
    let three_shown = layout.fitted(&three).columns_for(three_body.width);
    let three_idx = three_shown
        .iter()
        .position(|(column, _)| *column == mkvtui::layout::Column::Language)
        .expect("a language column");
    let three_start = three_body.x + mkvtui::layout::starts_of(&three_shown)[three_idx];
    let three_content = three_shown[three_idx].1 - 1;
    let three_y = (0..three_buf.area.height)
        .find(|&y| {
            (0..three_buf.area.width)
                .map(|x| three_buf[(x, y)].symbol())
                .collect::<String>()
                .contains("AAC")
        })
        .expect("the audio row");
    let three_cell: String = (0..three_content)
        .map(|offset| three_buf[(three_start + offset, three_y)].symbol())
        .collect();
    assert_eq!(three_cell, "und ", "three give up the leading one");

    // And a tag that fills its content keeps every character, with the seam beside
    // it rather than on top of it.
    let long: mkvtui::model::State = serde_json::from_str(
        r#"{"files":[{"id":"f0","fileName":"/x/a.mkv"}],
            "tracks":[{"id":"t0","type":"subtitles","file":"f0","codec":"SubRip/SRT","language":"pt-BR","name":"Legendas"}]}"#,
    )
    .expect("a state");

    let text = Preview::new(long).layout(layout).render(130, 14).text();
    let row = text
        .lines()
        .find(|line| line.contains("SubRip") && line.contains('\u{22ee}'))
        .expect("the track's row");

    assert!(
        row.contains("pt-BR"),
        "the seam took a letter of the tag:\n{row}"
    );
}

#[test]
fn a_toggle_is_a_padded_cell_and_a_flag_names_itself() {
    // Two things the flag columns have to get right.
    //
    // The cell is wider than the character in it, because the cursor stops
    // on these and lights the cell up: a highlight one column across reads
    // as a stray mark rather than as a control.
    //
    // And the character is a letter, not a tick. Two adjacent ticks are
    // told apart only by which column they are in, so reading a row means
    // going back up to the header; `D` and `F` say it where they stand.
    let text = Preview::new(sample_state()).render(130, 24).text();

    // Each flag keeps a caption of its own. They are allowed to shorten --
    // "force" over three columns pushes the language caption off its cell --
    // but they are not merged into one word covering both.
    assert!(
        text.contains("def frc"),
        "each flag keeps its own caption:\n{text}"
    );

    let row = |name: &str| {
        text.lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("a {name} row:\n{text}"))
            .to_owned()
    };

    assert!(
        row("Surround").contains(" ✓ "),
        "copy is a tick with a blank each side:\n{text}"
    );
    // The bar takes the cell's last column, so two adjacent flag cells read
    // "┃ F ┃" -- on a subtitles row, where forced is one of them. On the audio row
    // above there is no seam to draw: `def` is the last cell of its group, because
    // forced is offered where it means something.
    //
    assert!(
        row("Forced").contains("\u{2503} F\u{2503}"),
        "a forced track says so, barred:\n{text}"
    );

    // And the bar is a seam between two cells you can act on, so the audio
    // row has none: forced is not offered beside its `def`.
    assert!(
        row("Surround").contains(" D  "),
        "the audio row bars a cell nobody can stop on:\n{text}"
    );
    assert!(
        !row("Surround").contains('F'),
        "forced is drawn on a row that cannot set it:\n{text}"
    );
    assert!(
        !row("Stereo").contains('D'),
        "a track that is neither says nothing:\n{text}"
    );
}

#[test]
fn rendered_drawn_hit_targets_match_visible_buffer_across_sizes() {
    let state = sample_state();
    let layout = Layout::default();

    let mut confirm_app = mkvtui::app::App::new(state.clone());
    confirm_app.confirm_incomplete_mux(false, None);
    let mut confirm_preview = Preview::from_app(confirm_app).layout(layout.clone());

    let mut save_app = mkvtui::app::App::new(state.clone());
    save_app.set_viewport(20, 20, 20, 20);
    save_app.act(mkvtui::app::Action::EditDestination);
    let mut save_preview = Preview::from_app(save_app).layout(layout.clone());

    let mut browse_preview = Preview::new(state).layout(layout);

    for (width, height) in [(4, 4), (10, 4), (19, 10), (20, 6), (40, 12), (80, 24), (120, 35)] {
        // Confirm modal: every emitted button rect must sit inside inner bounds and draw `[`..`]`.
        let rendered = confirm_preview.render(width, height);
        let (buf, drawn) = (&rendered.buffer, &rendered.drawn);
        let confirm = drawn.confirm.as_ref().expect("confirm rendered geometry");
        assert!(drawn.hints.is_empty() && drawn.bars.is_empty() && drawn.panes.tracks.is_none());
        for &(rect, answer) in &confirm.buttons {
            assert!(rect.width >= 2 && rect.height == 1);
            assert!(rect.x > confirm.area.x && rect.x + rect.width < confirm.area.x + confirm.area.width);
            assert!(rect.y > confirm.area.y && rect.y < confirm.area.y + confirm.area.height - 1);
            assert_eq!(buf[(rect.x, rect.y)].symbol(), "[");
            assert_eq!(buf[(rect.x + rect.width - 1, rect.y)].symbol(), "]");
            assert_eq!(confirm.hit(rect.x, rect.y), Some(Some(answer)));
            assert_eq!(confirm.hit(rect.x + rect.width - 1, rect.y), Some(Some(answer)));
        }

        // Save modal: every emitted field, row & button rect must sit inside inner bounds; buttons draw `[`..`]`.
        let rendered = save_preview.render(width, height);
        let (buf, drawn) = (&rendered.buffer, &rendered.drawn);
        let path_box = drawn.path_box.as_ref().expect("save rendered geometry");
        assert!(drawn.hints.is_empty() && drawn.bars.is_empty() && drawn.panes.tracks.is_none());
        for &(rect, field_idx) in &path_box.fields {
            assert!(rect.width > 0 && rect.height == 1);
            assert!(rect.x > path_box.area.x && rect.x + rect.width < path_box.area.x + path_box.area.width);
            assert!(rect.y > path_box.area.y && rect.y < path_box.area.y + path_box.area.height - 1);
            assert_eq!(path_box.hit_field(rect.x, rect.y), Some(field_idx));
        }
        for &(rect, row_idx) in &path_box.rows {
            assert!(rect.width > 0 && rect.height == 1);
            assert!(rect.x > path_box.area.x && rect.x + rect.width < path_box.area.x + path_box.area.width);
            assert!(rect.y > path_box.area.y && rect.y < path_box.area.y + path_box.area.height - 1);
            assert_eq!(path_box.hit(rect.x, rect.y), Some(Some(row_idx)));
        }
        for &(rect, action_idx) in &path_box.buttons {
            assert!(rect.width >= 2 && rect.height == 1);
            assert!(rect.x > path_box.area.x && rect.x + rect.width < path_box.area.x + path_box.area.width);
            assert!(rect.y > path_box.area.y && rect.y < path_box.area.y + path_box.area.height - 1);
            assert_eq!(buf[(rect.x, rect.y)].symbol(), "[");
            assert_eq!(buf[(rect.x + rect.width - 1, rect.y)].symbol(), "]");
            assert_eq!(path_box.hit(rect.x, rect.y), Some(Some(action_idx)));
        }

        // Main browsing panes: `hit_drawn` must agree with `panes` and never report out-of-bounds hits.
        let drawn = browse_preview.render(width, height).drawn;
        assert!(drawn.confirm.is_none() && drawn.path_box.is_none());
        if let Some(tracks) = &drawn.panes.tracks
            && tracks.pane.visible_rows() > 0
            && tracks.pane.body.width > 0
        {
            let first_y = tracks.pane.body.y + tracks.pane.header;
            let hit = mkvtui::mouse::hit_drawn(&drawn.panes, tracks.pane.body.x, first_y)
                .expect("first track row hit");
            assert_eq!(hit.pane, mkvtui::app::Pane::Tracks);
            assert_eq!(hit.row, Some(tracks.pane.offset));
        }
    }
}

#[test]
fn live_stage_distinguishes_disabled_global_hidden_contextual_and_handover_hints() {
    use mkvtui::app::{Action, Encoder, Encoders};

    let theme = Theme::dark();
    let mut state = sample_state();
    state.undo.can = false;

    let mut preview = Preview::new(state.clone());
    let rendered = preview.render(200, 24);
    let text = rendered.lines();
    let bar = text[text.len() - 2..].join("\n");

    // Disabled global hint (`u undo`) is drawn dimmed and omits any clickable Spot.
    assert!(bar.contains("u undo"), "disabled global hint missing:\n{bar}");
    assert!(
        !rendered
            .drawn
            .hints
            .iter()
            .any(|spot| spot.action == Action::Undo),
        "disabled undo must not emit a clickable spot"
    );
    let undo_y = text
        .iter()
        .rposition(|line| line.contains("u undo"))
        .expect("undo row") as u16;
    let undo_x = column_of(&text[undo_y as usize], "u undo").expect("undo column") as u16;
    assert_eq!(Some(rendered.buffer[(undo_x, undo_y)].fg), theme.dim().fg);
    assert!(!rendered.buffer[(undo_x, undo_y)]
        .modifier
        .contains(ratatui::style::Modifier::BOLD));
    assert_eq!(Some(rendered.buffer[(undo_x + 2, undo_y)].fg), theme.dim().fg);

    // Unavailable contextual hints (`v view`, `e encode`, `a append`) are hidden on video track 0.
    for hidden in ["v view", "e encode", "a append"] {
        assert!(!bar.contains(hidden), "{hidden} should be hidden on track 0:\n{bar}");
    }

    // Enabling `undo.can` lights `u undo` back up and emits a clickable Spot.
    state.undo.can = true;
    let mut undo_preview = Preview::new(state);
    let rendered = undo_preview.render(200, 24);
    let text = rendered.lines();
    let undo_y = text
        .iter()
        .rposition(|line| line.contains("u undo"))
        .expect("undo row") as u16;
    let undo_x = column_of(&text[undo_y as usize], "u undo").expect("undo column") as u16;
    assert!(rendered.buffer[(undo_x, undo_y)]
        .modifier
        .contains(ratatui::style::Modifier::BOLD));
    assert_eq!(
        Some(rendered.buffer[(undo_x + 2, undo_y)].fg),
        theme.normal().fg
    );
    assert_ne!(Some(rendered.buffer[(undo_x + 2, undo_y)].fg), theme.dim().fg);
    assert!(rendered
        .drawn
        .hints
        .iter()
        .any(|spot| spot.action == Action::Undo));

    // Selecting an eligible standalone audio track (`t2` has audio track at index 2) with encoders
    // ready activates `e encode` as a clickable handover hint rendered immediately in handover style.
    let audio_row = row_for_track(&undo_preview.app().state, 2).expect("audio track t2 row");
    undo_preview.app_mut().learn_encoders(Encoders::Ready(vec![Encoder::codec(
        "libopus", "Opus", true, false, None,
    )]));
    let mut audio_preview = undo_preview.row(audio_row);
    let settled = audio_preview.render(200, 24);
    let stext = settled.lines();
    assert!(settled
        .drawn
        .hints
        .iter()
        .any(|spot| spot.action == Action::Encode));
    let enc_y = stext
        .iter()
        .rposition(|line| line.contains("r re-encode"))
        .expect("encode hint row") as u16;
    let enc_x = column_of(&stext[enc_y as usize], "re-encode").expect("encode label") as u16;
    assert_eq!(Some(settled.buffer[(enc_x, enc_y)].bg), theme.handover().bg);
}

#[test]
fn directories_in_open_and_save_show_blue_marker_before_normal_name() {
    use crossterm::event::{KeyCode, KeyModifiers};
    use mkvtui::app::{Action, App};

    let root = tempfile::tempdir().expect("a temporary directory");
    std::fs::create_dir(root.path().join("episodes")).expect("a subdirectory");
    std::fs::write(root.path().join("movie.mkv"), []).expect("a media file");
    std::fs::write(root.path().join("settings.mtxcfg"), []).expect("a configuration file");

    let mut state = sample_state();
    state.global.destination = root.path().join("out.mkv").to_string_lossy().into_owned();

    let assert_dir_row = |rendered: &mkvtui::preview::Rendered,
                          theme: Theme,
                          name: &str,
                          marker: &str,
                          sibling: Option<&str>| {
        let lines = rendered.lines();
        let y = find_row(&lines, name) as u16;
        let name_x = column_of(&lines[y as usize], name).expect("directory name column");
        assert!(name_x >= 3, "expected 3-cell left gutter before {name}");
        let cells: Vec<char> = lines[y as usize].chars().collect();
        let prefix: String = cells[name_x - 3..name_x].iter().collect();
        assert_eq!(
            prefix,
            format!(" {marker} "),
            "prefix before {name} in {}",
            lines[y as usize]
        );

        let base = ratatui::buffer::Cell::EMPTY.style();
        let marker_cell = &rendered.buffer[((name_x - 2) as u16, y)];
        assert_eq!(marker_cell.symbol(), marker);
        assert_eq!(marker_cell.style(), base.patch(theme.directory()));

        let name_cell = &rendered.buffer[(name_x as u16, y)];
        assert_eq!(name_cell.style(), base.patch(theme.normal()));

        if let Some(file_name) = sibling {
            let file_y = find_row(&lines, file_name);
            let file_x = column_of(&lines[file_y], file_name).expect("sibling file column");
            assert_eq!(name_x, file_x, "folder and file names should align");
        }
    };

    for theme in [Theme::dark(), Theme::light(), Theme::plain()] {
        let mut open_app =
            App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
        open_app.knows_media(std::collections::HashSet::from(["mkv".to_owned()]));
        open_app.act(Action::Open);
        open_app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
        open_app.key_in_opening(KeyCode::Down, KeyModifiers::NONE);
        let open_rendered = Preview::from_app(open_app).theme(theme).render(80, 24);
        assert_dir_row(&open_rendered, theme, "../", "\u{2191}", Some("movie.mkv"));
        assert_dir_row(
            &open_rendered,
            theme,
            "episodes/",
            "\u{25a0}",
            Some("movie.mkv"),
        );

        let mut save_app =
            App::starting_from(state.clone(), Some(format!("{}/", root.path().display())));
        save_app.act(Action::Save);
        let save_rendered = Preview::from_app(save_app).theme(theme).render(80, 24);
        assert_dir_row(&save_rendered, theme, "../", "\u{2191}", None);
        assert_dir_row(
            &save_rendered,
            theme,
            "episodes/",
            "\u{25a0}",
            Some("settings.mtxcfg"),
        );
    }
}

#[test]
fn ok_notice_uses_mint_banner_distinct_from_warning_notice() {
    use mkvtui::app::App;

    let base = ratatui::buffer::Cell::EMPTY.style();
    for theme in [Theme::dark(), Theme::light(), Theme::plain()] {
        let mut ok_app = App::new(sample_state());
        ok_app.set_ok("muxing finished".to_owned());
        let ok_rendered = Preview::from_app(ok_app).theme(theme).render(80, 24);
        let ok_lines = ok_rendered.lines();
        let ok_y = find_row(&ok_lines, "muxing finished") as u16;
        let ok_x = column_of(&ok_lines[ok_y as usize], "muxing finished").expect("ok text") as u16;
        assert_eq!(
            ok_rendered.buffer[(ok_x, ok_y)].style(),
            base.patch(theme.ok_notice()),
            "{:?} ok banner style",
            theme.mode(),
        );

        let mut warn_app = App::new(sample_state());
        warn_app.set_notice("muxing finished with 7569 warnings".to_owned());
        let warn_rendered = Preview::from_app(warn_app).theme(theme).render(80, 24);
        let warn_lines = warn_rendered.lines();
        let warn_y = find_row(&warn_lines, "muxing finished with 7569 warnings") as u16;
        let warn_x = column_of(&warn_lines[warn_y as usize], "muxing finished with 7569 warnings")
            .expect("warn text") as u16;
        assert_eq!(
            warn_rendered.buffer[(warn_x, warn_y)].style(),
            base.patch(theme.notice()),
            "{:?} warning banner style",
            theme.mode(),
        );
        assert_ne!(
            ok_rendered.buffer[(ok_x, ok_y)].style(),
            warn_rendered.buffer[(warn_x, warn_y)].style(),
            "{:?} ok and warn banners should look distinct",
            theme.mode(),
        );
    }
}

#[test]
fn standalone_and_unreadable_chapters_and_open_inline_errors_render_cleanly() {
    use mkvtui::app::{Action, App, Direction};

    // 1. Standalone external chapters row shows `§+`, entries count, filename, `File` fact, and no `Options`.
    let valid_json = r#"{
        "files": [{"id": "f0", "fileName": "/dir/movie.mkv"}],
        "tracks": [
            {"id": "t0", "type": "video", "copy": true, "file": "f0"},
            {
                "id": "chapters",
                "type": "chapters",
                "copy": true,
                "entries": 8,
                "path": "/dir/ch2.xml",
                "name": "ch2.xml",
                "properties": {}
            }
        ]
    }"#;
    let state: mkvtui::model::State = serde_json::from_str(valid_json).expect("valid state");
    let mut app_valid = App::new(state.clone());
    app_valid.act(Action::MoveCursor(Direction::Down));
    let rendered = Preview::from_app(app_valid).render(130, 24);
    let text = rendered.lines().join("\n");
    assert!(
        text.contains("§+") && text.contains("chapters") && text.contains("8 entries") && text.contains("ch2.xml"),
        "expected standalone chapters row badges and name in:\n{text}"
    );
    assert!(
        text.contains("File") && text.contains("/dir/ch2.xml") && !text.contains("Options"),
        "expected File fact and omitted Options for standalone chapters in:\n{text}"
    );

    // 2. Unreadable standalone chapters row renders `unreadable` with alert style and `Error` in Details.
    let bad_json = r#"{
        "files": [{"id": "f0", "fileName": "/dir/movie.mkv"}],
        "tracks": [
            {
                "id": "chapters",
                "type": "chapters",
                "copy": true,
                "path": "/dir/missing.xml",
                "name": "missing.xml",
                "metadataUnread": "no such file",
                "properties": {}
            }
        ]
    }"#;
    let bad_state: mkvtui::model::State = serde_json::from_str(bad_json).expect("bad state");
    let theme = Theme::dark();
    let bad_rendered = Preview::new(bad_state).theme(theme).render(130, 24);
    let bad_lines = bad_rendered.lines();
    let row_y = find_row(&bad_lines, "unreadable") as u16;
    let cell_x = column_of(&bad_lines[row_y as usize], "unreadable").expect("unreadable cell") as u16;
    let base = ratatui::buffer::Cell::EMPTY.style();
    assert_eq!(
        bad_rendered.buffer[(cell_x, row_y)].style(),
        base.patch(theme.alert_mark(mkvtui::theme::CursorState::Focused)),
        "expected alert style on unreadable detail cell"
    );
    let bad_text = bad_lines.join("\n");
    assert!(
        bad_text.contains("Error") && bad_text.contains("no such file"),
        "expected Error detail in inspector:\n{bad_text}"
    );

    // 3. Open dialog renders inline error from fail_opening while keeping marks visible.
    let mut app = App::new(state);
    app.act(Action::Open);
    app.fail_opening("Only one external chapter file is allowed");
    let open_text = Preview::from_app(app).render(100, 24).lines().join("\n");
    assert!(
        open_text.contains("Only one external chapter file is allowed"),
        "expected inline open error in modal:\n{open_text}"
    );
}

#[test]
fn dialog_warning_uses_notice_with_triangle_and_error_uses_alert_with_cross() {
    use crossterm::event::{KeyCode, KeyModifiers};
    use mkvtui::app::{Action, App};

    let root = tempfile::tempdir().expect("tempdir");
    let existing = root.path().join("Film.mkv");
    std::fs::write(&existing, "existing").expect("existing destination");

    let mut state = sample_state();
    state.global.destination = existing.to_string_lossy().into_owned();

    let base = ratatui::buffer::Cell::EMPTY.style();
    for theme in [Theme::dark(), Theme::light(), Theme::plain()] {
        let mut app = App::new(state.clone());
        app.act(Action::EditDestination);

        let rendered = Preview::from_app(app).theme(theme).render(100, 24);
        let lines = rendered.lines();
        let warn_y = find_row(&lines, "▲ Film.mkv exists");
        let warn_x = column_of(&lines[warn_y], "▲").expect("triangle column") as u16;
        assert_eq!(
            rendered.buffer[(warn_x, warn_y as u16)].style(),
            base.patch(theme.notice()),
            "warning row should use theme.notice() in {:?}",
            theme.mode()
        );

        let mut err_app = App::new(state.clone());
        err_app.act(Action::EditDestination);
        err_app.key_in_saving(KeyCode::Up, KeyModifiers::NONE);
        for ch in "missing".chars() {
            err_app.key_in_saving(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        let err_rendered = Preview::from_app(err_app).theme(theme).render(100, 24);
        let err_lines = err_rendered.lines();
        let err_y = find_row(&err_lines, "× directory does not exist");
        let err_x = column_of(&err_lines[err_y], "×").expect("cross column") as u16;
        assert_eq!(
            err_rendered.buffer[(err_x, err_y as u16)].style(),
            base.patch(theme.alert_notice()),
            "blocking error row should use theme.alert_notice() in {:?}",
            theme.mode()
        );
    }
}
