//! Concurrency stress test hammering overlapping `merge.measure` scans against
//! `merge.moveTracks`, `merge.appendFiles`/`unappendFiles`, `merge.removeFiles`,
//! `merge.undo`/`redo`, `merge.validate`, and `merge.new`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use mtx_tui::core::client::Client;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace parent")
        .to_path_buf()
}

fn core_binary() -> Option<PathBuf> {
    if let Ok(overridden) = std::env::var("MTXCORE_BIN") {
        let p = PathBuf::from(overridden);
        return p.is_file().then_some(p);
    }
    let p = repo_root().join("src/mkvtoolnix-core/mkvtoolnix-core");
    p.is_file().then_some(p)
}

fn mkvmerge_binary() -> Option<PathBuf> {
    let p = repo_root().join("src/mkvmerge");
    p.is_file().then_some(p)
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

#[test]
fn concurrent_measure_churn_stress() {
    let Some(core) = core_binary() else {
        eprintln!("skipped: mkvtoolnix-core not found");
        return;
    };
    let Some(mkvmerge) = mkvmerge_binary() else {
        eprintln!("skipped: mkvmerge not found");
        return;
    };

    let tmp = tempfile::tempdir().expect("measure stress tempdir");
    let root = tmp.path();
    let wav = root.join("silence.wav");
    write_wav(&wav, 24_000);

    let mut mkvs = Vec::new();
    for i in 0..3 {
        let p = root.join(format!("Stream_{i}.mkv"));
        let status = Command::new(&mkvmerge)
            .args(["-q", "--disable-track-statistics-tags", "-o"])
            .arg(&p)
            .arg(&wav)
            .status()
            .expect("spawn mkvmerge");
        assert!(status.success(), "mkvmerge failed building Stream_{i}.mkv");
        mkvs.push(p.to_string_lossy().into_owned());
    }

    let qt_home = root.join(".qttest");
    std::fs::create_dir_all(&qt_home).expect("qt cache dir");
    let cfg = root.join("prefs.ini");
    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("CFFIXED_USER_HOME", qt_home.to_str().unwrap()),
        ("XDG_CACHE_HOME", qt_home.to_str().unwrap()),
        ("MKVTOOLNIX_GUI_STATE_DIR", root.to_str().unwrap()),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", cfg.to_str().unwrap()),
    ];
    let mut client = Client::spawn(&core, &env, root).expect("spawn mkvtoolnix-core");

    for round in 0..12 {
        let state = client
            .call("merge.new", json!({"paths": [&mkvs[0], &mkvs[1]]}))
            .expect("merge.new");
        let f0 = state["files"][0]["id"].as_str().unwrap().to_owned();
        let f1 = state["files"][1]["id"].as_str().unwrap().to_owned();
        let t1 = state["tracks"][1]["id"].as_str().unwrap().to_owned();

        // Fire overlapping scans alongside rapid track/file/undo/redo mutations.
        let m1: Value = client.call("merge.measure", json!({})).expect("measure 1");
        assert!(m1["started"].is_array());

        let _ = client
            .call("merge.moveTracks", json!({"tracks": [t1], "direction": "up"}))
            .expect("moveTracks");
        let _ = client.call("merge.measure", json!({})).expect("measure 2");

        let _ = client
            .call("merge.appendFiles", json!({"files": [f1], "target": f0}))
            .expect("appendFiles");
        let _ = client.call("merge.measure", json!({})).expect("measure 3");

        let _ = client
            .call("merge.removeFiles", json!({"files": [f1]}))
            .expect("removeFiles");
        let _ = client.call("merge.undo", json!({})).expect("undo");
        let _ = client.call("merge.redo", json!({})).expect("redo");
        let _ = client
            .call("merge.addFiles", json!({"paths": [&mkvs[2]]}))
            .expect("addFiles");
        let _ = client.call("merge.measure", json!({})).expect("measure 4");

        let valid = client.call("merge.validate", json!({})).expect("merge.validate");
        assert_eq!(
            valid["ok"].as_bool(),
            Some(true),
            "round {round} left invalid structure: {valid}"
        );
        let _ = client.take_notifications();
    }

    client
        .call("merge.new", json!({"paths": [&mkvs[0]]}))
        .expect("final merge.new");
    client.call("merge.measure", json!({})).expect("final merge.measure");
    for _ in 0..200 {
        let st = client.call("merge.state", json!({})).expect("merge.state");
        if st["measuring"].as_array().is_some_and(Vec::is_empty) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        let _ = client.take_notifications();
    }
    let final_state = client.call("merge.state", json!({})).expect("final merge.state");
    assert_eq!(final_state["files"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        final_state["measuring"].as_array().map(Vec::len),
        Some(0),
        "measuring failed to drain: {final_state}"
    );
    client.shutdown();
}
