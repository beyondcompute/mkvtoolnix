//! Reading and writing the wire format.
//!
//! `Content-Length: N`, CRLF, a blank line, then exactly N bytes of JSON. The
//! server's implementation is `src/mkvtoolnix-core/rpc.cpp`; this has to agree
//! with it byte for byte, so the rules it accepts are spelled out here rather
//! than assumed:
//!
//! * the length is in **bytes**, not characters — a track name with a CJK
//!   character makes those two differ;
//! * header names are **case-insensitive**, as in HTTP and therefore in LSP;
//! * a space after the colon is optional;
//! * unknown headers are skipped rather than rejected;
//! * a length beyond [`MAXIMUM_MESSAGE`] is refused rather than allocated,
//!   because a mistyped header would otherwise reserve whatever number arrived
//!   and then block waiting for a body that never comes.
//!
//! The reader is stricter than the server in a few places where the server's
//! leniency (`strtoul`, last-wins, no limits) would only hide a broken peer:
//!
//! * header lines are read as raw bytes, at most [`MAXIMUM_HEADER_LINE`] each
//!   and [`MAXIMUM_HEADERS`] per frame, so a peer that never sends a newline
//!   or a blank line costs a bounded amount of memory rather than all of it;
//! * the length is ASCII digits, optionally surrounded by ASCII whitespace —
//!   no sign, no Unicode spaces;
//! * a repeated `Content-Length` must repeat the same number;
//! * the body buffer grows as bytes arrive, so a declared 64 MiB with nothing
//!   behind it allocates a chunk rather than the whole cap;
//! * `EINTR` is retried, because `SIGWINCH` and `SIGCHLD` arrive during reads
//!   in both front-ends and are not a reason to drop the connection.
//!
//! The body is read as bytes and only then parsed. Keeping those two steps
//! separate is the entire reason the header exists: mux output reaches the
//! front-end through these frames and contains arbitrary bytes, newlines
//! included, which a line-delimited protocol would mangle.

use std::io::{BufRead, ErrorKind, Read, Write};

/// Matches the server's cap (`rpc.cpp`). Nothing legitimate approaches it.
pub const MAXIMUM_MESSAGE: usize = 64 * 1024 * 1024;

/// Longest header line accepted, line ending included. The only header either
/// side writes is `Content-Length: <at most 8 digits>`, so this leaves ample
/// room for unknown headers while bounding a peer that never sends `\n`.
pub const MAXIMUM_HEADER_LINE: usize = 1024;

/// Most non-blank header lines accepted in one frame. Bounds a peer that sends
/// headers forever and never the blank line that ends them.
pub const MAXIMUM_HEADERS: usize = 32;

/// The first body allocation; later ones double what has already arrived, so
/// memory tracks bytes received rather than bytes promised.
const BODY_CHUNK: usize = 64 * 1024;

#[derive(Debug)]
pub enum FramingError {
    /// The stream ended cleanly. Distinct from every other failure because it
    /// is the normal way a session ends, and because telling it apart from a
    /// server that has merely gone quiet is what lets a caller decide whether
    /// something is wrong.
    Closed,
    Io(std::io::Error),
    /// A header line that is not `name: value`, a length that is not ASCII
    /// digits, two lengths that disagree, no length at all, a header past
    /// [`MAXIMUM_HEADER_LINE`] or [`MAXIMUM_HEADERS`], or the stream ending
    /// part-way through the header.
    BadHeader(String),
    /// A length past the cap: declared by the peer when reading, or the
    /// body's own when writing.
    TooLarge(usize),
    /// The stream ended part-way through a body.
    Truncated {
        expected: usize,
        got: usize,
    },
}

impl std::fmt::Display for FramingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => write!(f, "the connection was closed"),
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::BadHeader(h) => write!(f, "malformed header: {h}"),
            Self::TooLarge(n) => write!(
                f,
                "frame length {n} exceeds the {MAXIMUM_MESSAGE} byte cap"
            ),
            Self::Truncated { expected, got } => {
                write!(f, "body truncated: expected {expected} bytes, read {got}")
            }
        }
    }
}

impl std::error::Error for FramingError {}

