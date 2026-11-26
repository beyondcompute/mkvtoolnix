//! Stateful property-based invariant fuzzer driving the real `mkvtoolnix-core serve`.
//!
//! Generates random interleavings of structural, multi-select, attachment,
//! cover-art, metadata, global-mode, encode-replacement, save/open, canDrop,
//! and undo/redo operations across varied initial sessions and adversarial inputs,
//! verifying after every single step:
//! - `merge.validate` (`MuxConfig::findErrorInStructure()`),
//! - monotonic non-ABA file/track IDs and structural graph invariants,
//! - strict failure-atomicity on every rejected/no-op RPC (`actual == history[at]`),
//! - positive refusal checks (no wildcard RPC error swallowing),
//! - forward per-action semantic postconditions on resulting `state`,
//! - exact shadow-history `(state, argv, [canUndo, canRedo])` undo/redo equality,
//! - token-by-token `merge.save` -> independent `verifier` `merge.open` equivalence
//!   (both `persistMetadata: false` and `persistMetadata: true`),
//! - end-of-sequence and post-undo/redo real `mkvmerge` muxing + `mkvmerge -J`
//!   container inspection (tracks, order, names, languages, attachments, chapters, title),
//! - action & branch coverage telemetry (non-zero hit assertions on >= 24 cases).

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use serde_json::{Value, json};

use mtx_tui::core::client::{CallError, Client};
use mtx_tui::wire::{self, CoverCatalog, CoverSource, PreviewCoverArt};

fn connect(scratch: &Path) -> Option<Client> {
    let binary = common::core_binary()?;
    let config = scratch.join("prefs.ini");
    let qt_home = scratch.join(".qttest");
    std::fs::create_dir_all(&qt_home).expect("create isolated qt cache root");
    let scratch_str = scratch.to_str().unwrap();
    let qt_home_str = qt_home.to_str().unwrap();
    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("CFFIXED_USER_HOME", qt_home_str),
        ("XDG_CACHE_HOME", qt_home_str),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch_str),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap()),
    ];
    Some(Client::spawn(&binary, &env, scratch).expect("mkvtoolnix-core should start"))
}

struct Fixtures {
    _dir: tempfile::TempDir,
    /// Openable media inputs:
    /// 0: Rich.mkv, 1: PartA.mkv, 2: PartB.mkv, 3: Solo.eng.wav,
    /// 4: Sub.ger.srt, 5: @Odd Name.mkv, 6: ChaptersOnly.mks,
    /// 7: bitdepth-avc-10.mp4, 8: NoStats.mkv, 9: NoFileUid.mkv
    media: Vec<String>,
    /// Pre-built MultiPart configuration with `PartB.mkv` in `PartA.mkv`'s `m_additionalParts`.
    multipart_cfg: String,
    /// Standalone WAV used only as an encoded replacement track.
    encoded_wav: String,
    /// Valid 1x1 PNG image for cover art slots.
    cover_png: String,
    /// Additional external attachment files (distinct basenames from embedded attachments).
    extra_att_png: String,
    extra_att_jpg: String,
    extra_att_txt: String,
    /// Replacement OGM chapter text.
    alt_chapters: String,
    /// Scratch directory for per-case temporary exports / saves / muxes (cleaned each case).
    work_dir: PathBuf,
}

fn write_wav(path: &Path, samples: usize) {
    let data = vec![0u8; samples * 4];
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&192_000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(path, wav).expect("write wav");
}

// Valid minimal 1x1 red RGB PNG.
const TINY_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
    b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
    0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08, 0xd7, 0x63, 0xf8,
    0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00,
    0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
];

// Valid minimal 1x1 red baseline JFIF JPEG.
const TINY_JPEG: &[u8] = &[
    0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
    0x48, 0x00, 0x48, 0x00, 0x00, 0xff, 0xe1, 0x00, 0x4c, 0x45, 0x78, 0x69, 0x66, 0x00, 0x00,
    0x4d, 0x4d, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x08, 0x00, 0x01, 0x87, 0x69, 0x00, 0x04, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x1a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xa0, 0x01,
    0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xa0, 0x02, 0x00, 0x04, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0xa0, 0x03, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0xff, 0xed, 0x00, 0x38, 0x50, 0x68, 0x6f,
    0x74, 0x6f, 0x73, 0x68, 0x6f, 0x70, 0x20, 0x33, 0x2e, 0x30, 0x00, 0x38, 0x42, 0x49, 0x4d,
    0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x38, 0x42, 0x49, 0x4d, 0x04, 0x25, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x10, 0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80,
    0x09, 0x98, 0xec, 0xf8, 0x42, 0x7e, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x01, 0x00, 0x01,
    0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xc4, 0x00, 0x1f, 0x00,
    0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4,
    0x00, 0xb5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04,
    0x00, 0x00, 0x01, 0x7d, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41,
    0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42,
    0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17,
    0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
    0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77,
    0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95,
    0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2,
    0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8,
    0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4,
    0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9,
    0xfa, 0xff, 0xc4, 0x00, 0x1f, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
    0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4, 0x00, 0xb5, 0x11, 0x00, 0x02, 0x01, 0x02, 0x04, 0x04,
    0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77, 0x00, 0x01, 0x02, 0x03, 0x11,
    0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81,
    0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72,
    0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86,
    0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3,
    0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9,
    0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6,
    0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3,
    0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03, 0x05, 0x03, 0x03, 0x03, 0x05, 0x06, 0x05, 0x05,
    0x05, 0x05, 0x06, 0x08, 0x06, 0x06, 0x06, 0x06, 0x06, 0x08, 0x0a, 0x08, 0x08, 0x08, 0x08,
    0x08, 0x08, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c,
    0x0c, 0x0e, 0x0e, 0x0e, 0x0e, 0x0e, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f,
    0x0f, 0xff, 0xdb, 0x00, 0x43, 0x01, 0x02, 0x02, 0x02, 0x04, 0x04, 0x04, 0x07, 0x04, 0x04,
    0x07, 0x10, 0x0b, 0x09, 0x0b, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10,
    0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0xff, 0xdd, 0x00, 0x04, 0x00, 0x01,
    0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3f, 0x00, 0xf8,
    0xbe, 0x8a, 0x28, 0xaf, 0xe5, 0x33, 0xfd, 0xfc, 0x3f, 0xff, 0xd9,
];

