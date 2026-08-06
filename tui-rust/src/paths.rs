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

/// One candidate under the cursor's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Directories are descended into rather than opened, so the difference has
    /// to survive as far as the key that acts on it.
    pub directory: bool,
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
        Some(at) => (PathBuf::from(&expanded[..=at]), expanded[at + 1..].to_owned()),
        // No slash at all: relative to where the program was started, which is
        // the directory a shell would have completed against.
        None => (PathBuf::from("."), expanded),
    }
}

/// `~` for the home directory, because a path field that does not take it is one
/// people type into and then correct.
pub fn expand(typed: &str) -> String {
    let Some(rest) = typed.strip_prefix('~') else { return typed.to_owned() };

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
pub fn matching(typed: &str, limit: usize) -> Vec<Entry> {
    let (directory, prefix) = split(typed);
    let wanted = prefix.to_lowercase();

    let Ok(listing) = std::fs::read_dir(&directory) else { return Vec::new() };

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

            Some(Entry { name, directory })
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
    Path::new(path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mtxcfg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mtx-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    fn make(at: &Path, names: &[&str]) {
        for name in names {
            match name.ends_with('/') {
                true => std::fs::create_dir_all(at.join(name.trim_end_matches('/'))).expect("a directory"),
                false => std::fs::write(at.join(name), b"").expect("a file"),
            }
        }
    }

    #[test]
    fn it_lists_what_the_prefix_could_become() {
        let at = scratch("prefix");
        make(&at, &["Show.S01E01.mkv", "Show.S01E02.mkv", "other.mkv", "season-1/"]);

        let typed = format!("{}/Show", at.display());
        let found: Vec<String> = matching(&typed, 20).iter().map(Entry::shown).collect();

        assert_eq!(found, vec!["Show.S01E01.mkv".to_owned(), "Show.S01E02.mkv".to_owned()]);

        // Case-insensitively: a file is not unreachable because of how its name
        // was capitalised by whoever made it.
        let lower = format!("{}/show", at.display());
        assert_eq!(matching(&lower, 20).len(), 2, "typing lowercase found nothing");
    }

    #[test]
    fn directories_come_first_and_wear_a_slash() {
        let at = scratch("order");
        make(&at, &["a.mkv", "b-dir/", "c.mkv", "a-dir/"]);

        let typed = format!("{}/", at.display());
        let found: Vec<String> = matching(&typed, 20).iter().map(Entry::shown).collect();

        assert_eq!(found, vec!["a-dir/".to_owned(), "b-dir/".to_owned(), "a.mkv".to_owned(), "c.mkv".to_owned()]);
    }

    #[test]
    fn hidden_entries_wait_to_be_asked_for() {
        // The rule every shell uses, and the one that keeps a home directory
        // legible: forty dotfiles ahead of the one thing you wanted is a list
        // that has stopped helping.
        let at = scratch("hidden");
        make(&at, &[".hidden.mkv", "shown.mkv"]);

        let typed = format!("{}/", at.display());
        assert_eq!(matching(&typed, 20).len(), 1, "a dotfile appeared unasked");

        let dotted = format!("{}/.", at.display());
        assert_eq!(matching(&dotted, 20).len(), 1, "a dotfile stayed hidden when asked for");
    }

    #[test]
    fn taking_a_directory_leaves_it_ready_to_be_walked_into() {
        let at = scratch("taken");
        make(&at, &["season-1/", "film.mkv"]);

        let typed = format!("{}/s", at.display());
        let entry = matching(&typed, 20).into_iter().next().expect("the directory");

        let next = taken(&typed, &entry);
        assert!(next.ends_with('/'), "a taken directory has no trailing slash: {next}");

        // And the slash is what makes the next listing its contents rather than
        // the entries starting with its name.
        assert_eq!(matching(&next, 20), Vec::new(), "an empty directory listed something");

        let file = matching(&format!("{}/f", at.display()), 20).into_iter().next().expect("the file");
        assert!(!taken(&typed, &file).ends_with('/'), "a taken file gained a slash");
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
