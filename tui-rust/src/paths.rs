//! Completing a path as it is typed.
//!
//! The filesystem, and nothing else. This is not domain knowledge -- there is no
//! merge rule in "which files are in this directory" -- so it stays on this side
//! rather than becoming a call, and a keystroke costs a `read_dir` rather than a
//! round trip.
//!
//! As-you-type rather than on tab: the language cell settled that argument
//! already. A field that shows what it would accept needs no second key to ask.

use std::path::{Path, PathBuf};

/// Where an attachment is written to be looked at.
///
/// Deliberately *not* the run's scratch directory, which is removed on exit. The
/// desktop launcher returns as soon as the request is accepted, so quitting can
/// delete the file before the application has opened it -- and worse, some
/// handlers keep the path and read it again later: Font Book when the font is
/// actually installed, Preview on save. Those do not race our exit, they lose the
/// file whenever it happens, which in a normal session is long afterwards.
///
/// So these outlive the run and the operating system reaps them, which is what
/// every mail client does with "open attachment" and for this reason. Not per
/// process, either: a name with a pid in it would leave a fresh directory behind
/// every run, where one shared directory accumulates files and nothing else.
///
/// Named so a person who finds it knows what it is and that binning it is safe.
pub fn viewing() -> PathBuf {
    std::env::temp_dir().join("mkvtoolnix-tui-viewed-attachments")
}

/// One candidate under the cursor's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Directories are descended into rather than opened, so the difference has
    /// to survive as far as the key that acts on it.
    pub directory: bool,
    /// Whether this is something the core would read: a source file by its
    /// extension, or a configuration.
    ///
    /// Decided when the listing is built rather than when it is drawn, because it
    /// is a fact about the entry and the renderer should not be looking things up
    /// in a set. A hint and never a filter -- everything is listed, and the field
    /// still opens whatever is typed. The core is what refuses.
    pub media: bool,
}

impl Entry {
    /// How it is written in the list: a trailing slash, as every shell does it.
    pub fn shown(&self) -> String {
        match self.directory {
            true => format!("{}/", self.name),
            false => self.name.clone(),
        }
    }
}

/// Splits what has been typed into the directory to list and the prefix to
/// match within it.
///
/// A trailing slash means the directory itself with nothing typed yet, which is
/// what makes descending into one show its whole contents rather than nothing.
fn split(typed: &str) -> (PathBuf, String) {
    let expanded = expand(typed);

    match expanded.rfind('/') {
        Some(at) => (
            PathBuf::from(&expanded[..=at]),
            expanded[at + 1..].to_owned(),
        ),
        // No slash at all: relative to where the program was started, which is
        // the directory a shell would have completed against.
        None => (PathBuf::from("."), expanded),
    }
}

/// The working directory written as a directory path for an initially empty
/// browser. Keeping that context in the field makes `../` an ordinary parent
/// operation instead of a special case for an empty string.
pub fn current_directory() -> String {
    let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    with_separator(&directory)
}

/// The parent of the directory currently being listed, and the name of the
/// directory being left. The listing directory is made absolute because a
/// relative query still has a perfectly real parent even though
/// `Path::parent()` on `.` does not express it. This deliberately does not
/// canonicalize: following a symlink must not rewrite the path on screen.
pub fn parent_directory(typed: &str) -> Option<(String, String)> {
    let (directory, _) = split(typed);
    let directory = std::path::absolute(directory).ok()?;
    let left = directory.file_name()?.to_string_lossy().into_owned();
    let parent = directory.parent()?;
    Some((with_separator(parent), left))
}

fn with_separator(path: &Path) -> String {
    let shown = path.to_string_lossy();
    match shown.as_ref() {
        "/" => "/".to_owned(),
        _ => format!("{shown}/"),
    }
}

/// `~` for the home directory, because a path field that does not take it is one
/// people type into and then correct.
pub fn expand(typed: &str) -> String {
    let Some(rest) = typed.strip_prefix('~') else {
        return typed.to_owned();
    };

    if !rest.is_empty() && !rest.starts_with('/') {
        // `~someone` is another user's home, which this does not resolve. Left
        // alone rather than mangled into something that would silently be the
        // wrong directory.
        return typed.to_owned();
    }

    match std::env::var_os("HOME") {
        Some(home) => format!("{}{rest}", home.to_string_lossy()),
        None => typed.to_owned(),
    }
}

