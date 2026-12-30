#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    Entry, Error, Identity, Kind, Limits, Peer, Stop, Trust,
    entries::{Checked, check, free_name},
    limits::Room,
    link::{Line, Link, Stream},
    pair,
    wire::{Answer, CHUNK, Finished, Request, pump, read_message, write_message},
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
type Ask = dyn Fn(Question, &Line) -> bool + Send + Sync;
type Tell = dyn Fn(Event) + Send + Sync;

/// Whose files are taken without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accepts {
    Nobody,
    #[default]
    Paired,
    Everyone,
}

pub struct Receiver {
    pub me: Arc<Identity>,
    pub trust: Trust,
    /// Where things land. Asked at the start of each transfer, so it can change in between.
    pub destination: Box<dyn Fn() -> PathBuf + Send + Sync>,
    pub ask: Box<Ask>,
    pub tell: Box<Tell>,
    /// Asked for every transfer, as the person may change their mind.
    pub accepts: Box<dyn Fn() -> Accepts + Send + Sync>,
    pub limits: Limits,
}

impl Receiver {
    /// Serves every device that connects, each on its own thread. Never returns.
    pub fn serve(self: Arc<Self>, listener: &TcpListener) -> ! {
        {
            let _tidying = tidying();
            sweep(&(self.destination)());
        }
        loop {
            let started = listener.accept().and_then(|(tcp, from)| {
                let receiver = self.clone();
                thread::Builder::new().spawn(move || {
                    if let Some(room) = receiver.limits.enter(from.ip()) {
                        receiver.connection(tcp, &room);
                    }
                })
            });
            if let Err(error) = started {
                (self.tell)(Event::Failed { peer: None, error: &error.into() });
                // Out of files or threads: the next try fails at once too, and would spin.
                thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn connection(&self, tcp: TcpStream, room: &Room) {
        let stop = Stop::default();
        let begun = Link::accept(&self.me, tcp, &stop).and_then(|mut link| {
            let request = read_message(&mut link.stream)?;
            Ok((link, request))
        });
        // One that leaves without asking for anything only wanted to see who is here.
        let (mut link, request) = match begun {
            Ok(begun) => begun,
            Err(error) => return (self.tell)(Event::Failed { peer: None, error: &error }),
        };
        let done = stop.explain(|| match request {
            Request::Pair { commitment } => {
                let same = |peer: &Peer, code: &str, line: &Line| {
                    room.ask(|| (self.ask)(Question::SameCode { peer, code }, line)).unwrap_or(false)
                };
                if pair::answer(&self.me, &self.trust, &mut link, commitment, same)? {
                    (self.tell)(Event::Paired(&link.peer));
                }
                Ok(())
            }
            Request::Send { entries } => self.receive(&mut link, &entries, &stop, room),
            Request::Text { text } => {
                let welcome = self.welcome(&link, Question::AcceptText { peer: &link.peer, text: &text }, room);
                let Link { stream, peer, .. } = &mut link;
                if answered(stream, welcome.map(|yes| yes.then_some(())))?.is_none() {
                    return Ok(());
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
    fn welcome(&self, link: &Link, question: Question, room: &Room) -> Result<bool, Error> {
        let is_welcome = match (self.accepts)() {
            Accepts::Nobody => false,
            Accepts::Paired => self.trust.all()?.contains_key(&link.peer.id),
            // Files land in a folder and wait there. The clipboard is what gets pasted next, so a stranger still asks.
            Accepts::Everyone => {
                matches!(question, Question::Accept { .. }) || self.trust.all()?.contains_key(&link.peer.id)
            }
        };
        if is_welcome { Ok(true) } else { room.ask(|| (self.ask)(question, &Line(&link.tcp))).ok_or(Error::Busy) }
    }

    fn receive(&self, link: &mut Link, entries: &[Entry], stop: &Stop, room: &Room) -> Result<(), Error> {
        let ready = check(entries).and_then(|Checked { paths, size }| {
            if !self.welcome(link, Question::Accept { peer: &link.peer, entries, size }, room)? {
                return Ok(None);
            }
            let staging = Staging::open((self.destination)(), &link.peer, entries, paths)?;
            let have = staging.prepare(entries, size)?;
            Ok(Some((size, staging, have)))
        });
        let Link { stream, peer, .. } = link;
        let Some((size, staging, have)) = answered(stream, ready)? else { return Ok(()) };
        write_message(stream, &Answer::Accepted { have: have.clone() })?;
        (self.tell)(Event::Started { peer, entries, size, stop });

        let mut done = have.iter().sum();
        (self.tell)(Event::Progress { peer, done, size });
        let mut chunk = vec![0; CHUNK];
        let mut damaged = Vec::new();
        for (index, (entry, have)) in entries.iter().zip(have).enumerate() {
            let Kind::File { size: length, modified, executable } = entry.kind else { continue };
            let path = staging.path(index);
            let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
            let mut hash = blake3::Hasher::new();
            pump(&mut file, &mut io::sink(), have, &mut chunk, &mut hash, |_| {})?;
            pump(stream, &mut file, length - have, &mut chunk, &mut hash, |moved| {
                done += moved;
                (self.tell)(Event::Progress { peer, done, size });
            })?;
            let mut sent = [0; 32];
            stream.read_exact(&mut sent)?;
            if hash.finalize() == sent {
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
            } else {
                fs::remove_file(&path)?;
                damaged.push(index);
            }
        }

        let items = if damaged.is_empty() { Some(staging.deliver()?) } else { None };
        write_message(stream, &Finished { damaged })?;
        if let Some(items) = items {
            (self.tell)(Event::Received { peer, items: &items });
        }
        Ok(())
    }
}

/// Tells the other side when there is nothing to go on with: `None` when it was declined, the error when it can't be.
fn answered<T>(stream: &mut dyn Stream, ready: Result<Option<T>, Error>) -> Result<Option<T>, Error> {
    match &ready {
        Ok(Some(_)) => {}
        Ok(None) => write_message(stream, &Answer::Declined)?,
        Err(error) => write_message(stream, &Answer::Refused { why: error.to_string() })?,
    }
    ready
}

/// In the folder things are received into.
const STAGING: &str = ".para-send";
/// A transfer nobody has come back to for this long is given up.
const ABANDONED: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Held while the staging folder comes or goes, so that none is taken away from under a transfer that is starting.
static TIDYING: Mutex<()> = Mutex::new(());

fn tidying() -> MutexGuard<'static, ()> {
    TIDYING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Clears out abandoned transfers. The caller holds [`TIDYING`]. One that can't be is tried again next time.
fn sweep(destination: &Path) {
    let transfers = fs::read_dir(destination.join(STAGING)).into_iter().flatten().flatten();
    for transfer in transfers {
        let Ok(lock) = File::open(transfer.path().join("lock")) else { continue };
        let age = lock.metadata().and_then(|about| about.modified()).map(|time| time.elapsed().unwrap_or_default());
        if age.is_ok_and(|age| age > ABANDONED) && lock.try_lock().is_ok() {
            let _ = fs::remove_dir_all(transfer.path());
        }
    }
    // Fails when a transfer is still in there, which is right.
    let _ = fs::remove_dir(destination.join(STAGING));
}

/// Where a transfer lives until all of it is here and verified.
struct Staging {
    destination: PathBuf,
    folder: PathBuf,
    /// For each entry, where it is under `folder/files`.
    paths: Vec<String>,
    /// Held so that the same transfer can't run twice into one place.
    lock: File,
}

impl Staging {
    fn open(destination: PathBuf, peer: &Peer, entries: &[Entry], paths: Vec<String>) -> Result<Self, Error> {
        // Not made anew: it may be on a drive that isn't plugged in.
        if !destination.is_dir() {
            return Err(Error::NoFolder);
        }
        let _tidying = tidying();
        sweep(&destination);
        let mut key = blake3::Hasher::new_derive_key("para-send 1 transfer key");
        key.update(peer.id.as_bytes()).update(&serde_json::to_vec(entries)?);
        let folder = destination.join(STAGING).join(&key.finalize().to_hex()[..32]);
        fs::create_dir_all(folder.join("files"))?;
        let lock = File::create(folder.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => lock.set_modified(SystemTime::now())?,
            Err(TryLockError::WouldBlock) => return Err(Error::AlreadyRunning),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        Ok(Self { destination, folder, paths, lock })
    }

    fn path(&self, index: usize) -> PathBuf {
        self.folder.join("files").join(&self.paths[index])
    }

    /// Makes the folders, and says how much of each file an earlier try left here.
    fn prepare(&self, entries: &[Entry], size: u64) -> Result<Vec<u64>, Error> {
        let mut have = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let path = self.path(index);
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
    fn deliver(self) -> Result<Vec<PathBuf>, Error> {
        // Finding a free name and taking it is two steps, too; two transfers must not find the same one.
        let _tidying = tidying();
        let mut items = Vec::new();
        for path in self.paths.iter().filter(|path| !path.contains('/')) {
            let place = free_name(&self.destination, path)?;
            fs::rename(self.folder.join("files").join(path), &place)?;
            items.push(place);
        }
        drop(self.lock);
        // Everything has arrived; what is left is ours to tidy, now or in a later sweep.
        let _ = fs::remove_dir_all(&self.folder);
        let _ = fs::remove_dir(self.destination.join(STAGING));
        Ok(items)
    }
}
