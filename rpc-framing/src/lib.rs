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
//! The body is read as bytes and only then parsed. Keeping those two steps
//! separate is the entire reason the header exists: mux output reaches the
//! front-end through these frames and contains arbitrary bytes, newlines
//! included, which a line-delimited protocol would mangle.

use std::io::{BufRead, Read, Write};

/// Matches the server's cap (`rpc.cpp`). Nothing legitimate approaches it.
pub const MAXIMUM_MESSAGE: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub enum FramingError {
    /// The stream ended cleanly. Distinct from every other failure because it
    /// is the normal way a session ends, and because telling it apart from a
    /// server that has merely gone quiet is what lets a caller decide whether
    /// something is wrong.
    Closed,
    Io(std::io::Error),
    /// A header line that is not `name: value`, or a length that is not a
    /// number, or no length at all.
    BadHeader(String),
    /// A declared length past the cap.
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
                "declared length {n} exceeds the {MAXIMUM_MESSAGE} byte cap"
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

/// One non-blank header line (line ending already removed). Records the length
/// if this is the `Content-Length` header and ignores everything else.
fn parse_header_line(line: &str, length: &mut Option<usize>) -> Result<(), FramingError> {
    let Some((name, value)) = line.split_once(':') else {
        return Err(FramingError::BadHeader(line.to_owned()));
    };

    if name.trim().eq_ignore_ascii_case("content-length") {
        let value = value.trim();
        *length = Some(
            value
                .parse()
                .map_err(|_| FramingError::BadHeader(format!("Content-Length: {value}")))?,
        );
    }
    // Anything else is ignored on purpose: a future header must not break
    // an older client.
    Ok(())
}

/// Reads exactly `length` bytes (already checked against the cap).
fn read_body<R: Read>(input: &mut R, length: usize) -> Result<Vec<u8>, FramingError> {
    let mut body = vec![0u8; length];
    fill(input, &mut body)?;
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
        match input.read(&mut buf[filled..])? {
            0 => {
                return Err(FramingError::Truncated {
                    expected: length,
                    got: filled,
                })
            }
            n => filled += n,
        }
    }

    Ok(())
}

/// Reads one frame and returns its body. `Err(Closed)` at end of stream.
pub fn read_frame<R: BufRead>(input: &mut R) -> Result<Vec<u8>, FramingError> {
    let mut length: Option<usize> = None;
    let mut saw_any_header = false;

    loop {
        let mut line = String::new();
        let read = input.read_line(&mut line)?;

        if read == 0 {
            // End of stream. Mid-header this is a truncation, but with nothing
            // read at all it is simply the end of the conversation.
            return Err(if saw_any_header {
                FramingError::Truncated {
                    expected: 0,
                    got: 0,
                }
            } else {
                FramingError::Closed
            });
        }

        let line = line.trim_end_matches(['\r', '\n']);

        if line.is_empty() {
            break;
        }

        saw_any_header = true;

        parse_header_line(line, &mut length)?;
    }

    let length = length.ok_or_else(|| FramingError::BadHeader("no Content-Length".to_owned()))?;

    let length = checked_length(length)?;

    read_body(input, length)
}

/// Writes one frame. The length is `body.len()`, which is bytes.
pub fn write_frame<W: Write>(output: &mut W, body: &[u8]) -> std::io::Result<()> {
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(body)?;
    output.flush()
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
}

/// Kani proofs (`rake tests:kani`, or `cargo kani` in this directory).
///
/// `read_frame` itself is not proved end to end: its `String::read_line`
/// (memchr + UTF-8 validation) makes CBMC run for minutes even on a fully
/// concrete 21-byte frame. The proofs instead cover the pure pieces it is
/// built from (`checked_length`, `fill`). Bytes are fully
/// symbolic, so `\r`, `\n`, NUL and invalid UTF-8 are covered; payload length
/// is bounded because CBMC unrolls every loop.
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

    /// A reader that returns symbolic short reads, as a pipe does. `fill`
    /// must still deliver every byte in order, or report exactly how many it
    /// got.
    struct Chunky {
        data: [u8; BOUND],
        len: usize,
        pos: usize,
    }

    impl Read for Chunky {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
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
        let mut src = Chunky { data: kani::any(), len, pos: 0 };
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
}
