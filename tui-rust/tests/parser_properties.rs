//! Pure property-based test suites for parsers and LSP framing:
//! - `document`: `write_chapters`/`read_chapters`, `normalize_chapter_time` bounds,
//!   `write_row`/`read_row`, `write_column`/`read_column`, BOM/CRLF, `skip_when_appended`
//! - `editor::split_command`: empty quotes, whitespace, internal backslashes, arbitrary strings
//! - `theme::{parse_background, has_da1_reply}`: OSC 11 terminators, echoed queries, DA1
//! - `rpc_framing::{read_frame, write_frame}`: arbitrary chunk splits + `EINTR` + bad headers

use std::io::{self, BufRead, Read};

use proptest::prelude::*;
use serde_json::json;

use mtx_tui::document::{
    chapters_changed, read_chapters, read_column, read_row, write_chapters, write_column, write_row,
};
use mtx_tui::editor::split_command;
use mtx_tui::model::State;
use mtx_tui::theme::{has_da1_reply, parse_background};
use mtx_tui::wire::{Chapter, Property};
use rpc_framing::{FramingError, read_frame, write_frame};

fn schema_fixture() -> Vec<Property> {
    vec![
        Property {
            key: "name".to_owned(),
            label: "Track name".to_owned(),
            kind: "string".to_owned(),
            applies_to: vec!["video".to_owned(), "audio".to_owned()],
            choices: Vec::new(),
            hint: String::new(),
            skip_when_appended: true,
        },
        Property {
            key: "delay".to_owned(),
            label: "Delay".to_owned(),
            kind: "unsigned".to_owned(),
            applies_to: vec!["video".to_owned(), "audio".to_owned()],
            choices: Vec::new(),
            hint: String::new(),
            skip_when_appended: false,
        },
        Property {
            key: "tags".to_owned(),
            label: "Tags path".to_owned(),
            kind: "path".to_owned(),
            applies_to: vec!["video".to_owned(), "audio".to_owned()],
            choices: Vec::new(),
            hint: String::new(),
            skip_when_appended: false,
        },
    ]
}

fn state_fixture() -> State {
    serde_json::from_value(json!({
        "global": { "destination": "/tmp/out.mkv" },
        "files": [
            { "id": "f0", "fileName": "/media/a.mkv", "container": "Matroska", "appended": false },
            { "id": "f1", "fileName": "/media/b.mkv", "container": "Matroska", "appended": true, "appendedTo": "f0" }
        ],
        "tracks": [
            { "id": "t0", "type": "audio", "codec": "AAC", "language": "eng", "name": "Orig", "copy": true, "enabled": true, "default": true, "forced": false, "appended": false, "file": "f0", "delay": "0" },
            { "id": "t1", "type": "audio", "codec": "AAC", "language": "eng", "name": "Child", "copy": true, "enabled": true, "default": false, "forced": false, "appended": true, "appendedTo": "t0", "file": "f1", "delay": "15" }
        ]
    }))
    .expect("valid state")
}

struct ChaosReader {
    data: Vec<u8>,
    pos: usize,
    splits: Vec<usize>,
    split_idx: usize,
    eintr_every: usize,
    calls: usize,
}

impl Read for ChaosReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.eintr_every > 0 && self.calls.is_multiple_of(self.eintr_every) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "injected EINTR"));
        }
        if self.pos >= self.data.len() {
            return Ok(0);
        }
        let step = self.splits[self.split_idx % self.splits.len()].max(1);
        self.split_idx += 1;
        let take = step.min(buf.len()).min(self.data.len() - self.pos);
        buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
        self.pos += take;
        Ok(take)
    }
}

struct ChaosBufReader {
    inner: ChaosReader,
    buf: Vec<u8>,
    filled: usize,
    pos: usize,
}

impl ChaosBufReader {
    fn new(data: Vec<u8>, splits: Vec<usize>, eintr_every: usize) -> Self {
        Self {
            inner: ChaosReader {
                data,
                pos: 0,
                splits: if splits.is_empty() { vec![1] } else { splits },
                split_idx: 0,
                eintr_every,
                calls: 0,
            },
            buf: vec![0u8; 16],
            filled: 0,
            pos: 0,
        }
    }
}

