//! Local filesystem path completion for file and destination dialogs.

use std::path::{Path, PathBuf};
use std::io::Read;

#[derive(Clone, Copy)]
pub enum CoverFormat {
    Jpeg,
    Png,
}

/// A cheap check for the picker. The core decodes the image when producing a cover.
pub fn cover_image(path: &Path) -> Result<(PathBuf, CoverFormat), String> {
    let source = path.canonicalize().map_err(|err| format!("Could not open image ({err})"))?;
    if !source.is_file() {
        return Err("Choose a JPEG or PNG file".to_owned());
    }
    let mut header = [0; 8];
    let mut file = std::fs::File::open(&source).map_err(|err| format!("Could not open image ({err})"))?;
    let format = match file.read_exact(&mut header) {
        Ok(()) if header == *b"\x89PNG\r\n\x1a\n" => CoverFormat::Png,
        Ok(()) if header.starts_with(&[0xff, 0xd8, 0xff]) => CoverFormat::Jpeg,
        Ok(()) => return Err("Choose a JPEG or PNG file".to_owned()),
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err("Choose a JPEG or PNG file".to_owned());
        }
        Err(err) => return Err(format!("Could not read image ({err})")),
    };
    Ok((source, format))
}

/// Creates a user-private directory (mode 0o700 on Unix) with a unique name in `std::env::temp_dir()`.
pub fn create_private_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    let base = std::env::temp_dir();
    let base = std::path::absolute(&base).unwrap_or(base);
    let pid = std::process::id();

    for _ in 0..100 {
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{count}"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            use std::os::unix::fs::PermissionsExt;

            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&candidate) {
                Ok(()) => {
                    let _ = std::fs::set_permissions(
                        &candidate,
                        std::fs::Permissions::from_mode(0o700),
                    );
                    return Ok(candidate);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }

        #[cfg(not(unix))]
        {
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to create unique temporary directory after 100 attempts",
    ))
}

fn cached_private_temp_dir(
    cache: &std::sync::Mutex<Option<PathBuf>>,
    prefix: &str,
) -> std::io::Result<PathBuf> {
    let mut slot = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(dir) = slot.as_ref()
        && std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.file_type().is_dir())
    {
        return Ok(dir.clone());
    }
    let fresh = create_private_temp_dir(prefix)?;
    *slot = Some(fresh.clone());
    Ok(fresh)
}

/// Shared temporary directory for viewed attachments.
///
/// Separate from the per-run scratch directory so viewed files outlive the TUI
/// session while a desktop viewer is still opening or reading them. Recreates
/// a fresh private `0o700` directory if the cached directory was deleted.
pub fn viewing() -> std::io::Result<PathBuf> {
    static VIEWING_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
    cached_private_temp_dir(&VIEWING_DIR, "mkvtui-viewed-attachments")
}

/// Shared private fallback directory for re-encoded `.mka` outputs when the
/// source directory is not writable.
pub fn encoded_output_fallback() -> std::io::Result<PathBuf> {
    static FALLBACK_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
    cached_private_temp_dir(&FALLBACK_DIR, "mtx-encode-output")
}

/// One candidate entry in the directory being completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    /// Whether this entry matches a known media extension or `.mtxcfg` (visual hint only).
    pub media: bool,
}

impl Entry {
    /// Display name with a trailing slash for directories.
    pub fn shown(&self) -> String {
        match self.directory {
            true => format!("{}/", self.name),
            false => self.name.clone(),
        }
    }
}

/// Splits `typed` into the directory to list and the filename prefix to match.
fn split(typed: &str) -> (PathBuf, String) {
    let expanded = expand(typed);
    if typed == "~" && expanded != "~" {
        return (
            PathBuf::from(with_separator(Path::new(&expanded))),
            String::new(),
        );
    }

    match expanded.rfind(std::path::is_separator) {
        Some(at) => (
            PathBuf::from(&expanded[..=at]),
            expanded[at + 1..].to_owned(),
        ),
        None => (PathBuf::from("."), expanded),
    }
}

/// Current working directory with a trailing slash for initializing path browsers.
pub fn current_directory() -> String {
    let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    with_separator(&directory)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                // Never collapse `prev/..` across a symlink or non-directory;
                // lexically popping a symlink changes the resolved path.
                let can_pop = normalized
                    .components()
                    .next_back()
                    .is_some_and(|c| matches!(c, std::path::Component::Normal(_)))
                    && match std::fs::symlink_metadata(&normalized) {
                        Ok(meta) => meta.file_type().is_dir(),
                        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
                    };
                if can_pop {
                    let _ = normalized.pop();
                } else {
                    normalized.push(component.as_os_str());
                }
            }
            c => normalized.push(c.as_os_str()),
        }
    }
    normalized
}