fn build_fixtures() -> Option<Fixtures> {
    let mkvmerge = common::mkvmerge_binary()?;
    common::core_binary()?;
    let dir = tempfile::tempdir().expect("fixtures tempdir");
    let root = dir.path();

    let h264 = common::repo_root().join("tests/corpus/fixtures/bitdepth-avc-8.h264");
    let wav_a = root.join("src_a.wav");
    let wav_b = root.join("src_b.wav");
    let solo_wav = root.join("Solo.eng.wav");
    let encoded_wav = root.join("Encoded.wav");
    write_wav(&wav_a, 2_400);
    write_wav(&wav_b, 2_400);
    write_wav(&solo_wav, 2_400);
    write_wav(&encoded_wav, 2_400);

    let sub_srt = root.join("Sub.ger.srt");
    std::fs::write(&sub_srt, "1\n00:00:00,100 --> 00:00:00,500\nLine\n\n").expect("write srt");

    let chapters = root.join("chapters.txt");
    std::fs::write(
        &chapters,
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Intro\nCHAPTER02=00:00:00.250\nCHAPTER02NAME=Next\n",
    )
    .expect("write chapters");

    let chapters_only_src = root.join("chapters_only_src.txt");
    std::fs::write(&chapters_only_src, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Solo\n")
        .expect("write chapters only src");

    let alt_chapters = root.join("alt_chapters.txt");
    std::fs::write(
        &alt_chapters,
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Edited\n",
    )
    .expect("write alt chapters");

    let global_tags = root.join("global_tags.xml");
    std::fs::write(
        &global_tags,
        "<Tags><Tag><Simple><Name>TITLE</Name><String>FuzzMovie</String></Simple></Tag></Tags>\n",
    )
    .expect("write global tags");

    let track_tags = root.join("track_tags.xml");
    std::fs::write(
        &track_tags,
        "<Tags><Tag><Simple><Name>COMMENT</Name><String>AudioTrack</String></Simple></Tag></Tags>\n",
    )
    .expect("write track tags");

    let cover_png = root.join("poster.png");
    std::fs::write(&cover_png, TINY_PNG).expect("write cover png");

    let cover_jpg = root.join("Cover.JPG");
    std::fs::write(&cover_jpg, TINY_JPEG).expect("write cover jpg");

    let extra_att_png = root.join("extra_cover.png");
    std::fs::write(&extra_att_png, TINY_PNG).expect("write extra png");

    let extra_att_jpg = root.join("ExtraCover.JPG");
    std::fs::write(&extra_att_jpg, TINY_JPEG).expect("write extra jpg");

    let note_txt = root.join("note.txt");
    std::fs::write(&note_txt, "attachment text\n").expect("write note");

    let extra_att_txt = root.join("extra_note.txt");
    std::fs::write(&extra_att_txt, "external attachment text\n").expect("write extra note");

    let rich_mkv = root.join("Rich.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&rich_mkv)
        .arg(&h264)
        .args(["--language", "0:eng", "--tags"])
        .arg(format!("0:{}", track_tags.display()))
        .arg(&wav_a)
        .args(["--language", "0:jpn"])
        .arg(&wav_b)
        .arg(&sub_srt)
        .args(["--chapters"])
        .arg(&chapters)
        .args(["--global-tags"])
        .arg(&global_tags)
        .args(["--attachment-name", "cover.png", "--attach-file"])
        .arg(&cover_png)
        .args(["--attachment-name", "Cover.JPG", "--attach-file"])
        .arg(&cover_jpg)
        .args(["--attachment-name", "note.txt", "--attach-file"])
        .arg(&note_txt)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build Rich.mkv");

    let part_a = root.join("PartA.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&part_a)
        .arg(&h264)
        .arg(&wav_a)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build PartA.mkv");

    let part_b = root.join("PartB.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&part_b)
        .arg(&h264)
        .arg(&wav_b)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build PartB.mkv");

    let odd_mkv = root.join("@Odd Name.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&odd_mkv)
        .arg(&h264)
        .arg(&wav_a)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build @Odd Name.mkv");

    let chapters_only_mks = root.join("ChaptersOnly.mks");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&chapters_only_mks)
        .args(["--no-audio", "--chapters"])
        .arg(&chapters_only_src)
        .arg(&wav_a)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build ChaptersOnly.mks");

    let mp4_src = common::repo_root().join("tests/corpus/fixtures/bitdepth-avc-10.mp4");
    let mp4_copy = root.join("bitdepth-avc-10.mp4");
    std::fs::copy(&mp4_src, &mp4_copy).expect("copy mp4 fixture");

    let no_stats_mkv = root.join("NoStats.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "--disable-track-statistics-tags", "-o"])
        .arg(&no_stats_mkv)
        .arg(&h264)
        .arg(&wav_a)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build NoStats.mkv");

    // Matroska file with an attachment whose KaxFileUID is blanked with EbmlVoid.
    let no_uid_mkv = root.join("NoFileUid.mkv");
    let ok = Command::new(&mkvmerge)
        .args(["-q", "-o"])
        .arg(&no_uid_mkv)
        .args(["--attachment-name", "cover_nouid.png", "--attach-file"])
        .arg(&cover_png)
        .arg(&wav_a)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mkvmerge failed to build NoFileUid.mkv");
    let mut uid_bytes = std::fs::read(&no_uid_mkv).expect("read NoFileUid.mkv");
    if let Some(pos) = uid_bytes.windows(2).position(|w| w == [0x46, 0xAE]) {
        let size_byte = uid_bytes[pos + 2];
        assert_ne!(size_byte & 0x80, 0, "expected 1-byte VINT size for KaxFileUID");
        let len = (size_byte & 0x7f) as usize;
        assert!(len < 126, "unexpected KaxFileUID payload len {len}");
        uid_bytes[pos] = 0xEC;
        uid_bytes[pos + 1] = ((len + 1) as u8) | 0x80;
        for b in &mut uid_bytes[pos + 2..pos + 3 + len] {
            *b = 0;
        }
        std::fs::write(&no_uid_mkv, uid_bytes).expect("write patched NoFileUid.mkv");
    } else {
        panic!("expected KaxFileUID in NoFileUid.mkv");
    }

    // Generate MultiPart.mtxcfg with `mp_part2.h264` inside `mp_part1.h264`'s `m_additionalParts`.
    let mp_part1 = root.join("mp_part1.h264");
    let mp_part2 = root.join("mp_part2.h264");
    std::fs::copy(&h264, &mp_part1).expect("copy mp_part1.h264");
    std::fs::copy(&h264, &mp_part2).expect("copy mp_part2.h264");

    let multipart_cfg = root.join("MultiPart.mtxcfg");
    let setup_scratch = root.join(".setup_multipart");
    std::fs::create_dir_all(&setup_scratch).expect("create multipart setup dir");
    let mut setup_client = connect(&setup_scratch).expect("spawn core for multipart fixture");
    setup_client
        .call(
            "merge.new",
            json!({"paths": [mp_part1.to_string_lossy(), mp_part2.to_string_lossy()]}),
        )
        .expect("multipart merge.new");
    setup_client
        .call(
            "merge.save",
            json!({"path": multipart_cfg.to_string_lossy(), "persistMetadata": false}),
        )
        .expect("multipart merge.save");
    let mut cfg: Value = serde_json::from_slice(
        &std::fs::read(&multipart_cfg).expect("read multipart mtxcfg"),
    )
    .expect("parse multipart mtxcfg");
    let mut f0_track_ids = Vec::new();
    let f0_tracks = cfg["input"]["files"]["0"]["tracks"].as_object().unwrap();
    let n_tracks = f0_tracks["numberOfEntries"].as_u64().unwrap_or(0);
    for idx in 0..n_tracks {
        if let Some(t) = f0_tracks.get(&idx.to_string()) {
            f0_track_ids.push(t["objectID"].clone());
        }
    }
    let mut f1 = cfg["input"]["files"]["1"].clone();
    f1["additionalPart"] = json!(true);
    f1["appended"] = json!(false);
    f1["appendedTo"] = json!(0);
    f1["tracks"] = json!({ "numberOfEntries": 0 });
    f1["attachedFiles"] = json!({ "numberOfEntries": 0 });
    let mut f0 = cfg["input"]["files"]["0"].clone();
    f0["additionalParts"] = json!({ "0": f1, "numberOfEntries": 1 });
    cfg["input"]["files"] = json!({ "0": f0, "numberOfEntries": 1 });
    cfg["input"]["trackOrder"] = json!(f0_track_ids);
    std::fs::write(
        &multipart_cfg,
        serde_json::to_vec(&cfg).expect("serialize multipart mtxcfg"),
    )
    .expect("write multipart mtxcfg");
    setup_client
        .call("merge.open", json!({"path": multipart_cfg.to_string_lossy()}))
        .expect("multipart merge.open verify");
    let mp_valid = setup_client
        .call("merge.validate", json!({}))
        .expect("multipart merge.validate");
    assert_eq!(mp_valid["ok"].as_bool(), Some(true), "multipart fixture invalid: {mp_valid}");
    setup_client.shutdown();
    let _ = std::fs::remove_dir_all(&setup_scratch);

    let work_dir = root.join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    Some(Fixtures {
        _dir: dir,
        media: vec![
            rich_mkv.to_string_lossy().into_owned(),
            part_a.to_string_lossy().into_owned(),
            part_b.to_string_lossy().into_owned(),
            solo_wav.to_string_lossy().into_owned(),
            sub_srt.to_string_lossy().into_owned(),
            odd_mkv.to_string_lossy().into_owned(),
            chapters_only_mks.to_string_lossy().into_owned(),
            mp4_copy.to_string_lossy().into_owned(),
            no_stats_mkv.to_string_lossy().into_owned(),
            no_uid_mkv.to_string_lossy().into_owned(),
        ],
        multipart_cfg: multipart_cfg.to_string_lossy().into_owned(),
        encoded_wav: encoded_wav.to_string_lossy().into_owned(),
        cover_png: cover_png.to_string_lossy().into_owned(),
        extra_att_png: extra_att_png.to_string_lossy().into_owned(),
        extra_att_jpg: extra_att_jpg.to_string_lossy().into_owned(),
        extra_att_txt: extra_att_txt.to_string_lossy().into_owned(),
        alt_chapters: alt_chapters.to_string_lossy().into_owned(),
        work_dir,
    })
}

fn clean_work_dir(work_dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(work_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

#[derive(Clone, Debug)]
enum CoreAction {
    AddFile(usize),
    AppendFile(usize, usize),
    AppendPaths(usize, usize),
    UnappendFile(usize, bool),
    RemoveFile(usize, bool),
    MoveFile(usize, Vec<bool>, bool),
    MoveTrack(usize, Vec<bool>, bool),
    SetTrackName(usize, u8, bool),
    SetTrackLang(usize, u8, bool),
    EditTracksBatch(usize, usize, bool, bool),
    SetCopy(usize, bool, bool),
    SetTitle(u8),
    SetCustomDestination(bool),
    SetWebm(bool),
    SetChapterLanguage(u8),
    AddAttachment(u8),
    RemoveAttachments(usize, bool),
    ReplaceTags(usize),
    ReplaceChapters(usize),
    RestoreMetadata(usize),
    ApplyCoverArt(u8),
    InstallEncoded(usize),
    CheckCanDrop(usize, Option<usize>),
    SaveAndVerify(bool),
    Undo,
    Redo,
}

impl CoreAction {
    fn kind_name(&self) -> &'static str {
        match self {
            Self::AddFile(..) => "AddFile",
            Self::AppendFile(..) => "AppendFile",
            Self::AppendPaths(..) => "AppendPaths",
            Self::UnappendFile(..) => "UnappendFile",
            Self::RemoveFile(..) => "RemoveFile",
            Self::MoveFile(..) => "MoveFile",
            Self::MoveTrack(..) => "MoveTrack",
            Self::SetTrackName(..) => "SetTrackName",
            Self::SetTrackLang(..) => "SetTrackLang",
            Self::EditTracksBatch(..) => "EditTracksBatch",
            Self::SetCopy(..) => "SetCopy",
            Self::SetTitle(..) => "SetTitle",
            Self::SetCustomDestination(..) => "SetCustomDestination",
            Self::SetWebm(..) => "SetWebm",
            Self::SetChapterLanguage(..) => "SetChapterLanguage",
            Self::AddAttachment(..) => "AddAttachment",
            Self::RemoveAttachments(..) => "RemoveAttachments",
            Self::ReplaceTags(..) => "ReplaceTags",
            Self::ReplaceChapters(..) => "ReplaceChapters",
            Self::RestoreMetadata(..) => "RestoreMetadata",
            Self::ApplyCoverArt(..) => "ApplyCoverArt",
            Self::InstallEncoded(..) => "InstallEncoded",
            Self::CheckCanDrop(..) => "CheckCanDrop",
            Self::SaveAndVerify(..) => "SaveAndVerify",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
        }
    }
}

fn core_action() -> impl Strategy<Value = CoreAction> {
    use CoreAction::*;
    let idx = 0usize..12;
    prop_oneof![
        3 => (0usize..10).prop_map(AddFile),
        3 => (idx.clone(), idx.clone()).prop_map(|(a, b)| AppendFile(a, b)),
        2 => (0usize..10, idx.clone()).prop_map(|(m, to)| AppendPaths(m, to)),
        2 => (idx.clone(), any::<bool>()).prop_map(|(i, m)| UnappendFile(i, m)),
        3 => (idx.clone(), any::<bool>()).prop_map(|(i, m)| RemoveFile(i, m)),
        2 => (idx.clone(), proptest::collection::vec(any::<bool>(), 1..4), any::<bool>())
            .prop_map(|(i, steps, m)| MoveFile(i, steps, m)),
        3 => (idx.clone(), proptest::collection::vec(any::<bool>(), 1..4), any::<bool>())
            .prop_map(|(i, steps, m)| MoveTrack(i, steps, m)),
        2 => (idx.clone(), 0u8..3, any::<bool>()).prop_map(|(i, v, m)| SetTrackName(i, v, m)),
        2 => (idx.clone(), 0u8..4, any::<bool>()).prop_map(|(i, v, m)| SetTrackLang(i, v, m)),
        2 => (idx.clone(), idx.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(a, b, n, c)| EditTracksBatch(a, b, n, c)),
        3 => (idx.clone(), any::<bool>(), any::<bool>()).prop_map(|(i, c, m)| SetCopy(i, c, m)),
        1 => (0u8..4).prop_map(SetTitle),
        1 => any::<bool>().prop_map(SetCustomDestination),
        1 => any::<bool>().prop_map(SetWebm),
        1 => (0u8..3).prop_map(SetChapterLanguage),
        2 => (0u8..3).prop_map(AddAttachment),
        2 => (idx.clone(), any::<bool>()).prop_map(|(i, m)| RemoveAttachments(i, m)),
        2 => idx.clone().prop_map(ReplaceTags),
        1 => idx.clone().prop_map(ReplaceChapters),
        1 => idx.clone().prop_map(RestoreMetadata),
        2 => (0u8..6).prop_map(ApplyCoverArt),
        1 => idx.clone().prop_map(InstallEncoded),
        1 => (idx.clone(), prop::option::of(idx)).prop_map(|(a, b)| CheckCanDrop(a, b)),
        2 => Just(SaveAndVerify(true)),
        2 => Just(SaveAndVerify(false)),
        3 => Just(Undo),
        2 => Just(Redo),
    ]
}

#[derive(Default)]
struct Stats {
    actions: BTreeMap<&'static str, (usize, usize)>,
    mux_ok: usize,
    merge_run_ok: usize,
    track_tags_checked: usize,
    mux_self_append_err: usize,
    mux_incompatible_append_err: usize,
    save_verify_persist: usize,
    save_verify_nopersist: usize,
    resave_orphan_checked: usize,
    refused_atomic: usize,
}

impl Stats {
    fn record_attempt(&mut self, action: &CoreAction) {
        self.actions.entry(action.kind_name()).or_default().0 += 1;
    }

    fn record_commit(&mut self, action: &CoreAction) {
        self.actions.entry(action.kind_name()).or_default().1 += 1;
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    state: Value,
    argv: Value,
}

#[derive(Debug)]
enum AppliedPost {
    None,
    AddFile { path: String },
    AppendFile { from_id: String, to_id: String },
    AppendPaths { path: String, root_target_id: String },
    UnappendFile { ids: Vec<String> },
    RemoveFile { ids: Vec<String> },
    SetTrackName { targets: Vec<(String, bool, bool)>, name: String },
    SetTrackLang { targets: Vec<String>, bcp47: String },
    SetCopy { targets: Vec<(String, bool)>, copy: bool },
    SetTitle { title: String },
    SetWebm { enable: bool },
    SetCustomDestination { dest: String },
    AddAttachment { basename: String },
    RemoveAttachments { ids: Vec<String> },
    Metadata { id: String, overridden: bool },
    InstallEncoded { orig_id: String, new_id: String, path: String },
}

#[derive(Debug)]
enum EditOutcome {
    NoChange,
    Committed {
        is_drag_move: bool,
        post: AppliedPost,
    },
}

fn observe(client: &mut Client) -> Result<(Snapshot, [bool; 2], Value), TestCaseError> {
    let mut state = client
        .call("merge.state", json!({}))
        .map_err(|e| TestCaseError::fail(common::format_client_error("merge.state", client, &e)))?;
    let obj = state.as_object_mut().expect("state object");
    let available = ["undo", "redo"].map(|k| obj.remove(k).unwrap()["can"].as_bool().unwrap());
    let argv = client
        .call("merge.buildOptions", json!({}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                "merge.buildOptions",
                client,
                &e,
            ))
        })?;
    let validation = client
        .call("merge.validate", json!({}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error("merge.validate", client, &e))
        })?;
    Ok((Snapshot { state, argv }, available, validation))
}

fn is_generated_cover(track: &Value) -> bool {
    track["properties"]["generatedCover"].as_bool() == Some(true)
}

fn is_regular_kind(kind: &str) -> bool {
    matches!(kind, "video" | "audio" | "subtitles" | "buttons")
}

fn is_lang_kind(kind: &str) -> bool {
    matches!(kind, "video" | "audio" | "subtitles")
}

fn is_external_attachment(track: &Value) -> bool {
    track["type"].as_str() == Some("attachment") && track["file"].is_null()
}

fn pick(items: &[Value], idx: usize) -> Option<&Value> {
    if items.is_empty() {
        None
    } else {
        Some(&items[idx % items.len()])
    }
}

fn pick_one_or_two(items: &[Value], idx: usize, multi: bool) -> Vec<&Value> {
    if items.is_empty() {
        return Vec::new();
    }
    let first = idx % items.len();
    let mut out = vec![&items[first]];
    if multi && items.len() > 1 {
        out.push(&items[(first + 1) % items.len()]);
    }
    out
}

/// Checks core invariants that must hold after EVERY operation in ANY state.
#[allow(clippy::too_many_arguments)]
fn assert_state_invariants(
    snap: &Snapshot,
    validation: &Value,
    prev_active_files: &HashSet<String>,
    prev_active_tracks: &HashSet<String>,
    ever_seen_files: &HashSet<String>,
    ever_seen_tracks: &HashSet<String>,
    is_history_nav: bool,
    just_removed_file: bool,
    context: &str,
) -> Result<(), TestCaseError> {
    let files = snap.state["files"].as_array().expect("files array");
    let tracks = snap.state["tracks"].as_array().expect("tracks array");
    let dest = snap.state["global"]["destination"].as_str().unwrap_or("");

    // 0. Core's own `MuxConfig::findErrorInStructure()` must NEVER fail.
    let valid_ok = validation["ok"].as_bool().unwrap_or(false);
    if !valid_ok {
        let err = validation["error"].as_str().unwrap_or("");
        prop_assert!(
            dest.is_empty() && err.contains("destination file name"),
            "{context}: merge.validate reported structural/unexpected error (dest={dest:?}): {err}"
        );
    }

    // 1. Unique file IDs and monotonic non-ABA allocation (newly appearing IDs on non-history ops).
    let mut file_map: HashMap<&str, &Value> = HashMap::new();
    for file in files {
        let id = file["id"].as_str().expect("file id");
        prop_assert!(
            file_map.insert(id, file).is_none(),
            "{context}: duplicate file id {id:?}"
        );
        if !is_history_nav && !prev_active_files.contains(id) {
            prop_assert!(
                !ever_seen_files.contains(id),
                "{context}: ABA file id reuse: {id:?} was previously allocated in this session"
            );
        }
    }

    // 2. Every appended file points to a valid non-appended parent in `files`.
    for file in files {
        let id = file["id"].as_str().unwrap();
        let appended = file["appended"].as_bool().unwrap_or(false);
        let parent_id = file["appendedTo"].as_str();
        if appended {
            let parent_id = parent_id.unwrap_or("");
            let parent = file_map.get(parent_id);
            prop_assert!(
                parent.is_some(),
                "{context}: appended file {id} references missing parent {parent_id:?}"
            );
            prop_assert!(
                !parent.unwrap()["appended"].as_bool().unwrap_or(false),
                "{context}: appended file {id} chains onto appended parent {parent_id}"
            );
        } else {
            prop_assert!(
                parent_id.is_none(),
                "{context}: top-level file {id} has non-null appendedTo {parent_id:?}"
            );
        }
    }

    // 3. Unique track IDs, valid file references, valid appended-track nesting, valid tags targets.
    let mut track_ids: HashSet<&str> = HashSet::new();
    for track in tracks {
        let id = track["id"].as_str().expect("track id");
        prop_assert!(
            track_ids.insert(id),
            "{context}: duplicate track id {id:?}"
        );
        if !is_history_nav && !is_generated_cover(track) && !prev_active_tracks.contains(id) {
            prop_assert!(
                !ever_seen_tracks.contains(id),
                "{context}: ABA track id reuse: {id:?} was previously allocated in this session"
            );
        }
        if let Some(fid) = track["file"].as_str() {
            prop_assert!(
                file_map.contains_key(fid),
                "{context}: track {id} references missing file {fid:?}"
            );
        }
    }

    let mut current_parent_kind: Option<&str> = None;
    let mut current_parent_file: Option<&str> = None;
    for (idx, track) in tracks.iter().enumerate() {
        let kind = track["type"].as_str().unwrap_or("");
        let appended = track["appended"].as_bool().unwrap_or(false);
        let is_regular = is_regular_kind(kind);
        if is_regular && appended {
            prop_assert!(
                current_parent_kind.is_some_and(is_regular_kind),
                "{context}: appended track at index {idx} (type={kind}) has no regular parent (got {current_parent_kind:?})"
            );
            prop_assert_ne!(
                track["file"].as_str(),
                current_parent_file,
                "{}: appended track at index {} shares its direct parent's file {:?}",
                context,
                idx,
                current_parent_file
            );
            if current_parent_kind != Some(kind) {
                prop_assert!(
                    !track["copy"].as_bool().unwrap_or(true),
                    "{context}: type-mismatched appended track at index {idx} (type={kind} under {current_parent_kind:?}) must not be copied"
                );
            }
        } else if is_regular {
            current_parent_kind = Some(kind);
            current_parent_file = track["file"].as_str();
        } else {
            current_parent_kind = None;
            current_parent_file = None;
        }

        if let Some(target_id) = track["forTrack"].as_str() {
            prop_assert!(
                track_ids.contains(target_id),
                "{context}: tags row {} references missing track {target_id:?}",
                track["id"]
            );
        }
    }

    // 4. Closing the last file clears stale destination and title; non-empty session produces valid argv.
    let options = snap.argv["options"].as_array().expect("options array");
    if files.is_empty() {
        let has_attachments = tracks
            .iter()
            .any(|t| t["type"].as_str() == Some("attachment"));
        if just_removed_file && !has_attachments {
            prop_assert_eq!(
                snap.state["global"]["title"].as_str().unwrap_or(""),
                "",
                "{}: closing last file kept stale title",
                context
            );
            prop_assert_eq!(
                dest,
                "",
                "{}: closing last file kept stale destination",
                context
            );
        }
    } else {
        prop_assert!(
            !options.is_empty(),
            "{context}: non-empty session produced empty buildOptions"
        );
    }

    Ok(())
}

/// Verifies concrete forward semantics of a committed action against `before` -> `actual`.
fn assert_postcondition(
    before: &Value,
    actual: &Value,
    post: &AppliedPost,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let before_files = before["files"].as_array().unwrap();
    let actual_files = actual["files"].as_array().unwrap();
    let actual_tracks = actual["tracks"].as_array().unwrap();

    let find_file = |id: &str| actual_files.iter().find(|f| f["id"].as_str() == Some(id));
    let find_track = |id: &str| actual_tracks.iter().find(|t| t["id"].as_str() == Some(id));

    match post {
        AppliedPost::None => {}
        AppliedPost::AddFile { path } => {
            prop_assert_eq!(
                actual_files.len(),
                before_files.len() + 1,
                "{}: AddFile did not add exactly 1 file",
                ctx
            );
            prop_assert!(
                actual_files.iter().any(|f| f["fileName"].as_str() == Some(path)),
                "{ctx}: AddFile missing added path {path:?}"
            );
        }
        AppliedPost::AppendFile { from_id, to_id } => {
            let f = find_file(from_id)
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: appended file {from_id} vanished")))?;
            prop_assert_eq!(f["appended"].as_bool(), Some(true), "{}: AppendFile not marked appended", ctx);
            prop_assert_eq!(f["appendedTo"].as_str(), Some(to_id.as_str()), "{}: AppendFile wrong parent", ctx);
        }
        AppliedPost::AppendPaths {
            path,
            root_target_id,
        } => {
            prop_assert_eq!(
                actual_files.len(),
                before_files.len() + 1,
                "{}: AppendPaths did not add exactly 1 file",
                ctx
            );
            let before_ids: HashSet<&str> = before_files
                .iter()
                .map(|f| f["id"].as_str().unwrap())
                .collect();
            let added = actual_files
                .iter()
                .find(|f| !before_ids.contains(f["id"].as_str().unwrap()))
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: could not find newly appended file")))?;
            prop_assert_eq!(added["fileName"].as_str(), Some(path.as_str()));
            prop_assert_eq!(added["appended"].as_bool(), Some(true));
            prop_assert_eq!(added["appendedTo"].as_str(), Some(root_target_id.as_str()));
        }
        AppliedPost::UnappendFile { ids } => {
            for id in ids {
                let f = find_file(id)
                    .ok_or_else(|| TestCaseError::fail(format!("{ctx}: unappended file {id} vanished")))?;
                prop_assert_eq!(f["appended"].as_bool(), Some(false), "{}: UnappendFile stayed appended", ctx);
                prop_assert!(f["appendedTo"].is_null(), "{ctx}: UnappendFile kept appendedTo");
            }
        }
        AppliedPost::RemoveFile { ids } => {
            let removed_set: HashSet<&str> = ids.iter().map(String::as_str).collect();
            for f in before_files {
                let fid = f["id"].as_str().unwrap();
                let parent_removed = f["appendedTo"]
                    .as_str()
                    .is_some_and(|p| removed_set.contains(p));
                if removed_set.contains(fid) || parent_removed {
                    prop_assert!(
                        find_file(fid).is_none(),
                        "{ctx}: RemoveFile left file {fid} behind"
                    );
                }
            }
            if !actual_files.is_empty() {
                let before_dest = before["global"]["destination"].as_str().unwrap_or("");
                let actual_dest = actual["global"]["destination"].as_str().unwrap_or("");
                if before_dest.ends_with("custom_output.mkv") {
                    prop_assert_eq!(
                        actual_dest,
                        before_dest,
                        "{}: partial RemoveFile overwrote custom destination",
                        ctx
                    );
                } else {
                    let webm = actual["global"]["webm"].as_bool().unwrap_or(false);
                    let mut has_tracks = false;
                    let mut has_video = false;
                    let mut has_audio = false;
                    for t in actual_tracks {
                        if !t["copy"].as_bool().unwrap_or(false)
                            || t["type"].as_str() == Some("attachment")
                        {
                            continue;
                        }
                        has_tracks = true;
                        match t["type"].as_str() {
                            Some("video") => has_video = true,
                            Some("audio") => has_audio = true,
                            _ => {}
                        }
                    }
                    let expected_ext = if webm {
                        ".webm"
                    } else if has_video {
                        ".mkv"
                    } else if has_audio {
                        ".mka"
                    } else if has_tracks {
                        ".mks"
                    } else {
                        ".mkv"
                    };
                    prop_assert!(
                        actual_dest.ends_with(expected_ext),
                        "{ctx}: partial RemoveFile destination {actual_dest:?} missing expected extension {expected_ext}"
                    );
                }
            }
        }
        AppliedPost::SetTrackName { targets, name } => {
            for (id, is_top_regular, is_attachment) in targets {
                let Some(t) = find_track(id) else {
                    continue;
                };
                if *is_top_regular || (*is_attachment && !name.is_empty()) {
                    prop_assert_eq!(
                        t["name"].as_str(),
                        Some(name.as_str()),
                        "{}: SetTrackName on {} did not apply",
                        ctx,
                        id
                    );
                }
            }
        }
        AppliedPost::SetTrackLang { targets, bcp47 } => {
            for id in targets {
                let t = find_track(id)
                    .ok_or_else(|| TestCaseError::fail(format!("{ctx}: track {id} missing after SetTrackLang")))?;
                prop_assert_eq!(
                    t["language"].as_str(),
                    Some(bcp47.as_str()),
                    "{}: SetTrackLang on {} did not apply",
                    ctx,
                    id
                );
            }
        }
        AppliedPost::SetCopy { targets, copy } => {
            for (id, is_top_level) in targets {
                let t = find_track(id)
                    .ok_or_else(|| TestCaseError::fail(format!("{ctx}: track {id} missing after SetCopy")))?;
                if !*copy {
                    prop_assert_eq!(t["copy"].as_bool(), Some(false), "{}: SetCopy(false) failed on {}", ctx, id);
                } else if *is_top_level {
                    prop_assert_eq!(t["copy"].as_bool(), Some(true), "{}: SetCopy(true) failed on top-level {}", ctx, id);
                }
            }
            let prev_dest = before["global"]["destination"].as_str().unwrap_or("");
            if prev_dest.ends_with("custom_output.mkv") && !actual_files.is_empty() {
                prop_assert_eq!(
                    actual["global"]["destination"].as_str(),
                    Some(prev_dest),
                    "{}: SetCopy overwrote custom user destination",
                    ctx
                );
            }
        }
        AppliedPost::SetTitle { title } => {
            prop_assert_eq!(actual["global"]["title"].as_str(), Some(title.as_str()), "{}: SetTitle failed", ctx);
        }
        AppliedPost::SetWebm { enable } => {
            prop_assert_eq!(actual["global"]["webm"].as_bool(), Some(*enable), "{}: SetWebm failed", ctx);
        }
        AppliedPost::SetCustomDestination { dest } => {
            if !dest.is_empty() {
                prop_assert_eq!(
                    actual["global"]["destination"].as_str(),
                    Some(dest.as_str()),
                    "{}: SetCustomDestination failed",
                    ctx
                );
            }
        }
        AppliedPost::AddAttachment { basename } => {
            let before_tracks = before["tracks"].as_array().unwrap();
            prop_assert_eq!(actual_tracks.len(), before_tracks.len() + 1, "{}: AddAttachment count", ctx);
            prop_assert!(
                actual_tracks.iter().any(|t| {
                    is_external_attachment(t) && t["name"].as_str() == Some(basename.as_str())
                }),
                "{ctx}: AddAttachment missing external attachment {basename:?}"
            );
        }
        AppliedPost::RemoveAttachments { ids } => {
            for id in ids {
                prop_assert!(
                    find_track(id).is_none(),
                    "{ctx}: RemoveAttachments left {id} behind"
                );
            }
        }
        AppliedPost::Metadata { id, overridden } => {
            let t = find_track(id)
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: metadata row {id} vanished")))?;
            prop_assert_eq!(
                t["overridden"].as_bool().unwrap_or(false),
                *overridden,
                "{}: Replace/RestoreMetadata overridden flag",
                ctx
            );
            prop_assert_eq!(
                t["copy"].as_bool(),
                Some(true),
                "{}: Replace/RestoreMetadata effective copy flag",
                ctx
            );
        }
        AppliedPost::InstallEncoded {
            orig_id,
            new_id,
            path,
        } => {
            prop_assert!(
                actual_files.iter().any(|f| f["fileName"].as_str() == Some(path.as_str())),
                "{ctx}: InstallEncoded missing file {path:?}"
            );
            let orig = find_track(orig_id)
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: orig track {orig_id} vanished")))?;
            let repl = find_track(new_id)
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: new encoded track {new_id} vanished")))?;
            prop_assert_eq!(orig["copy"].as_bool(), Some(false), "{}: original track still copied", ctx);
            prop_assert_eq!(repl["copy"].as_bool(), Some(true), "{}: encoded replacement not copied", ctx);
        }
    }

    Ok(())
}

/// Splits an optional `<digits>:` track-id prefix (e.g. `--tags 0:/path/to/tags.xml`).
fn split_track_path(token: &str) -> (&str, &str) {
    if let Some((prefix, rest)) = token.split_once(':')
        && !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_digit())
    {
        return (prefix, rest);
    }
    ("", token)
}

/// Compares `buildOptions` tokens between live session and reloaded `.mtxcfg`.
///
/// With `persist_metadata == false`, every token must match literally.
/// With `persist_metadata == true`, any token whose path moved into the sibling
/// persisted-metadata directory under `work_dir` must preserve its `<tid>:` prefix
/// and reference a file with identical contents.
fn assert_argv_roundtrip_eq(
    orig: &[Value],
    reload: &[Value],
    persist_metadata: bool,
    work_dir: &Path,
    ctx: &str,
) -> Result<(), TestCaseError> {
    prop_assert_eq!(
        orig.len(),
        reload.len(),
        "{}: save/open (persistMetadata={}) changed argv length:\norig:   {:?}\nreload: {:?}",
        ctx,
        persist_metadata,
        orig,
        reload
    );

    for (i, (a, b)) in orig.iter().zip(reload.iter()).enumerate() {
        if a == b {
            continue;
        }
        prop_assert!(
            persist_metadata,
            "{ctx}: save/open (persistMetadata=false) differed at token {i}: orig={a:?}, reload={b:?}\norig:   {orig:?}\nreload: {reload:?}"
        );
        let a_str = a.as_str().unwrap_or("");
        let b_str = b.as_str().unwrap_or("");
        let (a_pref, a_path) = split_track_path(a_str);
        let (b_pref, b_path) = split_track_path(b_str);
        prop_assert_eq!(
            a_pref,
            b_pref,
            "{}: save/open metadata token {} prefix mismatch: orig={:?}, reload={:?}",
            ctx,
            i,
            a_str,
            b_str
        );
        let reload_p = Path::new(b_path);
        let orig_p = Path::new(a_path);
        prop_assert!(
            reload_p.starts_with(work_dir) && reload_p.is_file() && orig_p.is_file(),
            "{ctx}: save/open (persistMetadata=true) token {i} diverged outside persisted metadata dir: orig={a_str:?}, reload={b_str:?}"
        );
        let orig_bytes = std::fs::read(orig_p).expect("read original metadata file");
        let reload_bytes = std::fs::read(reload_p).expect("read persisted metadata file");
        prop_assert_eq!(
            orig_bytes,
            reload_bytes,
            "{}: persisted metadata bytes differed at token {} ({} vs {})",
            ctx,
            i,
            a_path,
            b_path
        );
    }
    Ok(())
}

/// Upstream `findNthOrLastTrackOfType` attaches overflow same-type tracks
/// from a multi-track appended file (e.g. 2 audio tracks in `Rich.mkv`) onto
/// the single matching parent track (e.g. `PartA.mkv` audio), causing
/// `buildAppendToMapping` to chain `<f>:<t2>:<f>:<t1>`, which `mkvmerge`
/// rejects with `"Files cannot be appended to themselves."`.
fn has_same_file_overflow_append(tracks: &[Value]) -> bool {
    let mut appended_files_under_parent: HashSet<&str> = HashSet::new();
    for track in tracks {
        let kind = track["type"].as_str().unwrap_or("");
        let appended = track["appended"].as_bool().unwrap_or(false);
        if !is_regular_kind(kind) || !appended {
            appended_files_under_parent.clear();
            continue;
        }
        if track["copy"].as_bool().unwrap_or(false)
            && let Some(fid) = track["file"].as_str()
            && !appended_files_under_parent.insert(fid)
        {
            return true;
        }
    }
    false
}

/// True when an active copied append chain mixes incompatible track codecs, types,
/// or unframed elementary H.264 (`container == "AVC/H.264"`) with framed containers.
fn has_incompatible_appended_track(files: &[Value], tracks: &[Value]) -> bool {
    let file_map: HashMap<&str, &Value> = files
        .iter()
        .filter_map(|f| f["id"].as_str().map(|id| (id, f)))
        .collect();
    let is_unframed_avc = |f: &Value| f["container"].as_str() == Some("AVC/H.264");
    let mut chain_prev: Option<(&Value, &Value)> = None;
    for track in tracks {
        let kind = track["type"].as_str().unwrap_or("");
        if !is_regular_kind(kind) {
            chain_prev = None;
            continue;
        }
        let copied = track["copy"].as_bool().unwrap_or(false);
        let appended = track["appended"].as_bool().unwrap_or(false);
        let Some(f) = track["file"].as_str().and_then(|fid| file_map.get(fid)).copied() else {
            chain_prev = None;
            continue;
        };
        if !appended {
            chain_prev = copied.then_some((track, f));
            continue;
        }
        if copied {
            if let Some((prev_t, prev_f)) = chain_prev
                && (prev_t["type"] != track["type"]
                    || prev_t["codec"] != track["codec"]
                    || is_unframed_avc(prev_f) != is_unframed_avc(f))
            {
                return true;
            }
            chain_prev = Some((track, f));
        }
    }
    false
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn expected_muxed_text(s: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        // mkvmerge's args_in_utf8 (src/common/command_line.cpp) normalizes CLI args to NFD on macOS.
        s.replace('\u{00e9}', "e\u{0301}")
    }
    #[cfg(not(target_os = "macos"))]
    {
        s.to_owned()
    }
}

fn verify_muxed_container(
    mkvmerge: &Path,
    out_path: &Path,
    snap: &Snapshot,
    args: &[String],
    stats: &mut Stats,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let files = snap.state["files"].as_array().unwrap();
    let tracks = snap.state["tracks"].as_array().unwrap();

    // End-to-end container inspection with `mkvmerge -J`.
    let probe = Command::new(mkvmerge)
        .arg("-J")
        .arg(out_path)
        .output()
        .expect("spawn mkvmerge -J");
    prop_assert!(
        probe.status.success(),
        "{ctx}: mkvmerge -J failed on muxed output {}: {}",
        out_path.display(),
        String::from_utf8_lossy(&probe.stderr)
    );
    let muxed: Value = serde_json::from_slice(&probe.stdout)
        .expect("valid mkvmerge -J JSON");

    // 1. Tracks: count, order, type, track_name, and BCP-47/ISO language.
    let expected_tracks: Vec<&Value> = tracks
        .iter()
        .filter(|t| {
            t["copy"].as_bool().unwrap_or(false)
                && !t["appended"].as_bool().unwrap_or(false)
                && t["type"].as_str().is_some_and(is_regular_kind)
        })
        .collect();
    let got_tracks = muxed["tracks"].as_array().expect("muxed tracks array");
    prop_assert_eq!(
        got_tracks.len(),
        expected_tracks.len(),
        "{}: muxed track count mismatch\nargv: {:?}\ngot: {:?}",
        ctx,
        args,
        got_tracks
    );
    for (idx, (exp, got)) in expected_tracks.iter().zip(got_tracks.iter()).enumerate() {
        prop_assert_eq!(
            got["type"].as_str(),
            exp["type"].as_str(),
            "{}: muxed track {} type mismatch",
            ctx,
            idx
        );
        let expected_name = expected_muxed_text(exp["name"].as_str().unwrap_or(""));
        prop_assert_eq!(
            got["properties"]["track_name"].as_str().unwrap_or(""),
            expected_name.as_str(),
            "{}: muxed track {} name mismatch",
            ctx,
            idx
        );
        let exp_lang = match exp["language"].as_str().unwrap_or("") {
            "" => "und",
            s => s,
        };
        let got_lang = got["properties"]["language_ietf"]
            .as_str()
            .or_else(|| got["properties"]["language"].as_str())
            .unwrap_or("und");
        prop_assert_eq!(
            got_lang,
            exp_lang,
            "{}: muxed track {} language mismatch",
            ctx,
            idx
        );

        // Verify track tags are emitted when a copied track has an active copied tags row.
        if let (Some(fid), Some(tid), Some(out_tid)) = (
            exp["file"].as_str(),
            exp["trackId"].as_u64(),
            got["id"].as_u64(),
        ) {
            let copied_tags = tracks.iter().find(|tr| {
                tr["type"].as_str() == Some("tags")
                    && tr["file"].as_str() == Some(fid)
                    && tr["trackId"].as_u64() == Some(tid)
                    && tr["copy"].as_bool() == Some(true)
            });
            if let Some(tr) = copied_tags {
                let has_user_tags = tr["overridden"].as_bool() == Some(true)
                    || exp["properties"]
                        .as_object()
                        .is_some_and(|p| p.keys().any(|k| k.starts_with("tag_") && !k.starts_with("tag__")));
                if has_user_tags {
                    let has_muxed_tags = muxed["track_tags"].as_array().is_some_and(|arr| {
                        arr.iter().any(|entry| {
                            entry["track_id"].as_u64() == Some(out_tid)
                                && entry["num_entries"].as_u64().unwrap_or(0) >= 1
                        })
                    });
                    prop_assert!(
                        has_muxed_tags,
                        "{}: missing track_tags entry for output track {} (source track {}): {:?}",
                        ctx,
                        out_tid,
                        exp["id"],
                        muxed["track_tags"]
                    );
                    stats.track_tags_checked += 1;
                }
            }
        }
    }

    // 2. Attachments: unique name set agrees (mkvmerge deduplicates identical attachments
    // across multiple copies of the same MKV) and count never exceeds selected count.
    let expected_att_list: Vec<String> = tracks
        .iter()
        .filter(|t| t["type"].as_str() == Some("attachment") && t["copy"].as_bool().unwrap_or(false))
        .map(|t| t["name"].as_str().unwrap_or("").to_owned())
        .collect();
    let got_att_list: Vec<String> = muxed["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| a["file_name"].as_str().unwrap_or("").to_owned())
        .collect();
    prop_assert!(
        got_att_list.len() <= expected_att_list.len(),
        "{ctx}: muxed attachment count {} exceeded selected {}",
        got_att_list.len(),
        expected_att_list.len()
    );
    let expected_atts: BTreeSet<String> = expected_att_list.into_iter().collect();
    let got_atts: BTreeSet<String> = got_att_list.into_iter().collect();
    prop_assert_eq!(got_atts, expected_atts, "{}: muxed attachment names mismatch", ctx);

    // 3. Chapters: presence agrees with `--chapters` or active chapters rows.
    let appended_files: HashSet<&str> = files
        .iter()
        .filter(|f| f["appended"].as_bool().unwrap_or(false))
        .filter_map(|f| f["id"].as_str())
        .collect();
    let files_with_copied_regular: HashSet<&str> = tracks
        .iter()
        .filter(|t| {
            t["copy"].as_bool().unwrap_or(false)
                && t["type"].as_str().is_some_and(is_regular_kind)
        })
        .filter_map(|t| t["file"].as_str())
        .collect();
    let expect_chapters = args.iter().any(|a| a == "--chapters")
        || tracks.iter().any(|t| {
            t["type"].as_str() == Some("chapters")
                && t["copy"].as_bool().unwrap_or(false)
                && t["file"].as_str().is_some_and(|fid| {
                    !appended_files.contains(fid) || files_with_copied_regular.contains(fid)
                })
        });
    let got_chapters = muxed["chapters"]
        .as_array()
        .is_some_and(|c| !c.is_empty());
    prop_assert_eq!(got_chapters, expect_chapters, "{}: muxed chapters presence mismatch", ctx);

    // 4. Container title when non-empty.
    if let Some(title) = snap.state["global"]["title"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        let expected_title = expected_muxed_text(title);
        prop_assert_eq!(
            muxed["container"]["properties"]["title"].as_str(),
            Some(expected_title.as_str()),
            "{}: muxed container title mismatch",
            ctx
        );
    }

    Ok(())
}

/// Runs real `mkvmerge` on `snap.argv` (redirecting `-o`/`--output` to a temp file)
/// whenever the configuration is muxable (non-empty, non-WebM, and >=1 copied regular track),
/// and verifies container tracks, languages, names, track_tags, attachments, chapters, and title.
fn verify_mkvmerge_mux(
    mkvmerge: &Path,
    snap: &Snapshot,
    work_dir: &Path,
    seq: &mut usize,
    stats: &mut Stats,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let files = snap.state["files"].as_array().unwrap();
    let tracks = snap.state["tracks"].as_array().unwrap();
    let webm = snap.state["global"]["webm"].as_bool().unwrap_or(false);
    let has_copied_regular = tracks.iter().any(|t| {
        t["copy"].as_bool().unwrap_or(false)
            && t["type"].as_str().is_some_and(is_regular_kind)
    });
    if files.is_empty() || webm || !has_copied_regular {
        return Ok(());
    }

    let expect_self_append_err = has_same_file_overflow_append(tracks);
    let expect_incompat_append_err = has_incompatible_appended_track(files, tracks);

    let options = snap.argv["options"].as_array().unwrap();
    *seq += 1;
    let out_path = work_dir.join(format!("mux_out_{seq}.mkv"));
    let out_guard = TempFileGuard(out_path.clone());
    let out_str = out_guard.0.to_str().unwrap();

    let mut args: Vec<String> = options
        .iter()
        .map(|v| v.as_str().expect("argv string").to_owned())
        .collect();
    let mut replaced_output = false;
    let mut i = 0;
    while i < args.len() {
        if (args[i] == "--output" || args[i] == "-o") && i + 1 < args.len() {
            args[i + 1] = out_str.to_owned();
            replaced_output = true;
            break;
        }
        i += 1;
    }
    if !replaced_output {
        args.insert(0, out_str.to_owned());
        args.insert(0, "--output".to_owned());
    }

    let opts_guard = TempFileGuard(work_dir.join(format!("mux_opts_{seq}.json")));
    std::fs::write(
        &opts_guard.0,
        serde_json::to_vec(&args).expect("serialize mkvmerge options"),
    )
    .expect("write mkvmerge options file");

    let output = Command::new(mkvmerge)
        .arg(format!("@{}", opts_guard.0.display()))
        .output()
        .expect("spawn mkvmerge");
    let code = output.status.code().unwrap_or(-1);
    let exists_nonempty = out_guard.0.metadata().is_ok_and(|m| m.len() > 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if expect_self_append_err {
        prop_assert!(
            code == 2
                && (stdout.contains("Files cannot be appended to themselves")
                    || stderr.contains("Files cannot be appended to themselves")),
            "{ctx}: expected mkvmerge self-append error for overflow append, got exit={code}\nargv: {args:?}\nstdout: {stdout}\nstderr: {stderr}"
        );
        stats.mux_self_append_err += 1;
        return Ok(());
    }

    if expect_incompat_append_err {
        prop_assert!(
            code == 2
                && (stdout.contains("formats do not match")
                    || stdout.contains("codecs of the two tracks are different")
                    || stderr.contains("formats do not match")),
            "{ctx}: expected mkvmerge format/codec mismatch error, got exit={code}\nargv: {args:?}\nstdout: {stdout}\nstderr: {stderr}"
        );
        stats.mux_incompatible_append_err += 1;
        return Ok(());
    }

    // mkvmerge exits 0 (ok) or 1 (warnings); exit 2 means rejected options / fatal error.
    prop_assert!(
        (code == 0 || code == 1) && exists_nonempty,
        "{ctx}: real mkvmerge failed (exit={code}, output_nonempty={exists_nonempty})\nargv: {args:?}\nstdout: {stdout}\nstderr: {stderr}"
    );

    verify_muxed_container(mkvmerge, &out_guard.0, snap, &args, stats, ctx)?;
    stats.mux_ok += 1;
    Ok(())
}

/// Executes real `merge.run` RPC on the core session (exercising `MuxOutput::prepare`,
/// `collectInputPaths`, `@`-title / option-safety, and atomic `publish()`), awaits
/// `merge.finished` + `muxing == false`, and inspects the output via `mkvmerge -J`.
fn verify_core_merge_run(
    client: &mut Client,
    mkvmerge: &Path,
    snap: &Snapshot,
    work_dir: &Path,
    seq: &mut usize,
    stats: &mut Stats,
    ctx: &str,
) -> Result<(), TestCaseError> {
    let files = snap.state["files"].as_array().unwrap();
    let tracks = snap.state["tracks"].as_array().unwrap();
    let webm = snap.state["global"]["webm"].as_bool().unwrap_or(false);
    let has_copied_regular = tracks.iter().any(|t| {
        t["copy"].as_bool().unwrap_or(false)
            && t["type"].as_str().is_some_and(is_regular_kind)
    });
    if files.is_empty() || webm || !has_copied_regular {
        return Ok(());
    }

    let expect_self_append_err = has_same_file_overflow_append(tracks);
    let expect_incompat_append_err = has_incompatible_appended_track(files, tracks);

    *seq += 1;
    let out_path = work_dir.join(format!("core_run_{seq}.mkv"));
    let out_guard = TempFileGuard(out_path.clone());
    let out_str = out_guard.0.to_str().unwrap();

    client
        .call("merge.set", json!({"key": "destination", "value": out_str}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("{ctx}: set destination before merge.run"),
                client,
                &e,
            ))
        })?;

    let argv_reply = client
        .call("merge.buildOptions", json!({}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("{ctx}: buildOptions before merge.run"),
                client,
                &e,
            ))
        })?;
    let args: Vec<String> = argv_reply["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();

    let _ = client.take_notifications();
    let started = client
        .call("merge.run", json!({"overwrite": true, "allowIncomplete": true}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("{ctx}: merge.run failed"),
                client,
                &e,
            ))
        })?;
    prop_assert_eq!(started["started"].as_bool(), Some(true), "{}: merge.run started != true", ctx);

    let mut finished = None;
    for _ in 0..400 {
        for note in client.take_notifications() {
            if note.method == "merge.finished" {
                finished = Some(note.params);
            }
        }
        if finished.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let finished = finished.ok_or_else(|| {
        TestCaseError::fail(format!("{ctx}: merge.run timed out waiting for merge.finished"))
    })?;

    let state = client
        .call("merge.state", json!({}))
        .map_err(|e| {
            TestCaseError::fail(common::format_client_error(
                &format!("{ctx}: merge.state after merge.finished"),
                client,
                &e,
            ))
        })?;
    prop_assert_eq!(
        state["muxing"].as_bool(),
        Some(false),
        "{}: muxing remained true after merge.finished",
        ctx
    );

    let status = finished["status"].as_str().unwrap_or("");
    if expect_self_append_err {
        prop_assert_eq!(
            status,
            "failed",
            "{}: expected failed merge.run on overflow self-append: {}",
            ctx,
            finished
        );
        stats.mux_self_append_err += 1;
        return Ok(());
    }

    if expect_incompat_append_err {
        prop_assert_eq!(
            status,
            "failed",
            "{}: expected failed merge.run on incompatible appended stream: {}",
            ctx,
            finished
        );
        stats.mux_incompatible_append_err += 1;
        return Ok(());
    }

    let exists_nonempty = out_guard.0.metadata().is_ok_and(|m| m.len() > 0);
    prop_assert!(
        matches!(status, "ok" | "warnings") && exists_nonempty,
        "{ctx}: merge.run failed (finished={finished}, output_nonempty={exists_nonempty})\nargv: {args:?}"
    );

    verify_muxed_container(mkvmerge, &out_guard.0, snap, &args, stats, ctx)?;
    stats.merge_run_ok += 1;
    Ok(())
}

/// Applies one fuzz action; returns `Ok(EditOutcome::Committed { .. })` when a core
/// state-changing operation ran, or `Ok(EditOutcome::NoChange)` otherwise.
fn apply_action(
    client: &mut Client,
    verifier: &mut Client,
    current: &Snapshot,
    action: &CoreAction,
    fixtures: &Fixtures,
    seq: &mut usize,
    stats: &mut Stats,
) -> Result<EditOutcome, TestCaseError> {
    use CoreAction::*;
    let files = current.state["files"].as_array().unwrap();
    let tracks = current.state["tracks"].as_array().unwrap();
    let webm = current.state["global"]["webm"].as_bool().unwrap_or(false);
    let dir_str = |up| if up { "up" } else { "down" };

    match action {
        AddFile(i) => {
            let path = fixtures.media[*i % fixtures.media.len()].clone();
            if files.iter().any(|f| f["fileName"].as_str() == Some(path.as_str())) {
                return Ok(EditOutcome::NoChange);
            }
            client
                .call("merge.addFiles", json!({"paths": [path]}))
                .map_err(|e| TestCaseError::fail(format!("addFiles failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::AddFile { path },
            })
        }
        AppendFile(from_idx, to_idx) => {
            let standalone: Vec<&Value> = files
                .iter()
                .filter(|f| {
                    !f["appended"].as_bool().unwrap_or(false)
                        && !files.iter().any(|c| c["appendedTo"] == f["id"])
                })
                .collect();
            if standalone.len() < 2 {
                return Ok(EditOutcome::NoChange);
            }
            let from = standalone[*from_idx % standalone.len()];
            let mut to = standalone[*to_idx % standalone.len()];
            if from["id"] == to["id"] {
                to = standalone[(*to_idx + 1) % standalone.len()];
            }
            let from_id = from["id"].as_str().unwrap().to_owned();
            let to_id = to["id"].as_str().unwrap().to_owned();
            let has_remaining_regular = tracks.iter().any(|t| {
                t["file"].as_str() != Some(from_id.as_str())
                    && t["type"].as_str().is_some_and(is_regular_kind)
            });
            let res = client.call(
                "merge.appendFiles",
                json!({"files": [from_id], "target": to_id}),
            );
            if !has_remaining_regular {
                prop_assert!(
                    matches!(&res, Err(CallError::Rpc(e)) if e.message.contains("no regular tracks")),
                    "expected no-regular-tracks refusal on appendFiles, got {res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("appendFiles failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::AppendFile { from_id, to_id },
            })
        }
        AppendPaths(media_idx, to_idx) => {
            if files.is_empty() || files.len() >= 6 {
                return Ok(EditOutcome::NoChange);
            }
            let target = pick(files, *to_idx).unwrap();
            let root_target_id = if target["appended"].as_bool().unwrap_or(false) {
                target["appendedTo"].as_str().unwrap().to_owned()
            } else {
                target["id"].as_str().unwrap().to_owned()
            };
            let path = fixtures.media[*media_idx % fixtures.media.len()].clone();
            let has_regular = tracks
                .iter()
                .any(|t| t["type"].as_str().is_some_and(is_regular_kind));
            let res = client.call(
                "merge.appendFiles",
                json!({"paths": [path], "target": target["id"]}),
            );
            if !has_regular {
                prop_assert!(
                    matches!(&res, Err(CallError::Rpc(e)) if e.message.contains("no regular tracks")),
                    "expected no-regular-tracks refusal on appendFiles(paths), got {res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("appendFiles(paths) failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::AppendPaths {
                    path,
                    root_target_id,
                },
            })
        }
        UnappendFile(i, multi) => {
            let appended: Vec<Value> = files
                .iter()
                .filter(|f| f["appended"].as_bool().unwrap_or(false))
                .cloned()
                .collect();
            let chosen = pick_one_or_two(&appended, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<String> = chosen
                .iter()
                .map(|f| f["id"].as_str().unwrap().to_owned())
                .collect();
            client
                .call("merge.unappendFiles", json!({"files": ids}))
                .map_err(|e| TestCaseError::fail(format!("unappendFiles failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::UnappendFile { ids },
            })
        }
        RemoveFile(i, multi) => {
            let chosen = pick_one_or_two(files, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<String> = chosen
                .iter()
                .map(|f| f["id"].as_str().unwrap().to_owned())
                .collect();
            client
                .call("merge.removeFiles", json!({"files": ids}))
                .map_err(|e| TestCaseError::fail(format!("removeFiles failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::RemoveFile { ids },
            })
        }
        MoveFile(i, steps, multi) => {
            let chosen = pick_one_or_two(files, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<&str> = chosen.iter().map(|f| f["id"].as_str().unwrap()).collect();
            let mut before = current.state["files"].clone();
            let mut moved = false;
            let mut checkpoint: Option<String> = None;
            for &up in steps {
                let mut params = json!({"files": ids, "direction": dir_str(up)});
                if let Some(cp) = &checkpoint {
                    params["afterMove"] = json!(cp);
                }
                let reply = client
                    .call("merge.moveFiles", params)
                    .map_err(|e| TestCaseError::fail(format!("moveFiles failed: {e}")))?;
                let changed = before != reply["files"];
                prop_assert_eq!(reply["moved"].as_bool(), Some(changed));
                prop_assert_eq!(reply["moveCheckpoint"].is_string(), changed);
                if changed {
                    checkpoint = reply["moveCheckpoint"].as_str().map(str::to_owned);
                }
                moved |= changed;
                before = reply["files"].clone();
            }
            if moved {
                Ok(EditOutcome::Committed {
                    is_drag_move: true,
                    post: AppliedPost::None,
                })
            } else {
                Ok(EditOutcome::NoChange)
            }
        }
        MoveTrack(i, steps, multi) => {
            let chosen = pick_one_or_two(tracks, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let has_non_track_att = chosen
                .iter()
                .any(|t| is_generated_cover(t) || is_external_attachment(t));
            let ids: Vec<&str> = chosen.iter().map(|t| t["id"].as_str().unwrap()).collect();
            if has_non_track_att {
                let res = client.call(
                    "merge.moveTracks",
                    json!({"tracks": ids, "direction": "up"}),
                );
                prop_assert!(
                    matches!(res, Err(CallError::Rpc(_))),
                    "expected RPC refusal moving non-track attachment, got {res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            let mut before = current.state["tracks"].clone();
            let mut moved = false;
            let mut checkpoint: Option<String> = None;
            for &up in steps {
                let mut params = json!({"tracks": ids, "direction": dir_str(up)});
                if let Some(cp) = &checkpoint {
                    params["afterMove"] = json!(cp);
                }
                let reply = client
                    .call("merge.moveTracks", params)
                    .map_err(|e| TestCaseError::fail(format!("moveTracks failed: {e}")))?;
                let changed = before != reply["tracks"];
                prop_assert_eq!(reply["moved"].as_bool(), Some(changed));
                prop_assert_eq!(reply["moveCheckpoint"].is_string(), changed);
                if changed {
                    checkpoint = reply["moveCheckpoint"].as_str().map(str::to_owned);
                }
                moved |= changed;
                before = reply["tracks"].clone();
            }
            if moved {
                Ok(EditOutcome::Committed {
                    is_drag_move: true,
                    post: AppliedPost::None,
                })
            } else {
                Ok(EditOutcome::NoChange)
            }
        }
        SetTrackName(i, variant, multi) => {
            let chosen = pick_one_or_two(tracks, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<&str> = chosen.iter().map(|t| t["id"].as_str().unwrap()).collect();
            let name = ["", "Main", "Commentary"][(*variant as usize) % 3].to_owned();
            let res = client.call(
                "merge.setTrack",
                json!({"tracks": ids, "props": {"name": name}}),
            );
            if chosen.iter().any(|t| is_generated_cover(t)) {
                prop_assert!(matches!(res, Err(CallError::Rpc(_))));
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("setTrack name failed: {e}")))?;
            let targets = chosen
                .iter()
                .map(|t| {
                    let kind = t["type"].as_str().unwrap_or("");
                    let appended = t["appended"].as_bool().unwrap_or(false);
                    (
                        t["id"].as_str().unwrap().to_owned(),
                        !appended && is_regular_kind(kind),
                        kind == "attachment",
                    )
                })
                .collect();
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetTrackName { targets, name },
            })
        }
        SetTrackLang(i, variant, multi) => {
            let chosen = pick_one_or_two(tracks, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<&str> = chosen.iter().map(|t| t["id"].as_str().unwrap()).collect();
            let (lang, bcp47) = [
                ("eng", "en"),
                ("deu", "de"),
                ("jpn", "ja"),
                ("und", "und"),
            ][(*variant as usize) % 4];
            let res = client.call(
                "merge.setTrack",
                json!({"tracks": ids, "props": {"language": lang}}),
            );
            if chosen.iter().any(|t| is_generated_cover(t)) {
                prop_assert!(matches!(res, Err(CallError::Rpc(_))));
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("setTrack lang failed: {e}")))?;
            let targets = chosen
                .iter()
                .filter(|t| {
                    !t["appended"].as_bool().unwrap_or(false)
                        && t["type"].as_str().is_some_and(is_lang_kind)
                })
                .map(|t| t["id"].as_str().unwrap().to_owned())
                .collect();
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetTrackLang {
                    targets,
                    bcp47: bcp47.to_owned(),
                },
            })
        }
        EditTracksBatch(a, b, named, copy) => {
            let Some(t1) = pick(tracks, *a) else {
                return Ok(EditOutcome::NoChange);
            };
            let name = if *named { "Batch" } else { "" };
            let mut edits = vec![
                json!({"kind": "property", "track": t1["id"], "key": "name", "value": name}),
                json!({"kind": "copy", "track": t1["id"], "copy": copy}),
            ];
            let mut any_gen_cover = is_generated_cover(t1);
            if tracks.len() > 1 {
                let t2 = &tracks[*b % tracks.len()];
                if t2["id"] != t1["id"] {
                    any_gen_cover |= is_generated_cover(t2);
                    edits.push(json!({"kind": "copy", "track": t2["id"], "copy": !copy}));
                }
            }
            let res = client.call("merge.editTracks", json!({"edits": edits}));
            if any_gen_cover {
                prop_assert!(matches!(res, Err(CallError::Rpc(_))));
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("editTracks failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::None,
            })
        }
        SetCopy(i, copy, multi) => {
            let chosen = pick_one_or_two(tracks, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let params = if chosen.len() == 1 {
                json!({"track": chosen[0]["id"], "copy": copy})
            } else {
                let ids: Vec<&str> = chosen.iter().map(|t| t["id"].as_str().unwrap()).collect();
                json!({"tracks": ids, "copy": copy})
            };
            let res = client.call("merge.setCopy", params);
            if chosen.iter().any(|t| is_generated_cover(t)) {
                prop_assert!(matches!(res, Err(CallError::Rpc(_))));
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("setCopy failed: {e}")))?;
            let targets = chosen
                .iter()
                .map(|t| {
                    (
                        t["id"].as_str().unwrap().to_owned(),
                        !t["appended"].as_bool().unwrap_or(false),
                    )
                })
                .collect();
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetCopy {
                    targets,
                    copy: *copy,
                },
            })
        }
        SetTitle(v) => {
            let title = ["", "Director Cut", "@evil -o title", "Café 日本"][(*v as usize) % 4].to_owned();
            client
                .call("merge.set", json!({"key": "title", "value": title}))
                .map_err(|e| TestCaseError::fail(format!("set title failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetTitle { title },
            })
        }
        SetCustomDestination(set_custom) => {
            if files.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let dest = if *set_custom {
                fixtures
                    .work_dir
                    .join("custom_output.mkv")
                    .to_string_lossy()
                    .into_owned()
            } else {
                String::new()
            };
            client
                .call("merge.set", json!({"key": "destination", "value": dest}))
                .map_err(|e| TestCaseError::fail(format!("set destination failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetCustomDestination { dest },
            })
        }
        SetWebm(enable) => {
            client
                .call("merge.set", json!({"key": "webm", "value": enable}))
                .map_err(|e| TestCaseError::fail(format!("set webm failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::SetWebm { enable: *enable },
            })
        }
        SetChapterLanguage(v) => {
            let lang = ["und", "eng", "deu"][(*v as usize) % 3];
            client
                .call("merge.set", json!({"key": "chapter-language", "value": lang}))
                .map_err(|e| TestCaseError::fail(format!("set chapter-language failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::None,
            })
        }
        AddAttachment(which) => {
            let path = match which % 3 {
                0 => &fixtures.extra_att_png,
                1 => &fixtures.extra_att_jpg,
                _ => &fixtures.extra_att_txt,
            };
            let basename = Path::new(path)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let res = client.call("merge.addAttachments", json!({"paths": [path]}));
            if webm {
                prop_assert!(
                    matches!(&res, Err(CallError::Rpc(e)) if e.message.contains("WebM")),
                    "WebM mode must refuse merge.addAttachments, got {res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            res.map_err(|e| TestCaseError::fail(format!("addAttachments failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::AddAttachment { basename },
            })
        }
        RemoveAttachments(i, multi) => {
            let removable: Vec<Value> = tracks
                .iter()
                .filter(|t| is_external_attachment(t) && !is_generated_cover(t))
                .cloned()
                .collect();
            let chosen = pick_one_or_two(&removable, *i, *multi);
            if chosen.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let ids: Vec<String> = chosen
                .iter()
                .map(|t| t["id"].as_str().unwrap().to_owned())
                .collect();
            client
                .call("merge.removeAttachments", json!({"attachments": ids}))
                .map_err(|e| TestCaseError::fail(format!("removeAttachments failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::RemoveAttachments { ids },
            })
        }
        ReplaceTags(i) => {
            let tag_rows: Vec<&Value> = tracks
                .iter()
                .filter(|t| matches!(t["type"].as_str(), Some("tags" | "global-tags")))
                .collect();
            let Some(row) = tag_rows.get(*i % tag_rows.len().max(1)).copied() else {
                return Ok(EditOutcome::NoChange);
            };
            let id = row["id"].as_str().unwrap().to_owned();
            *seq += 1;
            let export_dir = fixtures.work_dir.join(format!("tags_{seq}"));
            std::fs::create_dir_all(&export_dir).unwrap();
            let exported = match client.call(
                "merge.editTags",
                json!({"track": id, "into": export_dir.to_str().unwrap()}),
            ) {
                Ok(v) => v,
                Err(CallError::Rpc(e)) => {
                    prop_assert!(
                        e.message.to_lowercase().contains("statistics"),
                        "unexpected editTags RPC error on {id}: {e}"
                    );
                    stats.refused_atomic += 1;
                    return Ok(EditOutcome::NoChange);
                }
                Err(e) => return Err(TestCaseError::fail(format!("editTags transport failed: {e}"))),
            };
            let xml_path = exported["path"].as_str().unwrap();
            std::fs::write(
                xml_path,
                format!(
                    "<Tags><Tag><Simple><Name>FUZZ</Name><String>v{seq}</String></Simple></Tag></Tags>\n"
                ),
            )
            .unwrap();
            client
                .call(
                    "merge.replaceMetadata",
                    json!({"track": id, "path": xml_path}),
                )
                .map_err(|e| TestCaseError::fail(format!("replaceMetadata tags failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::Metadata {
                    id,
                    overridden: true,
                },
            })
        }
        ReplaceChapters(i) => {
            let chap_rows: Vec<&Value> = tracks
                .iter()
                .filter(|t| t["type"].as_str() == Some("chapters"))
                .collect();
            let Some(row) = chap_rows.get(*i % chap_rows.len().max(1)).copied() else {
                return Ok(EditOutcome::NoChange);
            };
            let id = row["id"].as_str().unwrap().to_owned();
            client
                .call(
                    "merge.replaceMetadata",
                    json!({"track": id, "path": fixtures.alt_chapters}),
                )
                .map_err(|e| TestCaseError::fail(format!("replaceMetadata chapters failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::Metadata {
                    id,
                    overridden: true,
                },
            })
        }
        RestoreMetadata(i) => {
            let meta_rows: Vec<&Value> = tracks
                .iter()
                .filter(|t| matches!(t["type"].as_str(), Some("tags" | "global-tags" | "chapters")))
                .collect();
            let Some(row) = meta_rows.get(*i % meta_rows.len().max(1)).copied() else {
                return Ok(EditOutcome::NoChange);
            };
            let id = row["id"].as_str().unwrap().to_owned();
            client
                .call("merge.replaceMetadata", json!({"track": id, "path": ""}))
                .map_err(|e| TestCaseError::fail(format!("restoreMetadata failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::Metadata {
                    id,
                    overridden: false,
                },
            })
        }
        ApplyCoverArt(mode) => {
            let catalog: CoverCatalog = client
                .ask(wire::CoverArtContext {})
                .map_err(|e| TestCaseError::fail(format!("merge.coverArt failed: {e}")))?;
            let existing_img = catalog
                .images
                .first()
                .map(|img| CoverSource::Image {
                    image: img.id.clone(),
                });
            let choices: [Option<CoverSource>; 4] = match mode % 6 {
                0 => [
                    Some(CoverSource::Path {
                        path: fixtures.cover_png.clone(),
                    }),
                    None,
                    None,
                    None,
                ],
                1 => [
                    Some(CoverSource::Path {
                        path: fixtures.cover_png.clone(),
                    }),
                    Some(CoverSource::Generate { generate: true }),
                    None,
                    None,
                ],
                2 => [
                    None,
                    None,
                    Some(CoverSource::Path {
                        path: fixtures.cover_png.clone(),
                    }),
                    Some(CoverSource::Generate { generate: true }),
                ],
                3 => [
                    existing_img.clone(),
                    existing_img
                        .as_ref()
                        .map(|_| CoverSource::Generate { generate: true }),
                    None,
                    None,
                ],
                4 => [
                    None,
                    None,
                    existing_img.clone(),
                    existing_img
                        .as_ref()
                        .map(|_| CoverSource::Generate { generate: true }),
                ],
                _ => [None, None, None, None],
            };
            let preview_res = client.ask(PreviewCoverArt {
                choices: choices.clone(),
            });
            if webm {
                prop_assert!(
                    matches!(preview_res, Err(CallError::Rpc(_))),
                    "WebM mode must refuse previewCoverArt, got {preview_res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            let plan = preview_res
                .map_err(|e| TestCaseError::fail(format!("previewCoverArt failed: {e}")))?;
            client
                .ask(wire::ApplyCoverArt {
                    choices,
                    preview: plan,
                })
                .map_err(|e| TestCaseError::fail(format!("applyCoverArt failed: {e}")))?;
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::None,
            })
        }
        InstallEncoded(i) => {
            if files
                .iter()
                .any(|f| f["fileName"].as_str() == Some(fixtures.encoded_wav.as_str()))
            {
                return Ok(EditOutcome::NoChange);
            }
            let audio: Vec<(usize, &Value)> = tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t["type"].as_str() == Some("audio") && !t["appended"].as_bool().unwrap_or(false)
                })
                .collect();
            if audio.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            let (_, track) = audio[*i % audio.len()];
            let orig_id = track["id"].as_str().unwrap().to_owned();
            let has_appended_children = tracks
                .iter()
                .any(|cand| cand["appendedTo"].as_str() == Some(orig_id.as_str()));
            let res = client.call(
                "merge.installEncodedTrack",
                json!({"track": orig_id, "path": fixtures.encoded_wav}),
            );
            if has_appended_children {
                prop_assert!(
                    matches!(&res, Err(CallError::Rpc(e)) if e.message.contains("standalone audio")),
                    "expected standalone-audio refusal on track with appended children, got {res:?}"
                );
                stats.refused_atomic += 1;
                return Ok(EditOutcome::NoChange);
            }
            let reply = res.map_err(|e| TestCaseError::fail(format!("installEncodedTrack failed: {e}")))?;
            let new_id = reply["track"]
                .as_str()
                .ok_or_else(|| TestCaseError::fail(format!("missing track id in installEncodedTrack reply: {reply:?}")))?
                .to_owned();
            Ok(EditOutcome::Committed {
                is_drag_move: false,
                post: AppliedPost::InstallEncoded {
                    orig_id,
                    new_id,
                    path: fixtures.encoded_wav.clone(),
                },
            })
        }
        CheckCanDrop(src_idx, dst_idx) => {
            let movable: Vec<&Value> = tracks
                .iter()
                .filter(|t| !is_generated_cover(t) && !is_external_attachment(t))
                .collect();
            let Some(src) = movable.get(*src_idx % movable.len().max(1)).copied() else {
                return Ok(EditOutcome::NoChange);
            };
            let target = dst_idx
                .and_then(|j| movable.get(j % movable.len().max(1)).copied());
            let mut params = json!({"tracks": [src["id"]]});
            if let Some(t) = target {
                params["target"] = json!(t["id"]);
            }
            let reply = client
                .call("merge.canDrop", params)
                .map_err(|e| TestCaseError::fail(format!("canDrop failed: {e}")))?;
            let allowed = reply["allowed"].as_bool().expect("allowed bool");
            let src_appended = src["appended"].as_bool().unwrap_or(false);
            let src_kind = src["type"].as_str().unwrap_or("");
            if is_regular_kind(src_kind) {
                match target {
                    None if src_appended => prop_assert!(
                        !allowed,
                        "canDrop allowed dropping appended track {} onto root",
                        src["id"]
                    ),
                    Some(dst) => {
                        let dst_appended = dst["appended"].as_bool().unwrap_or(false);
                        let dst_kind = dst["type"].as_str().unwrap_or("");
                        if !src_appended {
                            prop_assert!(
                                !allowed,
                                "canDrop allowed dropping top-level track {} onto track {}",
                                src["id"],
                                dst["id"]
                            );
                        } else if dst_appended || (is_regular_kind(dst_kind) && dst_kind != src_kind) {
                            prop_assert!(
                                !allowed,
                                "canDrop allowed dropping appended {src_kind} onto {dst_kind} (appended={dst_appended})"
                            );
                        }
                    }
                    _ => {}
                }
            }
            Ok(EditOutcome::NoChange)
        }
        SaveAndVerify(persist_metadata) => {
            if files.is_empty() {
                return Ok(EditOutcome::NoChange);
            }
            *seq += 1;
            let save_dir = fixtures.work_dir.join(format!("save_{seq}"));
            std::fs::create_dir_all(&save_dir).unwrap();
            let cfg_path = save_dir.join(format!("fuzz_{seq}.mtxcfg"));
            let cfg_str = cfg_path.to_str().unwrap();
            client
                .call(
                    "merge.save",
                    json!({"path": cfg_str, "persistMetadata": persist_metadata}),
                )
                .map_err(|e| TestCaseError::fail(format!("merge.save failed: {e}")))?;
            let reloaded_state = verifier
                .call("merge.open", json!({"path": cfg_str}))
                .map_err(|e| TestCaseError::fail(format!("verifier merge.open failed: {e}")))?;
            let reloaded_argv = verifier
                .call("merge.buildOptions", json!({}))
                .map_err(|e| TestCaseError::fail(format!("verifier buildOptions failed: {e}")))?;

            let orig_opts = current.argv["options"].as_array().unwrap();
            let reload_opts = reloaded_argv["options"].as_array().unwrap();
            assert_argv_roundtrip_eq(
                orig_opts,
                reload_opts,
                *persist_metadata,
                &save_dir,
                "SaveAndVerify",
            )?;

            // Structural state projection must also agree across save/open.
            let reload_files = reloaded_state["files"].as_array().unwrap();
            let reload_tracks = reloaded_state["tracks"].as_array().unwrap();
            prop_assert_eq!(files.len(), reload_files.len(), "save/open changed file count");
            prop_assert_eq!(tracks.len(), reload_tracks.len(), "save/open changed track count");
            for (idx, (orig_t, rel_t)) in tracks.iter().zip(reload_tracks.iter()).enumerate() {
                for field in ["type", "copy", "appended", "name", "language"] {
                    prop_assert_eq!(
                        &orig_t[field],
                        &rel_t[field],
                        "save/open track {} mismatch on {}",
                        idx,
                        field
                    );
                }
            }
            if *persist_metadata {
                let count_meta_dirs = |dir: &Path| -> usize {
                    std::fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| {
                            e.file_type().is_ok_and(|t| t.is_dir())
                                && e.file_name()
                                    .to_string_lossy()
                                    .starts_with("mkvtoolnix-metadata-")
                        })
                        .count()
                };
                let dirs_before = count_meta_dirs(&save_dir);
                let has_overridden = tracks
                    .iter()
                    .any(|t| t["overridden"].as_bool() == Some(true));
                prop_assert!(dirs_before <= 1, "expected at most 1 metadata dir after save, found {dirs_before}");
                if has_overridden {
                    prop_assert_eq!(dirs_before, 1, "expected 1 persisted metadata dir when overridden metadata exists");
                    verifier
                        .call(
                            "merge.save",
                            json!({"path": cfg_str, "persistMetadata": true}),
                        )
                        .map_err(|e| TestCaseError::fail(format!("verifier resave 1 failed: {e}")))?;
                    verifier
                        .call(
                            "merge.save",
                            json!({"path": cfg_str, "persistMetadata": true}),
                        )
                        .map_err(|e| TestCaseError::fail(format!("verifier resave 2 failed: {e}")))?;
                    let dirs_after = count_meta_dirs(&save_dir);
                    prop_assert_eq!(
                        dirs_after,
                        dirs_before,
                        "in-place reopen+resave accumulated orphan mkvtoolnix-metadata-* dirs ({} -> {})",
                        dirs_before,
                        dirs_after
                    );
                    stats.resave_orphan_checked += 1;
                }
                stats.save_verify_persist += 1;
            } else {
                stats.save_verify_nopersist += 1;
            }
            Ok(EditOutcome::NoChange)
        }
        Undo | Redo => unreachable!("handled by outer driver"),
    }
}

#[test]
#[ignore = "slow stateful fuzzer; run via `just test-fuzz` or `cargo test -- --include-ignored`"]
fn core_stateful_invariant_fuzzer() {
    let Some(fixtures) = build_fixtures() else {
        return;
    };
    let mkvmerge = common::mkvmerge_binary().expect("mkvmerge exists");

    let scratch_main = tempfile::tempdir().expect("main scratch");
    let scratch_verify = tempfile::tempdir().expect("verify scratch");
    let Some(client) = connect(scratch_main.path()) else {
        return;
    };
    let Some(verifier) = connect(scratch_verify.path()) else {
        return;
    };

    let (config, seed) = common::fuzz_config(
        file!(),
        "core_stateful_invariant_fuzzer",
        24,
        256,
    );
    let cases = config.cases;
    let mut runner = TestRunner::new(config);

    let state = std::cell::RefCell::new((client, verifier, 0usize, Stats::default()));
    let strategy = (0u8..5, proptest::collection::vec(core_action(), 6..28));

    let result = runner.run(&strategy, |(initial_mode, actions)| {
        let mut guard = state.borrow_mut();
        let (client, verifier, seq, stats) = &mut *guard;

        if client.is_disconnected() {
            *client = connect(scratch_main.path()).expect("respawn mkvtoolnix-core");
        }
        if verifier.is_disconnected() {
            *verifier = connect(scratch_verify.path()).expect("respawn verifier mkvtoolnix-core");
        }

        clean_work_dir(&fixtures.work_dir);

        match initial_mode % 5 {
            4 => {
                client
                    .call("merge.open", json!({"path": fixtures.multipart_cfg}))
                    .map_err(|e| {
                        TestCaseError::fail(common::format_client_error(
                            "merge.open MultiPart.mtxcfg reset",
                            client,
                            &e,
                        ))
                    })?;
            }
            m => {
                let initial_paths: Vec<&str> = match m {
                    0 => vec![&fixtures.media[0], &fixtures.media[1]],
                    1 => Vec::new(),
                    2 => vec![&fixtures.media[0]],
                    _ => vec![&fixtures.media[7], &fixtures.media[8], &fixtures.media[4]],
                };
                client
                    .call("merge.new", json!({"paths": initial_paths}))
                    .map_err(|e| {
                        TestCaseError::fail(common::format_client_error(
                            "merge.new reset",
                            client,
                            &e,
                        ))
                    })?;
            }
        }

        let (initial, available, validation) = observe(client)?;
        prop_assert_eq!(available, [false, false]);

        let mut active_files: HashSet<String> = initial.state["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_owned())
            .collect();
        let mut active_tracks: HashSet<String> = initial.state["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_owned())
            .collect();
        let mut ever_seen_files = active_files.clone();
        let mut ever_seen_tracks = active_tracks.clone();

        assert_state_invariants(
            &initial,
            &validation,
            &active_files,
            &active_tracks,
            &ever_seen_files,
            &ever_seen_tracks,
            false,
            false,
            "initial",
        )?;

        let mut history = vec![initial];
        let mut at = 0usize;
        let action_count = actions.len();

        for (step, action) in actions
            .iter()
            .cloned()
            .chain(std::iter::repeat_n(CoreAction::Undo, 6))
            .chain(std::iter::repeat_n(CoreAction::Redo, 6))
            .enumerate()
        {
            // Before unwinding history with trailing Undo/Redo, verify real mkvmerge
            // accepts the mutated configuration's generated argv and writes a valid MKV.
            if step == action_count {
                verify_mkvmerge_mux(
                    &mkvmerge,
                    &history[at],
                    &fixtures.work_dir,
                    seq,
                    stats,
                    "end-of-sequence mux",
                )?;
            }

            let ctx = format!("step {step} ({action:?})");
            stats.record_attempt(&action);

            let (is_nav, outcome) = match action {
                CoreAction::Undo => {
                    client
                        .call("merge.undo", json!({}))
                        .map_err(|e| {
                            TestCaseError::fail(common::format_client_error(
                                &format!("{ctx}: undo failed"),
                                client,
                                &e,
                            ))
                        })?;
                    if at > 0 {
                        stats.record_commit(&action);
                    }
                    at = at.saturating_sub(1);
                    (true, EditOutcome::NoChange)
                }
                CoreAction::Redo => {
                    client
                        .call("merge.redo", json!({}))
                        .map_err(|e| {
                            TestCaseError::fail(common::format_client_error(
                                &format!("{ctx}: redo failed"),
                                client,
                                &e,
                            ))
                        })?;
                    if at + 1 < history.len() {
                        stats.record_commit(&action);
                    }
                    at = (at + 1).min(history.len() - 1);
                    (true, EditOutcome::NoChange)
                }
                _ => (
                    false,
                    apply_action(client, verifier, &history[at], &action, &fixtures, seq, stats)?,
                ),
            };

            let (actual, available, validation) = observe(client)?;
            assert_state_invariants(
                &actual,
                &validation,
                &active_files,
                &active_tracks,
                &ever_seen_files,
                &ever_seen_tracks,
                is_nav,
                matches!(action, CoreAction::RemoveFile(..))
                    && matches!(outcome, EditOutcome::Committed { .. }),
                &ctx,
            )?;

            let new_files: HashSet<String> = actual.state["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["id"].as_str().unwrap().to_owned())
                .collect();
            let new_tracks: HashSet<String> = actual.state["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["id"].as_str().unwrap().to_owned())
                .collect();

            ever_seen_files.extend(new_files.iter().cloned());
            ever_seen_tracks.extend(new_tracks.iter().cloned());
            active_files = new_files;
            active_tracks = new_tracks;

            match outcome {
                EditOutcome::Committed { is_drag_move, post } => {
                    assert_postcondition(&history[at].state, &actual.state, &post, &ctx)?;
                    stats.record_commit(&action);
                    let changed = actual != history[at];
                    if is_drag_move || changed {
                        history.truncate(at + 1);
                    }
                    if changed {
                        history.push(actual);
                        at += 1;
                    }
                }
                EditOutcome::NoChange => {
                    // Applies both to Undo/Redo (after updating `at`) and to every
                    // refused/read-only/no-op action (enforcing strict rollback atomicity).
                    for key in ["global", "files", "tracks"] {
                        prop_assert_eq!(
                            &actual.state[key],
                            &history[at].state[key],
                            "{}: {} state mismatch on {}",
                            ctx,
                            if is_nav { "history" } else { "no-op/refusal atomicity" },
                            key
                        );
                    }
                    prop_assert_eq!(
                        &actual.argv,
                        &history[at].argv,
                        "{}: {} argv mismatch",
                        ctx,
                        if is_nav { "history" } else { "no-op/refusal atomicity" }
                    );
                }
            }

            prop_assert_eq!(
                available,
                [at > 0, at + 1 < history.len()],
                "{}: checkpoint {} undo/redo availability",
                ctx,
                at
            );
        }

        // Verify real `merge.run` RPC completes and produces a valid MKV after undo/redo!
        verify_core_merge_run(
            client,
            &mkvmerge,
            &history[at],
            &fixtures.work_dir,
            seq,
            stats,
            "post-undo/redo merge.run",
        )?;

        Ok(())
    });

    let (mut client, mut verifier, _, stats) = state.into_inner();
    client.shutdown();
    verifier.shutdown();

    if let Err(err) = result {
        panic!(
            "core_stateful_invariant_fuzzer failed (reproduce with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}): {err}"
        );
    }

    eprintln!(
        "core_fuzzer coverage ({cases} cases, seed={seed}): mux_ok={}, merge_run_ok={}, track_tags_checked={}, \
         mux_self_append_err={}, mux_incompat_err={}, save_persist={}, save_nopersist={}, resave_orphan_checked={}, refused_atomic={}",
        stats.mux_ok,
        stats.merge_run_ok,
        stats.track_tags_checked,
        stats.mux_self_append_err,
        stats.mux_incompatible_append_err,
        stats.save_verify_persist,
        stats.save_verify_nopersist,
        stats.resave_orphan_checked,
        stats.refused_atomic,
    );
    for (name, (att, com)) in &stats.actions {
        eprintln!("  {name:<22} attempted={att:<4} committed={com}");
    }

    if cases >= 24 {
        assert!(stats.mux_ok > 0, "expected at least one successful mkvmerge -J mux");
        assert!(stats.merge_run_ok > 0, "expected at least one successful merge.run RPC mux");
        assert!(stats.track_tags_checked > 0, "expected verified track_tags entries");
        assert!(stats.save_verify_persist > 0, "expected SaveAndVerify(persist=true) hits");
        assert!(stats.save_verify_nopersist > 0, "expected SaveAndVerify(persist=false) hits");
        for required in [
            "AddFile",
            "AppendFile",
            "RemoveFile",
            "MoveTrack",
            "SetCopy",
            "ApplyCoverArt",
            "ReplaceTags",
            "Undo",
            "Redo",
        ] {
            let committed = stats.actions.get(required).map_or(0, |(_, c)| *c);
            assert!(committed > 0, "starved action {required}: 0 committed hits in {cases} cases");
        }
    }
}

#[test]
fn core_additional_options_refuses_source_overwrite() {
    let Some(fixtures) = build_fixtures() else {
        return;
    };
    let scratch = tempfile::tempdir().expect("overwrite scratch");
    let Some(mut client) = connect(scratch.path()) else {
        return;
    };

    let target_src = Path::new(&fixtures.media[0]);
    let orig_bytes = std::fs::read(target_src).expect("read Rich.mkv");

    for prefix in ['+', '='] {
        client
            .call("merge.new", json!({"paths": [&fixtures.media[1]]}))
            .expect("merge.new");
        client
            .call(
                "merge.set",
                json!({
                    "key": "additional-options",
                    "value": format!("{prefix}{}", target_src.display())
                }),
            )
            .expect("set additional-options");
        client
            .call(
                "merge.set",
                json!({
                    "key": "destination",
                    "value": target_src.to_str().unwrap()
                }),
            )
            .expect("set destination to source");

        let _ = client.take_notifications();
        let reply = client
            .call("merge.run", json!({"overwrite": true, "allowIncomplete": true}))
            .expect("merge.run reply");
        assert_eq!(reply["started"].as_bool(), Some(true));

        let mut finished = None;
        for _ in 0..300 {
            for note in client.take_notifications() {
                if note.method == "merge.finished" {
                    finished = Some(note.params);
                }
            }
            if finished.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let finished = finished.expect("merge.finished arrived");
        assert_eq!(
            finished["status"].as_str(),
            Some("failed"),
            "expected merge.run to refuse overwriting {prefix}-prefixed additional-options source: {finished}"
        );
        assert_eq!(
            std::fs::read(target_src).expect("re-read Rich.mkv"),
            orig_bytes,
            "source file bytes modified despite overwrite refusal ({prefix})"
        );
    }

    client.shutdown();
}

#[test]
fn core_persist_metadata_resave_no_orphan_dirs() {
    let Some(fixtures) = build_fixtures() else {
        return;
    };
    let scratch_a = tempfile::tempdir().expect("resave scratch a");
    let scratch_b = tempfile::tempdir().expect("resave scratch b");
    let (Some(mut client), Some(mut verifier)) =
        (connect(scratch_a.path()), connect(scratch_b.path()))
    else {
        return;
    };

    let state = client
        .call("merge.new", json!({"paths": [&fixtures.media[0]]}))
        .expect("merge.new");
    let chap_id = state["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["type"].as_str() == Some("chapters"))
        .expect("chapters row")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .call(
            "merge.replaceMetadata",
            json!({"track": chap_id, "path": fixtures.alt_chapters}),
        )
        .expect("replaceMetadata chapters");

    let save_dir = fixtures.work_dir.join("deterministic_resave");
    std::fs::create_dir_all(&save_dir).expect("create save_dir");
    let cfg_path = save_dir.join("project.mtxcfg");
    let cfg_str = cfg_path.to_str().unwrap();

    client
        .call(
            "merge.save",
            json!({"path": cfg_str, "persistMetadata": true}),
        )
        .expect("initial persist save");
    verifier
        .call("merge.open", json!({"path": cfg_str}))
        .expect("reopen project");
    for _ in 0..3 {
        verifier
            .call(
                "merge.save",
                json!({"path": cfg_str, "persistMetadata": true}),
            )
            .expect("in-place resave");
    }

    let meta_dirs: Vec<_> = std::fs::read_dir(&save_dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.file_name()
                    .to_string_lossy()
                    .starts_with("mkvtoolnix-metadata-")
        })
        .collect();
    assert_eq!(
        meta_dirs.len(),
        1,
        "expected exactly 1 persisted metadata dir after reopen + 3 in-place resaves, found {}",
        meta_dirs.len()
    );

    client.shutdown();
    verifier.shutdown();
}
