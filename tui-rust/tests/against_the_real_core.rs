//! Drives the real `mkvtoolnix-core serve` from Rust.
//!
//! The framing tests are pure and fast; these are the ones that would catch a
//! disagreement with the actual server. They are skipped with a message rather
//! than failed when the binary is not built, the same way `tests/corpus/*`
//! behaves, so `cargo test` is useful in a tree that has not run `rake`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

// The crate is a binary, so the modules are reached through the source rather
// than through a library target. Kept to one place so there is one thing to
// change if the crate later grows a lib.rs.
#[path = "../src/core/framing.rs"]
mod framing;
#[path = "../src/core/client.rs"]
mod client;

use client::{CallError, Client};

fn core_binary() -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .join("src/mkvtoolnix-core/mkvtoolnix-core");

    path.is_file().then_some(path)
}

/// A client in its own scratch directory, isolated the way the corpus isolates
/// itself. Note what is *not* set: `HOME`. Overriding it defeats Qt's test mode
/// -- the identification cache lands back in the user's real one -- and the
/// core now refuses to start when that happens.
fn connect(scratch: &Path) -> Option<Client> {
    let binary = core_binary()?;
    let config = scratch.join("prefs.ini");

    let env = [
        ("MTXCORE_TEST_MODE", "1"),
        ("MKVTOOLNIX_GUI_STATE_DIR", scratch.to_str().unwrap()),
        ("MKVTOOLNIX_GUI_CONFIG_FILE", config.to_str().unwrap()),
    ];

    Some(Client::spawn(&binary, &env, scratch).expect("the core should start"))
}

macro_rules! with_core {
    ($client:ident, $scratch:ident, $body:block) => {{
        let dir = tempfile::tempdir().expect("a scratch directory");
        let $scratch = dir.path();
        match connect($scratch) {
            None => eprintln!("skipped: mkvtoolnix-core is not built (rake apps:core)"),
            Some(mut $client) => {
                $body
                $client.shutdown();
            }
        }
    }};
}

#[test]
fn hello_reports_a_protocol_and_capabilities() {
    with_core!(client, scratch, {
        let hello = client.call("core.hello", json!({})).expect("hello should answer");

        assert!(hello["protocol"].is_i64(), "protocol should be an integer: {hello}");

        let capabilities: Vec<&str> = hello["capabilities"]
            .as_array()
            .expect("capabilities should be a list")
            .iter()
            .filter_map(Value::as_str)
            .collect();

        // Named rather than counted: the point is that the features this
        // front-end needs are present, not how many exist.
        for wanted in ["merge", "trackEditing"] {
            assert!(capabilities.contains(&wanted), "expected {wanted:?} in {capabilities:?}");
        }

        let _ = scratch;
    });
}

#[test]
fn an_unknown_method_is_an_error_the_session_survives() {
    with_core!(client, _scratch, {
        let error = client.call("nope.missing", json!({})).expect_err("should be refused");
        assert!(matches!(&error, CallError::Rpc(e) if e.code == -32601), "got {error}");

        // The connection must still work afterwards.
        client.call("core.hello", json!({})).expect("the session should survive");
    });
}

#[test]
fn ids_survive_a_removal_but_a_stale_one_is_refused() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["A.eng.wav", "B.ger.srt"]);
        let state = client
            .call("merge.addFiles", json!({ "paths": paths }))
            .expect("adding should work");

        let ids: Vec<String> = state["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids.len(), 2, "expected two files");

        let after = client
            .call("merge.removeFiles", json!({ "ids": [ ids[0] ] }))
            .expect("removing should work");

        let survivor = after["files"][0]["id"].as_str().unwrap();
        assert_eq!(survivor, ids[1], "the surviving file should keep its id");

        // And the removed id must not resolve to something else, which is the
        // property stable ids exist to provide.
        let error = client
            .call("merge.removeFiles", json!({ "ids": [ ids[0] ] }))
            .expect_err("a stale id should be refused");
        assert!(error.is_unknown_object(), "expected UnknownObject, got {error}");
    });
}

#[test]
fn set_track_reports_the_stored_value_not_the_requested_one() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["A.eng.wav"]);
        let state = client.call("merge.addFiles", json!({ "paths": paths })).unwrap();
        let track = state["tracks"][0]["id"].as_str().unwrap().to_owned();

        let outcome = client
            .call("merge.setTrack", json!({ "tracks": [ track ], "props": { "language": "ger" } }))
            .expect("setting a language should work");

        // The core normalises; a front-end that echoed the request would show a
        // value the configuration does not hold.
        assert_eq!(
            outcome["applied"][0]["language"].as_str(),
            Some("de"),
            "ger should come back as de: {outcome}"
        );
    });
}

#[test]
fn notifications_arrive_interleaved_with_a_reply_in_flight() {
    with_core!(client, scratch, {
        let paths = generate_inputs(scratch, &["A.eng.wav"]);
        client.call("merge.addFiles", json!({ "paths": paths })).unwrap();

        let destination = scratch.join("OUT.mka");
        client
            .call("merge.set", json!({ "key": "destination", "value": destination.to_str().unwrap() }))
            .unwrap();

        // merge.run streams progress while the request is outstanding. This is
        // the case a naive client gets wrong: it would read the first
        // merge.progress and mistake it for the result.
        let outcome = client.call("merge.run", json!({})).expect("the mux should run");
        assert_eq!(outcome["status"].as_str(), Some("ok"), "expected a clean mux: {outcome}");

        let notes = client.take_notifications();
        let progress: Vec<i64> = notes
            .iter()
            .filter(|n| n.method == "merge.progress")
            .filter_map(|n| n.params["percent"].as_i64())
            .collect();

        assert!(!progress.is_empty(), "expected progress notifications, got {notes:?}");
        assert!(progress.windows(2).all(|w| w[0] <= w[1]), "progress went backwards: {progress:?}");
        assert!(progress.contains(&100), "expected to reach 100%: {progress:?}");

        // And the file is really there.
        assert!(destination.is_file(), "the mux reported ok but wrote nothing");
    });
}

/// A WAV of silence and an SRT, generated rather than checked in — the same
/// approach `tests/corpus/differential.rb` takes, and the core only ever sees
/// them through `mkvmerge --identify`.
fn generate_inputs(directory: &Path, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| {
            let path = directory.join(name);

            if name.ends_with(".wav") {
                let samples = 4_800usize; // 0.1 s at 48 kHz, stereo, 16-bit
                let data = vec![0u8; samples * 4];
                let mut wav = Vec::new();
                wav.extend_from_slice(b"RIFF");
                wav.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
                wav.extend_from_slice(b"WAVEfmt ");
                wav.extend_from_slice(&16u32.to_le_bytes());
                wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
                wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
                wav.extend_from_slice(&48_000u32.to_le_bytes());
                wav.extend_from_slice(&192_000u32.to_le_bytes());
                wav.extend_from_slice(&4u16.to_le_bytes());
                wav.extend_from_slice(&16u16.to_le_bytes());
                wav.extend_from_slice(b"data");
                wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
                wav.extend_from_slice(&data);
                std::fs::write(&path, wav).expect("writing the wav");
            } else {
                std::fs::write(&path, "1\n00:00:01,000 --> 00:00:04,000\nText\n\n").expect("writing the srt");
            }

            path.to_str().unwrap().to_owned()
        })
        .collect()
}
