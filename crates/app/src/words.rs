//! What the app says is in `locales`, a file for each language; `t!` reads it. Here is which languages there are, and
//! what the engine's errors are in them.

use para_send_core::{Error, bytes};
use rust_i18n::t;

/// Its tag, and its name for itself.
pub const LANGUAGES: [(&str, &str); 5] =
    [("en", "English"), ("es", "Español"), ("fr", "Français"), ("de", "Deutsch"), ("pt", "Português")];

/// What went wrong and what to do about it, whole sentences. What only a developer can act on stays in the engine's own
/// words.
pub fn explain(error: &Error) -> String {
    let file = |path: &std::path::Path| path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    let words = match error {
        Error::Unreachable(_) => t!("error.unreachable"),
        Error::Protocol(_) | Error::Tls(_) | Error::BadResume => t!("error.not_understood"),
        Error::MessageTooLong => t!("error.too_long"),
        Error::WrongDevice { .. } | Error::NoCertificate => t!("error.impostor"),
        Error::Myself => t!("error.myself"),
        Error::BrokenCommitment => t!("error.unfair_code"),
        Error::NotFound(name) => t!("error.not_found", name = name),
        Error::Declined => t!("error.declined"),
        Error::Refused(why) => t!("error.refused", why = why),
        Error::HungUp => t!("error.hung_up"),
        Error::NoSpace { needed, free } => t!("error.no_space", needed = bytes(*needed), free = bytes(*free)),
        Error::NoFolder => t!("error.no_folder"),
        Error::SameName(name) => t!("error.same_name", name = name),
        Error::Changed(path) => t!("error.changed", name = file(path)),
        Error::ArrivedDamaged(_) => t!("error.damaged"),
        Error::AlreadyRunning => t!("error.running"),
        other => return sentence(&other.to_string()),
    };
    words.into_owned()
}

/// The engine's errors are written to follow a colon.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", letters.as_str())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs, path::Path};

    use super::*;

    /// Each phrase, and what is filled in to it.
    fn phrases(tag: &str) -> BTreeMap<String, Vec<String>> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("locales/{tag}.yml"));
        let text = fs::read_to_string(file).unwrap();
        let lines = text.lines().filter(|line| !line.starts_with('#'));
        lines
            .map(|line| {
                let (key, words) = line.split_once(": ").unwrap();
                let mut blanks: Vec<_> =
                    words.split("%{").skip(1).map(|rest| rest.split('}').next().unwrap().to_owned()).collect();
                blanks.sort();
                (key.to_owned(), blanks)
            })
            .collect()
    }

    #[test]
    fn every_language_says_everything() {
        for (tag, name) in LANGUAGES {
            assert_eq!(phrases(tag), phrases("en"), "{name}");
        }
    }
}
