//! What a transfer contains. Names from the network become paths only through [`check`].

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization as _;

use crate::Error;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Relative, with `/` between names on every OS. A folder comes before what is in it.
    pub path: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Folder,
    File {
        size: u64,
        /// Milliseconds since 1970.
        modified: Option<u64>,
        #[serde(default)]
        executable: bool,
    },
}

impl Kind {
    /// Gives a file that has arrived what else is known about it.
    pub fn dress(&self, file: &File) -> io::Result<()> {
        let Self::File { modified, executable, .. } = *self else { return Ok(()) };
        if let Some(time) = modified.and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))) {
            file.set_modified(time)?;
        }
        #[cfg(unix)]
        if executable {
            // For whoever may read it, and nobody else.
            let mut permissions = file.metadata()?.permissions();
            permissions.set_mode(permissions.mode() | (permissions.mode() & 0o444) >> 2);
            file.set_permissions(permissions)?;
        }
        #[cfg(not(unix))]
        let _ = executable;
        Ok(())
    }

    /// `None` for what can't be sent: links, sockets, devices.
    pub fn of(about: &Metadata) -> Option<Self> {
        #[cfg(unix)]
        let executable = about.permissions().mode() & 0o111 != 0;
        #[cfg(not(unix))]
        let executable = false;
        if about.is_dir() {
            return Some(Self::Folder);
        }
        let since_1970 = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let modified = since_1970.map(|time| time.as_millis() as u64);
        about.is_file().then_some(Self::File { size: about.len(), modified, executable })
    }
}

/// An entry and where it is on this computer.
#[derive(Debug)]
pub struct Source {
    pub entry: Entry,
    pub from: PathBuf,
}

#[derive(Debug, Default)]
pub struct Collected {
    pub sources: Vec<Source>,
    /// Links inside folders, sockets and names that aren't text: reported, never silently dropped.
    pub skipped: Vec<PathBuf>,
}

/// Lists everything under `paths`. A link given directly is followed; one inside a folder is skipped, as it may lead
/// anywhere, or in circles.
pub fn collect(paths: &[PathBuf]) -> Result<Collected, Error> {
    let mut found = Collected::default();
    let mut names = HashSet::new();
    let mut waiting = Vec::new();
    for path in paths {
        let full = fs::canonicalize(path)?;
        let name = path.file_name().or(full.file_name()).and_then(|name| name.to_str());
        let name = name.ok_or_else(|| Error::NoName(path.clone()))?.to_owned();
        if !names.insert(name.clone()) {
            return Err(Error::SameName(name));
        }
        waiting.push((name, full));
    }
    while let Some((path, from)) = waiting.pop() {
        let Some(kind) = Kind::of(&fs::symlink_metadata(&from)?) else {
            found.skipped.push(from);
            continue;
        };
        if kind == Kind::Folder {
            for child in fs::read_dir(&from)? {
                let child = child?;
                match child.file_name().to_str() {
                    Some(name) => waiting.push((format!("{path}/{name}"), child.path())),
                    None => found.skipped.push(child.path()),
                }
            }
        }
        found.sources.push(Source { entry: Entry { path, kind }, from });
    }
    // The same things in the same order each time, so that sending again resumes. Puts a folder before its contents.
    found.sources.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
    Ok(found)
}

pub fn total_size<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Option<u64> {
    entries.into_iter().try_fold(0u64, |total, entry| match entry.kind {
        Kind::Folder => Some(total),
        Kind::File { size, .. } => total.checked_add(size),
    })
}

/// What an OS makes of a name.
struct Rules {
    /// Can't be in a name. Replaced, as the file is still wanted.
    replaced: &'static [char],
    /// Names opened as a device, with any extension.
    devices: &'static [&'static str],
    /// Whether control characters, and a dot or space at the end, are taken away or refused.
    is_strict: bool,
    ignores_case: bool,
    /// Whether two ways to write one accent are one name.
    ignores_composition: bool,
}

const WINDOWS: Rules = Rules {
    replaced: &['\\', ':', '<', '>', '"', '|', '?', '*'],
    devices: &[
        "con", "prn", "aux", "nul", "conin$", "conout$", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
        "com8", "com9", "com¹", "com²", "com³", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
        "lpt¹", "lpt²", "lpt³",
    ],
    is_strict: true,
    ignores_case: true,
    ignores_composition: false,
};
const LINUX: Rules =
    Rules { replaced: &[], devices: &[], is_strict: false, ignores_case: false, ignores_composition: false };
const MAC: Rules = Rules { ignores_case: true, ignores_composition: true, ..LINUX };

const HERE: Rules = if cfg!(windows) {
    WINDOWS
} else if cfg!(target_os = "macos") {
    MAC
} else {
    LINUX
};

impl Rules {
    /// `name` as it can be written here. `None` when it would lead out of its folder, whatever is done to it.
    fn local(&self, name: &str) -> Option<String> {
        if matches!(name, "" | "." | "..") || name.contains(['\0', '/']) {
            return None;
        }
        let bad = |c: char| self.replaced.contains(&c) || (self.is_strict && c.is_control());
        let mut local = name.replace(bad, "_");
        if self.is_strict && local.ends_with(['.', ' ']) {
            local.push('_');
        }
        let stem = local.split('.').next().unwrap_or(&local).trim_end().to_lowercase();
        if self.devices.contains(&stem.as_str()) {
            local.insert(0, '_');
        }
        Some(local)
    }