fn resolve_parent_traversal(abs: &Path, is_dir_path: bool) -> PathBuf {
    let normalized = normalize_path(abs);
    if !normalized
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return normalized;
    }

    let mut cur = normalized.clone();
    let leaf = if !is_dir_path
        && let Some(std::path::Component::Normal(name)) = cur.components().next_back()
    {
        let owned = name.to_os_string();
        let _ = cur.pop();
        Some(owned)
    } else {
        None
    };

    let mut tail = Vec::new();
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(&cur) {
            for segment in tail.into_iter().rev() {
                resolved.push(segment);
            }
            if let Some(leaf) = leaf {
                resolved.push(leaf);
            }
            return resolved;
        }
        let Some(std::path::Component::Normal(segment)) = cur.components().next_back() else {
            return normalized;
        };
        tail.push(segment.to_os_string());
        let _ = cur.pop();
    }
}

/// Parent of the directory currently being listed and the name of the directory being left.
/// Uses `std::path::absolute` without canonicalizing so symlinks are not rewritten.
pub fn parent_directory(typed: &str) -> Option<(String, String)> {
    let path = if typed == ".." || typed.ends_with("/..") || typed.ends_with("\\..") {
        PathBuf::from(expand(typed))
    } else {
        split(typed).0
    };
    let directory = resolve_parent_traversal(&std::path::absolute(path).ok()?, true);
    let left = directory.file_name()?.to_str()?.to_owned();
    let parent = directory.parent()?;
    parent.to_str()?;
    Some((with_separator(parent), left))
}

pub fn with_separator(path: &Path) -> String {
    let shown = path.to_string_lossy();
    if shown.ends_with(std::path::is_separator) {
        shown.into_owned()
    } else {
        format!("{shown}{}", std::path::MAIN_SEPARATOR)
    }
}

/// Expands a leading `~` or `~/...` using `$HOME` (falling back to `%USERPROFILE%` on Windows; leaves `~user` untouched).
pub fn expand(typed: &str) -> String {
    #[cfg(windows)]
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    expand_with_home(typed, home.as_deref())
}

/// Expands `~` and resolves relative paths against `mkvtui`'s current working
/// directory without dereferencing symlinks, so paths sent to child processes
/// running in a disposable scratch directory always address the intended file.
pub fn absolutize(typed: &str) -> String {
    let expanded = expand(typed);
    if expanded.is_empty() {
        return expanded;
    }
    let trailing_slash = expanded.ends_with(std::path::is_separator) && expanded.len() > 1;
    let path = Path::new(&expanded);
    let resolved = std::path::absolute(path)
        .map(|abs| resolve_parent_traversal(&abs, trailing_slash))
        .unwrap_or_else(|_| path.to_path_buf());
    if trailing_slash {
        with_separator(&resolved)
    } else {
        resolved.to_string_lossy().into_owned()
    }
}

fn expand_with_home(typed: &str, home: Option<&std::ffi::OsStr>) -> String {
    let Some(rest) = typed.strip_prefix('~') else {
        return typed.to_owned();
    };

    if !rest.is_empty() && !rest.starts_with(std::path::is_separator) {
        return typed.to_owned();
    }

    let Some(home) = home else {
        return typed.to_owned();
    };
    if home.is_empty() {
        return typed.to_owned();
    }

    let Some(home_str) = home.to_str() else {
        return typed.to_owned();
    };
    let home_trimmed = home_str.trim_end_matches(std::path::is_separator);
    if home_trimmed.is_empty() {
        match rest.is_empty() {
            true => std::path::MAIN_SEPARATOR.to_string(),
            false => rest.to_owned(),
        }
    } else if rest.is_empty() && home_trimmed.ends_with(':') {
        // Preserve Windows drive root (`C:\`) rather than collapsing it to drive-relative `C:`.
        home_str.to_owned()
    } else {
        format!("{home_trimmed}{rest}")
    }
}

/// Lists directory entries matching `typed` (case-insensitive prefix, directories first,
/// dotfiles hidden unless the prefix starts with `.`).
pub fn matching(
    typed: &str,
    limit: usize,
    media: &std::collections::HashSet<String>,
) -> Vec<Entry> {
    matching_where(typed, limit, media, |_| true)
}

