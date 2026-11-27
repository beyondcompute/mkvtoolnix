//! Serialising track rows, columns, and chapter lists to `$EDITOR` text buffers and parsing them back.
//!
//! Pure transformation between [`State`]/[`Property`] and plain text; property applicability
//! and enum choices come from `merge.trackSchema`.

use crate::model::{State, Track};
use crate::wire::Property;

/// One track property modification parsed from an edited buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub track: String,
    pub property: String,
    pub value: serde_json::Value,
}

/// First validation error encountered when parsing an edited buffer.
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

/// Full-line comment prefix (trailing `#` inside values such as track names is preserved verbatim).
const COMMENT: char = '#';

/// Uppercase banner header used at the top of single-column buffers.
fn banner(title: &str) -> String {
    let title = title.to_uppercase();
    let rule: String = std::iter::repeat_n(COMMENT, (title.chars().count() + 4).max(34)).collect();

    format!("{rule}\n{COMMENT} {title}\n{rule}\n\n")
}

/// Synthetic [`Property`] descriptor for the `copy` column (which is mutated via
/// `merge.setCopy` rather than `merge.setTrack` and applies to all row kinds).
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
        hint: String::new(),
    }
}

fn sanitize_line(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

/// Formats one property across all `tracks` for bulk editing in `$EDITOR`.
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
        out.push_str(&format!("{COMMENT} {}\n", sanitize_line(&context(state, track))));
        out.push_str(&format!(
            "{}: {}\n",
            track.id,
            sanitize_line(&current(track, &property.key))
        ));
    }

    out
}

/// Formats all non-path schema properties applicable to `track` for editing in `$EDITOR`.
pub fn write_row(state: &State, schema: &[Property], track: &Track) -> String {
    let mut out = String::new();

    out.push_str(&format!("{COMMENT} {}\n", sanitize_line(&context(state, track))));
    out.push_str(&format!(
        "{COMMENT} Lines starting with {COMMENT} are ignored.\n"
    ));
    out.push_str(&format!(
        "{COMMENT} Delete a line to leave that property as it is.\n"
    ));

    let appended = track.stream().is_some_and(|stream| stream.appended());
    for property in schema.iter().filter(|property| {
        property.applies_to(&track.kind)
            && !(appended && property.skip_when_appended)
            && !property.is_a_path()
    }) {
        out.push('\n');
        out.push_str(&format!(
            "{COMMENT} {} — {}\n",
            property.label,
            allowed(property)
        ));
        out.push_str(&format!(
            "{}: {}\n",
            property.key,
            sanitize_line(&current(track, &property.key))
        ));
    }

    out
}

/// Parses an edited column buffer back into [`Edit`]s for modified tracks.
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

        let current_val = current(track, &property.key);
        if value == current_val.trim() {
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

/// Parses an edited row buffer back into [`Edit`]s for modified properties on `track`.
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

        if track.stream().is_some_and(|stream| stream.appended()) && property.skip_when_appended {
            return Err(Problem {
                line: number,
                says: format!("{key} is inherited by appended tracks"),
            });
        }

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

        let current_val = current(track, &property.key);
        if value == current_val.trim() {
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

/// Formats `chapters` in `mkvmerge` simple chapter format, annotating any nested,
/// hidden, disabled, or multi-language attributes lost by flattening as `#` comments.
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

        if let Some(parent) = chapter
            .nested_under
            .as_deref()
            .filter(|parent| !parent.is_empty())
        {
            out.push_str(&format!("{COMMENT} was inside \"{}\"\n", sanitize_line(parent)));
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
                sanitize_line(&named.name),
                sanitize_line(&named.language)
            ));
        }

        out.push_str(&format!("CHAPTER{:02}={}\n", index + 1, sanitize_line(&chapter.at)));
        out.push_str(&format!("CHAPTER{:02}NAME={}\n", index + 1, sanitize_line(&chapter.name)));
    }

    out
}

