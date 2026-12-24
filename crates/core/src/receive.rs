use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, UNIX_EPOCH},
};

use crate::{
    Entry, Error, Identity, Kind, Peer, Stop, Trust,
    entries::{check, free_name},
    link::Link,
    pair,
    wire::{Answer, Finished, Request, pump, read_message, write_message},
};

/// Something only the person can decide.
#[derive(Debug)]
pub enum Question<'a> {
    /// Does the other screen show this code?
    SameCode {
        peer: &'a Peer,
        code: &'a str,
    },
    /// A device that isn't paired wants to send this.
    Accept {
        peer: &'a Peer,
        entries: &'a [Entry],
        size: u64,
    },
    AcceptText {
        peer: &'a Peer,
        text: &'a str,
    },
}

#[derive(Debug)]
pub enum Event<'a> {
    Paired(&'a Peer),
    /// Files are on their way. `stop` ends it from here.
    Started {
        peer: &'a Peer,
        entries: &'a [Entry],
        size: u64,
        stop: &'a Stop,
    },
    Progress {
        peer: &'a Peer,
        done: u64,
        size: u64,
    },
    Text {
        peer: &'a Peer,
        text: &'a str,
    },
    /// Everything arrived and was verified; these are the files and folders as they are now called.
    Received {
        peer: &'a Peer,
        items: &'a [PathBuf],
    },
    /// `peer` is `None` when the connection failed before it was known.
    Failed {
        peer: Option<&'a Peer>,
        error: &'a Error,
    },
}

/// Called from the connection's own thread, so several may ask at once.
type Ask = dyn Fn(Question) -> bool + Send + Sync;
type Tell = dyn Fn(Event) + Send + Sync;

pub struct Receiver {
    pub me: Arc<Identity>,
    pub trust: Trust,
    /// Where things land. Asked at the start of each transfer, so it can change in between.
    pub destination: Box<dyn Fn() -> PathBuf + Send + Sync>,
    pub ask: Box<Ask>,
    pub tell: Box<Tell>,
}

impl Receiver {
    /// Serves every device that connects, each on its own thread. Never returns.
    pub fn serve(self: Arc<Self>, listener: &TcpListener) -> ! {
        loop {
            let started = listener.accept().and_then(|(tcp, _)| {
                let receiver = self.clone();
                thread::Builder::new().spawn(move || receiver.connection(tcp))
            });
            if let Err(error) = started {
                (self.tell)(Event::Failed { peer: None, error: &error.into() });
                // Out of files or threads: the next try fails at once too, and would spin.
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn connection(&self, tcp: TcpStream) {
        let stop = Stop::default();
        let mut link = match Link::accept(&self.me, tcp, &stop) {
            Ok(link) => link,
            Err(error) => return (self.tell)(Event::Failed { peer: None, error: &error }),
        };
        let done = stop.explain(|| match read_message(&mut link.stream)? {
            Request::Pair { commitment } => {
                let same = |peer: &Peer, code: &str| (self.ask)(Question::SameCode { peer, code });
                if pair::answer(&self.me, &self.trust, &mut link, commitment, same)? {
                    (self.tell)(Event::Paired(&link.peer));
                }
                Ok(())
            }
            Request::Send { entries } => self.receive(&mut link, &entries, &stop),
            Request::Text { text } => {
                let Link { stream, peer } = &mut link;
                if !self.welcome(peer, Question::AcceptText { peer, text: &text })? {
                    return write_message(stream, &Answer::Declined);
                }
                write_message(stream, &Answer::Accepted { have: Vec::new() })?;
                (self.tell)(Event::Text { peer, text: &text });
                Ok(())
            }
        });
        if let Err(error) = done {
            (self.tell)(Event::Failed { peer: Some(&link.peer), error: &error });
        }
    }

    /// Who may send: a paired device always, anyone else when the person says so.
    fn welcome(&self, peer: &Peer, question: Question) -> Result<bool, Error> {
        Ok(self.trust.all()?.contains_key(&peer.id) || (self.ask)(question))
    }

    fn receive(&self, link: &mut Link, entries: &[Entry], stop: &Stop) -> Result<(), Error> {
        let Link { stream, peer } = link;
        let ready = check(entries).and_then(|size| {
            if !self.welcome(peer, Question::Accept { peer, entries, size })? {
                return Ok(None);
            }
            let staging = Staging::open(&(self.destination)(), peer, entries)?;
            let have = staging.prepare(entries, size)?;
            Ok(Some((size, staging, have)))
        });
        let (size, staging, have) = match ready {
            Ok(Some(ready)) => ready,
            Ok(None) => return write_message(stream, &Answer::Declined),
            Err(error) => {
                write_message(stream, &Answer::Refused { why: error.to_string() })?;
                return Err(error);
            }
        };
        write_message(stream, &Answer::Accepted { have: have.clone() })?;
        (self.tell)(Event::Started { peer, entries, size, stop });

        let mut done = have.iter().sum();
        (self.tell)(Event::Progress { peer, done, size });
        let mut damaged = Vec::new();
        for (index, (entry, have)) in entries.iter().zip(have).enumerate() {
            let Kind::File { size: length, modified } = entry.kind else { continue };
            let path = staging.files.join(&entry.path);
            let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
            let mut hash = blake3::Hasher::new();
            pump(&mut file, &mut io::sink(), have, &mut hash, |_| {})?;
            pump(stream, &mut file, length - have, &mut hash, |moved| {
                done += moved;
                (self.tell)(Event::Progress { peer, done, size });
            })?;
            let mut sent = [0; 32];
            stream.read_exact(&mut sent)?;
            if hash.finalize() == sent {
                if let Some(time) = modified.and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms))) {
                    file.set_modified(time)?;
                }
            } else {
                fs::remove_file(&path)?;
                damaged.push(index);
            }
        }

        let items = if damaged.is_empty() { Some(staging.deliver(entries)?) } else { None };
        write_message(stream, &Finished { damaged })?;
        if let Some(items) = items {
            (self.tell)(Event::Received { peer, items: &items });
        }
        Ok(())
    }
}