impl From<std::io::Error> for FramingError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// The cap check, on its own so that it can be proved for every `usize`
/// without making a solver format and re-parse a symbolic number.
fn checked_length(length: usize) -> Result<usize, FramingError> {
    if length > MAXIMUM_MESSAGE {
        Err(FramingError::TooLarge(length))
    } else {
        Ok(length)
    }
}

/// A `Content-Length` value: ASCII digits, optionally surrounded by ASCII
/// whitespace. `str::parse` would also take a leading `+`, and `str::trim`
/// would strip Unicode spaces; neither is something a correct peer sends.
/// `None` also on overflow. Free of formatting so that it can be proved.
fn parse_length(value: &[u8]) -> Option<usize> {
    let digits = value.trim_ascii();
    if digits.is_empty() {
        return None;
    }

    let mut length: usize = 0;
    for &byte in digits {
        if !byte.is_ascii_digit() {
            return None;
        }
        length = length
            .checked_mul(10)?
            .checked_add(usize::from(byte - b'0'))?;
    }
    Some(length)
}

/// One non-blank header line (line ending already removed). Records the length
/// if this is the `Content-Length` header and ignores everything else.
fn parse_header_line(line: &[u8], length: &mut Option<usize>) -> Result<(), FramingError> {
    let Some(colon) = line.iter().position(|&b| b == b':') else {
        return Err(FramingError::BadHeader(
            String::from_utf8_lossy(line).into_owned(),
        ));
    };
    let (name, value) = (&line[..colon], &line[colon + 1..]);

    if name.trim_ascii().eq_ignore_ascii_case(b"content-length") {
        let parsed = parse_length(value).ok_or_else(|| {
            FramingError::BadHeader(format!(
                "Content-Length: {}",
                String::from_utf8_lossy(value).trim()
            ))
        })?;
        match *length {
            // Two framers disagreeing about where the body ends is how a
            // request-smuggling bug starts; refuse rather than pick one.
            Some(previous) if previous != parsed => {
                return Err(FramingError::BadHeader(format!(
                    "conflicting Content-Length: {previous} and {parsed}"
                )));
            }
            _ => *length = Some(parsed),
        }
    }
    // Anything else is ignored on purpose, bytes and all: a future header must
    // not break an older client.
    Ok(())
}

/// How many leading bytes of `available` belong to the current header line,
/// given `room` bytes left under the cap, and whether they end it with `\n`.
/// Pure, so that it can be proved on an array without a `Vec` in the way.
fn line_extent(available: &[u8], room: usize) -> (usize, bool) {
    let window = &available[..available.len().min(room)];
    match window.iter().position(|&b| b == b'\n') {
        Some(newline) => (newline + 1, true),
        None => (window.len(), false),
    }
}

/// Reads one header line, terminator included, into `line`. Returns `false`
/// if the stream ended first, leaving whatever partial line arrived in `line`.
/// Raw bytes rather than `read_line`, so that an unknown header with non-UTF-8
/// bytes is skipped like any other; capped, so that a peer that never sends
/// `\n` cannot grow `line` without bound.
fn read_header_line<R: BufRead>(input: &mut R, line: &mut Vec<u8>) -> Result<bool, FramingError> {
    line.clear();

    loop {
        let available = match input.fill_buf() {
            Ok(available) => available,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };

        if available.is_empty() {
            return Ok(false);
        }

        let (taken, complete) = line_extent(available, MAXIMUM_HEADER_LINE - line.len());
        line.extend_from_slice(&available[..taken]);
        input.consume(taken);

        if complete {
            return Ok(true);
        }

        if line.len() >= MAXIMUM_HEADER_LINE {
            return Err(FramingError::BadHeader(format!(
                "header line longer than {MAXIMUM_HEADER_LINE} bytes"
            )));
        }
    }
}

/// Reads exactly `length` bytes (already checked against the cap), growing
/// the buffer as bytes arrive rather than allocating `length` up front.
fn read_body<R: Read>(input: &mut R, length: usize) -> Result<Vec<u8>, FramingError> {
    let mut body = Vec::new();

    while body.len() < length {
        let start = body.len();
        let end = length.min(start + start.max(BODY_CHUNK));
        body.resize(end, 0);

        fill(input, &mut body[start..]).map_err(|e| match e {
            FramingError::Truncated { got, .. } => FramingError::Truncated {
                expected: length,
                got: start + got,
            },
            other => other,
        })?;
    }

    Ok(body)
}

