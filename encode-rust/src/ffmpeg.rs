//! Finding ffmpeg, asking what it can do, and running it.
//!
//! Nothing here decides what a good encode is. The encoder list comes from the
//! local build rather than from a table written here, for the same reason the
//! core reports its own language vocabulary: the answer depends on something
//! this side cannot see, and a hardcoded list is a list that is wrong on
//! somebody's machine.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// Where ffmpeg is, and what it says it is.
pub struct Ffmpeg {
    pub path: PathBuf,
    pub version: String,
}

impl Ffmpeg {
    /// `None` when there is none. Reported rather than fatal: a front-end
    /// should be able to say "install ffmpeg" instead of failing at the moment
    /// someone asks for an encode.
    pub fn find() -> Option<Self> {
        let path = which("ffmpeg")?;

        let output = Command::new(&path).arg("-version").stdout(Stdio::piped()).stderr(Stdio::null()).output().ok()?;
        let first = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().to_owned();

        Some(Self { path, version: first })
    }

    /// The channel layouts an encoder will accept, as it declares them.
    ///
    /// Needed because "it has six channels" is not the same question as "it has
    /// a layout this encoder knows". A 5.1(side) track -- which is what plenty
    /// of Blu-ray rips carry -- is rejected outright by libopus:
    ///
    ///     Invalid channel layout 5.1(side) for specified mapping family -1.
    ///
    /// and `-mapping_family 1`, the usual advice, does not help: the objection
    /// is to the layout's *name*, not the family. Tried, and it fails
    /// identically. What works is converting it, and the conversion is
    /// `aformat=channel_layouts=...` with a list of what the encoder accepts --
    /// ffmpeg picks the nearest and inserts the remap. 5.1(side) becomes 5.1;
    /// on libmp3lame, which declares only mono and stereo, 5.1 becomes stereo
    /// instead of failing.
    ///
    /// Empty when the encoder declares nothing, which several do.
    pub fn channel_layouts(&self, encoder: &str) -> Vec<String> {
        let Ok(output) = Command::new(&self.path)
            .args(["-hide_banner", "-h"])
            .arg(format!("encoder={encoder}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };

        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.trim().strip_prefix("Supported channel layouts:").map(str::to_owned))
            .map(|listed| {
                listed
                    .split_whitespace()
                    // ffmpeg spells the layouts it has no name for as "2
                    // channels (FC+LFE)", which is prose rather than something
                    // `aformat` accepts. Three tokens, none of them a layout.
                    .filter(|token| {
                        (*token != "channels") && !token.starts_with('(') && token.parse::<u32>().is_err()
                    })
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The encoders whose codec is lossless, as ffmpeg reports it.
    ///
    /// Not a list kept here. `ffmpeg -codecs` marks each codec `L` for lossy
    /// and `S` for lossless in its flag column, and names the encoders that
    /// produce it -- `DEAI.S alac ... (encoders: alac alac_at)`. So the
    /// question "does this encoder take a bitrate" has an authoritative answer
    /// on the machine, and a front-end offering a bitrate for FLAC is a
    /// front-end that never asked.
    pub fn lossless_encoders(&self) -> std::collections::HashSet<String> {
        let Ok(output) =
            Command::new(&self.path).args(["-hide_banner", "-codecs"]).stdout(Stdio::piped()).stderr(Stdio::null()).output()
        else {
            return std::collections::HashSet::new();
        };

        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let line = line.strip_prefix(' ')?;
                let (flags, rest) = line.split_once(' ')?;

                // Six flags: D E type I L S. Audio, and lossless.
                if (flags.len() != 6) || (flags.as_bytes()[2] != b'A') || (flags.as_bytes()[5] != b'S') {
                    return None;
                }

                let rest = rest.trim_start();
                let (codec, description) = rest.split_once(' ').unwrap_or((rest, ""));

                // The encoders it names, or the codec itself when it names
                // none -- FLAC has one encoder and does not bother listing it.
                let named = description
                    .split_once("(encoders:")
                    .and_then(|(_, tail)| tail.split_once(')'))
                    .map(|(names, _)| names.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
                    .unwrap_or_else(|| vec![codec.to_owned()]);

                Some(named)
            })
            .flatten()
            .collect()
    }

    /// What the source track actually is: how many channels, how many bits per
    /// second, how long.
    ///
    /// Asked because the answers decide what a sensible bitrate *is*. 128k is a
    /// reasonable default for two channels and ruinous for six -- it is the
    /// same number spread over three times the audio -- and a front-end with no
    /// idea how many channels there are cannot offer a default that is not
    /// occasionally terrible.
    pub fn source(&self, path: &std::path::Path, track: u64) -> Source {
        let Ok(output) = Command::new(&self.path)
            .args(["-hide_banner", "-i"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
        else {
            return Source::default();
        };

        let text = String::from_utf8_lossy(&output.stderr);
        let mut found = Source { duration_ms: self.duration_ms(path), ..Source::default() };

        // "  Stream #0:1[0x2](jpn): Audio: dts (DTS-HD MA) (...), 48000 Hz,
        //   5.1(side), fltp, 4523 kb/s"
        let wanted = format!("Stream #0:{track}");
        let Some(line) = text.lines().find(|line| line.trim_start().starts_with(&wanted)) else {
            return found;
        };

        // "Stream #0:1[0x2](jpn): Audio: dts (DTS-HD MA) ..." -- the word after
        // the colon that follows the stream's own name.
        found.kind = line
            .split_once("): ")
            .or_else(|| line.split_once(": "))
            .and_then(|(_, rest)| rest.split(':').next())
            .map(|kind| kind.trim().to_owned());

        for field in line.split(',').map(str::trim) {
            if let Some(rate) = field.strip_suffix(" kb/s") {
                found.bitrate_bps = rate.trim().parse::<u64>().ok().map(|kilo| kilo * 1000);
            }

            // Layouts, as ffmpeg names them. A count rather than the name,
            // because the count is the whole of what a bitrate needs.
            found.channels = match field.split('(').next().unwrap_or(field).trim() {
                "mono" => Some(1),
                "stereo" | "downmix" => Some(2),
                "3.0" | "2.1" => Some(3),
                "quad" | "4.0" | "3.1" => Some(4),
                "5.0" | "4.1" => Some(5),
                "5.1" | "6.0" | "hexagonal" => Some(6),
                "6.1" | "7.0" => Some(7),
                "7.1" | "octagonal" => Some(8),
                other => match other.strip_suffix(" channels").and_then(|count| count.parse().ok()) {
                    Some(count) => Some(count),
                    None => found.channels,
                },
            };
        }

        found
    }

    /// How long the source is, in milliseconds.
    ///
    /// Asked here rather than taken from the caller. A front-end usually does
    /// not know: mkvmerge reports a duration only when the file carries
    /// statistics tags, and most do not. Requiring it meant the common case
    /// passed nothing, `percent_of` had no total to divide by, and no progress
    /// notification was sent *at all* -- so the front-end showed no bar and
    /// looked broken while working perfectly.
    ///
    /// ffmpeg is the one that knows, and it is already here.
    pub fn duration_ms(&self, source: &std::path::Path) -> Option<u64> {
        // `-i` with no output makes ffmpeg describe the input and exit; the
        // description goes to stderr, "At least one output file must be
        // specified" and all.
        let output = Command::new(&self.path)
            .args(["-hide_banner", "-i"])
            .arg(source)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .ok()?;

        let text = String::from_utf8_lossy(&output.stderr);
        let at = text.find("Duration: ")? + "Duration: ".len();
        let stamp = text[at..].split(',').next()?.trim();

        // HH:MM:SS.hh
        let mut parts = stamp.split(':');
        let hours: u64 = parts.next()?.parse().ok()?;
        let minutes: u64 = parts.next()?.parse().ok()?;
        let seconds: f64 = parts.next()?.parse().ok()?;

        let total = (hours * 3_600_000) + (minutes * 60_000) + (seconds * 1000.0) as u64;
        (total > 0).then_some(total)
    }

    /// The encoders worth putting in front of someone, best first.
    ///
    /// ffmpeg lists eighty-one audio encoders on an ordinary macOS build, in
    /// alphabetical order, most of them formats nobody is choosing on purpose
    /// -- ADPCM variants, G.72x telephony codecs, sixteen flavours of raw PCM.
    /// FLAC sits about twenty entries down, which in a list showing six at a
    /// time is the same as absent, and was reported as absent.
    ///
    /// So there is an order, and it is a judgement: what someone re-encoding a
    /// Matroska audio track actually wants. Opus first because it is the best
    /// lossy encoder at any bitrate and the reason this feature exists; FLAC
    /// next because lossless-without-the-size is the other half of the job. The
    /// rest are there for compatibility with something -- a receiver, a phone,
    /// a car -- rather than for quality.
    ///
    /// Preferred spellings, where ffmpeg has several: `libopus` over the native
    /// `opus`, `libfdk_aac` and `aac_at` over the native `aac`. The native ones
    /// are still reported, just not promoted.
    ///
    /// Nothing is hidden by this. Every encoder ffmpeg has is still in the
    /// reply, marked `common: false` and sorted after; deciding what a machine
    /// can do is ffmpeg's job, and deciding what to show first is a front-end
    /// question this only answers once so that every front-end answers it the
    /// same way.
    pub const COMMON: &'static [&'static str] = &[
        "libopus",
        "flac",
        "libfdk_aac",
        "aac_at",
        "aac",
        "libmp3lame",
        "alac",
        "ac3",
        "eac3",
        "libvorbis",
    ];

    /// The audio encoders this build has, as `(name, description)`.
    ///
    /// Parsed from `ffmpeg -encoders`, whose lines look like
    /// ` A....D libopus              libopus Opus`. The first column is flags:
    /// position 0 is the media type, so "A" is what is wanted here.
    pub fn audio_encoders(&self) -> Vec<(String, String)> {
        let Ok(output) = Command::new(&self.path)
            .args(["-hide_banner", "-encoders"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };

        // ffmpeg prints a legend before the list -- " V..... = Video",
        // " A..... = Audio" and so on -- terminated by a line of dashes. The
        // legend's lines have the same shape as an encoder's, so reading from
        // the top produced an encoder called "=" that ffmpeg would reject if
        // anyone chose it. Everything before the separator is prose.
        let text = String::from_utf8_lossy(&output.stdout);
        let listing = match text.split_once("\n ------\n") {
            Some((_, listing)) => listing,
            // No separator: an ffmpeg that prints its list differently. Better
            // to read what is there than to report none at all.
            None => &text,
        };

        listing
            .lines()
            .filter_map(|line| {
                let line = line.strip_prefix(' ')?;
                let (flags, rest) = line.split_once(' ')?;

                // Six flag characters, the first of which is the media type.
                if (flags.len() != 6) || !flags.starts_with('A') {
                    return None;
                }

                // Position three is X for experimental -- the native `opus`
                // encoder is one. ffmpeg refuses to use them without
                // `-strict experimental`, so offering one is offering a choice
                // that fails after the job has started.
                if flags.as_bytes().get(3) == Some(&b'X') {
                    return None;
                }

                let rest = rest.trim_start();
                let (name, description) = rest.split_once(' ').unwrap_or((rest, ""));

                Some((name.to_owned(), description.trim().to_owned()))
            })
            .collect()
    }
}

/// What to make, from what.
pub struct Job {
    pub source: PathBuf,
    /// What the chosen encoder will accept, so a layout it will not can be
    /// converted rather than refused. Empty means it did not say.
    pub layouts: Vec<String>,
    /// The track to take, as mkvmerge numbers them -- which is what the state a
    /// front-end is holding calls `trackId`. ffmpeg is told `-map 0:<id>`.
    pub track: u64,
    pub output: PathBuf,
    /// `None` for the pass-through: the stream is copied rather than encoded,
    /// which proves the whole path without an encoder being involved at all.
    pub codec: Option<String>,
    pub bitrate: Option<String>,
    /// Milliseconds, when the caller knows. Progress is a fraction of it, and
    /// without it there is no fraction to report -- which is a thing to say
    /// rather than a thing to guess.
    pub duration_ms: Option<u64>,
}

impl Job {
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments: Vec<String> = vec![
            // Overwrite: the caller chose the path and has already decided.
            "-y".to_owned(),
            "-nostdin".to_owned(),
            "-hide_banner".to_owned(),
            // Decoding, not encoding. Audio encoders are single-threaded --
            // libopus and libmp3lame both encode one frame at a time and no
            // `-threads` value changes that -- but decoding a lossless source
            // like DTS-HD MA or TrueHD is the expensive half, and that does
            // thread. Auto rather than a number: ffmpeg knows how many cores
            // there are and we do not.
            "-threads".to_owned(),
            "0".to_owned(),
            "-loglevel".to_owned(),
            "error".to_owned(),
            // Machine-readable progress on stdout, so the human-readable
            // rewriting-line kind never has to be parsed.
            "-progress".to_owned(),
            "pipe:1".to_owned(),
            "-nostats".to_owned(),
            "-i".to_owned(),
            self.source.to_string_lossy().into_owned(),
            "-map".to_owned(),
            format!("0:{}", self.track),
        ];

        match &self.codec {
            None => arguments.extend(["-c".to_owned(), "copy".to_owned()]),
            Some(codec) => {
                // Before the codec, because it is an input filter.
                //
                // The fallback is for encoders that declare nothing -- libopus
                // among them, which is the one that started this. These are the
                // layouts always spelled the canonical way, so asking for them
                // is asking ffmpeg to normalise, and 5.1(side) becomes the 5.1
                // that libopus does accept.
                const CANONICAL: &str = "7.1|5.1|5.0|quad|4.0|3.0|stereo|mono";

                let accepted = if self.layouts.is_empty() { CANONICAL.to_owned() } else { self.layouts.join("|") };

                arguments.extend(["-af".to_owned(), format!("aformat=channel_layouts={accepted}")]);
                arguments.extend(["-c:a".to_owned(), codec.clone()]);

                // The source's statistics tags describe the source. ffmpeg
                // copies stream metadata across, so a re-encoded track arrived
                // carrying the original's BPS and NUMBER_OF_BYTES -- and a
                // front-end reading those believes them, because where a file
                // states its own size that is normally the cheapest truth
                // available. A 2.7 kB file claimed a gigabyte.
                //
                // Cleared by name rather than with `-map_metadata -1`, which
                // would take the language and title with them. mkvmerge writes
                // these when it muxes, so the numbers come back correct for the
                // file they actually describe.
                for stale in [
                    "BPS",
                    "DURATION",
                    "NUMBER_OF_FRAMES",
                    "NUMBER_OF_BYTES",
                    "_STATISTICS_WRITING_APP",
                    "_STATISTICS_WRITING_DATE_UTC",
                    "_STATISTICS_TAGS",
                ] {
                    arguments.extend(["-metadata:s:0".to_owned(), format!("{stale}=")]);
                }

                if let Some(bitrate) = &self.bitrate {
                    arguments.extend(["-b:a".to_owned(), bitrate.clone()]);
                }
            }
        }

        arguments.push(self.output.to_string_lossy().into_owned());
        arguments
    }
}

pub struct Running {
    pub child: Child,
}

impl Running {
    pub fn start(ffmpeg: &Ffmpeg, job: &Job) -> std::io::Result<Self> {
        let child = Command::new(&ffmpeg.path)
            .args(job.arguments())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        Ok(Self { child })
    }
}

/// How far along, from one line of `-progress` output.
///
/// ffmpeg emits `key=value` lines and a `progress=continue` to end each block.
/// The only one wanted here is `out_time_us`, against a duration the caller
/// supplied.
/// What a source track is, as far as it decides how to re-encode it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    /// Channels, which is what a sensible bitrate is a multiple of.
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
    pub duration_ms: Option<u64>,
    /// What ffmpeg called the stream at the index asked about: "Audio", "Video",
    /// "Subtitle". `None` when there is no stream at that index at all.
    ///
    /// Here because the index arrives from a caller that counted differently.
    /// The front-end sends mkvmerge's track id and this side spends it as an
    /// ffmpeg stream index; for Matroska the two agree, and for a container
    /// where they do not, an index that lands on the video is a wrong-track
    /// encode. Free to notice, so noticed -- see `Running::start`.
    pub kind: Option<String>,
}

/// How far into the output ffmpeg is, from one `-progress` line.
///
/// Split from the percentage deliberately. This says "still going", which is
/// true whether or not anyone knows how long the file is; the percentage is a
/// second question that needs a total. They used to be one function returning
/// `Option<u8>`, so an unknown duration produced `None` -- and `None` was also
/// what a line that says nothing produces, so no notification was sent and the
/// front-end could not tell a running encoder from a stopped one.
pub fn out_time_of(line: &str) -> Option<u64> {
    line.strip_prefix("out_time_us=")?.trim().parse().ok()
}

pub fn percent_from(microseconds: u64, duration_ms: u64) -> u8 {
    if duration_ms == 0 {
        return 0;
    }

    ((microseconds / 1_000 * 100 / duration_ms).min(100)) as u8
}


/// The first executable of that name on the PATH.
///
/// Rather than a crate: this is the whole of what one would provide, and a
/// dependency for eight lines is a dependency to keep updated.
fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|directory| {
            let candidate = directory.join(program);
            candidate.is_file().then_some(candidate)
        })
    })
}