/// Where a transfer lives until all of it is here and verified.
struct Staging {
    destination: PathBuf,
    folder: PathBuf,
    files: PathBuf,
    /// Held so that the same transfer can't run twice into one place.
    lock: File,
}

impl Staging {
    fn open(destination: &Path, peer: &Peer, entries: &[Entry]) -> Result<Self, Error> {
        let mut key = blake3::Hasher::new_derive_key("para-send 1 transfer key");
        key.update(peer.id.as_bytes()).update(&serde_json::to_vec(entries)?);
        let folder = destination.join(".para-send").join(&key.finalize().to_hex()[..32]);
        let files = folder.join("files");
        fs::create_dir_all(&files)?;
        let lock = File::create(folder.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self { destination: destination.to_owned(), folder, files, lock }),
            Err(TryLockError::WouldBlock) => Err(Error::AlreadyRunning),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// Makes the folders, and says how much of each file an earlier try left here.
    fn prepare(&self, entries: &[Entry], size: u64) -> Result<Vec<u64>, Error> {
        let mut have = Vec::with_capacity(entries.len());
        for entry in entries {
            let path = self.files.join(&entry.path);
            have.push(match entry.kind {
                Kind::Folder => {
                    fs::create_dir_all(&path)?;
                    0
                }
                Kind::File { size, .. } => match fs::metadata(&path) {
                    Ok(there) if there.len() <= size => there.len(),
                    Ok(_) => {
                        fs::remove_file(&path)?;
                        0
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                    Err(error) => return Err(error.into()),
                },
            });
        }
        let (needed, free) = (size - have.iter().sum::<u64>(), fs4::available_space(&self.folder)?);
        if needed > free {
            return Err(Error::NoSpace { needed, free });
        }
        Ok(have)
    }

    /// Moves the finished files and folders to where the person looks for them.
    fn deliver(self, entries: &[Entry]) -> Result<Vec<PathBuf>, Error> {
        /// Finding a free name and taking it is two steps; two transfers must not find the same one.
        static NAMING: Mutex<()> = Mutex::new(());
        let naming = NAMING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut items = Vec::new();
        for Entry { path, .. } in entries.iter().filter(|entry| !entry.path.contains('/')) {
            let place = free_name(&self.destination, path)?;
            fs::rename(self.files.join(path), &place)?;
            items.push(place);
        }
        drop(naming);
        drop(self.lock);
        fs::remove_dir_all(&self.folder)?;
        // Fails when another transfer is still in there, which is right.
        let _ = fs::remove_dir(self.destination.join(".para-send"));
        Ok(items)
    }
}
