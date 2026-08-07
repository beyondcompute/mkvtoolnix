//! A slice of the configuration as a text file, and back.
//!
//! What `$EDITOR` is handed and what comes back from it. Pure: state and schema
//! in, text out; text in, edits out. Nothing here knows about a terminal or a
//! client, which is what makes the whole round trip testable without either --
//! the part that cannot be tested is spawning the editor, and that is kept to
//! three lines somewhere else.
//!
//! Two shapes, and they are the two the keys offer: a **row**, which is every
//! property of one track, and a **column**, which is one property of every track
//! that has it. A table is good at neither -- one is too many fields for a line,
//! the other is twenty cells you have to walk to.
//!
//! Which properties exist, which apply to which kind of row, and what an enum's
//! values are all come from `merge.trackSchema`. Not a table kept here: that
//! would be a second copy of rules the core owns, and the guidance printed in
//! the file's own comments would drift away from what the core accepts.

use crate::model::{State, Track};
use crate::wire::Property;

/// One value a person changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub track: String,
    pub property: String,
    /// As typed, already checked against the property's kind. A JSON value
    /// rather than a string because that is what `merge.setTrack` takes, and
    /// converting here is where the kind is known.
    pub value: serde_json::Value,
}

/// Why a file could not be read back, in a sentence for the status line.
///
/// One error, not a list. The first mistake usually causes the rest, and a
/// status line is one line -- reporting "line 4: ..., line 9: ..., line 12: ..."
/// in eighty columns means reporting none of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub line: usize,
    pub says: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "line {}: {}", self.line, self.says)
    }
}

/// The comment marker, and the separator between an id and its value.
///
/// A full-line marker rather than a trailing one, and this is not a style
/// choice: a track name may contain `#` and `:` freely, so anything that reads a
/// comment out of the middle of a line eats names. Everything after the first
/// `:` is the value, verbatim.
const COMMENT: char = '#';

/// One property of every row that has it.
///
/// The rows come from the caller in the order the table shows them, so the file
/// reads down the screen -- someone editing the language column is looking at
/// the same sequence they were looking at a moment ago.
pub fn write_column(state: &State, property: &Property, tracks: &[&Track]) -> String {
    let mut out = String::new();

    out.push_str(&format!("{COMMENT} {} — one track per line.\n", property.label.to_lowercase()));
    out.push_str(&format!("{COMMENT} {}\n", allowed(property)));
    out.push_str(&format!("{COMMENT}\n{COMMENT} Lines starting with {COMMENT} are ignored.\n"));
    out.push_str(&format!("{COMMENT} Delete a line to leave that track as it is.\n{COMMENT}\n"));

    for track in tracks {
        out.push_str(&format!("{COMMENT} {}\n", context(state, track)));
        out.push_str(&format!("{}: {}\n", track.id, current(track, &property.key)));
    }

    out
}

/// Every property one row has, one per line.
pub fn write_row(state: &State, schema: &[Property], track: &Track) -> String {
    let mut out = String::new();

    out.push_str(&format!("{COMMENT} {}\n", context(state, track)));
    out.push_str(&format!("{COMMENT}\n{COMMENT} Lines starting with {COMMENT} are ignored.\n"));
    out.push_str(&format!("{COMMENT} Delete a line to leave that property as it is.\n{COMMENT}\n"));

    // Only what applies to this kind of row. A file offering `defaultDuration`
    // on an audio track is a file whose lines the core would decline one by one,
    // and reading the refusals afterwards is a poor substitute for not asking.
    for property in schema.iter().filter(|property| property.applies_to(&track.kind)) {
        out.push_str(&format!("{COMMENT} {}: {}\n", property.label, allowed(property)));
        out.push_str(&format!("{}: {}\n", property.key, current(track, &property.key)));
    }

    out
}