pub(crate) fn matching_where(
    typed: &str,
    limit: usize,
    media: &std::collections::HashSet<String>,
    include: impl Fn(&Entry) -> bool,
) -> Vec<Entry> {
    let (directory, prefix) = split(typed);
    let wanted = prefix.to_lowercase();

    let Ok(listing) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };

    let mut found: Vec<Entry> = listing
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;

            if !name.to_lowercase().starts_with(&wanted) {
                return None;
            }

            if name.starts_with('.') && !prefix.starts_with('.') {
                return None;
            }

            let directory = std::fs::metadata(entry.path())
                .map(|kind| kind.is_dir())
                .unwrap_or(false);

            // Empty `media` set means core extensions are unknown, so treat all as media.
            let known = media.is_empty()
                || is_configuration(&name)
                || std::path::Path::new(&name)
                    .extension()
                    .and_then(std::ffi::OsStr::to_str)
                    .is_some_and(|extension| media.contains(&extension.to_lowercase()));

            Some(Entry {
                name,
                directory,
                media: known,
            })
        })
        .filter(include)
        .collect();

    found.sort_by(|left, right| {
        right
            .directory
            .cmp(&left.directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });

    found.truncate(limit);
    found
}

/// Joins a chosen `entry` onto `typed`'s directory, appending `/` for directories.
pub fn taken(typed: &str, entry: &Entry) -> String {
    let (directory, _) = split(typed);
    let joined = directory.join(&entry.name);

    match entry.directory {
        true => format!("{}/", joined.to_string_lossy()),
        false => joined.to_string_lossy().into_owned(),
    }
}