/// Parses an edited chapter buffer into a comment-free, sequentially numbered
/// `mkvmerge` simple chapter file (empty string when all chapter lines were deleted).
pub fn read_chapters(text: &str) -> Result<String, Problem> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;

    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let trimmed_start = line.trim_start();

        if trimmed_start.is_empty() || trimmed_start.starts_with(COMMENT) {
            continue;
        }

        let Some((key, value)) = trimmed_start.split_once('=') else {
            return Err(Problem {
                line: number,
                says: "expected CHAPTER01=00:00:00.000".to_owned(),
            });
        };

        let key = key.trim().to_uppercase();
        if !key.starts_with("CHAPTER") {
            return Err(Problem {
                line: number,
                says: "expected CHAPTER01=00:00:00.000".to_owned(),
            });
        }

        match (&pending, key.ends_with("NAME")) {
            (None, true) => {
                return Err(Problem {
                    line: number,
                    says: "a name with no time before it".to_owned(),
                });
            }

            (Some((was, _)), false) => {
                return Err(Problem {
                    line: *was,
                    says: "this chapter has a time but no name".to_owned(),
                });
            }

            (None, false) => {
                let at = value.trim();
                let Some(normalized) = normalize_chapter_time(at) else {
                    return Err(Problem {
                        line: number,
                        says: format!("{at:?} is not a time like 00:01:30.000"),
                    });
                };
                pending = Some((number, normalized));
            }

            (Some((_, at)), true) => {
                pairs.push((at.clone(), value.to_owned()));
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

/// Returns the normalised chapter file when `saved` differs from `handed_over`
/// (ignoring comment edits and returning `None` when all lines were deleted).
pub fn chapters_changed(handed_over: &str, saved: &str) -> Result<Option<String>, Problem> {
    let clean = read_chapters(saved)?;

    if clean.is_empty() {
        return Ok(None);
    }

    let was = read_chapters(handed_over).unwrap_or_default();

    Ok((clean != was).then_some(clean))
}

/// Validates `HH:MM:SS`, `HH:MM:SS.fff...`, or `HH:MM:SS,fff...` (1..=9 fractional digits,
/// `MM < 60`, `SS < 60`), normalizing fractionless timestamps to `.000` and `,` to `.` so
/// `mkvmerge` accepts them.
fn normalize_chapter_time(value: &str) -> Option<String> {
    let (rest, fraction) = match value.split_once('.').or_else(|| value.split_once(',')) {
        Some((rest, frac)) => (rest, Some(frac)),
        None => (value, None),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() != 3 {
        return None;
    }

    let [hours, minutes, seconds] = [parts[0], parts[1], parts[2]];
    if hours.is_empty()
        || !hours.chars().all(|c| c.is_ascii_digit())
        || hours.parse::<u32>().is_err()
    {
        return None;
    }
    if minutes.is_empty()
        || minutes.len() > 2
        || !minutes.chars().all(|c| c.is_ascii_digit())
        || minutes.parse::<u8>().ok()? >= 60
    {
        return None;
    }
    if seconds.is_empty()
        || seconds.len() > 2
        || !seconds.chars().all(|c| c.is_ascii_digit())
        || seconds.parse::<u8>().ok()? >= 60
    {
        return None;
    }

    match fraction {
        Some(frac) => {
            if frac.is_empty() || frac.len() > 9 || !frac.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some(format!("{rest}.{frac}"))
        }
        None => Some(format!("{rest}.000")),
    }
}

/// Splits non-empty, non-comment lines at the first `:` with 1-based line numbers.
fn lines(text: &str) -> Result<Vec<(usize, String, String)>, Problem> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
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

        out.push((number, key.trim().to_owned(), value.trim().to_owned()));
    }

    Ok(out)
}

/// Formats the current value of `key` on `track` as written in the editor buffer.
pub fn current(track: &Track, key: &str) -> String {
    let stream = track.stream();
    let yes_no = |flag: bool| if flag { "yes" } else { "no" }.to_owned();
    let settings = &track.settings;

    match key {
        "copy" => yes_no(track.copy),
        "name" => sanitize_line(&track.name_display()),
        "language" => stream
            .map(|stream| sanitize_line(stream.language()))
            .unwrap_or_default(),
        "default" => yes_no(stream.is_some_and(|stream| stream.default())),
        "forced" => yes_no(stream.is_some_and(|stream| stream.forced())),
        "enabled" => yes_no(stream.is_some_and(|stream| stream.enabled())),
        "hearingImpaired" => yes_no(settings.hearing_impaired),
        "visualImpaired" => yes_no(settings.visual_impaired),
        "textDescriptions" => yes_no(settings.text_descriptions),
        "original" => yes_no(settings.original),
        "commentary" => yes_no(settings.commentary),
        "compression" => sanitize_line(&settings.compression),
        "tags" => sanitize_line(&settings.tags),
        "delay" => sanitize_line(&settings.delay),
        "stretchBy" => sanitize_line(&settings.stretch_by),
        "characterSet" => sanitize_line(&settings.character_set),
        "defaultDuration" => sanitize_line(&settings.default_duration),
        _ => String::new(),
    }
}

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

        _ => Ok(serde_json::Value::String(value.to_owned())),
    }
}

