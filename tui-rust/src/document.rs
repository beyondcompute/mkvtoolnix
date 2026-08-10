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

/// A heading nobody can miss. For a column, and only for a column.
///
/// A column needs it: every line is `t3: yes`, five of the sixteen properties
/// render exactly alike, and there is nothing else on screen saying which one you
/// are looking at. A row does not -- its lines are named, `language:` and
/// `commentary:` -- and neither do chapters, whose lines say `CHAPTER01=`. A box
/// round those is shouting something already obvious.
///
/// Sized to what it holds rather than fixed, so a long label is not framed by a
/// box narrower than itself.
fn banner(title: &str) -> String {
    let title = title.to_uppercase();
    let rule: String = std::iter::repeat_n(COMMENT, (title.chars().count() + 4).max(34)).collect();

    format!("{rule}\n{COMMENT} {title}\n{rule}\n\n")
}

/// The one column that is not a `merge.setTrack` property.
///
/// Whether a row goes into the output at all is `merge.setCopy`: a different call,
/// with rules of its own -- excluding a parent excludes what is appended to it,
/// and the answer comes back as the *effective* value rather than the one asked
/// for. So it is not in `merge.trackSchema` and cannot be.
///
/// It is still the most useful column to edit in bulk, which is why it is here
/// rather than left out: dropping every tags row, or keeping four subtitle tracks
/// out of nine, is one pass down a file and a dozen keystrokes otherwise. And it
/// is the one property *every* kind of row has -- a chapters row, a tags row and
/// an attachment have nothing else.
///
/// Synthesised rather than faked into the schema: the schema is the core's answer
/// about what setTrack writes, and adding a row to it here would make it a lie.
pub fn the_copy_column() -> Property {
    Property {
        key: "copy".to_owned(),
        label: "Keep in the output".to_owned(),
        kind: "bool".to_owned(),
        applies_to: [
            "video",
            "audio",
            "subtitles",
            "buttons",
            "chapters",
            "tags",
            "global-tags",
            "attachment",
        ]
        .iter()
        .map(|kind| (*kind).to_owned())
        .collect(),
        choices: Vec::new(),
        skip_when_appended: false,
        // A tick needs no description of its values.
        hint: String::new(),
    }
}

/// One property of every row that has it.
///
/// The rows come from the caller in the order the table shows them, so the file
/// reads down the screen -- someone editing the language column is looking at
/// the same sequence they were looking at a moment ago.
pub fn write_column(state: &State, property: &Property, tracks: &[&Track]) -> String {
    let mut out = String::new();

    out.push_str(&banner(&property.label));
    out.push_str(&format!(
        "{COMMENT} One track per line. {}.\n",
        allowed(property)
    ));
    out.push_str(&format!(
        "{COMMENT} Lines starting with {COMMENT} are ignored.\n"
    ));
    out.push_str(&format!(
        "{COMMENT} Delete a line to leave that track as it is.\n"
    ));

    for track in tracks {
        out.push('\n');
        out.push_str(&format!("{COMMENT} {}\n", context(state, track)));
        out.push_str(&format!(
            "{}: {}\n",
            track.id,
            current(track, &property.key)
        ));
    }

    out
}

/// Every property one row has, one per line.
pub fn write_row(state: &State, schema: &[Property], track: &Track) -> String {
    let mut out = String::new();

    out.push_str(&format!("{COMMENT} {}\n", context(state, track)));
    out.push_str(&format!(
        "{COMMENT} Lines starting with {COMMENT} are ignored.\n"
    ));
    out.push_str(&format!(
        "{COMMENT} Delete a line to leave that property as it is.\n"
    ));

    // A path is not offered. Every other line here is a *value*, which a text
    // editor is good at; a path is a reference to a file that has to exist, with
    // nothing to complete against in a buffer and no complaint until mux time --
    // the core stores free text as typed, so a mistyped tags file reaches mkvmerge
    // and fails there.
    //
    // Left out silently, and that was a decision taken twice. The file did say
    // "Not here: Tags file", on the reasoning that a document claiming to hold
    // every property should name the gap -- but these files are already dense with
    // comments, three headers and one per property, and a line about something
    // absent is the least useful of them. Reading back still refuses a path line
    // with the reason, which is where somebody who wants one finds out.
    //
    // Which properties those are comes from the core's own table (`kind: "path"`),
    // not from a list of keys here. Today it is a track's tags file; the global
    // schema has two more.
    //
    // Only what applies to this kind of row. A file offering `defaultDuration`
    // on an audio track is a file whose lines the core would decline one by one,
    // and reading the refusals afterwards is a poor substitute for not asking.
    for property in schema
        .iter()
        .filter(|property| property.applies_to(&track.kind) && !property.is_a_path())
    {
        out.push('\n');
        out.push_str(&format!(
            "{COMMENT} {} — {}\n",
            property.label,
            allowed(property)
        ));
        out.push_str(&format!(
            "{}: {}\n",
            property.key,
            current(track, &property.key)
        ));
    }

    out
}

