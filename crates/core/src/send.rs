use std::{
    fs::File,
    io::{self, Write},
};

use crate::{
    Entry, Error, Identity, Kind, Source, Target,
    link::Link,
    wire::{Answer, Finished, Request, pump, read_message, write_message},
};

/// Sends `sources` and returns once the other side has verified all of it. `progress` hears how many bytes are there,
/// counting those that already were.
pub fn send(me: &Identity, target: &Target, sources: &[Source], mut progress: impl FnMut(u64)) -> Result<(), Error> {
    let mut link = Link::connect(me, target)?;
    let entries: Vec<Entry> = sources.iter().map(|source| source.entry.clone()).collect();
    write_message(&mut link.stream, &Request::Send { entries })?;
    let have = match read_message(&mut link.stream)? {
        Answer::Declined => return Err(Error::Declined),
        Answer::Accepted { have } if have.len() == sources.len() => have,
        Answer::Accepted { .. } => return Err(Error::BadResume),
    };

    let mut done = 0;
    for (source, have) in sources.iter().zip(have) {
        let Kind::File { size, .. } = source.entry.kind else { continue };
        let rest = size.checked_sub(have).ok_or(Error::BadResume)?;
        let mut file = File::open(&source.from)?;
        if file.metadata()?.len() != size {
            return Err(Error::Changed(source.from.clone()));
        }
        let mut hash = blake3::Hasher::new();
        pump(&mut file, &mut io::sink(), have, &mut hash, |_| {})?;
        done += have;
        progress(done);
        pump(&mut file, &mut link.stream, rest, &mut hash, |moved| {
            done += moved;
            progress(done);
        })?;
        link.stream.write_all(hash.finalize().as_bytes())?;
    }
    link.stream.flush()?;

    let Finished { damaged } = read_message(&mut link.stream)?;
    if damaged.is_empty() {
        return Ok(());
    }
    let names = damaged.iter().filter_map(|index| sources.get(*index)).map(|source| source.entry.path.clone());
    Err(Error::ArrivedDamaged(names.collect()))
}
