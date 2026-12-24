//! What a transfer contains. Names from the network become paths only through [`check`].

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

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
    },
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
        let about = fs::symlink_metadata(&from)?;
        let kind = if about.is_dir() {
            for child in fs::read_dir(&from)? {
                let child = child?;
                match child.file_name().to_str() {
                    Some(name) => waiting.push((format!("{path}/{name}"), child.path())),
                    None => found.skipped.push(child.path()),
                }
            }
            Kind::Folder
        } else if about.is_file() {
            let since_1970 = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
            Kind::File { size: about.len(), modified: since_1970.map(|time| time.as_millis() as u64) }
        } else {
            found.skipped.push(from);
            continue;
        };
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

/// What one name in a path may not contain on this OS. `\` and `:` lead out of the folder on Windows only.
const FORBIDDEN: &[char] =
    if cfg!(windows) { &['\0', '/', '\\', ':', '<', '>', '"', '|', '?', '*'] } else { &['\0', '/'] };

/// Windows opens these as devices, with any extension.
const DEVICES: &[&str] = if cfg!(windows) {
    &[
        "con", "prn", "aux", "nul", "conin$", "conout$", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
        "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ]
} else {
    &[]
};

/// Two names that differ only in case are one file here, so the second would silently replace the first.
const CASE_IS_IGNORED: bool = cfg!(any(windows, target_os = "macos"));

/// Accepts only a list that stays inside the folder it is received into, with no two entries in one place. Answers
/// its size.
pub(crate) fn check(entries: &[Entry]) -> Result<u64, Error> {
    let mut places = HashSet::new();
    for Entry { path, .. } in entries {
        let safe = path.split('/').all(|name| {
            let stem = name.split('.').next().unwrap_or(name).trim_end().to_lowercase();
            !matches!(name, "" | "." | "..")
                && !name.contains(FORBIDDEN)
                && !(cfg!(windows) && (name.ends_with(['.', ' ']) || name.chars().any(char::is_control)))
                && !DEVICES.contains(&stem.as_str())
        });
        let place = if CASE_IS_IGNORED { path.to_lowercase() } else { path.clone() };
        if !safe || !places.insert(place) {
            return Err(Error::UnsafePath(path.clone()));
        }
    }
    total_size(entries).ok_or(Error::ImpossibleSize)
}

/// A name nothing in `dir` has: `photo.jpg`, `photo (2).jpg`, `photo (3).jpg`…
pub(crate) fn free_name(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let mut candidate = dir.join(name);
    let mut number = 2;
    loop {
        // Not `exists`, which calls a broken link free.
        match fs::symlink_metadata(&candidate) {
            Ok(_) => candidate = dir.join(format!("{stem} ({number}){extension}")),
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
        Entry { path: path.to_owned(), kind: Kind::File { size, modified: None } }
    }

    #[test]
    fn only_lists_that_stay_inside_are_accepted() {
        for (name, paths, accepted) in [
            ("nothing", &[][..], true),
            ("a file", &["a.txt"], true),
            ("nested", &["a", "a/b", "a/b/c.txt"], true),
            ("dots in names", &["..a", "a..b", ".hidden", "a/..."], !cfg!(windows)),
            ("up", &[".."], false),
            ("up from inside", &["a/../../b"], false),
            ("absolute", &["/etc/passwd"], false),
            ("here", &["./a"], false),
            ("empty", &[""], false),
            ("empty name inside", &["a//b"], false),
            ("trailing slash", &["a/"], false),
            ("nul", &["a\0b"], false),
            ("twice", &["a", "a"], false),
            ("differs in case", &["a", "A"], !CASE_IS_IGNORED),
            ("backslash", &["..\\a"], !cfg!(windows)),
            ("drive or stream", &["c:a"], !cfg!(windows)),
            ("device", &["NUL.txt"], !cfg!(windows)),
        ] {
            let entries: Vec<_> = paths.iter().map(|path| file(path, 1)).collect();
            assert_eq!(check(&entries).is_ok(), accepted, "{name}");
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
