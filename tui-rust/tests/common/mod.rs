#![allow(dead_code)]

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proptest::test_runner::{Config, FileFailurePersistence, RngSeed};

use mtx_tui::core::client::{CallError, Client};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace parent")
        .to_path_buf()
}

pub fn strict_tests() -> bool {
    matches!(
        std::env::var("MTX_STRICT_TESTS").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

pub fn skip_or_fail(reason: &str) {
    if strict_tests() {
        panic!("MTX_STRICT_TESTS=1 refused silent skip: {reason}");
    }
    eprintln!("skipped: {reason}");
}

fn resolve_binary(env_var: &str, default_rel: &str, label: &str) -> Option<PathBuf> {
    if let Some(overridden) = std::env::var_os(env_var)
        && !overridden.is_empty()
    {
        let p = PathBuf::from(overridden);
        if !p.is_file() {
            panic!("{env_var} points to missing {label} binary: {}", p.display());
        }
        return Some(p);
    }

    let p = repo_root().join(default_rel);
    if p.is_file() {
        Some(p)
    } else {
        skip_or_fail(&format!(
            "{label} binary not found at {} (build first or set {env_var})",
            p.display()
        ));
        None
    }
}

pub fn core_binary() -> Option<PathBuf> {
    resolve_binary(
        "MTXCORE_BIN",
        "src/mkvtoolnix-core/mkvtoolnix-core",
        "mkvtoolnix-core",
    )
}

pub fn harness_binary() -> Option<PathBuf> {
    resolve_binary(
        "MTXHARNESS_BIN",
        "src/model-harness/model-harness",
        "model-harness",
    )
}

pub fn mkvmerge_binary() -> Option<PathBuf> {
    resolve_binary("MKVMERGE_BIN", "src/mkvmerge", "mkvmerge")
}

pub fn connect_core(scratch: &Path) -> Option<Client> {
    let binary = core_binary()?;
    let qt_home = scratch.join(".qttest");
    std::fs::create_dir_all(&qt_home).expect("create isolated qt cache dir");
    let config = scratch.join("prefs.ini");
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

pub fn write_wav(path: &Path, samples: usize) {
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

pub fn format_client_error(label: &str, client: &mut Client, err: &CallError) -> String {
    if !matches!(err, CallError::Rpc(_)) {
        std::thread::sleep(Duration::from_millis(50));
        let tail = client.stderr_tail();
        if !tail.is_empty() {
            let start = tail.len().saturating_sub(60);
            return format!(
                "{label}: {err}\n--- {label} stderr tail ---\n{}",
                tail[start..].join("\n")
            );
        }
    }
    format!("{label}: {err}")
}

pub fn fuzz_config(
    source_file: &'static str,
    test_name: &'static str,
    default_cases: u32,
    default_max_shrink_iters: u32,
) -> (Config, u64) {
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = default_cases;
    }
    if std::env::var_os("PROPTEST_MAX_SHRINK_ITERS").is_none() {
        config.max_shrink_iters = default_max_shrink_iters;
    }
    config.source_file = Some(source_file);
    config.test_name = Some(test_name);
    if config.failure_persistence.is_some() {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        )));
    }

    let seed = match config.rng_seed {
        RngSeed::Fixed(s) => s,
        RngSeed::Random => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u128(nanos);
            hasher.write_u32(std::process::id());
            let s = hasher.finish();
            config.rng_seed = RngSeed::Fixed(s);
            s
        }
    };

    (config, seed)
}