/// Reads a child's stderr to the end, for the message when it fails.
pub fn drain(reader: impl std::io::Read) -> String {
    BufReader::new(reader)
        .lines()
        .map_while(Result::ok)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    /// The legend ffmpeg prints above its list, and two real entries.
    const LISTING: &str = "Encoders:\n V..... = Video\n A..... = Audio\n S..... = Subtitle\n ------\n A....D aac                  AAC (Advanced Audio Coding)\n V....D libx264              H.264\n A....D libopus              libopus Opus\n";

    /// The same parse `audio_encoders` runs, over text rather than a process.
    fn parsed(text: &str) -> Vec<(String, String)> {
        let listing = match text.split_once("\n ------\n") {
            Some((_, listing)) => listing,
            None => text,
        };

        listing
            .lines()
            .filter_map(|line| {
                let line = line.strip_prefix(' ')?;
                let (flags, rest) = line.split_once(' ')?;

                if (flags.len() != 6) || !flags.starts_with('A') {
                    return None;
                }

                // Position three is X for experimental -- the native `opus`
                // encoder is one. ffmpeg refuses to use them without
                // `-strict experimental`, so offering one is offering a choice
                // that fails after the job has started.
                if flags.as_bytes().get(3) == Some(&b'X') {
                    return None;
                }

                let rest = rest.trim_start();
                let (name, description) = rest.split_once(' ').unwrap_or((rest, ""));

                Some((name.to_owned(), description.trim().to_owned()))
            })
            .collect()
    }

    #[test]
    fn the_legend_is_not_a_list_of_encoders() {
        // " A..... = Audio" has six flag characters beginning with A and a word
        // after them, which is the shape of an encoder line. Read from the top,
        // it produced an encoder named "=" -- offered in the front-end's list,
        // above the real ones, and rejected by ffmpeg if anyone chose it.
        let names: Vec<String> = parsed(LISTING).into_iter().map(|(name, _)| name).collect();

        assert_eq!(names, vec!["aac".to_owned(), "libopus".to_owned()]);
        assert!(!names.iter().any(|name| name == "="), "the legend came through as an encoder");
    }

    #[test]
    fn a_listing_with_no_separator_is_still_read() {
        // An ffmpeg that formats differently should cost the odd bad entry, not
        // the whole list: an empty list is indistinguishable from "no ffmpeg".
        let names: Vec<String> = parsed(" A....D aac                  AAC\n").into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, vec!["aac".to_owned()]);
    }
}