/// Fills `buf` completely or says how much arrived. Split from `read_body` so
/// that it can be proved on a plain array, without an allocation in the way.
fn fill<R: Read>(input: &mut R, buf: &mut [u8]) -> Result<(), FramingError> {
    let length = buf.len();
    let mut filled = 0;

    // read_exact would be shorter but would lose how much arrived, and that
    // number is the difference between "the server died mid-reply" and "the
    // framing is out of step" when reading a bug report.
    while filled < length {
        match input.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(FramingError::Truncated {
                    expected: length,
                    got: filled,
                })
            }
            Ok(n) => filled += n,
            // A signal landed during read(2). read_exact retries this itself;
            // a hand-written loop has to, or every terminal resize ends the
            // session.
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }

    Ok(())
}

/// Reads one frame and returns its body. `Err(Closed)` at end of stream.
pub fn read_frame<R: BufRead>(input: &mut R) -> Result<Vec<u8>, FramingError> {
    let mut length: Option<usize> = None;
    let mut headers = 0;
    let mut line = Vec::new();

    loop {
        if !read_header_line(input, &mut line)? {
            // End of stream. With nothing read at all it is simply the end of
            // the conversation; anywhere else the header is incomplete, and
            // there is no body length yet to report a truncation against.
            return Err(if headers == 0 && line.is_empty() {
                FramingError::Closed
            } else {
                FramingError::BadHeader("the stream ended inside the header".to_owned())
            });
        }

        let end = line
            .iter()
            .rposition(|&b| b != b'\r' && b != b'\n')
            .map_or(0, |last| last + 1);
        let content = &line[..end];

        if content.is_empty() {
            break;
        }

        headers += 1;
        if headers > MAXIMUM_HEADERS {
            return Err(FramingError::BadHeader(format!(
                "more than {MAXIMUM_HEADERS} header lines"
            )));
        }

        parse_header_line(content, &mut length)?;
    }

    let length = length.ok_or_else(|| FramingError::BadHeader("no Content-Length".to_owned()))?;

    let length = checked_length(length)?;

    read_body(input, length)
}

