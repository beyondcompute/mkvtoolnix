//! Pure property-based test suites for parsers and LSP framing:
//! - `document`: `write_chapters`/`read_chapters`, `normalize_chapter_time` bounds, BOM/CRLF
//! - `editor::split_command`: empty quotes, whitespace, internal backslashes, arbitrary strings
//! - `theme::{parse_background, has_da1_reply}`: panic-freedom on arbitrary bytes
//! - `rpc_framing::{read_frame, write_frame}`: arbitrary chunk splits + `EINTR` + bad headers

use std::io::{self, BufReader, Read};

use proptest::prelude::*;

use mkvtui::document::{chapters_changed, read_chapters, write_chapters};
use mkvtui::editor::split_command;
use mkvtui::theme::{has_da1_reply, parse_background};
use mkvtui::wire::Chapter;
use rpc_framing::{FramingError, read_frame, write_frame};

struct ChaosReader {
    data: Vec<u8>,
    pos: usize,
    splits: Vec<usize>,
    split_idx: usize,
    eintr_every: usize,
    calls: usize,
    eintr_injected: usize,
}

impl ChaosReader {
    fn new(data: Vec<u8>, splits: Vec<usize>, eintr_every: usize) -> Self {
        Self {
            data,
            pos: 0,
            splits: if splits.is_empty() { vec![1] } else { splits },
            split_idx: 0,
            eintr_every,
            calls: 0,
            eintr_injected: 0,
        }
    }
}

impl Read for ChaosReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.eintr_every > 0 && self.calls.is_multiple_of(self.eintr_every) {
            self.eintr_injected += 1;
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

fn clean_single_line() -> impl Strategy<Value = String> {
    prop::string::string_regex("[A-Za-z0-9 #:._=日本語é\\-]{0,40}").expect("regex")
}

fn format_shell_token(tok: &str, style: u8) -> String {
    if style == 0
        && !tok.is_empty()
        && tok
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c))
    {
        return tok.to_owned();
    }
    if style == 1 && !tok.contains('\'') {
        return format!("'{tok}'");
    }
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
        failure_persistence: ProptestConfig::default().failure_persistence.map(|_| {
            Box::new(proptest::test_runner::FileFailurePersistence::WithSource(
                "proptest-regressions",
            )) as Box<dyn proptest::test_runner::FailurePersistence>
        }),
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
        arbitrary in ".*",
    ) {
        let chapters_expected: Vec<(String, String)> = chapters_spec.iter().map(|(h, m, s, sep, frac, digits, _name)| {
            if sep.is_empty() {
                (format!("{h:02}:{m:02}:{s:02}"), format!("{h:02}:{m:02}:{s:02}.000"))
            } else {
                let frac_str = format!("{:0width$}", frac % 10u32.pow(*digits as u32), width = *digits);
                (format!("{h:02}:{m:02}:{s:02}{sep}{frac_str}"), format!("{h:02}:{m:02}:{s:02}.{frac_str}"))
            }
        }).collect();

        let chapters: Vec<Chapter> = chapters_expected
            .iter()
            .zip(chapters_spec.iter())
            .map(|((at, _), (_, _, _, _, _, _, name))| Chapter {
                at: at.clone(),
                name: name.clone(),
                edition: 1,
                nested_under: None,
                hidden: false,
                disabled: false,
                also_called: Vec::new(),
            })
            .collect();

        let mut text = write_chapters(&chapters, editions);
        if bom {
            text = format!("\u{feff}{text}");
        }
        if crlf {
            text = text.replace('\n', "\r\n");
        }

        let parsed = read_chapters(&text).expect("valid chapters must parse");
        prop_assert_eq!(chapters_changed(&text, &text).expect("unchanged compare"), None);

        // Preserve exact count, leading spaces in CHAPTERnnNAME, and normalized timestamps.
        let parsed_lines: Vec<&str> = parsed.lines().collect();
        prop_assert_eq!(parsed_lines.len(), chapters.len() * 2);
        for (i, ((_, norm_at), ch)) in chapters_expected.iter().zip(chapters.iter()).enumerate() {
            prop_assert_eq!(parsed_lines[i * 2], format!("CHAPTER{:02}={norm_at}", i + 1));
            prop_assert_eq!(parsed_lines[i * 2 + 1], format!("CHAPTER{:02}NAME={}", i + 1, ch.name));
        }

        let reparsed = read_chapters(&parsed).expect("normalized chapters reparse cleanly");
        prop_assert_eq!(parsed, reparsed);

        let _ = read_chapters(&arbitrary);
    }

    #[test]
    fn editor_split_command_roundtrips_and_never_panics(
        tokens in prop::collection::vec(
            ("([A-Za-z0-9 _./'\"-][A-Za-z0-9 _./'\"\\\\-]{0,15})?", 0u8..3),
            0..=6
        ),
        raw in ".*",
    ) {
        let cmd = tokens
            .iter()
            .map(|(t, style)| format_shell_token(t, *style))
            .collect::<Vec<_>>()
            .join(" ");
        let split = split_command(&cmd);
        let expected: Vec<String> = tokens.into_iter().map(|(t, _)| t).collect();
        prop_assert_eq!(split, expected);
        let _ = split_command(&raw);
    }

    #[test]
    fn theme_osc11_and_da1_never_panic_on_arbitrary_bytes(
        raw_bytes in prop::collection::vec(any::<u8>(), 0..=128),
    ) {
        let _ = has_da1_reply(&raw_bytes);
        let s = String::from_utf8_lossy(&raw_bytes);
        let _ = parse_background(&s);
    }

    #[test]
    fn vt_input_never_panics_on_arbitrary_chunked_bytes(
        chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..=32), 0..=16),
    ) {
        let mut parser = mkvtui::runtime::vt_input::VtParser::new();
        for chunk in chunks {
            parser.feed(&chunk);
            while parser.next_event().is_some() {}
        }
        parser.flush_escape();
        while parser.next_event().is_some() {}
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
        let mut reader = BufReader::with_capacity(16, ChaosReader::new(wire_bytes, splits.clone(), eintr_every));
        for expected in &bodies {
            let got = read_frame(&mut reader).expect("read_frame");
            prop_assert_eq!(got, expected.as_slice());
        }
        prop_assert!(matches!(read_frame(&mut reader), Err(FramingError::Closed)));
        if eintr_every > 0 {
            prop_assert!(
                reader.get_ref().eintr_injected > 0,
                "expected EINTR to be delivered to read_frame"
            );
        }

        let mut bad_reader = BufReader::with_capacity(16, ChaosReader::new(garbage, splits, 0));
        while let Ok(frame) = read_frame(&mut bad_reader) {
            prop_assert!(frame.len() <= 64 * 1024 * 1024);
        }
    }
}