/// Reads a column back. `tracks` is what was written, so an id that was never
/// offered is refused rather than sent to the core to be refused there.
pub fn read_column(text: &str, property: &Property, tracks: &[&Track]) -> Result<Vec<Edit>, Problem> {
    let mut edits = Vec::new();
    let mut seen: Vec<&str> = Vec::new();

    for (number, key, value) in lines(text)? {
        let Some(track) = tracks.iter().find(|track| track.id == key) else {
            return Err(Problem { line: number, says: format!("{key} is not one of the tracks in this file") });
        };

        if seen.contains(&key.as_str()) {
            return Err(Problem { line: number, says: format!("{key} appears twice") });
        }
        seen.push(&track.id);

        // Unchanged is not an edit. Without this, opening a file and saving it
        // untouched would send a call per line and report a change that was not
        // one -- and the core would drop the step, leaving a key that did
        // nothing visible.
        if value == current(track, &property.key) {
            continue;
        }

        edits.push(Edit {
            track: track.id.clone(),
            property: property.key.clone(),
            value: typed(&value, property).map_err(|says| Problem { line: number, says })?,
        });
    }

    Ok(edits)
}

/// Reads a row back. The keys are property names this time, and only the ones
/// that apply to this row are accepted.
pub fn read_row(text: &str, schema: &[Property], track: &Track) -> Result<Vec<Edit>, Problem> {
    let mut edits = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    for (number, key, value) in lines(text)? {
        let Some(property) = schema.iter().find(|property| property.key == key) else {
            return Err(Problem { line: number, says: format!("there is no property called {key}") });
        };

        if !property.applies_to(&track.kind) {
            return Err(Problem { line: number, says: format!("{key} does not apply to a {} track", track.kind) });
        }

        if seen.contains(&key) {
            return Err(Problem { line: number, says: format!("{key} appears twice") });
        }
        seen.push(key.clone());

        if value == current(track, &property.key) {
            continue;
        }

        edits.push(Edit {
            track: track.id.clone(),
            property: property.key.clone(),
            value: typed(&value, property).map_err(|says| Problem { line: number, says })?,
        });
    }

    Ok(edits)
}

/// The lines that are not comments, split once at the first colon.
///
/// Numbered from one, and the number is the file's -- comments included -- so
/// the message names the line an editor would jump to.
fn lines(text: &str) -> Result<Vec<(usize, String, String)>, Problem> {
    let mut out = Vec::new();

    for (index, line) in text.lines().enumerate() {
        let number = index + 1;

        if line.trim().is_empty() || line.trim_start().starts_with(COMMENT) {
            continue;
        }

        let Some((key, value)) = line.split_once(':') else {
            return Err(Problem { line: number, says: "expected \"name: value\"".to_owned() });
        };

        // Trailing whitespace goes, which costs the ability to set a name ending
        // in a space and buys not being surprised by one you cannot see.
        out.push((number, key.trim().to_owned(), value.trim().to_owned()));
    }

    Ok(out)
}

/// What a property currently holds, spelled the way the file spells it.
///
/// One function for reading and one for writing would be one too many: the value
/// written into the file has to compare equal to the value read back out of an
/// untouched line, or every save would report edits nobody made.
pub fn current(track: &Track, key: &str) -> String {
    let stream = track.stream();
    let yes_no = |flag: bool| if flag { "yes" } else { "no" }.to_owned();
    let settings = &track.settings;

    match key {
        "name" => stream.map(|stream| stream.name().to_owned()).unwrap_or_default(),
        "language" => stream.map(|stream| stream.language().to_owned()).unwrap_or_default(),
        "default" => yes_no(stream.is_some_and(|stream| stream.default())),
        "forced" => yes_no(stream.is_some_and(|stream| stream.forced())),
        "enabled" => yes_no(stream.is_some_and(|stream| stream.enabled())),
        "hearingImpaired" => yes_no(settings.hearing_impaired),
        "visualImpaired" => yes_no(settings.visual_impaired),
        "textDescriptions" => yes_no(settings.text_descriptions),
        "original" => yes_no(settings.original),
        "commentary" => yes_no(settings.commentary),
        "compression" => settings.compression.clone(),
        "tags" => settings.tags.clone(),
        "delay" => settings.delay.clone(),
        "stretchBy" => settings.stretch_by.clone(),
        "characterSet" => settings.character_set.clone(),
        "defaultDuration" => settings.default_duration.clone(),
        // A property this front-end has not heard of. Written blank rather than
        // omitted, so a newer core's field is at least visible and editable.
        _ => String::new(),
    }
}