/// Writes one frame. The length is `body.len()`, which is bytes. A body past
/// [`MAXIMUM_MESSAGE`] is refused with [`FramingError::TooLarge`] before
/// anything is written: the peer would refuse it anyway, and refusing it here
/// leaves the stream in step for the next frame.
pub fn write_frame<W: Write>(output: &mut W, body: &[u8]) -> Result<(), FramingError> {
    checked_length(body.len())?;
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(body)?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read(input: &str) -> Result<Vec<u8>, FramingError> {
        read_frame(&mut Cursor::new(input.as_bytes().to_vec()))
    }

    #[test]
    fn reads_a_canonical_frame() {
        let body = read("Content-Length: 2\r\n\r\n{}").unwrap();
        assert_eq!(body, b"{}");
    }

    #[test]
    fn accepts_the_variations_a_server_accepts() {
        // Each of these is something the C++ side tolerates, so refusing any of
        // them would make this client stricter than the protocol.
        for input in [
            "content-length: 2\r\n\r\n{}", // lowercase
            "CONTENT-LENGTH: 2\r\n\r\n{}", // uppercase
            "Content-Length:2\r\n\r\n{}",  // no space
            "Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}", // unknown header first
            "Content-Length: 2\r\nContent-Type: application/json\r\n\r\n{}", // and after
            "Content-Length: 2\n\n{}",     // bare LF
        ] {
            assert_eq!(read(input).unwrap(), b"{}", "failed on {input:?}");
        }
    }

    #[test]
    fn length_is_bytes_not_characters() {
        // "é" is two bytes; a client counting characters would read one byte
        // short and then desynchronise for the rest of the session.
        let body = r#"{"a":"é"}"#;
        assert_eq!(body.len(), 10);

        let mut framed = Vec::new();
        write_frame(&mut framed, body.as_bytes()).unwrap();

        let read_back = read_frame(&mut Cursor::new(framed)).unwrap();
        assert_eq!(read_back, body.as_bytes());
    }

    #[test]
    fn round_trips_a_body_containing_newlines() {
        // The reason for a length prefix at all: mux output arrives inside a
        // frame and contains newlines.
        let body = "line one\nline two\r\nline three";
        let mut framed = Vec::new();
        write_frame(&mut framed, body.as_bytes()).unwrap();
        assert_eq!(
            read_frame(&mut Cursor::new(framed)).unwrap(),
            body.as_bytes()
        );
    }

    #[test]
    fn end_of_stream_is_closed_not_an_error() {
        assert!(matches!(read(""), Err(FramingError::Closed)));
    }

    #[test]
    fn refuses_an_implausible_length_without_allocating() {
        // The server refuses this too; matching it means a mistyped header
        // fails fast on both sides instead of hanging on one.
        let huge = MAXIMUM_MESSAGE + 1;
        assert!(matches!(
            read(&format!("Content-Length: {huge}\r\n\r\n")),
            Err(FramingError::TooLarge(n)) if n == huge
        ));
    }

    #[test]
    fn reports_a_truncated_body_with_what_arrived() {
        assert!(matches!(
            read("Content-Length: 10\r\n\r\nshort"),
            Err(FramingError::Truncated {
                expected: 10,
                got: 5
            })
        ));
    }

    #[test]
    fn refuses_a_frame_with_no_length() {
        assert!(matches!(
            read("Content-Type: x\r\n\r\n{}"),
            Err(FramingError::BadHeader(_))
        ));
    }

    #[test]
    fn reads_two_frames_back_to_back() {
        let mut stream =
            Cursor::new(b"Content-Length: 2\r\n\r\n{}Content-Length: 4\r\n\r\n[1,2]".to_vec());
        assert_eq!(read_frame(&mut stream).unwrap(), b"{}");
        // Deliberately wrong length in the second frame: it declares 4 and the
        // body is 5, so a reader that trusted the delimiter rather than the
        // count would not notice.
        assert_eq!(read_frame(&mut stream).unwrap(), b"[1,2");
    }

    fn read_bytes(input: &[u8]) -> Result<Vec<u8>, FramingError> {
        read_frame(&mut Cursor::new(input.to_vec()))
    }

    fn bad_header(result: Result<Vec<u8>, FramingError>) -> String {
        match result {
            Err(FramingError::BadHeader(why)) => why,
            other => panic!("expected BadHeader, got {other:?}"),
        }
    }

    /// Hands out at most one byte per call and fails every other call with
    /// `Interrupted`, as `read(2)` does when `SIGWINCH` or `SIGCHLD` lands.
    struct Interrupting {
        data: Vec<u8>,
        pos: usize,
        interrupt_next: bool,
        interrupts: usize,
    }

    impl Interrupting {
        fn new(data: &[u8]) -> Self {
            Self {
                data: data.to_vec(),
                pos: 0,
                interrupt_next: true,
                interrupts: 0,
            }
        }
    }

    impl Read for Interrupting {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.interrupt_next = !self.interrupt_next;
            if !self.interrupt_next {
                self.interrupts += 1;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            let n = out.len().min(1).min(self.data.len() - self.pos);
            out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn retries_interrupted_reads_in_header_and_body() {
        // BufReader passes the inner Interrupted straight up from fill_buf,
        // and bypasses its buffer for body reads at least its capacity, so a
        // one-byte buffer puts both read paths in front of the signal.
        let mut input = std::io::BufReader::with_capacity(
            1,
            Interrupting::new(b"X-Junk: 1\r\nContent-Length: 5\r\n\r\nhello"),
        );
        assert_eq!(read_frame(&mut input).unwrap(), b"hello");
        assert!(input.get_ref().interrupts > 30, "the reader was never interrupted");
        assert!(matches!(read_frame(&mut input), Err(FramingError::Closed)));
    }

    #[test]
    fn fill_retries_interrupted_reads() {
        let mut input = Interrupting::new(b"abc");
        let mut buf = [0u8; 3];
        fill(&mut input, &mut buf).unwrap();
        assert_eq!(&buf, b"abc");
        assert_eq!(input.interrupts, 3);
    }

    #[test]
    fn other_read_errors_still_surface() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(ErrorKind::BrokenPipe))
            }
        }
        assert!(matches!(
            fill(&mut Broken, &mut [0u8; 1]),
            Err(FramingError::Io(e)) if e.kind() == ErrorKind::BrokenPipe
        ));
    }

    #[test]
    fn header_line_cap_is_exact() {
        // "X: " + padding + "\r\n" totalling exactly the cap is accepted.
        let fits = format!("X: {}\r\n", "a".repeat(MAXIMUM_HEADER_LINE - 5));
        assert_eq!(fits.len(), MAXIMUM_HEADER_LINE);
        let frame = format!("{fits}Content-Length: 2\r\n\r\n{{}}");
        assert_eq!(read(&frame).unwrap(), b"{}");

        let too_long = format!("X: {}\r\n", "a".repeat(MAXIMUM_HEADER_LINE - 4));
        let frame = format!("{too_long}Content-Length: 2\r\n\r\n{{}}");
        assert!(bad_header(read(&frame)).contains("longer than"));
    }

    #[test]
    fn a_header_without_a_newline_is_refused_not_buffered_forever() {
        // An endless stream with no '\n': the reader must give up after the
        // cap instead of growing a line until memory runs out.
        let mut endless = std::io::BufReader::new(std::io::repeat(b'a'));
        assert!(bad_header(read_frame(&mut endless)).contains("longer than"));
    }

    #[test]
    fn header_count_cap_is_exact() {
        let ignored = "X: y\r\n".repeat(MAXIMUM_HEADERS - 1);
        let frame = format!("{ignored}Content-Length: 2\r\n\r\n{{}}");
        assert_eq!(read(&frame).unwrap(), b"{}");

        let ignored = "X: y\r\n".repeat(MAXIMUM_HEADERS);
        let frame = format!("{ignored}Content-Length: 2\r\n\r\n{{}}");
        assert!(bad_header(read(&frame)).contains("more than"));
    }

    #[test]
    fn endless_headers_are_refused() {
        let mut endless = std::io::BufReader::new(CycleHeaders);
        assert!(bad_header(read_frame(&mut endless)).contains("more than"));
    }

    /// `X: y\r\n` forever.
    struct CycleHeaders;
    impl Read for CycleHeaders {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            const LINE: &[u8] = b"X: y\r\n";
            for (i, byte) in out.iter_mut().enumerate() {
                *byte = LINE[i % LINE.len()];
            }
            Ok(out.len() - out.len() % LINE.len())
        }
    }

    #[test]
    fn non_utf8_in_an_ignored_header_is_skipped() {
        let frame = b"X-Name: \xff\xfe\x80\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_bytes(frame).unwrap(), b"{}");
    }

    #[test]
    fn non_utf8_in_a_malformed_line_or_length_is_a_bad_header() {
        // Previously Io(InvalidData) from read_line, which reads as a broken
        // pipe rather than a broken peer.
        bad_header(read_bytes(b"\xff\xfe\r\nContent-Length: 2\r\n\r\n{}"));
        bad_header(read_bytes(b"Content-Length: 2\xff\r\n\r\n{}"));
    }

    #[test]
    fn content_length_is_strict_ascii_digits() {
        for value in [
            "+2", "-2", "0x2", "2 2", "", " ", "2.0", "²",
            "\u{a0}2",  // no-break space: str::trim strips it
            "2\u{2003}", // em space
            "99999999999999999999999999", // overflows usize
        ] {
            let frame = format!("Content-Length: {value}\r\n\r\n{{}}");
            assert!(
                bad_header(read(&frame)).starts_with("Content-Length"),
                "accepted {value:?}"
            );
        }
        // ASCII whitespace around the digits is still fine (the server's
        // strtoul skips it too), as are leading zeros.
        for value in ["2", " 2 ", "\t2\t", "002"] {
            let frame = format!("Content-Length:{value}\r\n\r\n{{}}");
            assert_eq!(read(&frame).unwrap(), b"{}", "refused {value:?}");
        }
    }

    #[test]
    fn duplicate_content_length_must_agree() {
        assert_eq!(
            read("Content-Length: 2\r\ncontent-length: 02\r\n\r\n{}").unwrap(),
            b"{}"
        );
        assert!(bad_header(read("Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}x"))
            .contains("conflicting"));
    }

    #[test]
    fn end_of_stream_inside_the_header_is_a_bad_header_not_a_truncation() {
        for input in [
            "Content-Length: 2\r\n",       // no blank line
            "Content-Length: 2",           // no line ending at all
            "Content-Len",                 // part of a name
            "X: y\r\nContent-Length: 2\r", // half a CRLF
        ] {
            assert!(
                bad_header(read(input)).contains("ended inside the header"),
                "on {input:?}"
            );
        }
    }

    #[test]
    fn body_spanning_several_chunks_round_trips() {
        let body: Vec<u8> = (0..BODY_CHUNK * 3 + 17).map(|i| (i % 251) as u8).collect();
        let mut framed = Vec::new();
        write_frame(&mut framed, &body).unwrap();
        assert_eq!(read_frame(&mut Cursor::new(framed)).unwrap(), body);
    }

    #[test]
    fn truncation_past_a_chunk_boundary_counts_every_byte() {
        let expected = BODY_CHUNK * 4 + 5;
        let sent = BODY_CHUNK * 2 + 3;
        let mut frame = format!("Content-Length: {expected}\r\n\r\n").into_bytes();
        frame.extend(std::iter::repeat_n(b'x', sent));
        assert!(matches!(
            read_bytes(&frame),
            Err(FramingError::Truncated { expected: e, got }) if e == expected && got == sent
        ));
    }

    #[test]
    fn a_declared_maximum_does_not_allocate_the_maximum_up_front() {
        // The first read asks for at most one chunk, so the buffer behind it
        // is at most one chunk: a peer that promises 64 MiB and sends ten
        // bytes costs 64 KiB.
        struct Watch {
            largest: usize,
            left: usize,
        }
        impl Read for Watch {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.largest = self.largest.max(out.len());
                let n = out.len().min(self.left);
                self.left -= n;
                Ok(n)
            }
        }
        let mut input = Watch { largest: 0, left: 10 };
        assert!(matches!(
            read_body(&mut input, MAXIMUM_MESSAGE),
            Err(FramingError::Truncated { expected: MAXIMUM_MESSAGE, got: 10 })
        ));
        assert_eq!(input.largest, BODY_CHUNK);
    }

    #[test]
    fn write_frame_refuses_a_body_past_the_cap_without_writing() {
        let body = vec![0u8; MAXIMUM_MESSAGE + 1];
        let mut output = Vec::new();
        assert!(matches!(
            write_frame(&mut output, &body),
            Err(FramingError::TooLarge(n)) if n == MAXIMUM_MESSAGE + 1
        ));
        assert!(output.is_empty(), "a refused frame left bytes on the wire");

        write_frame(&mut std::io::sink(), &body[..MAXIMUM_MESSAGE]).unwrap();
    }
}