/// What could come next, given what has been typed.
///
/// Case-insensitive on the prefix, because a file called `Show.S01E01.mkv` should
/// be reachable by typing `show`. Directories first, then files, each
/// alphabetically -- the order a listing is read in.
///
/// Hidden entries are shown only once a dot has been typed, which is the rule
/// every shell uses and the one that keeps a home directory legible.
pub fn matching(
    typed: &str,
    limit: usize,
    media: &std::collections::HashSet<String>,
) -> Vec<Entry> {
    let (directory, prefix) = split(typed);
    let wanted = prefix.to_lowercase();

    let Ok(listing) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };

    let mut found: Vec<Entry> = listing
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();

            if !name.to_lowercase().starts_with(&wanted) {
                return None;
            }

            if name.starts_with('.') && !prefix.starts_with('.') {
                return None;
            }

            // `file_type` rather than `metadata`: a broken symlink still has a
            // type and would otherwise vanish from a listing that shows it.
            let directory = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);

            // With nothing to compare against -- an older core, or one that could
            // not be asked -- everything reads as media. Saying "not media" out of
            // ignorance would mislabel every file in the directory.
            let known = media.is_empty()
                || is_configuration(&name)
                || std::path::Path::new(&name)
                    .extension()
                    .is_some_and(|extension| {
                        media.contains(&extension.to_string_lossy().to_lowercase())
                    });

            Some(Entry {
                name,
                directory,
                media: known,
            })
        })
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

/// What the field should hold once an entry is taken.
///
/// A directory gains its slash, so the next keystroke lists its contents; a file
/// does not, so `enter` on it means open rather than descend.
pub fn taken(typed: &str, entry: &Entry) -> String {
    let (directory, _) = split(typed);
    let joined = directory.join(&entry.name);

    match entry.directory {
        true => format!("{}/", joined.to_string_lossy()),
        false => joined.to_string_lossy().into_owned(),
    }
}

/// Whether this names a saved configuration rather than something to mux.
///
/// The extension the Qt GUI writes. Opening one is a different act from adding a
/// file -- it replaces the configuration rather than joining it -- and the only
/// thing distinguishing them is the name.
pub fn is_configuration(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mtxcfg"))
}

/// Whether this names something mkvmerge could have written.
///
/// The destination list exists to be navigated and to offer names worth
/// replacing, so it shows the containers the muxer produces rather than every
/// file in the directory. A hint about the *listing* only: an output the muxer
/// would refuse is the core's answer to give, and a path typed in full is still
/// sent as typed.
pub fn is_output_container(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|extension| {
        ["mkv", "mka", "mks", "mk3d", "webm"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Whether an entry's name begins with what has been typed, case-insensitively.
///
/// The same rule `matching` applies to a query, applied a second time because
/// the save surfaces list a directory whole and filter the files within it: the
/// prefix there is the output's name, which must never hide a directory that
/// only exists to be walked through.
pub fn starts_with_prefix(name: &str, prefix: &str) -> bool {
    name.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// The name the configuration writer uses. A save field should not make the
/// extension another thing the user has to remember, while preserving the case
/// of an extension that was supplied explicitly.
pub fn configuration_name(path: &str) -> String {
    match is_configuration(path) {
        true => path.to_owned(),
        false => format!("{path}.mtxcfg"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty set, which `matching` reads as "nothing is known about media, so
    /// call it all media". These tests are about listing and ordering rather than
    /// about what the core reads.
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
        // Ours rather than mkvmerge's: this dialog opens configurations too, and
        // `mtxcfg` is in no list of media types.
        assert!(
            marked("job.mtxcfg"),
            "a configuration is something this box opens"
        );
        assert!(!marked("notes.txt"), "an extension it does not read");
        assert!(!marked("plain"), "and a name with no extension at all");

        // Every one of them is still listed. The mark is a hint, and the field
        // opens whatever is typed -- a file wrongly unmarked must still be
        // reachable.
        assert_eq!(listed.len(), 5, "something was filtered out: {listed:#?}");

        // And with nothing known -- an older core, or one that could not be asked
        // -- everything reads as media, because saying otherwise out of ignorance
        // would mislabel the whole directory.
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

        // Case-insensitively: a file is not unreachable because of how its name
        // was capitalised by whoever made it.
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
        // The rule every shell uses, and the one that keeps a home directory
        // legible: forty dotfiles ahead of the one thing you wanted is a list
        // that has stopped helping.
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

        // And the slash is what makes the next listing its contents rather than
        // the entries starting with its name.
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
        // The only thing distinguishing them, and the difference decides whether
        // the current configuration survives.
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

        // Another user's home is not resolved here, so it is left alone rather
        // than turned into a path that would quietly be the wrong one.
        assert_eq!(expand("~someone/media"), "~someone/media");
        assert_eq!(expand("/media/~backup"), "/media/~backup");
    }
}