/// A typed value from what was typed, or why it will not do.
fn typed(value: &str, property: &Property) -> Result<serde_json::Value, String> {
    match property.kind.as_str() {
        "bool" => match value.to_lowercase().as_str() {
            "yes" | "true" | "on" | "1" => Ok(serde_json::Value::Bool(true)),
            "no" | "false" | "off" | "0" => Ok(serde_json::Value::Bool(false)),
            _ => Err(format!("{value:?} is not yes or no")),
        },

        "enum" if !property.choices.contains(&value.to_owned()) => {
            Err(format!("{value:?} is not one of {}", property.choices.join(", ")))
        }

        "unsigned" => value
            .parse::<u64>()
            .map(|number| serde_json::Value::Number(number.into()))
            .map_err(|_| format!("{value:?} is not a whole number")),

        // Strings, languages and the enums that passed. A language is checked by
        // the core, which round-trips every tag through `language_c` -- guessing
        // here would be a second, worse copy of that.
        _ => Ok(serde_json::Value::String(value.to_owned())),
    }
}

/// The one-line note above a value, saying what it may be.
fn allowed(property: &Property) -> String {
    match property.kind.as_str() {
        "bool" => "yes or no".to_owned(),
        "enum" => property.choices.join(" | "),
        "language" => "a language tag, like en or de".to_owned(),
        "unsigned" => "a whole number".to_owned(),
        _ => "text; leave it empty for none".to_owned(),
    }
}