impl Read for ChaosBufReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let avail = self.fill_buf()?;
        let take = avail.len().min(out.len());
        out[..take].copy_from_slice(&avail[..take]);
        self.consume(take);
        Ok(take)
    }
}

impl BufRead for ChaosBufReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos >= self.filled {
            self.pos = 0;
            self.filled = loop {
                match self.inner.read(&mut self.buf) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            };
        }
        Ok(&self.buf[self.pos..self.filled])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.filled);
    }
}

fn clean_single_line() -> impl Strategy<Value = String> {
    prop::string::string_regex("[A-Za-z0-9 #:._=日本語é\\-]{0,40}")
        .expect("regex")
}

fn posix_quote(tok: &str) -> String {
    let mut out = String::from("\"");
    for ch in tok.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 256,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn document_chapters_roundtrip_and_bounds(
        chapters_spec in prop::collection::vec(
            (0u32..300, 0u8..60, 0u8..60, prop_oneof![Just(String::new()), Just(".".to_owned()), Just(",".to_owned())], 0u32..1_000_000_000, 1usize..=9, clean_single_line()),
            0..=6
        ),
        editions in 1u32..=3,
        bom in any::<bool>(),
        crlf in any::<bool>(),
    ) {
        let chapters: Vec<Chapter> = chapters_spec.iter().map(|(h, m, s, sep, frac, digits, name)| {
            let at = if sep.is_empty() {
                format!("{h:02}:{m:02}:{s:02}")
            } else {
                let frac_str = format!("{:0width$}", frac % 10u32.pow(*digits as u32), width = *digits);
                format!("{h:02}:{m:02}:{s:02}{sep}{frac_str}")
            };
            Chapter {
                at,
                name: name.clone(),
                edition: 1,
                nested_under: None,
                hidden: false,
                disabled: false,
                also_called: Vec::new(),
            }
        }).collect();

        let mut text = write_chapters(&chapters, editions);
        if bom {
            text = format!("\u{feff}{text}");
        }
        if crlf {
            text = text.replace('\n', "\r\n");
        }

        let parsed = read_chapters(&text).expect("valid chapters must parse");
        prop_assert_eq!(chapters_changed(&text, &text).expect("unchanged compare"), None);

        // Preserve leading spaces in CHAPTERnnNAME and normalize fractional separators.
        let reparsed = read_chapters(&parsed).expect("normalized chapters reparse cleanly");
        prop_assert_eq!(parsed, reparsed);
    }

    #[test]
    fn document_rejects_bad_chapter_times_and_never_panics(
        bad_min in 60u8..99,
        bad_sec in 60u8..99,
        long_frac in "[0-9]{10,14}",
        arbitrary in ".*",
    ) {
        let m_bad = format!("CHAPTER01=00:{bad_min:02}:00.000\nCHAPTER01NAME=x\n");
        let s_bad = format!("CHAPTER01=00:00:{bad_sec:02}.000\nCHAPTER01NAME=x\n");
        let f_bad = format!("CHAPTER01=00:00:00.{long_frac}\nCHAPTER01NAME=x\n");
        prop_assert!(read_chapters(&m_bad).is_err());
        prop_assert!(read_chapters(&s_bad).is_err());
        prop_assert!(read_chapters(&f_bad).is_err());
        let _ = read_chapters(&arbitrary);
    }

    #[test]
    fn document_row_and_column_respect_bom_crlf_and_appended_skip(
        new_name in clean_single_line(),
        delay in 0u32..10_000,
        bom in any::<bool>(),
        crlf in any::<bool>(),
    ) {
        let schema = schema_fixture();
        let state = state_fixture();
        let top = &state.tracks[0];
        let app_track = &state.tracks[1];

        let mut row_buf = write_row(&state, &schema, top);
        if bom { row_buf = format!("\u{feff}{row_buf}"); }
        if crlf { row_buf = row_buf.replace('\n', "\r\n"); }
        prop_assert!(read_row(&row_buf, &schema, top).expect("unchanged row").is_empty());

        let app_buf = write_row(&state, &schema, app_track);
        prop_assert!(!app_buf.contains("name:"), "appended row must skip skip_when_appended");
        prop_assert!(app_buf.contains("delay:"));
        prop_assert!(read_row("name: Hacked\n", &schema, app_track).is_err());

        let edited = format!("name: {new_name}\ndelay: {delay}\n");
        let edits = read_row(&edited, &schema, top).expect("edited row parses");
        let name_trimmed = new_name.trim();
        let expected_name_changed = name_trimmed != "Orig";
        prop_assert_eq!(edits.iter().any(|e| e.property == "name"), expected_name_changed);
        prop_assert_eq!(edits.iter().any(|e| e.property == "delay"), delay != 0);

        let col_buf = write_column(&state, &schema[0], &[top]);
        prop_assert!(read_column(&col_buf, &schema[0], &[top]).expect("unchanged col").is_empty());
    }

    #[test]
    fn editor_split_command_roundtrips_and_never_panics(
        tokens in prop::collection::vec("[A-Za-z0-9 _./'\"\\-]{0,16}", 0..=6),
        raw in ".*",
    ) {
        // Note: intentional UNC rule at token start treats leading "\\\\" specially;
        // exclude tokens starting with '\\' when asserting exact POSIX round-trip.
        if tokens.iter().all(|t| !t.starts_with('\\')) {
            let cmd = tokens.iter().map(|t| posix_quote(t)).collect::<Vec<_>>().join(" ");
            let split = split_command(&cmd);
            prop_assert_eq!(split, tokens);
        }
        let _ = split_command(&raw);
    }

    #[test]
    fn theme_osc11_and_da1_properties(
        r in 0u16..=0xffff,
        g in 0u16..=0xffff,
        b in 0u16..=0xffff,
        digits in 1usize..=4,
        st_term in any::<bool>(),
        echo_prefix in any::<bool>(),
        raw_bytes in prop::collection::vec(any::<u8>(), 0..=128),
    ) {
        let mask = (1u32 << (digits * 4)) - 1;
        let fmt_chan = |v: u16| format!("{:0width$x}", (u32::from(v) & mask), width = digits);
        let term = if st_term { "\x1b\\" } else { "\x07" };
        let prefix = if echo_prefix { "\x1b]11;?\x07" } else { "" };
        let valid = format!("{prefix}\x1b]11;rgb:{}/{}/{}{term}", fmt_chan(r), fmt_chan(g), fmt_chan(b));
        prop_assert!(parse_background(&valid).is_some(), "expected valid OSC11: {valid:?}");

        let unterminated = format!("\x1b]11;rgb:{}/{}/{}", fmt_chan(r), fmt_chan(g), fmt_chan(b));
        prop_assert_eq!(parse_background(&unterminated), None);

        prop_assert!(!has_da1_reply(b"\x1b[c"));
        prop_assert!(has_da1_reply(b"\x1b[?62;22c"));

        let _ = has_da1_reply(&raw_bytes);
        let s = String::from_utf8_lossy(&raw_bytes);
        let _ = parse_background(&s);
    }

    #[test]
    fn rpc_framing_chunking_eintr_and_bad_headers(
        bodies in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..=2048), 1..=5),
        splits in prop::collection::vec(1usize..=7, 1..=8),
        eintr_every in prop_oneof![Just(0usize), 2usize..=6],
        garbage in prop::collection::vec(any::<u8>(), 0..=256),
    ) {
        let mut wire_bytes = Vec::new();
        for body in &bodies {
            write_frame(&mut wire_bytes, body).expect("write_frame");
        }
        let mut reader = ChaosBufReader::new(wire_bytes, splits.clone(), eintr_every);
        for expected in &bodies {
            let got = read_frame(&mut reader).expect("read_frame");
            prop_assert_eq!(got, expected.as_slice());
        }
        prop_assert!(matches!(read_frame(&mut reader), Err(FramingError::Closed)));

        let mut bad_reader = ChaosBufReader::new(garbage, splits, 0);
        while let Ok(frame) = read_frame(&mut bad_reader) {
            prop_assert!(frame.len() <= 64 * 1024 * 1024);
        }
    }
}
