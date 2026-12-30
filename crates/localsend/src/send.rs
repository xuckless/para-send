//! Sending: say what there is, wait for the answer, then send each file that is wanted.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Write},
    path::Path,
    time::Duration,
};

use para_send_core::{CHUNK, Error, Kind, Proven, Source, Stop, Stream, Target, clean, dial, pump};
use serde::Serialize;

use crate::{
    LocalSend,
    http::{Head, escaped, write_request},
    messages::{Accepted, Described, Offer, Times, type_of},
};

/// As long as a person may take to answer there.
const PATIENCE: Duration = Duration::from_secs(300);

/// Requests to one device, on one connection for as long as it keeps that open.
pub struct Line<'a> {
    from: &'a LocalSend,
    target: &'a Target,
    stop: &'a Stop,
    open: Option<BufReader<Box<dyn Stream>>>,
}

impl<'a> Line<'a> {
    pub fn new(from: &'a LocalSend, target: &'a Target, stop: &'a Stop) -> Self {
        Self { from, target, stop, open: None }
    }

    /// The answer, or the error that its number stands for.
    fn request(
        &mut self,
        path: &str,
        kind: &str,
        length: u64,
        write: impl FnOnce(&mut dyn Stream) -> Result<(), Error>,
    ) -> Result<Vec<u8>, Error> {
        let mut line = match self.open.take() {
            Some(line) => line,
            None => dial(&self.from.me, self.target, self.stop, None, |Proven { stream, tcp, .. }| {
                tcp.set_read_timeout(Some(PATIENCE))?;
                tcp.set_write_timeout(Some(PATIENCE))?;
                Ok(BufReader::new(stream))
            })?,
        };
        let to = line.get_mut();
        write_request(to, &format!("/api/localsend/v2/{path}"), kind, length)?;
        write(to.as_mut())?;
        to.flush()?;
        let head = Head::read(&mut line)?.ok_or(Error::HungUp)?;
        let answer = head.json(&mut line)?;
        if !head.is_last() {
            self.open = Some(line);
        }
        let status = head.first.split(' ').nth(1).unwrap_or_default();
        match REFUSALS.iter().find(|(number, _)| *number == status) {
            None if status.starts_with('2') => Ok(answer),
            None => Err(Error::Refused(clean(&format!("{status} {}", String::from_utf8_lossy(&answer))))),
            Some((_, error)) => Err(error()),
        }
    }

    pub fn ask(&mut self, path: &str, question: &impl Serialize) -> Result<Vec<u8>, Error> {
        let json = serde_json::to_vec(question)?;
        self.request(path, "application/json", json.len() as u64, |to| Ok(to.write_all(&json)?))
    }
}

type Meaning = fn() -> Error;

/// What a number in an answer means. One that isn't here is shown as it came.
const REFUSALS: [(&str, Meaning); 4] = [
    ("401", || Error::Refused("it wants a PIN, which only LocalSend can give; turn that off there".to_owned())),
    ("403", || Error::Declined),
    ("409", || Error::Refused("it is busy with another transfer".to_owned())),
    ("429", || Error::Busy),
];

struct Parcel<'a> {
    what: Described,
    from: From<'a>,
}

enum From<'a> {
    File(&'a Path, &'a Kind),
    Text(&'a str),
}

impl LocalSend {
    /// Sends `sources`, and answers how many were left out: empty folders, which LocalSend doesn't know, and what the
    /// person there didn't want. `progress` hears how many bytes are there, first when the other side accepts.
    pub fn send(
        &self,
        target: &Target,
        sources: &[Source],
        stop: &Stop,
        progress: impl FnMut(u64),
    ) -> Result<usize, Error> {
        let files = sources.iter().filter_map(|Source { entry, from }| match entry.kind {
            Kind::File { size, modified, .. } => Some((entry, from, size, modified)),
            Kind::Folder => None,
        });
        let parcels = files.enumerate().map(|(index, (entry, from, size, modified))| Parcel {
            what: Described {
                id: index.to_string(),
                file_name: entry.path.clone(),
                size,
                file_type: type_of(&entry.path).to_owned(),
                sha256: None,
                preview: None,
                metadata: modified.and_then(Times::modified),
            },
            from: From::File(from, &entry.kind),
        });
        let parcels: Vec<_> = parcels.collect();
        let is_empty = |folder: &&Source| {
            let inside = format!("{}/", folder.entry.path);
            folder.entry.kind == Kind::Folder && !sources.iter().any(|source| source.entry.path.starts_with(&inside))
        };
        let empty = sources.iter().filter(is_empty).count();
        if parcels.is_empty() {
            return Err(Error::Refused("LocalSend takes files, and there are none in this folder".to_owned()));
        }
        Ok(empty + self.deliver(target, &parcels, stop, progress)?)
    }

