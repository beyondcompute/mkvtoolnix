//! Starting the real encoder sidecar (`mtx-encode`) directly from `mkvtui`,
//! independent of `mkvtoolnix-core`, and verifying discovery, shortlist ordering,
//! and progress percentage reporting with real `ffmpeg`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use mkvtui::app::Encoders;

fn a_source(at: &Path) -> Option<PathBuf> {
    let path = at.join("source.mka");
    let made = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "3",
        ])
        .arg(&path)
        .status()
        .ok()?;

    made.success().then_some(path)
}

#[test]
fn sidecar_discovery_ordering_and_progress_without_duration_hint() {
    if common::encode_binary().is_none() {
        return;
    }

    let dir = tempfile::tempdir().expect("scratch tempdir");
    let (client, encoders) = mkvtui::encoder::start(dir.path());

    assert!(
        !matches!(encoders, Encoders::Missing(_)),
        "the binary is built and was not found: {encoders:?}"
    );
    assert!(
        !matches!(encoders, Encoders::Unstartable(_) | Encoders::Incompatible(_)),
        "the sidecar would not start or was incompatible: {encoders:?}"
    );

    let Some(offered) = encoders.ready() else {
        // Without ffmpeg, `encoder::start` intentionally shuts down and yields None.
        assert!(client.is_none());
        common::skip_or_fail(&format!("{:?}", encoders.why()));
        return;
    };
    let mut client = client.expect("a ready sidecar has a client");

    let named: Vec<&str> = offered
        .iter()
        .filter_map(|encoder| encoder.name())
        .collect();

    assert!(named.contains(&"libopus"), "libopus missing: {named:?}");
    assert!(named.contains(&"flac"), "flac missing: {named:?}");
    assert!(!named.contains(&"="), "ffmpeg's legend came through as an encoder");
    assert!(!named.contains(&"opus"), "experimental opus offered instead of libopus");

    let last_lossy = offered
        .iter()
        .rposition(|encoder| encoder.rate_mode() == mkvtui::app::EncoderRateMode::VariableBitrate);
    let first_lossless = offered
        .iter()
        .position(|encoder| encoder.rate_mode() == mkvtui::app::EncoderRateMode::Lossless);
    if let (Some(lossy), Some(lossless)) = (last_lossy, first_lossless) {
        assert!(
            lossy < lossless,
            "lossy encoders must precede lossless encoders: {named:?}"
        );
    }

    let Some(source) = a_source(dir.path()) else {
        common::skip_or_fail("ffmpeg would not make a source file");
        return;
    };

    let target = dir.path().join("encoded.mka");
    client
        .ask(mkvtui::wire::Encode {
            source: source.to_string_lossy().into_owned(),
            selector: mkvtui::wire::TrackSelector::AudioOrdinal { index: 0 },
            output: target.to_string_lossy().into_owned(),
            spec: mkvtui::wire::EncodeSpec::transcode(
                mkvtui::wire::CodecName::parse("libopus").unwrap(),
                Some(mkvtui::wire::Bitrate::parse("64k").unwrap()),
                mkvtui::wire::ChannelPlan::Keep,
            )
            .unwrap(),
            duration_ms: None,
        })
        .expect("the encode started");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut progressed = false;
    let mut measured = false;
    let mut finished: Option<serde_json::Value> = None;

    while std::time::Instant::now() < deadline {
        for note in client.take_notifications() {
            match note.method.as_str() {
                "encode.progress" => {
                    progressed = true;
                    measured |= mkvtui::wire::payload::<mkvtui::wire::EncodeProgress>(&note)
                        .is_some_and(|progress| progress.percent.is_some());
                }
                "encode.finished" => finished = Some(note.params.clone()),
                _ => {}
            }
        }

        if finished.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let finished = finished.expect("the encode finished within a minute");
    assert_eq!(finished["status"], "ok", "the encode failed: {finished}");
    assert!(progressed, "no encode.progress arrived");
    assert!(measured, "progress arrived without a percentage");
    assert!(target.is_file(), "the encode reported ok and produced nothing");
}