/// Which row this is, for someone who cannot see the table any more.
fn context(state: &State, track: &Track) -> String {
    let mut said = format!("{} · {}", track.id, state.describe_track(track));

    let detail = state.detail_of(track);
    if !detail.is_empty() {
        said.push_str(&format!(" · {detail}"));
    }

    if let Some(file) = state.source_of(track) {
        let name = file.file_name.rsplit('/').next().unwrap_or(&file.file_name);
        said.push_str(&format!(" · {name}"));
    }

    said
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Vec<Property> {
        serde_json::from_str(
            r#"[{"key":"name","label":"Track name","kind":"string","appliesTo":["audio","video","subtitles"]},
                {"key":"language","label":"Language","kind":"language","appliesTo":["audio","video","subtitles"]},
                {"key":"commentary","label":"Commentary","kind":"bool","appliesTo":["audio","video","subtitles"]},
                {"key":"compression","label":"Compression","kind":"enum","choices":["default","none","zlib"],
                 "appliesTo":["audio","video","subtitles"]},
                {"key":"characterSet","label":"Character set","kind":"string","appliesTo":["subtitles","chapters"]}]"#,
        )
        .expect("the fixture schema should parse")
    }

    fn state() -> State {
        serde_json::from_str(
            r#"{"global":{},"files":[{"id":"f0","fileName":"/media/Show.S01E01.mkv"}],
                "tracks":[
                  {"id":"t0","type":"audio","codec":"AC-3","file":"f0","language":"en","name":"","copy":true},
                  {"id":"t1","type":"subtitles","codec":"SubRip/SRT","file":"f0","language":"de",
                   "name":"Forced: signs #2","copy":true,"characterSet":"UTF-8"}]}"#,
        )
        .expect("the fixture should parse")
    }

    fn property(key: &str) -> Property {
        schema().into_iter().find(|property| property.key == key).expect("no such fixture property")
    }

    #[test]
    fn a_column_untouched_is_no_edits_at_all() {
        // The round trip that matters most: open it, save it, change nothing.
        // If write and read disagree by so much as a space, every save reports
        // edits nobody made -- and each of those is a call and an undo step.
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();
        let language = property("language");

        let text = write_column(&state, &language, &tracks);
        assert_eq!(read_column(&text, &language, &tracks), Ok(vec![]), "an untouched file reported edits");
    }

    #[test]
    fn a_name_may_contain_the_comment_marker_and_a_colon() {
        // The reason context lives on its own lines rather than trailing the
        // value. "Forced: signs #2" is a name somebody would really write, and a
        // parser that read a trailing comment or split on the last colon would
        // quietly truncate it.
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();
        let name = property("name");

        let text = write_column(&state, &name, &tracks);
        assert_eq!(read_column(&text, &name, &tracks), Ok(vec![]), "a name with # and : did not survive");

        let changed = text.replace("t1: Forced: signs #2", "t1: Still: awkward #1");
        assert_eq!(
            read_column(&changed, &name, &tracks),
            Ok(vec![Edit { track: "t1".into(), property: "name".into(), value: "Still: awkward #1".into() }]),
            "the value is everything after the first colon"
        );
    }

    #[test]
    fn a_deleted_line_leaves_that_track_alone() {
        // Which is the only way to narrow an edit to a few rows. Read as "clear
        // it" instead, deleting the rows you did not care about would blank
        // every name in the file.
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();
        let language = property("language");

        let edits = read_column("t0: fr", &language, &tracks).expect("should read");
        assert_eq!(edits.len(), 1, "a file naming one track should edit one track");
        assert_eq!(edits[0].track, "t0");
    }

    #[test]
    fn what_will_not_do_is_refused_whole_and_says_which_line() {
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();

        let refusals = [
            ("t0: yes\nt9: no\n", property("commentary"), 2, "t9"),
            ("t0: maybe\n", property("commentary"), 1, "yes or no"),
            ("t0: gzip\n", property("compression"), 1, "default, none, zlib"),
            ("t0: en\nt0: de\n", property("language"), 2, "twice"),
            ("t0 en\n", property("language"), 1, "expected"),
        ];

        for (text, property, line, says) in refusals {
            let problem = read_column(text, &property, &tracks).expect_err(&format!("{text:?} was accepted"));
            assert_eq!(problem.line, line, "wrong line for {text:?}");
            assert!(problem.says.contains(says), "{text:?} said {:?}, wanted {says:?}", problem.says);
        }
    }

    #[test]
    fn a_row_is_offered_only_the_properties_it_can_have() {
        // characterSet is for subtitles and chapters. Offered on the audio track
        // it would be a line the core declines, and a file full of lines that do
        // nothing teaches people to ignore the file.
        let state = state();
        let schema = schema();

        let audio = write_row(&state, &schema, &state.tracks[0]);
        assert!(!audio.contains("characterSet"), "audio was offered a subtitles property:\n{audio}");

        let subs = write_row(&state, &schema, &state.tracks[1]);
        assert!(subs.contains("characterSet: UTF-8"), "subtitles were not offered theirs:\n{subs}");

        // And refused on the way back in, rather than sent to be refused.
        let problem = read_row("characterSet: UTF-8\n", &schema, &state.tracks[0]).expect_err("accepted");
        assert!(problem.says.contains("does not apply"), "{:?}", problem.says);
    }

    #[test]
    fn the_file_says_what_a_value_may_be() {
        // The guidance comes from the schema, so it cannot drift from what the
        // core accepts -- which is the whole reason the schema is fetched rather
        // than written down on this side.
        let state = state();
        let text = write_row(&state, &schema(), &state.tracks[0]);

        assert!(text.contains("default | none | zlib"), "an enum did not list its choices:\n{text}");
        assert!(text.contains("yes or no"), "a flag did not say what it takes:\n{text}");
        assert!(text.contains("Show.S01E01.mkv"), "the row does not say which file it came from:\n{text}");
    }

    #[test]
    fn every_property_the_schema_names_can_be_read() {
        // `current` is a match, and a match with a fallback arm cannot tell a
        // property it has not heard of from one somebody forgot to add. The five
        // that used to be reported and the eleven that were not are all here, so
        // a spelling mistake in one of the keys shows up as a blank value.
        let state: State = serde_json::from_str(
            r#"{"global":{},"files":[],"tracks":[{"id":"t0","type":"subtitles","copy":true,
                 "name":"n","language":"de","default":true,"forced":true,"enabled":true,
                 "hearingImpaired":true,"visualImpaired":true,"textDescriptions":true,
                 "original":true,"commentary":true,"compression":"zlib","tags":"t.xml",
                 "delay":"-150ms","stretchBy":"1.001","characterSet":"UTF-8","defaultDuration":"25p"}]}"#,
        )
        .expect("the fixture should parse");

        for key in [
            "name",
            "language",
            "default",
            "forced",
            "enabled",
            "hearingImpaired",
            "visualImpaired",
            "textDescriptions",
            "original",
            "commentary",
            "compression",
            "tags",
            "delay",
            "stretchBy",
            "characterSet",
            "defaultDuration",
        ] {
            assert!(!current(&state.tracks[0], key).is_empty(), "{key} reads as nothing");
        }
    }
}