    /// Shown there as a message, to be copied.
    pub fn send_text(&self, target: &Target, text: &str, stop: &Stop) -> Result<(), Error> {
        let what = Described {
            id: "0".to_owned(),
            file_name: "text.txt".to_owned(),
            size: text.len() as u64,
            file_type: "text/plain".to_owned(),
            sha256: None,
            preview: Some(text.to_owned()),
            metadata: None,
        };
        self.deliver(target, &[Parcel { what, from: From::Text(text) }], stop, |_| {}).map(|_| ())
    }

    fn deliver(
        &self,
        target: &Target,
        parcels: &[Parcel],
        stop: &Stop,
        mut progress: impl FnMut(u64),
    ) -> Result<usize, Error> {
        let mut session = None;
        let sent = stop.explain(|| {
            let mut line = Line::new(self, target, stop);
            let files = parcels.iter().map(|parcel| (parcel.what.id.clone(), parcel.what.clone()));
            let answer = line.ask("prepare-upload", &Offer { info: self.info(), files: files.collect() })?;
            progress(0);
            if answer.is_empty() {
                // It has all it wants: the text, or nothing.
                let is_message = matches!(parcels, [Parcel { from: From::Text(_), .. }]);
                return Ok(if is_message { 0 } else { parcels.len() });
            }
            let Accepted { session_id, files } = serde_json::from_slice(&answer)?;
            let session = session.insert(escaped(&session_id));
            self.upload(&mut line, parcels, &files, session, &mut progress)
        });
        let is_theirs = matches!(sent, Err(Error::Declined | Error::Refused(_) | Error::Busy));
        if sent.is_err() && !is_theirs {
            // It would wait for the rest, or go on asking its person. When it can't be told, it finds out by itself.
            let path = session.map_or("cancel".to_owned(), |session| format!("cancel?sessionId={session}"));
            let _ = Line::new(self, target, &Stop::default()).ask(&path, &());
        }
        sent
    }

    fn upload(
        &self,
        line: &mut Line,
        parcels: &[Parcel],
        wanted: &BTreeMap<String, String>,
        session: &str,
        progress: &mut impl FnMut(u64),
    ) -> Result<usize, Error> {
        let (mut chunk, mut done, mut left_out) = (vec![0; CHUNK], 0, 0);
        for Parcel { what, from } in parcels {
            let Some(token) = wanted.get(&what.id) else {
                left_out += 1;
                continue;
            };
            let path = format!("upload?sessionId={session}&fileId={}&token={}", what.id, escaped(token));
            let answer = line.request(&path, &what.file_type, what.size, |to| match from {
                From::Text(text) => Ok(to.write_all(text.as_bytes())?),
                From::File(from, kind) => {
                    let changed = || Error::Changed(from.to_path_buf());
                    let mut file = File::open(from).map_err(|_| changed())?;
                    let is_same = |file: &File| Ok::<_, Error>(Kind::of(&file.metadata()?).as_ref() == Some(*kind));
                    if !is_same(&file)? {
                        return Err(changed());
                    }
                    let moved = pump(&mut file, to, what.size, &mut chunk, |part| {
                        done += part.len() as u64;
                        progress(done);
                    });
                    if is_same(&file)? { Ok(moved?) } else { Err(changed()) }
                }
            });
            // It said yes before, so this is someone there who has stopped it.
            answer.map_err(|error| if matches!(error, Error::Declined) { Error::HungUp } else { error })?;
        }
        Ok(left_out)
    }
}
