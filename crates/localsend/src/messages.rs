//! What LocalSend devices say to each other (protocol v2), and what that is in our words.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use para_send_core::{DeviceId, Entry, Form, Identity, Kind, Peer, clean, numbered};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The version of LocalSend's protocol this speaks.
const VERSION: &str = "2.1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    alias: String,
    version: String,
    #[serde(default)]
    device_model: Option<String>,
    #[serde(default)]
    device_type: Option<String>,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    download: bool,
    /// Only over multicast: whether an answer is wanted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    announce: Option<bool>,
    /// Ours, which LocalSend passes over: there is no one here to send to, only a command that looks for others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_only_looking: bool,
}

impl Info {
    pub fn of(me: &Identity, port: u16, is_only_looking: bool) -> Self {
        let model = match std::env::consts::OS {
            "macos" => "macOS",
            "windows" => "Windows",
            "linux" => "Linux",
            other => other,
        };
        Self {
            alias: me.name(),
            version: VERSION.to_owned(),
            device_model: Some(model.to_owned()),
            device_type: Some("desktop".to_owned()),
            // As LocalSend writes them.
            fingerprint: me.id.to_string().to_uppercase(),
            port,
            protocol: "https".to_owned(),
            download: false,
            announce: None,
            is_only_looking,
        }
    }

    pub fn announced(self) -> Self {
        Self { announce: Some(true), ..self }
    }

    /// Who it claims to be. `None` for one that has turned encryption off: nothing could prove who that is.
    pub fn claims(&self) -> Option<DeviceId> {
        (self.protocol == "https").then(|| self.fingerprint.to_lowercase().parse().ok())?
    }