/// Reads a column back. `tracks` is what was written, so an id that was never
/// offered is refused rather than sent to the core to be refused there.
pub fn read_column(
    text: &str,
    property: &Property,
    tracks: &[&Track],
) -> Result<Vec<Edit>, Problem> {
    let mut edits = Vec::new();
    let mut seen: Vec<&str> = Vec::new();

    for (number, key, value) in lines(text)? {
        let Some(track) = tracks.iter().find(|track| track.id == key) else {
            return Err(Problem {
                line: number,
                says: format!("{key} is not one of the tracks in this file"),
            });
        };

        if seen.contains(&key.as_str()) {
            return Err(Problem {
                line: number,
                says: format!("{key} appears twice"),
            });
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
            return Err(Problem {
                line: number,
                says: format!("there is no property called {key}"),
            });
        };

        if !property.applies_to(&track.kind) {
            return Err(Problem {
                line: number,
                says: format!("{key} does not apply to a {} track", track.kind),
            });
        }

        // Refused, because it was not offered. Accepting a line the document does
        // not write would be the worse half of both answers: a path typed here gets
        // no completion and no check, and the first complaint would come from
        // mkvmerge at mux time. Said as a refusal with the reason rather than
        // ignored, so a line someone deliberately added does not vanish in silence.
        if property.is_a_path() {
            return Err(Problem {
                line: number,
                says: format!("{key} is a path, and this file does not set paths"),
            });
        }

        if seen.contains(&key) {
            return Err(Problem {
                line: number,
                says: format!("{key} appears twice"),
            });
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

/// A file's chapters as the simple format, with what flattening cost in comments.
///
/// The core answers every chapter -- nested, hidden and disabled ones included,
/// which `mkvextract` drops -- and each becomes an ordinary line here. So nothing
/// disappears; what is lost is the *structure*, and the comments say which
/// structure, beside the chapter it belonged to.
///
/// The comments are ours and never leave this side. mkvmerge's simple parser
/// accepts nothing but `CHAPTERxx=` and `CHAPTERxxNAME=` lines, and does not even
/// recognise a file that starts with anything else -- so [`read_chapters`] writes
/// a clean one and that is what `--chapters` is given.
pub fn write_chapters(chapters: &[crate::wire::Chapter], editions: u32) -> String {
    let mut out = String::new();

    out.push_str(&format!(
        "{COMMENT} Chapters — {}\n",
        match chapters.len() {
            0 => "none yet, add them below.".to_owned(),
            1 => "1 of them.".to_owned(),
            many => format!("{many} of them."),
        }
    ));
    out.push_str(&format!(
        "{COMMENT} A flat list: one time, one name, in order.\n"
    ));

    // Said once at the top when it applies, because an edition is a property of
    // the file rather than of any one chapter -- there is no line to put it
    // beside.
    if editions > 1 {
        out.push_str(&format!(
            "{COMMENT}\n{COMMENT} The file has {editions} editions, and this list is all of them\n\
             {COMMENT} together. Saving keeps one.\n"
        ));
    }

    out.push_str(&format!(
        "{COMMENT}\n{COMMENT} Lines starting with {COMMENT} are notes, and are not saved.\n"
    ));
    out.push_str(&format!(
        "{COMMENT} Delete every line to keep the chapters as they are.\n"
    ));

    for (index, chapter) in chapters.iter().enumerate() {
        out.push('\n');

        // What this chapter was, above it. Each of these is something the flat
        // format cannot express, so each is something saving gives up -- and the
        // chapter itself is here either way, which is the difference from what
        // mkvextract would have handed over.
        if let Some(parent) = chapter
            .nested_under
            .as_deref()
            .filter(|parent| !parent.is_empty())
        {
            out.push_str(&format!("{COMMENT} was inside \"{parent}\"\n"));
        }
        if chapter.hidden {
            out.push_str(&format!("{COMMENT} was hidden\n"));
        }
        if chapter.disabled {
            out.push_str(&format!("{COMMENT} was disabled\n"));
        }
        for named in &chapter.also_called {
            out.push_str(&format!(
                "{COMMENT} was also \"{}\" in {}\n",
                named.name, named.language
            ));
        }

        // Numbered from one and renumbered on the way out, so inserting a chapter
        // in the middle does not mean renumbering by hand. mkvmerge ignores the
        // number -- it reads the pairs in order -- but a person does not.
        out.push_str(&format!("CHAPTER{:02}={}\n", index + 1, chapter.at));
        out.push_str(&format!("CHAPTER{:02}NAME={}\n", index + 1, chapter.name));
    }

    out
}

/// Reads them back as a clean simple file, or says which line will not do.
///
/// The answer is the text to hand to `--chapters`: comments gone, renumbered from
/// one. Empty when every line was deleted, which means "leave them alone" -- the
/// same rule a deleted line has everywhere else here.
///
/// The pairing rule is mkvmerge's: a timestamp line, then a name line, repeating.
/// Its own parser is stricter about the timestamp than this is, so a value that
/// looks right here and not to mkvmerge is refused at mux time rather than now --
/// worth knowing, and not worth a second copy of its regular expression.
pub fn read_chapters(text: &str) -> Result<String, Problem> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;

    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let line = line.trim();

        if line.is_empty() || line.starts_with(COMMENT) {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            return Err(Problem {
                line: number,
                says: "expected CHAPTER01=00:00:00.000".to_owned(),
            });
        };

        let key = key.trim().to_uppercase();

        match (&pending, key.ends_with("NAME")) {
            // A name with no time before it.
            (None, true) => {
                return Err(Problem {
                    line: number,
                    says: "a name with no time before it".to_owned(),
                });
            }

            // Two times in a row: the first has no name.
            (Some((was, _)), false) => {
                return Err(Problem {
                    line: *was,
                    says: "this chapter has a time but no name".to_owned(),
                });
            }

            (None, false) => {
                let at = value.trim();
                if !looks_like_a_time(at) {
                    return Err(Problem {
                        line: number,
                        says: format!("{at:?} is not a time like 00:01:30.000"),
                    });
                }
                pending = Some((number, at.to_owned()));
            }

            (Some((_, at)), true) => {
                // Not trimmed at the end for a reason the others are: a chapter
                // name is the last thing on its line and leading spaces in it
                // would be invisible, so only the leading ones go with the line's
                // own indentation.
                pairs.push((at.clone(), value.trim_start().to_owned()));
                pending = None;
            }
        }
    }

    if let Some((number, _)) = pending {
        return Err(Problem {
            line: number,
            says: "this chapter has a time but no name".to_owned(),
        });
    }

    let mut out = String::new();
    for (index, (at, name)) in pairs.iter().enumerate() {
        out.push_str(&format!("CHAPTER{:02}={at}\n", index + 1));
        out.push_str(&format!("CHAPTER{:02}NAME={name}\n", index + 1));
    }

    Ok(out)
}

/// The chapters to hand over, or `None` when nothing about them changed.
///
/// Takes what was handed to the editor as well as what came back, and compares
/// the *clean* forms of the two: the notes are not part of what is saved, so
/// reflowing or deleting one is not a change. Only the chapters are.
///
/// This decision lives here rather than at the call site because the call site is
/// the one place a test cannot reach -- and it is the decision that was missing.
/// Opening the editor and quitting with `:wq` replaced a file's chapters with a
/// copy of themselves: the row unticked, the status line announcing it, and
/// nothing in the output different. `read_column` had the rule from the start;
/// this did not.
///
/// `None` also for a file with every line deleted, which means leave them alone.
pub fn chapters_changed(handed_over: &str, saved: &str) -> Result<Option<String>, Problem> {
    let clean = read_chapters(saved)?;

    if clean.is_empty() {
        return Ok(None);
    }

    // The original read through the same parser rather than trusted: what was
    // handed over is text this module wrote, and comparing a rendering with a
    // parse is how two things that mean the same come to look different.
    let was = read_chapters(handed_over).unwrap_or_default();

    Ok((clean != was).then_some(clean))
}

/// `HH:MM:SS.mmm`, loosely: hours and fractions may be any length, which is what
/// mkvmerge's own expression allows.
fn looks_like_a_time(value: &str) -> bool {
    let (rest, fraction) = value.split_once('.').unwrap_or((value, "0"));
    let parts: Vec<&str> = rest.split(':').collect();

    parts.len() == 3
        && !fraction.is_empty()
        && fraction.chars().all(|c| c.is_ascii_digit())
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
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
            return Err(Problem {
                line: number,
                says: "expected \"name: value\"".to_owned(),
            });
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
        // Not a setTrack property; see `the_copy_column`. Read from the row rather
        // than from `settings`, which holds what setTrack writes.
        "copy" => yes_no(track.copy),
        "name" => stream
            .map(|stream| stream.name().to_owned())
            .unwrap_or_default(),
        "language" => stream
            .map(|stream| stream.language().to_owned())
            .unwrap_or_default(),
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

        "enum" if !property.choices.contains(&value.to_owned()) => Err(format!(
            "{value:?} is not one of {}",
            property.choices.join(", ")
        )),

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
    // The core's own words first, where it has any. `delay`, `stretchBy` and
    // `defaultDuration` are all `kind: "string"`, and each has a syntax mkvmerge
    // defines -- so the generic phrasing below described none of them: "text; leave
    // it empty for none" over a field that wants `-200`, or `25/24`, or `25p`.
    //
    // Not written here, because the syntax is mkvmerge's and a copy of it on this
    // side would drift from the option that has to accept it.
    if !property.hint.is_empty() {
        return property.hint.clone();
    }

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
                {"key":"default","label":"Default track","kind":"bool","appliesTo":["audio","video","subtitles"]},
                {"key":"characterSet","label":"Character set","kind":"string","appliesTo":["subtitles","chapters"]},
                {"key":"tags","label":"Tags file","kind":"path","appliesTo":["audio","video","subtitles"]},
                {"key":"delay","label":"Delay (ms)","kind":"string","appliesTo":["audio","video","subtitles"],
                 "hint":"milliseconds, may be negative or fractional (e.g. -200)"}]"#,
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
        schema()
            .into_iter()
            .find(|property| property.key == key)
            .expect("no such fixture property")
    }

    #[test]
    fn a_property_with_a_syntax_says_what_it_is_rather_than_that_it_is_text() {
        // `delay`, `stretchBy` and `defaultDuration` are all `kind: "string"`, and
        // each has a syntax mkvmerge defines. The generic phrasing described none of
        // them: "text; leave it empty for none" over a field that wants `-200`, or
        // `25/24`, or `25p` -- which is a hint that costs a line and teaches nothing.
        //
        // The words are the core's, from `doc/man/mkvmerge.xml`, because the syntax
        // is mkvmerge's: a copy on this side would drift from the option that has to
        // accept it.
        let state = state();
        let track = state.tracks.first().expect("a track");
        let written = write_row(&state, &schema(), track);

        assert!(
            written
                .contains("# Delay (ms) — milliseconds, may be negative or fractional (e.g. -200)"),
            "the core's own wording did not reach the file:\n{written}"
        );
        assert!(
            !written.contains("# Delay (ms) — text"),
            "delay is still described as text:\n{written}"
        );

        // And a property with nothing to add still gets the generic phrasing, or the
        // hint would have to be filled in for all sixteen to say the obvious.
        assert!(
            written.contains("# Track name — text; leave it empty for none"),
            "a plain string lost its wording"
        );
        assert!(
            written.contains("# Language — a language tag"),
            "a kind that speaks for itself was overridden"
        );
    }

    #[test]
    fn a_path_is_not_offered_in_a_document_and_not_taken_from_one() {
        // Every other line here is a value, which a text editor is good at. A path
        // is a reference to a file that must exist: there is nothing to complete
        // against in a buffer, the core stores free text as typed, and the first
        // complaint about a mistyped one comes from mkvmerge at mux time.
        //
        // Which properties are paths comes from the core's table -- `kind: "path"`,
        // which is `tags` on a track and two more among the globals -- so this side
        // does not keep a list of keys that would be wrong the first time one is
        // added.
        let state = state();
        let track = state.tracks.first().expect("a track");
        let written = write_row(&state, &schema(), track);

        assert!(
            !written.contains("\ntags:"),
            "the tags path was offered as a line:\n{written}"
        );
        assert!(
            written.contains("name:"),
            "the fixture writes nothing at all, so this proves nothing"
        );

        // And refused on the way back, because it was not offered. Ignoring it
        // would be the worse half of both answers -- the line looks accepted and
        // nothing happens.
        let refused = read_row("tags: /tmp/whatever.xml\n", &schema(), track)
            .expect_err("a path should be refused");

        assert!(
            refused.says.contains("does not set paths"),
            "unexpected refusal: {}",
            refused.says
        );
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
        assert_eq!(
            read_column(&text, &language, &tracks),
            Ok(vec![]),
            "an untouched file reported edits"
        );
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
        assert_eq!(
            read_column(&text, &name, &tracks),
            Ok(vec![]),
            "a name with # and : did not survive"
        );

        let changed = text.replace("t1: Forced: signs #2", "t1: Still: awkward #1");
        assert_eq!(
            read_column(&changed, &name, &tracks),
            Ok(vec![Edit {
                track: "t1".into(),
                property: "name".into(),
                value: "Still: awkward #1".into()
            }]),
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
        assert_eq!(
            edits.len(),
            1,
            "a file naming one track should edit one track"
        );
        assert_eq!(edits[0].track, "t0");
    }

    #[test]
    fn what_will_not_do_is_refused_whole_and_says_which_line() {
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();

        let refusals = [
            ("t0: yes\nt9: no\n", property("commentary"), 2, "t9"),
            ("t0: maybe\n", property("commentary"), 1, "yes or no"),
            (
                "t0: gzip\n",
                property("compression"),
                1,
                "default, none, zlib",
            ),
            ("t0: en\nt0: de\n", property("language"), 2, "twice"),
            ("t0 en\n", property("language"), 1, "expected"),
        ];

        for (text, property, line, says) in refusals {
            let problem =
                read_column(text, &property, &tracks).expect_err(&format!("{text:?} was accepted"));
            assert_eq!(problem.line, line, "wrong line for {text:?}");
            assert!(
                problem.says.contains(says),
                "{text:?} said {:?}, wanted {says:?}",
                problem.says
            );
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
        assert!(
            !audio.contains("characterSet"),
            "audio was offered a subtitles property:\n{audio}"
        );

        let subs = write_row(&state, &schema, &state.tracks[1]);
        assert!(
            subs.contains("characterSet: UTF-8"),
            "subtitles were not offered theirs:\n{subs}"
        );

        // And refused on the way back in, rather than sent to be refused.
        let problem =
            read_row("characterSet: UTF-8\n", &schema, &state.tracks[0]).expect_err("accepted");
        assert!(
            problem.says.contains("does not apply"),
            "{:?}",
            problem.says
        );
    }

    #[test]
    fn a_document_says_what_it_is_at_the_top() {
        // Because it did not, and that was the complaint: in an editor full of
        // `t3: yes` lines there was nothing saying *which* property you were
        // looking at, and five of the sixteen render exactly alike.
        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();

        let text = write_column(&state, &property("default"), &tracks);
        assert!(
            text.contains("# DEFAULT TRACK"),
            "a column does not name itself:\n{text}"
        );
        assert!(
            text.starts_with("####"),
            "the heading is not the first thing:\n{text}"
        );

        // A column only. A row's lines are named -- `language:`, `commentary:` --
        // and chapters say `CHAPTER01=`, so a box round either is shouting
        // something already obvious.
        assert!(
            !write_row(&state, &schema(), &state.tracks[0]).contains("####"),
            "a row was given a banner"
        );
        assert!(
            !write_chapters(&[], 1).contains("####"),
            "the chapters were given a banner"
        );
        assert!(
            write_chapters(&[], 1).contains("Chapters"),
            "the chapters do not say what they are"
        );

        // Wide enough for what it holds, rather than a fixed box a long label
        // hangs out of.
        let long = write_column(&state, &the_copy_column(), &tracks);
        let rule = long.lines().next().unwrap_or_default();
        assert!(
            rule.chars().count() >= "# KEEP IN THE OUTPUT".len(),
            "the heading is wider than its rule:\n{long}"
        );
    }

    #[test]
    fn the_copy_column_is_offered_even_though_it_is_not_a_schema_property() {
        // Keeping a row is merge.setCopy, not merge.setTrack, so it is not in the
        // schema and cannot be. It is still the most useful column to edit in
        // bulk, and the only property every kind of row has.
        let copy = the_copy_column();

        for kind in [
            "video",
            "audio",
            "subtitles",
            "chapters",
            "tags",
            "global-tags",
            "attachment",
        ] {
            assert!(copy.applies_to(kind), "copy should apply to a {kind} row");
        }

        let state = state();
        let tracks: Vec<&Track> = state.tracks.iter().collect();
        let text = write_column(&state, &copy, &tracks);

        assert!(
            text.contains("t0: yes"),
            "a kept row should read as yes:\n{text}"
        );
        assert_eq!(
            read_column(&text, &copy, &tracks),
            Ok(vec![]),
            "an untouched copy column reported edits"
        );

        let dropped =
            read_column(&text.replace("t0: yes", "t0: no"), &copy, &tracks).expect("should read");
        assert_eq!(
            dropped,
            vec![Edit {
                track: "t0".into(),
                property: "copy".into(),
                value: false.into()
            }],
            "unticking a row did not read back"
        );
    }

    #[test]
    fn the_file_says_what_a_value_may_be() {
        // The guidance comes from the schema, so it cannot drift from what the
        // core accepts -- which is the whole reason the schema is fetched rather
        // than written down on this side.
        let state = state();
        let text = write_row(&state, &schema(), &state.tracks[0]);

        assert!(
            text.contains("default | none | zlib"),
            "an enum did not list its choices:\n{text}"
        );
        assert!(
            text.contains("yes or no"),
            "a flag did not say what it takes:\n{text}"
        );
        assert!(
            text.contains("Show.S01E01.mkv"),
            "the row does not say which file it came from:\n{text}"
        );
    }

    fn a_rich_set() -> Vec<crate::wire::Chapter> {
        serde_json::from_str(
            r#"[{"at":"00:00:00.000","name":"Part one","edition":0,
                 "alsoCalled":[{"language":"de","name":"Teil eins"}]},
                {"at":"00:00:00.100","name":"A scene inside it","edition":0,"nestedUnder":"Part one"},
                {"at":"00:00:00.500","name":"Hidden","edition":0,"hidden":true}]"#,
        )
        .expect("the fixture chapters should parse")
    }

    #[test]
    fn every_chapter_survives_flattening_and_the_notes_say_what_did_not() {
        // The whole reason the core answers all of them: mkvextract's writer would
        // have handed over one of these three, with the nested one and the hidden
        // one simply gone. Here all three are ordinary lines somebody can edit,
        // and what they *were* is a note above each.
        let text = write_chapters(&a_rich_set(), 1);

        assert!(
            text.contains("CHAPTER02=00:00:00.100"),
            "the nested chapter is not a line:\n{text}"
        );
        assert!(
            text.contains("CHAPTER03=00:00:00.500"),
            "the hidden chapter is not a line:\n{text}"
        );
        assert!(
            text.contains("was inside \"Part one\""),
            "nothing says the second was nested:\n{text}"
        );
        assert!(
            text.contains("was hidden"),
            "nothing says the third was hidden:\n{text}"
        );
        assert!(
            text.contains("was also \"Teil eins\" in de"),
            "the second name is not mentioned:\n{text}"
        );

        // And every one of them comes back out, because the notes are ours.
        let clean = read_chapters(&text).expect("what was written should read back");
        assert_eq!(clean.lines().count(), 6, "expected three pairs:\n{clean}");
        assert!(
            !clean.contains(COMMENT),
            "a note reached the file mkvmerge reads:\n{clean}"
        );
        assert!(
            clean.starts_with("CHAPTER01=00:00:00.000"),
            "not a simple file:\n{clean}"
        );
    }

    #[test]
    fn saving_without_changing_anything_changes_nothing() {
        // The comparison the caller makes to decide nothing happened, and the
        // reason it compares the *clean* forms rather than the text: the notes
        // are not part of what is saved, so reflowing one is not a change.
        //
        // Without this, opening the editor and quitting with :wq replaced a
        // file's chapters with a copy of themselves -- the row unticked, the
        // status line announcing it, and nothing in the output different.
        let text = write_chapters(&a_rich_set(), 1);

        assert_eq!(
            chapters_changed(&text, &text),
            Ok(None),
            "saving it untouched read as a change"
        );

        // A note edited, or one deleted: still not a change. The notes are not
        // part of what is saved.
        let fiddled = text
            .replace("# was hidden\n", "")
            .replace("was inside", "WAS INSIDE");
        assert_eq!(
            chapters_changed(&text, &fiddled),
            Ok(None),
            "editing a note read as a change"
        );

        // Every line deleted means leave them alone.
        assert_eq!(
            chapters_changed(&text, "# nothing left"),
            Ok(None),
            "an emptied file read as a change"
        );

        // A chapter renamed: a change, and what comes back is the clean file.
        let renamed = chapters_changed(&text, &text.replace("Part one", "Part 1"))
            .expect("should read")
            .expect("renaming a chapter should be a change");
        assert!(
            renamed.contains("CHAPTER01NAME=Part 1"),
            "the new name is not in what would be saved:\n{renamed}"
        );
        assert!(
            !renamed.contains(COMMENT),
            "a note reached the file mkvmerge reads:\n{renamed}"
        );
    }

    #[test]
    fn a_chapter_added_in_the_middle_is_renumbered() {
        // mkvmerge ignores the numbers -- it reads the pairs in order -- but a
        // person does not, and renumbering by hand after inserting one is exactly
        // the tedium this feature exists to remove.
        let typed = "CHAPTER01=00:00:00.000\nCHAPTER01NAME=First\n\
                     CHAPTER01=00:00:05.000\nCHAPTER01NAME=Inserted\n\
                     CHAPTER02=00:00:10.000\nCHAPTER02NAME=Second\n";

        let clean = read_chapters(typed).expect("should read");
        assert!(
            clean.contains("CHAPTER02=00:00:05.000"),
            "the inserted chapter was not renumbered:\n{clean}"
        );
        assert!(
            clean.contains("CHAPTER03=00:00:10.000"),
            "the one after it was not renumbered:\n{clean}"
        );
    }

    #[test]
    fn every_line_deleted_means_leave_them_alone() {
        // The same rule as everywhere else here. Read as "no chapters at all" it
        // would be a way to wipe them by pressing a key and quitting the editor
        // with a stray :%d.
        assert_eq!(read_chapters("# only notes left\n"), Ok(String::new()));
    }

    #[test]
    fn a_chapter_file_that_will_not_do_says_which_line() {
        let refusals = [
            ("CHAPTER01=00:00:00.000\n", 1, "no name"),
            ("CHAPTER01NAME=Orphan\n", 1, "no time before it"),
            (
                "CHAPTER01=00:00:00.000\nCHAPTER02=00:00:01.000\n",
                1,
                "no name",
            ),
            (
                "CHAPTER01=half past two\nCHAPTER01NAME=x\n",
                1,
                "not a time",
            ),
            ("just some prose\n", 1, "expected CHAPTER01"),
        ];

        for (text, line, says) in refusals {
            let problem = read_chapters(text).expect_err(&format!("{text:?} was accepted"));
            assert_eq!(problem.line, line, "wrong line for {text:?}");
            assert!(
                problem.says.contains(says),
                "{text:?} said {:?}, wanted {says:?}",
                problem.says
            );
        }
    }

    #[test]
    fn more_than_one_edition_is_said_once_at_the_top() {
        // An edition belongs to the file rather than to any chapter, so there is
        // no line to put it beside -- and it is the one loss a note cannot
        // describe per chapter.
        let text = write_chapters(&a_rich_set(), 2);
        assert!(
            text.contains("2 editions"),
            "nothing says the editions were merged:\n{text}"
        );

        let one = write_chapters(&a_rich_set(), 1);
        assert!(
            !one.contains("editions"),
            "a single edition should not be mentioned:\n{one}"
        );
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
            assert!(
                !current(&state.tracks[0], key).is_empty(),
                "{key} reads as nothing"
            );
        }
    }
}