    /// The same for two paths that are one place here.
    fn place(&self, path: &str) -> String {
        let path = if self.ignores_composition { path.nfd().collect() } else { path.to_owned() };
        if self.ignores_case { path.to_lowercase() } else { path }
    }
}

/// A list that stays inside the folder it is received into, with no two entries in one place.
#[derive(Debug)]
pub struct Checked {
    /// For each entry, its path as it is written here.
    pub paths: Vec<String>,
    pub size: u64,
}

pub fn check(entries: &[Entry]) -> Result<Checked, Error> {
    check_by(&HERE, entries)
}

fn check_by(rules: &Rules, entries: &[Entry]) -> Result<Checked, Error> {
    let mut places = HashSet::new();
    let paths = entries.iter().map(|Entry { path, .. }| {
        let names: Option<Vec<_>> = path.split('/').map(|name| rules.local(name)).collect();
        names
            .map(|names| names.join("/"))
            .filter(|local| places.insert(rules.place(local)))
            .ok_or_else(|| Error::UnsafePath(path.clone()))
    });
    let paths = paths.collect::<Result<_, _>>()?;
    Ok(Checked { paths, size: total_size(entries).ok_or(Error::ImpossibleSize)? })
}

/// `photo (2).jpg` for `photo.jpg` and 2.
pub fn numbered(name: &str, number: usize) -> String {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    format!("{stem} ({number}){extension}")
}

/// A name nothing in `dir` has: `photo.jpg`, `photo (2).jpg`, `photo (3).jpg`…
pub(crate) fn free_name(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let mut candidate = dir.join(name);
    let mut number = 2;
    loop {
        // Not `exists`, which calls a broken link free.
        match fs::symlink_metadata(&candidate) {
            Ok(_) => candidate = dir.join(numbered(name, number)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
        number += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> Entry {
        Entry { path: path.to_owned(), kind: Kind::File { size, modified: None, executable: false } }
    }

    /// What each OS writes for a list, or `None` when the list is refused.
    #[test]
    fn only_lists_that_stay_inside_are_accepted() {
        for (name, paths, linux, mac, windows) in [
            ("nothing", &[][..], Some(""), Some(""), Some("")),
            (
                "nested",
                &["a", "a/b", "a/b/c.txt"],
                Some("a a/b a/b/c.txt"),
                Some("a a/b a/b/c.txt"),
                Some("a a/b a/b/c.txt"),
            ),
            (
                "dots in names",
                &["..a", "a..b", ".hidden"],
                Some("..a a..b .hidden"),
                Some("..a a..b .hidden"),
                Some("..a a..b .hidden"),
            ),
            ("up", &[".."], None, None, None),
            ("up from inside", &["a/../../b"], None, None, None),
            ("absolute", &["/etc/passwd"], None, None, None),
            ("here", &["./a"], None, None, None),
            ("empty", &[""], None, None, None),
            ("empty name inside", &["a//b"], None, None, None),
            ("trailing slash", &["a/"], None, None, None),
            ("nul", &["a\0b"], None, None, None),
            ("twice", &["a", "a"], None, None, None),
            ("differs in case", &["a", "A"], Some("a A"), None, None),
            (
                "differs in how é is written",
                &["\u{e9}", "e\u{301}"],
                Some("\u{e9} e\u{301}"),
                None,
                Some("\u{e9} e\u{301}"),
            ),
            ("up, the Windows way", &["..\\a"], Some("..\\a"), Some("..\\a"), Some(".._a")),
            ("drive or stream", &["c:a"], Some("c:a"), Some("c:a"), Some("c_a")),
            ("device", &["NUL.txt"], Some("NUL.txt"), Some("NUL.txt"), Some("_NUL.txt")),
            ("device, hidden by a space", &["aux .c"], Some("aux .c"), Some("aux .c"), Some("_aux .c")),
            ("dots at the end", &["a/..."], Some("a/..."), Some("a/..."), Some("a/..._")),
            ("one name after replacing", &["a?", "a*"], Some("a? a*"), Some("a? a*"), None),
        ] {
            let entries: Vec<_> = paths.iter().map(|path| file(path, 1)).collect();
            for (os, rules, expected) in [("linux", LINUX, linux), ("mac", MAC, mac), ("windows", WINDOWS, windows)] {
                let got = check_by(&rules, &entries).ok().map(|checked| checked.paths.join(" "));
                assert_eq!(got.as_deref(), expected, "{name} on {os}");
            }
        }
        assert!(matches!(check(&[file("a", u64::MAX), file("b", 1)]), Err(Error::ImpossibleSize)));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        for taken in ["a.txt", "b.txt", "b (2).txt", ".env", "folder", "x.tar.gz"] {
            fs::write(dir.path().join(taken), "").unwrap();
        }
        for (name, expected) in [
            ("new.txt", "new.txt"),
            ("a.txt", "a (2).txt"),
            ("b.txt", "b (3).txt"),
            (".env", ".env (2)"),
            ("folder", "folder (2)"),
            ("x.tar.gz", "x.tar (2).gz"),
        ] {
            assert_eq!(free_name(dir.path(), name).unwrap(), dir.path().join(expected), "{name}");
        }
    }
}