/// Kani proofs (`rake tests:kani`, or `cargo kani` in this directory).
///
/// `read_frame` itself is not proved end to end: the `format!` in its error
/// paths and the body `Vec` growth make CBMC slow out of proportion to what an
/// end-to-end proof would add. The proofs instead cover the pieces it is built
/// from (`checked_length`, `parse_length`, `line_extent`, `fill`). Bytes
/// are fully symbolic, so `\r`, `\n`, NUL and invalid UTF-8 are covered;
/// payload length is bounded because CBMC unrolls every loop.
#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const BOUND: usize = 4;

    #[kani::proof]
    fn cap_is_exact_for_every_length() {
        let n: usize = kani::any();
        match checked_length(n) {
            Ok(m) => {
                assert!(n <= MAXIMUM_MESSAGE && m == n);
            }
            Err(FramingError::TooLarge(m)) => {
                assert!(n > MAXIMUM_MESSAGE && m == n);
            }
            Err(_) => panic!("unexpected error"),
        }
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn fill_round_trip_then_closed() {
        let a: [u8; BOUND] = kani::any();
        let b: [u8; BOUND] = kani::any();
        let mut stream = &[a, b].concat()[..];
        let mut got = [0u8; BOUND];
        assert!(fill(&mut stream, &mut got).is_ok());
        assert_eq!(got, a);
        assert!(fill(&mut stream, &mut got).is_ok());
        assert_eq!(got, b);
        assert!(fill(&mut stream, &mut got[..1]).is_err());
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn short_body_reports_what_arrived() {
        let src: [u8; BOUND] = kani::any();
        let avail: usize = kani::any();
        kani::assume(avail < BOUND);
        let mut stream = &src[..avail];
        let mut got = [0u8; BOUND];
        match fill(&mut stream, &mut got) {
            Err(FramingError::Truncated { expected, got }) => {
                assert!(expected == BOUND && got == avail);
            }
            _ => panic!("expected Truncated"),
        }
    }

    /// A reader that returns symbolic short reads, as a pipe does, and fails
    /// up to `interrupts` symbolic calls with `Interrupted`, as `read(2)` does
    /// when a signal lands. `fill` must still deliver every byte in order, or
    /// report exactly how many it got.
    struct Chunky {
        data: [u8; BOUND],
        len: usize,
        pos: usize,
        interrupts: usize,
    }

    impl Read for Chunky {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.interrupts > 0 && kani::any() {
                self.interrupts -= 1;
                return Err(std::io::Error::from(ErrorKind::Interrupted));
            }
            let n: usize = kani::any();
            kani::assume(n <= out.len() && n <= self.len - self.pos);
            // Zero means end of stream, so it is only legal once drained.
            kani::assume(n > 0 || out.is_empty() || self.pos == self.len);
            out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn fill_survives_short_reads() {
        let len: usize = kani::any();
        kani::assume(len <= BOUND);
        let interrupts: usize = kani::any();
        kani::assume(interrupts <= 2);
        let mut src = Chunky { data: kani::any(), len, pos: 0, interrupts };
        let data = src.data;
        let mut buf = [0u8; BOUND];
        let want: usize = kani::any();
        kani::assume(want <= BOUND);
        match fill(&mut src, &mut buf[..want]) {
            Ok(()) => {
                assert!(want <= len);
                assert_eq!(&buf[..want], &data[..want]);
            }
            Err(FramingError::Truncated { expected, got }) => {
                assert!(expected == want && got == len && len < want);
            }
            Err(_) => panic!("unexpected error"),
        }
    }

    /// Accepted exactly when, after ASCII whitespace, what is left is one or
    /// more ASCII digits: no sign, no other byte of any kind.
    #[kani::proof]
    #[kani::unwind(6)]
    fn length_accepts_only_ascii_digits() {
        let bytes: [u8; BOUND] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= BOUND);
        let value = &bytes[..len];
        let digits = value.trim_ascii();
        let all_digits = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
        match parse_length(value) {
            Some(n) => {
                assert!(all_digits);
                // BOUND digits cannot overflow, so the value is the number.
                let mut expected = 0usize;
                for &d in digits {
                    expected = expected * 10 + usize::from(d - b'0');
                }
                assert_eq!(n, expected);
            }
            None => assert!(!all_digits),
        }
    }

    /// A line ends at the first `\n` within the cap and takes nothing past
    /// it; without one it takes everything the cap allows and is not ended.
    #[kani::proof]
    #[kani::unwind(6)]
    fn header_line_stops_at_the_first_newline_or_the_cap() {
        let src: [u8; BOUND] = kani::any();
        let avail: usize = kani::any();
        let room: usize = kani::any();
        kani::assume(avail <= BOUND);
        let (taken, complete) = line_extent(&src[..avail], room);
        let limit = avail.min(room);
        assert!(taken <= limit);
        assert!(!src[..taken.saturating_sub(1)].contains(&b'\n'));
        if complete {
            assert!(taken > 0 && src[taken - 1] == b'\n');
        } else {
            assert!(taken == limit && !src[..taken].contains(&b'\n'));
        }
    }
}
