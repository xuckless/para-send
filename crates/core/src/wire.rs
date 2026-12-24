//! What goes over a connection. The order of messages is in AGENTS.md, "The protocol".

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Entry, Error};

/// Room for a list of about 100,000 files, and a bound on what a stranger can make us hold.
const LONGEST_MESSAGE: u32 = 16 << 20;
const CHUNK: usize = 256 << 10;

#[derive(Serialize, Deserialize)]
pub(crate) struct Hello {
    pub name: String,
    pub os: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Request {
    /// The caller's commitment to a nonce it reveals later.
    Pair {
        commitment: [u8; 32],
    },
    Send {
        entries: Vec<Entry>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Answer {
    Declined,
    /// For each entry, how many bytes of it are already here.
    Accepted {
        have: Vec<u64>,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Finished {
    /// Which entries did not match their hash.
    pub damaged: Vec<usize>,
}

pub(crate) fn write_message(to: &mut (impl Write + ?Sized), message: &impl Serialize) -> Result<(), Error> {
    let json = serde_json::to_vec(message)?;
    let length =
        u32::try_from(json.len()).ok().filter(|length| *length <= LONGEST_MESSAGE).ok_or(Error::MessageTooLong)?;
    to.write_all(&length.to_be_bytes())?;
    to.write_all(&json)?;
    Ok(to.flush()?)
}

pub(crate) fn read_message<T: DeserializeOwned>(from: &mut (impl Read + ?Sized)) -> Result<T, Error> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length);
    if length > LONGEST_MESSAGE {
        return Err(Error::MessageTooLong);
    }
    // Grows as bytes arrive, so claiming a long message costs the sender, not us.
    let mut json = Vec::new();
    if from.take(length.into()).read_to_end(&mut json)? < length as usize {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(serde_json::from_slice(&json)?)
}

/// Moves exactly `length` bytes, hashing them on the way.
pub(crate) fn pump(
    from: &mut (impl Read + ?Sized),
    to: &mut (impl Write + ?Sized),
    length: u64,
    hash: &mut blake3::Hasher,
    mut moved: impl FnMut(u64),
) -> io::Result<()> {
    let mut chunk = vec![0; CHUNK];
    let mut left = length;
    while left > 0 {
        let most = left.min(CHUNK as u64) as usize;
        let count = from.read(&mut chunk[..most])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to.write_all(&chunk[..count])?;
        hash.update(&chunk[..count]);
        left -= count as u64;
        moved(count as u64);
    }
    Ok(())
}

/// Text another device chose, made safe to show: no control characters, no reversing the reading order, not endless.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_bounded() {
        let ok = [&2u32.to_be_bytes()[..], b"42"].concat();
        let too_long = (LONGEST_MESSAGE + 1).to_be_bytes().to_vec();
        let cut_short = [&9u32.to_be_bytes()[..], b"42"].concat();
        for (name, bytes, expected) in [
            ("whole", ok, "Ok(42)"),
            ("longer than allowed", too_long, "Err(MessageTooLong)"),
            ("cut in the length", vec![0, 0], "Err(Io("),
            ("cut in the body", cut_short, "Err(Io("),
        ] {
            let got = format!("{:?}", read_message::<u8>(&mut &bytes[..]));
            assert!(got.starts_with(expected), "{name}: {got}");
        }
    }

    #[test]
    fn cleaned_text_is_safe_to_show() {
        for (name, text, expected) in [
            ("plain", "Ali's Mac", "Ali's Mac"),
            ("accents and scripts stay", "Zoë 電腦", "Zoë 電腦"),
            ("terminal escape", "\x1b[2Jhi\r\n", "[2Jhi"),
            ("reversed extension", "a\u{202e}gpj.exe", "agpj.exe"),
        ] {
            assert_eq!(clean(text), expected, "{name}");
        }
        assert_eq!(clean(&"a".repeat(1000)).len(), 200, "endless");
    }
}