    /// The device that has proven to be `id`.
    pub fn peer(&self, id: DeviceId) -> Peer {
        // An Android tablet doesn't say that it is one, and a laptop says "desktop". LocalSend draws that as a laptop too.
        let form = match (self.device_type.as_deref(), self.device_model.as_deref()) {
            (Some("mobile"), Some("iPad")) => Form::Tablet,
            (Some("mobile"), _) => Form::Phone,
            (Some("headless" | "server"), _) => Form::Desktop,
            _ => Form::Laptop,
        };
        // What matters about it is not its system.
        Peer { id, name: clean(&self.alias), os: "LocalSend".to_owned(), form }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Offer {
    pub info: Info,
    /// By the id the sender calls each.
    pub files: BTreeMap<String, Described>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Described {
    pub id: String,
    /// With `/` between folders.
    pub file_name: String,
    pub size: u64,
    pub file_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The text itself, when it is a message and not a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Times>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Times {
    #[serde(default)]
    modified: Option<String>,
}

impl Times {
    pub fn modified(ms: u64) -> Option<Self> {
        let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()?;
        Some(Self { modified: Some(time.format(&Rfc3339).ok()?) })
    }

    fn since_1970(&self) -> Option<u64> {
        let time = OffsetDateTime::parse(self.modified.as_deref()?, &Rfc3339).ok()?;
        u64::try_from(time.unix_timestamp_nanos() / 1_000_000).ok()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accepted {
    pub session_id: String,
    /// For each file that is wanted, what allows sending it.
    pub files: BTreeMap<String, String>,
}

impl Offer {
    /// The text, when that is all there is. A long one comes cut short, and is then a file like any other.
    pub fn message(&self) -> Option<&str> {
        let mut files = self.files.values();
        let (Some(only), None) = (files.next(), files.next()) else { return None };
        let text = only.preview.as_deref()?;
        (only.file_type.starts_with("text/") && text.len() as u64 == only.size).then_some(text)
    }

    /// The same as our list: its folders, and then the files in the order they have here. Two files may have one name
    /// in LocalSend, so the later gets a number. Whether the names are safe is not decided here.
    pub fn entries(&self) -> Vec<Entry> {
        let mut folders = BTreeSet::new();
        for Described { file_name, .. } in self.files.values() {
            folders.extend(file_name.match_indices('/').map(|(end, _)| &file_name[..end]));
        }
        let mut taken: HashSet<String> = folders.iter().map(|folder| folder.to_lowercase()).collect();
        let files = self.files.values().map(|file| {
            let (folder, name) = file
                .file_name
                .rsplit_once('/')
                .map_or(("", &*file.file_name), |(folder, name)| (&file.file_name[..=folder.len()], name));
            let mut path = file.file_name.clone();
            let mut number = 2;
            while !taken.insert(path.to_lowercase()) {
                path = format!("{folder}{}", numbered(name, number));
                number += 1;
            }
            let modified = file.metadata.as_ref().and_then(Times::since_1970);
            Entry { path, kind: Kind::File { size: file.size, modified, executable: false } }
        });
        let files: Vec<_> = files.collect();
        folders.into_iter().map(|path| Entry { path: path.to_owned(), kind: Kind::Folder }).chain(files).collect()
    }
}

/// What a phone goes by to put pictures with its pictures. Anything else is a file.
const TYPES: [(&str, &[&str]); 12] = [
    ("image/jpeg", &["jpg", "jpeg"]),
    ("image/png", &["png"]),
    ("image/gif", &["gif"]),
    ("image/webp", &["webp"]),
    ("image/heic", &["heic", "heif"]),
    ("image/svg+xml", &["svg"]),
    ("video/mp4", &["mp4", "m4v"]),
    ("video/quicktime", &["mov"]),
    ("video/x-matroska", &["mkv", "webm"]),
    ("application/pdf", &["pdf"]),
    ("application/vnd.android.package-archive", &["apk"]),
    ("text/plain", &["txt", "md", "csv", "log"]),
];

pub fn type_of(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default();
    let known = TYPES.iter().find(|(_, extensions)| extensions.contains(&extension.as_str()));
    known.map_or("application/octet-stream", |(name, _)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(names: &[&str]) -> Offer {
        let files = names.iter().enumerate().map(|(index, name)| {
            let file = serde_json::json!({ "id": "x", "fileName": name, "size": 1, "fileType": "image/png",
                "metadata": { "modified": "1970-01-01T01:00:01.5+01:00" } });
            (format!("{index}"), serde_json::from_value(file).unwrap())
        });
        let info = serde_json::json!({ "alias": "Nice Orange", "version": "2.0", "deviceModel": null });
        Offer { info: serde_json::from_value(info).unwrap(), files: files.collect() }
    }

    #[test]
    fn a_list_of_files_gets_its_folders_and_no_name_twice() {
        for (name, files, expected) in [
            ("flat", &["a.png", "b.png"][..], &["a.png", "b.png"][..]),
            ("nested", &["t/x/a", "t/b"], &["t", "t/x", "t/x/a", "t/b"]),
            ("twice", &["a.png", "a.png", "A.png"], &["a.png", "a (2).png", "A (3).png"]),
            ("twice in a folder", &["t/a.b", "t/a.b"], &["t", "t/a.b", "t/a (2).b"]),
            ("like a folder", &["t", "t/a"], &["t", "t (2)", "t/a"]),
        ] {
            let entries = offer(files).entries();
            let paths: Vec<_> = entries.iter().map(|entry| entry.path.as_str()).collect();
            assert_eq!(paths, expected, "{name}");
        }
        let kind = Kind::File { size: 1, modified: Some(1500), executable: false };
        assert_eq!(offer(&["a"]).entries()[0].kind, kind);
    }

    #[test]
    fn only_a_whole_text_is_a_message() {
        for (name, kind, preview, size, expected) in [
            ("message", "text/plain", Some("hé"), 3, Some("hé")),
            ("cut short", "text/plain", Some("hé"), 9000, None),
            ("text file", "text/plain", None, 3, None),
            ("picture", "image/png", Some("abc"), 3, None),
        ] {
            let mut offer = offer(&["a"]);
            for file in offer.files.values_mut() {
                (file.file_type, file.preview, file.size) = (kind.to_owned(), preview.map(str::to_owned), size);
            }
            assert_eq!(offer.message(), expected, "{name}");
        }
    }
}
