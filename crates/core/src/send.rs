use std::{
    fs::File,
    io::{self, Write},
};

use crate::{
    Entry, Error, Identity, Kind, Source, Stop, Target, clean,
    link::Link,
    wire::{Answer, Finished, Request, pump, read_message, write_message},
};

/// Sends `sources` and returns once the other side has verified all of it. `progress` hears how many bytes are there,
/// counting those that already were: the first call comes when the other side accepts, and says how many those are.
pub fn send(
    me: &Identity,
    target: &Target,
    sources: &[Source],
    stop: &Stop,
    mut progress: impl FnMut(u64),
) -> Result<(), Error> {
    stop.explain(|| {
        let mut link = Link::connect(me, target, stop)?;
        let entries: Vec<Entry> = sources.iter().map(|source| source.entry.clone()).collect();
        let have = ask(&mut link, &Request::Send { entries })?;
        let possible = |(source, have): (&Source, &u64)| match source.entry.kind {
            Kind::Folder => *have == 0,
            Kind::File { size, .. } => *have <= size,
        };
        if have.len() != sources.len() || !sources.iter().zip(&have).all(possible) {
            return Err(Error::BadResume);
        }

        let mut done = have.iter().sum();
        progress(done);
        for (source, have) in sources.iter().zip(have) {
            let Kind::File { size, .. } = source.entry.kind else { continue };

            let mut file = File::open(&source.from)?;
            if file.metadata()?.len() != size {
                return Err(Error::Changed(source.from.clone()));
            }
            let mut hash = blake3::Hasher::new();
            pump(&mut file, &mut io::sink(), have, &mut hash, |_| {})?;
            pump(&mut file, &mut link.stream, size - have, &mut hash, |moved| {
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
    })
}

/// Sends text or a link, for the other side's clipboard.
pub fn send_text(me: &Identity, target: &Target, text: &str, stop: &Stop) -> Result<(), Error> {
    stop.explain(|| {
        let mut link = Link::connect(me, target, stop)?;
        ask(&mut link, &Request::Text { text: text.to_owned() }).map(|_| ())
    })
}

fn ask(link: &mut Link, request: &Request) -> Result<Vec<u64>, Error> {
    write_message(&mut link.stream, request)?;
    match read_message(&mut link.stream)? {
        Answer::Declined => Err(Error::Declined),
        Answer::Refused { why } => Err(Error::Refused(clean(&why))),
        Answer::Accepted { have } => Ok(have),
    }
}