/// Whether `path` has a common attachment extension for Open (`o`): fonts, images, or plain text/notes.
pub fn is_attachable(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|extension| {
        [
            "ttf", "otf", "ttc", "woff", "woff2", "jpg", "jpeg", "png", "webp", "gif", "bmp",
            "tif", "tiff", "svg", "txt", "md", "pdf",
        ]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Whether `path` has the `.mtxcfg` extension.
pub fn is_configuration(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mtxcfg"))
}

/// Whether `path` has a Matroska/WebM output extension (`mkv`, `mka`, `mks`, `mk3d`, `webm`).
pub fn is_output_container(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|extension| {
        ["mkv", "mka", "mks", "mk3d", "webm"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Case-insensitive prefix check for save-dialog filtering.
pub fn starts_with_prefix(name: &str, prefix: &str) -> bool {
    name.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// Appends `.mtxcfg` unless `path` already ends with it (case-insensitively).
pub fn configuration_name(path: &str) -> String {
    match is_configuration(path) {
        true => path.to_owned(),
        false => format!("{path}.mtxcfg"),
    }
}

/// Whether `path` has `ext` as its final extension (case-insensitively).
pub fn has_extension(path: &str, ext: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(ext))
}

/// Whether `path` has a supported text-subtitle extension (`srt`, `ass`, `ssa`, `vtt`, `usf`).
pub fn is_subtitle_file(path: &str) -> bool {
    ["srt", "ass", "ssa", "vtt", "usf"]
        .iter()
        .any(|known| has_extension(path, known))
}

/// Human-readable subtitle format name for an extractable extension.
pub fn subtitle_format_label(ext: &str) -> &str {
    match ext.to_ascii_lowercase().as_str() {
        "srt" => "SRT",
        "ass" => "ASS",
        "ssa" => "SSA",
        "vtt" => "WebVTT",
        "usf" => "USF",
        _ => ext,
    }
}

/// Returns the typed extension (lowercased) when `path` uses a known text-subtitle
/// extension that does not match `expected_ext` (since extraction does not convert formats).
pub fn mismatched_subtitle_extension(path: &str, expected_ext: &str) -> Option<String> {
    if !is_subtitle_file(path) || has_extension(path, expected_ext) {
        return None;
    }
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

/// Appends `.{default_ext}` unless `path` already ends with a supported text-subtitle extension.
pub fn subtitle_name(path: &str, default_ext: &str) -> String {
    match is_subtitle_file(path) {
        true => path.to_owned(),
        false => format!("{path}.{default_ext}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn everything() -> std::collections::HashSet<String> {
        std::collections::HashSet::new()
    }

    #[test]
    fn a_saved_configuration_gets_its_extension_once() {
        assert_eq!(configuration_name("job"), "job.mtxcfg");
        assert_eq!(configuration_name("job.mtxcfg"), "job.mtxcfg");
        assert_eq!(configuration_name("job.MTXCFG"), "job.MTXCFG");
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mtx-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    fn make(at: &Path, names: &[&str]) {
        for name in names {
            match name.ends_with('/') {
                true => std::fs::create_dir_all(at.join(name.trim_end_matches('/')))
                    .expect("a directory"),
                false => std::fs::write(at.join(name), b"").expect("a file"),
            }
        }
    }

    #[test]
    fn what_the_core_reads_is_marked_and_nothing_is_hidden() {
        let at = scratch("media");
        for name in ["Show.mkv", "notes.txt", "job.mtxcfg", "audio.FLAC", "plain"] {
            std::fs::write(at.join(name), []).expect("a fixture file");
        }

        let media: std::collections::HashSet<String> =
            ["mkv", "flac"].iter().map(|e| e.to_string()).collect();
        let listed = matching(&format!("{}/", at.display()), 20, &media);

        let marked = |name: &str| {
            listed
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{name} was not listed"))
                .media
        };

        assert!(marked("Show.mkv"), "an extension the core reads");
        assert!(
            marked("audio.FLAC"),
            "and the comparison is not case sensitive"
        );
        assert!(
            marked("job.mtxcfg"),
            "a configuration is something this box opens"
        );
        assert!(!marked("notes.txt"), "an extension it does not read");
        assert!(!marked("plain"), "and a name with no extension at all");

        assert_eq!(listed.len(), 5, "something was filtered out: {listed:#?}");

        let blind = matching(&format!("{}/", at.display()), 20, &everything());
        assert!(
            blind.iter().all(|entry| entry.media),
            "an empty set should mark nothing down"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn it_lists_what_the_prefix_could_become() {
        let at = scratch("prefix");
        make(
            &at,
            &[
                "Show.S01E01.mkv",
                "Show.S01E02.mkv",
                "other.mkv",
                "season-1/",
            ],
        );

        let typed = format!("{}/Show", at.display());
        let found: Vec<String> = matching(&typed, 20, &everything())
            .iter()
            .map(Entry::shown)
            .collect();

        assert_eq!(
            found,
            vec!["Show.S01E01.mkv".to_owned(), "Show.S01E02.mkv".to_owned()]
        );

        let lower = format!("{}/show", at.display());
        assert_eq!(
            matching(&lower, 20, &everything()).len(),
            2,
            "typing lowercase found nothing"
        );
    }

    #[test]
    fn directories_come_first_and_wear_a_slash() {
        let at = scratch("order");
        make(&at, &["a.mkv", "b-dir/", "c.mkv", "a-dir/"]);

        let typed = format!("{}/", at.display());
        let found: Vec<String> = matching(&typed, 20, &everything())
            .iter()
            .map(Entry::shown)
            .collect();

        assert_eq!(
            found,
            vec![
                "a-dir/".to_owned(),
                "b-dir/".to_owned(),
                "a.mkv".to_owned(),
                "c.mkv".to_owned()
            ]
        );
    }

    #[test]
    fn hidden_entries_wait_to_be_asked_for() {
        let at = scratch("hidden");
        make(&at, &[".hidden.mkv", "shown.mkv"]);

        let typed = format!("{}/", at.display());
        assert_eq!(
            matching(&typed, 20, &everything()).len(),
            1,
            "a dotfile appeared unasked"
        );

        let dotted = format!("{}/.", at.display());
        assert_eq!(
            matching(&dotted, 20, &everything()).len(),
            1,
            "a dotfile stayed hidden when asked for"
        );
    }

    #[test]
    fn the_listing_directory_has_a_parent_even_when_the_query_is_relative() {
        let (parent, left) = parent_directory("").expect("the working directory has a parent");
        let working = std::env::current_dir().expect("a working directory");

        assert_eq!(
            left,
            working.file_name().expect("its name").to_string_lossy()
        );
        assert_eq!(
            parent,
            with_separator(working.parent().expect("its parent"))
        );
        assert_eq!(parent_directory("/").map(|pair| pair.0), None);
    }

    #[test]
    fn taking_a_directory_leaves_it_ready_to_be_walked_into() {
        let at = scratch("taken");
        make(&at, &["season-1/", "film.mkv"]);

        let typed = format!("{}/s", at.display());
        let entry = matching(&typed, 20, &everything())
            .into_iter()
            .next()
            .expect("the directory");

        let next = taken(&typed, &entry);
        assert!(
            next.ends_with('/'),
            "a taken directory has no trailing slash: {next}"
        );

        assert_eq!(
            matching(&next, 20, &everything()),
            Vec::new(),
            "an empty directory listed something"
        );

        let file = matching(&format!("{}/f", at.display()), 20, &everything())
            .into_iter()
            .next()
            .expect("the file");
        assert!(
            !taken(&typed, &file).ends_with('/'),
            "a taken file gained a slash"
        );
    }

    #[test]
    fn a_configuration_is_told_apart_by_its_name() {
        assert!(is_configuration("/media/archive/job.mtxcfg"));
        assert!(is_configuration("/media/archive/JOB.MTXCFG"));
        assert!(!is_configuration("/media/archive/Show.S01E01.mkv"));
        assert!(!is_configuration("/media/archive/mtxcfg"));
    }

    #[test]
    fn a_tilde_means_home_and_nothing_else_does() {
        let home = std::env::var("HOME").unwrap_or_default();
        if home.is_empty() {
            return;
        }

        assert_eq!(expand("~/media"), format!("{home}/media"));
        assert_eq!(expand("~"), home);

        assert_eq!(expand("~someone/media"), "~someone/media");
        assert_eq!(expand("/media/~backup"), "/media/~backup");
    }

    #[test]
    fn expand_home_edge_cases() {
        use std::ffi::OsStr;

        // When HOME is unset or empty: do not turn ~/media into /media
        assert_eq!(expand_with_home("~/media", None), "~/media");
        assert_eq!(expand_with_home("~/media", Some(OsStr::new(""))), "~/media");
        assert_eq!(expand_with_home("~", Some(OsStr::new(""))), "~");

        // When HOME is "/": do not produce //media
        assert_eq!(expand_with_home("~/media", Some(OsStr::new("/"))), "/media");
        assert_eq!(expand_with_home("~", Some(OsStr::new("/"))), "/");

        // When HOME has trailing slash:
        assert_eq!(
            expand_with_home("~/media", Some(OsStr::new("/home/user/"))),
            "/home/user/media"
        );
        assert_eq!(
            expand_with_home("~", Some(OsStr::new("/home/user/"))),
            "/home/user"
        );
    }

    #[test]
    fn with_separator_avoids_double_slash() {
        assert_eq!(with_separator(Path::new("foo/")), "foo/");
        assert_eq!(with_separator(Path::new("foo//")), "foo//");
        assert_eq!(with_separator(Path::new("/")), "/");
        assert_eq!(with_separator(Path::new("foo")), "foo/");
        assert_eq!(with_separator(Path::new("/var/log")), "/var/log/");
        assert_eq!(with_separator(Path::new("/var/log/")), "/var/log/");
    }

    #[test]
    #[cfg(unix)]
    fn symlinks_to_directories_are_followed() {
        let at = scratch("symlinks");
        let real_dir = at.join("real-folder");
        std::fs::create_dir_all(&real_dir).expect("real dir");
        let link_dir = at.join("symlink-folder");
        std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink");

        let entries = matching(&format!("{}/", at.display()), 20, &everything());
        let sym_entry = entries
            .iter()
            .find(|e| e.name == "symlink-folder")
            .expect("symlink listed");
        assert!(
            sym_entry.directory,
            "symlink to a directory is marked as directory"
        );
        assert_eq!(sym_entry.shown(), "symlink-folder/");

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn parent_directory_resolves_dot_dot_paths() {
        let (parent, left) = parent_directory("..").expect("parent of ..");
        assert!(!left.is_empty());
        assert!(parent.ends_with('/'));

        let (parent_slash, left_slash) = parent_directory("../").expect("parent of ../");
        assert_eq!(left, left_slash);
        assert_eq!(parent, parent_slash);

        let at = scratch("parent-dots");
        let sub = at.join("sub");
        std::fs::create_dir_all(&sub).expect("create sub");
        let with_dots = format!("{}/sub/..", at.display());
        let res = parent_directory(&with_dots).expect("resolve sub/..");
        assert_eq!(res.1, at.file_name().unwrap().to_string_lossy());

        let with_dots_slash = format!("{}/sub/../", at.display());
        let res_slash = parent_directory(&with_dots_slash).expect("resolve sub/../");
        assert_eq!(res_slash.1, at.file_name().unwrap().to_string_lossy());

        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn private_temp_dir_is_unique_and_restricted() {
        let dir1 = create_private_temp_dir("test-priv").expect("dir1 made");
        let dir2 = create_private_temp_dir("test-priv").expect("dir2 made");
        assert_ne!(dir1, dir2);
        assert!(dir1.is_dir());
        assert!(dir2.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta1 = std::fs::metadata(&dir1).expect("dir1 metadata");
            let mode = meta1.permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "directory should be 0700: {mode:o}");
        }

        let _ = std::fs::remove_dir_all(&dir1);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn matching_where_filters_before_truncating() {
        let at = scratch("filter-trunc");
        for i in 0..250 {
            std::fs::write(at.join(format!("junk_{i:03}.txt")), b"").expect("write junk");
        }
        std::fs::write(at.join("target.mkv"), b"").expect("write target");

        let results = matching_where(
            &format!("{}/", at.display()),
            20,
            &everything(),
            |entry| entry.name.ends_with(".mkv"),
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "target.mkv");

        let _ = std::fs::remove_dir_all(&at);
    }

    #[cfg(unix)]
    #[test]
    fn absolutize_does_not_lexically_collapse_parent_across_symlink() {
        let root = tempfile::tempdir().expect("tempdir");
        let real_a = root.path().join("nas/s1");
        let real_b = root.path().join("nas/s2");
        std::fs::create_dir_all(&real_a).expect("s1");
        std::fs::create_dir_all(&real_b).expect("s2");
        let target_file = real_b.join("ep.mkv");
        std::fs::write(&target_file, b"ok").expect("ep.mkv");

        let link = root.path().join("link_s1");
        std::os::unix::fs::symlink(&real_a, &link).expect("symlink");

        let input = format!("{}/../s2/ep.mkv", link.display());
        let resolved = absolutize(&input);
        assert!(
            !resolved.contains(".."),
            "absolutize left '..' uncollapsed: {resolved}"
        );
        assert!(
            std::path::Path::new(&resolved).is_file(),
            "absolutize collapsed symlink/.. to a nonexistent path: {resolved}"
        );
        assert_eq!(
            std::fs::canonicalize(&resolved).expect("canon resolved"),
            std::fs::canonicalize(&target_file).expect("canon target")
        );
    }

    #[cfg(unix)]
    #[test]
    fn absolutize_resolves_symlink_parent_preserving_leaf_and_leaves_broken_symlink_uncollapsed() {
        let root = tempfile::tempdir().expect("tempdir");
        let other = root.path().join("other");
        let child = other.join("child");
        std::fs::create_dir_all(&child).expect("other/child");

        let top_picked = root.path().join("picked.srt");
        let other_picked = other.join("picked.srt");
        std::fs::write(&top_picked, b"top").expect("top picked");
        std::fs::write(&other_picked, b"other").expect("other picked");

        let link = root.path().join("link");
        std::os::unix::fs::symlink(&child, &link).expect("symlink");

        // Even when the leaf does not exist yet or is distinct, `link/../leaf` resolves through `other/`.
        let resolved_existing = absolutize(&format!("{}/../picked.srt", link.display()));
        assert_eq!(
            resolved_existing,
            other
                .canonicalize()
                .expect("canon other")
                .join("picked.srt")
                .to_string_lossy()
        );

        let resolved_new = absolutize(&format!("{}/../fresh.srt", link.display()));
        assert_eq!(
            resolved_new,
            other
                .canonicalize()
                .expect("canon other")
                .join("fresh.srt")
                .to_string_lossy()
        );

        // Broken symlink must not lexically collapse onto `root/picked.srt`.
        let broken = root.path().join("broken_link");
        std::os::unix::fs::symlink(root.path().join("missing/child"), &broken).expect("broken symlink");
        let resolved_broken = absolutize(&format!("{}/../picked.srt", broken.display()));
        assert_ne!(resolved_broken, top_picked.to_string_lossy());
        assert!(resolved_broken.contains(".."), "expected uncollapsed '..': {resolved_broken}");
    }

    #[test]
    fn bare_tilde_splits_inside_home_and_walks_to_homes_parent() {
        let home = expand("~");
        if home == "~" || !std::path::Path::new(&home).is_dir() {
            return;
        }
        let (dir, prefix) = split("~");
        assert_eq!(dir, PathBuf::from(with_separator(std::path::Path::new(&home))));
        assert!(prefix.is_empty());

        if let Some(expected_parent) = std::path::Path::new(&home).parent()
            && let Some(home_name) = std::path::Path::new(&home).file_name().and_then(|s| s.to_str())
        {
            assert_eq!(
                parent_directory("~"),
                Some((with_separator(expected_parent), home_name.to_owned()))
            );
        }
    }
}