fn allowed(property: &Property) -> String {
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

        let long = write_column(&state, &the_copy_column(), &tracks);
        let rule = long.lines().next().unwrap_or_default();
        assert!(
            rule.chars().count() >= "# KEEP IN THE OUTPUT".len(),
            "the heading is wider than its rule:\n{long}"
        );
    }

    #[test]
    fn the_copy_column_is_offered_even_though_it_is_not_a_schema_property() {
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
        let text = write_chapters(&a_rich_set(), 1);

        assert_eq!(
            chapters_changed(&text, &text),
            Ok(None),
            "saving it untouched read as a change"
        );

        let fiddled = text
            .replace("# was hidden\n", "")
            .replace("was inside", "WAS INSIDE");
        assert_eq!(
            chapters_changed(&text, &fiddled),
            Ok(None),
            "editing a note read as a change"
        );

        assert_eq!(
            chapters_changed(&text, "# nothing left"),
            Ok(None),
            "an emptied file read as a change"
        );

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

    #[test]
    fn chapter_names_preserve_trailing_spaces() {
        let typed = "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Opening Scene   \n";
        let clean = read_chapters(typed).expect("valid chapter");
        assert_eq!(
            clean,
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Opening Scene   \n"
        );
    }

    #[test]
    fn chapter_keys_must_start_with_chapter_prefix() {
        let bad_time = "SCENE01=00:00:00.000\nCHAPTER01NAME=Opening\n";
        let err = read_chapters(bad_time).expect_err("should reject invalid key");
        assert!(err.says.contains("expected CHAPTER01"));

        let bad_name = "CHAPTER01=00:00:00.000\nSCENE01NAME=Opening\n";
        let err2 = read_chapters(bad_name).expect_err("should reject invalid name key");
        assert!(err2.says.contains("expected CHAPTER01"));
    }

    #[test]
    fn untouched_whitespace_in_current_properties_creates_no_spurious_edits() {
        let st: State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/Show.S01E01.mkv"}],
            "tracks": [
                {"id": "t0", "type": "audio", "codec": "AC-3", "file": "f0", "language": "en", "name": "  surround sound  ", "copy": true},
                {"id": "t1", "type": "subtitles", "codec": "SubRip/SRT", "file": "f0", "language": "de", "name": "signs", "copy": true}
            ]
        })).expect("parse state");

        let name_prop = property("name");
        let tracks: Vec<&Track> = st.tracks.iter().collect();

        let col_text = write_column(&st, &name_prop, &tracks);
        let col_edits = read_column(&col_text, &name_prop, &tracks).expect("read column");
        assert_eq!(col_edits, vec![], "column should produce no spurious edits for whitespace");

        let row_text = write_row(&st, &schema(), &st.tracks[0]);
        let row_edits = read_row(&row_text, &schema(), &st.tracks[0]).expect("read row");
        assert_eq!(row_edits, vec![], "row should produce no spurious edits for whitespace");
    }

    #[test]
    fn raw_newlines_in_tracks_and_chapters_do_not_inject_uncommented_lines() {
        let st: State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/show\nwith\rnewlines.mkv"}],
            "tracks": [
                {"id": "t0", "type": "audio", "codec": "AC-3", "file": "f0", "language": "en", "name": "Track\nName\rWith\r\nBreaks", "copy": true},
                {"id": "t1", "type": "subtitles", "codec": "SubRip/SRT", "file": "f0", "language": "de", "name": "signs", "copy": true}
            ]
        })).expect("parse state");

        let tracks: Vec<&Track> = st.tracks.iter().collect();
        let name_prop = property("name");

        let col_text = write_column(&st, &name_prop, &tracks);
        for line in col_text.lines() {
            let t = line.trim();
            assert!(
                t.is_empty() || t.starts_with(COMMENT) || t.starts_with("t0:") || t.starts_with("t1:"),
                "injected uncommented line in column: {line}"
            );
        }
        let col_edits = read_column(&col_text, &name_prop, &tracks).expect("column reload should succeed");
        assert_eq!(col_edits, vec![]);

        let row_text = write_row(&st, &schema(), &st.tracks[0]);
        for line in row_text.lines() {
            let t = line.trim();
            assert!(
                t.is_empty() || t.starts_with(COMMENT) || t.contains(':'),
                "injected uncommented line in row: {line}"
            );
        }
        let row_edits = read_row(&row_text, &schema(), &st.tracks[0]).expect("row reload should succeed");
        assert_eq!(row_edits, vec![]);

        let chapters = vec![
            crate::wire::Chapter {
                at: "00:00:00.000".to_owned(),
                name: "Part\none\r\ntwo".to_owned(),
                edition: 0,
                nested_under: Some("Parent\nInside".to_owned()),
                hidden: false,
                disabled: false,
                also_called: vec![crate::wire::Named {
                    language: "de\n".to_owned(),
                    name: "Teil\neins".to_owned(),
                }],
            }
        ];
        let ch_text = write_chapters(&chapters, 1);
        for line in ch_text.lines() {
            let t = line.trim();
            assert!(
                t.is_empty() || t.starts_with(COMMENT) || t.starts_with("CHAPTER"),
                "injected uncommented line in chapters: {line}"
            );
        }
        let reloaded = read_chapters(&ch_text).expect("chapters reload should succeed");
        assert!(reloaded.contains("CHAPTER01NAME=Part one  two"));
    }

    #[test]
    fn chapters_validate_timestamps_preserve_leading_spaces_and_strip_bom() {
        // BOM stripped, fractionless time normalized to .000, leading/trailing spaces preserved.
        let with_bom = "\u{feff}# header\nCHAPTER01=00:01:30\nCHAPTER01NAME=  Indented  \n";
        let clean = read_chapters(with_bom).expect("valid chapter with BOM");
        assert_eq!(
            clean,
            "CHAPTER01=00:01:30.000\nCHAPTER01NAME=  Indented  \n"
        );

        // Comma decimal separators in OGM timestamps are normalized to `.`.
        let comma = "CHAPTER01=00:01:30,500\nCHAPTER01NAME=Intro\n";
        assert_eq!(
            read_chapters(comma).expect("comma timestamp should parse"),
            "CHAPTER01=00:01:30.500\nCHAPTER01NAME=Intro\n"
        );

        // Minutes >= 60, seconds >= 60, and >9 fractional digits are rejected.
        for bad in [
            "CHAPTER01=00:60:00.000\nCHAPTER01NAME=bad\n",
            "CHAPTER01=00:00:60.000\nCHAPTER01NAME=bad\n",
            "CHAPTER01=00:00:01.1234567890\nCHAPTER01NAME=bad\n",
            "CHAPTER01=00:00:01.\nCHAPTER01NAME=bad\n",
        ] {
            assert!(
                read_chapters(bad).is_err(),
                "invalid timestamp should be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn appended_track_omits_and_rejects_skip_when_appended_properties_and_strips_bom() {
        let st: State = serde_json::from_value(serde_json::json!({
            "global": {},
            "files": [{"id": "f0", "fileName": "/media/part2.mkv", "appended": true}],
            "tracks": [
                {"id": "t0", "type": "audio", "codec": "AC-3", "file": "f0", "appended": true, "language": "eng", "delay": "0", "copy": true}
            ]
        }))
        .expect("parse state");

        let mut test_schema = schema();
        for prop in &mut test_schema {
            if prop.key == "language" {
                prop.skip_when_appended = true;
            }
        }

        let row = write_row(&st, &test_schema, &st.tracks[0]);
        assert!(
            !row.contains("\nlanguage:"),
            "skip_when_appended property should be omitted from appended row:\n{row}"
        );
        assert!(
            read_row("\u{feff}# comment\nlanguage: fre\n", &test_schema, &st.tracks[0]).is_err(),
            "read_row must reject skip_when_appended property on appended track"
        );
        assert_eq!(
            read_row("\u{feff}# comment\ndelay: 100\r\n", &test_schema, &st.tracks[0])
                .expect("BOM + CRLF + allowed property should parse")
                .len(),
            1
        );

        let rendered = write_row(&st, &test_schema, &st.tracks[0]);
        for (bom, crlf) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut text = if bom { format!("\u{feff}{rendered}") } else { rendered.clone() };
            if crlf {
                text = text.replace('\n', "\r\n");
            }
            assert!(
                read_row(&text, &test_schema, &st.tracks[0])
                    .expect("unchanged BOM/CRLF row")
                    .is_empty()
            );
        }
    }
}
