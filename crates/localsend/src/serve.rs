//! Receiving: the small web server every LocalSend device is.
//!
//! A transfer is a question on one connection and then its files on others, perhaps several at once. The thread that was
//! asked stays for the whole transfer and is the only one that speaks of it; those that receive files tell it how they
//! get on ([`News`]). Files land where Para Send's own do, and come out together when the last one has.

use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{self, BufReader, Read as _},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use aws_lc_rs::digest::{Context, SHA256};
use para_send_core::{
    CHUNK, Checked, DeviceId, Entry, Error, Event, Kind, Peer, Proven, Question, Receiver, Room, Staging, Stop, Stream,
    Wire, admit, check, pump,
};
use serde::Serialize;

use crate::{
    LocalSend,
    http::{Head, asked, write_answer},
    lock,
    messages::{Accepted, Described, Info, Offer},
};

/// How long one that says nothing is listened to.
const SILENCE: Duration = Duration::from_secs(60);
/// How long a transfer waits with no file on its way. Between two files there is hardly a moment.
const BETWEEN_FILES: Duration = Duration::from_secs(30);
/// How often a transfer looks whether the person here has stopped it.
const STOP_CHECKED_EVERY: Duration = Duration::from_millis(250);

type Connection = BufReader<Box<dyn Stream>>;

/// Who is asking.
struct Caller {
    id: DeviceId,
    at: IpAddr,
    tcp: Wire,
    stop: Stop,
}

/// One transfer to here, as the connections that bring its files see it.
pub struct Session {
    from: DeviceId,
    /// The files still to come, by what allows sending each.
    awaited: HashMap<String, Awaited>,
    /// The connections files are coming on.
    busy: HashMap<String, Stop>,
    news: mpsc::Sender<News>,
}

#[derive(Clone)]
struct Awaited {
    path: PathBuf,
    kind: Kind,
    size: u64,
    sha256: Option<String>,
}

enum News {
    Begun,
    Moved(u64),
    /// A file is here. Its sender hears so only when it is safe, which for the last one is when all are delivered.
    Landed(mpsc::Sender<()>),
    /// One broke off after this many bytes. It may be sent again.
    Broke(u64),
    Cancelled,
}

/// The number that says why not. What isn't here is our trouble, 500.
fn status_of(error: &Error) -> u16 {
    match error {
        Error::Declined => 403,
        Error::Busy => 429,
        Error::Protocol(_) | Error::UnsafePath(_) | Error::ImpossibleSize => 400,
        Error::ArrivedDamaged(_) => 422,
        _ => 500,
    }
}

impl LocalSend {
    pub(crate) fn serve(&self, listener: &TcpListener) -> ! {
        thread::scope(|threads| {
            loop {
                let started = listener.accept().and_then(|(tcp, from)| {
                    thread::Builder::new().spawn_scoped(threads, move || {
                        let limits = self.receiver.as_ref().map_or(&self.limits, |receiver| &receiver.limits);
                        if let Some(room) = limits.enter(from.ip()) {
                            // Anything on the network can knock. What matters to the person has been said by now.
                            let _ = self.connection(tcp, from, &room);
                        }
                    })
                });
                if started.is_err() {
                    // Out of files or threads: the next try fails at once too, and would spin.
                    thread::sleep(Duration::from_millis(200));
                }
            }
        })
    }

    fn connection(&self, tcp: TcpStream, from: SocketAddr, room: &Room) -> Result<(), Error> {
        if (self.is_here)(from.ip()) {
            return Ok(());
        }
        let stop = Stop::default();
        let Proven { stream, id, tcp } = admit(&self.me, tcp, &stop, None)?;
        tcp.set_read_timeout(Some(SILENCE))?;
        tcp.set_write_timeout(Some(SILENCE))?;
        let caller = Caller { id, at: from.ip(), tcp, stop };
        // One for all the files that come this way.
        let (mut line, mut chunk) = (BufReader::new(stream), Vec::new());
        while let Some(head) = Head::read(&mut line)? {
            let address = head.first.split(' ').nth(1).unwrap_or_default();
            let (path, query) = address.split_once('?').unwrap_or((address, ""));
            let answered = match path.strip_prefix("/api/localsend/v2/") {
                Some("info") => Ok(json(&self.info())?),
                Some("register") => self.register(&head, &mut line, &caller),
                // Has its own connection from here on, as it takes as long as the transfer.
                Some("prepare-upload") => return self.prepare_upload(&head, line, &caller, room),
                Some("upload") => self.take_in(&head, &mut line, &mut chunk, query, &caller),
                Some("cancel") => {
                    head.json(&mut line)?;
                    self.cancel(query, &caller);
                    Ok(Vec::new())
                }
                _ => {
                    write_answer(line.get_mut(), 404, b"", true)?;
                    return Ok(());
                }
            };
            match answered {
                Ok(json) => write_answer(line.get_mut(), 200, &json, head.is_last())?,
                // What was left unread would be taken for the next request.
                Err(error) => return Ok(refuse(&mut line, &error)?),
            }
            if head.is_last() {
                break;
            }
        }
        Ok(())
    }

    fn register(&self, head: &Head, line: &mut Connection, caller: &Caller) -> Result<Vec<u8>, Error> {
        let info: Info = serde_json::from_slice(&head.json(line)?)?;
        // What it says of itself has to be what it has just proven.
        if info.claims() == Some(caller.id) {
            self.note(caller.id, &info, SocketAddr::new(caller.at, info.port));
        }
        json(&self.info())
    }

    fn prepare_upload(&self, head: &Head, mut line: Connection, caller: &Caller, room: &Room) -> Result<(), Error> {
        let offer: Result<Offer, Error> =
            head.json(&mut line).map_err(Error::from).and_then(|json| Ok(serde_json::from_slice(&json)?));
        let (offer, receiver) = match (offer, &self.receiver) {
            (Ok(offer), Some(receiver)) if !offer.files.is_empty() => (offer, receiver),
            (Ok(_), None) => return Ok(refuse(&mut line, &Error::Declined)?),
            (Ok(_), _) => return Ok(refuse(&mut line, &Error::ImpossibleSize)?),
            (Err(error), _) => return Ok(refuse(&mut line, &error)?),
        };
        let peer = offer.info.peer(caller.id);
        if let Some(text) = offer.message() {
            return match self.ask(receiver, &peer, Question::AcceptText { peer: &peer, text }, caller, room) {
                Ok(()) => {
                    write_answer(line.get_mut(), 204, b"", true)?;
                    (receiver.tell)(Event::Text { peer: &peer, text });
                    Ok(())
                }
                Err(error) => Ok(refuse(&mut line, &error)?),
            };
        }

        let entries = offer.entries();
        let ready = check(&entries).and_then(|Checked { paths, size }| {
            self.ask(receiver, &peer, Question::Accept { peer: &peer, entries: &entries, size }, caller, room)?;
            let staging = Staging::open((receiver.destination)(), &peer, &entries, paths)?;
            staging.prepare(&entries, size)?;
            Ok((staging, size))
        });
        let (staging, size) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                refuse(&mut line, &error)?;
                if !matches!(error, Error::Declined | Error::Busy) {
                    (receiver.tell)(Event::Failed { peer: Some(&peer), error: &error });
                }
                return Ok(());
            }
        };

        let (news, heard) = mpsc::channel();
        let (id, stop) = (secret()?, Stop::default());
        let (session, tokens) = Session::new(&offer, &entries, &staging, caller.id, news)?;
        let awaited = session.awaited.len();
        lock(&self.sessions).insert(id.clone(), session);
        let accepted = json(&Accepted { session_id: id.clone(), files: tokens })?;
        // The files come on connections of their own, so this thread is free for the transfer as a whole.
        let answered = write_answer(line.get_mut(), 200, &accepted, true);
        drop(line);
        (receiver.tell)(Event::Started { peer: &peer, entries: &entries, size, stop: &stop });
        let transfer = Transfer { receiver, peer: &peer, size, stop: &stop, heard };
        let done = answered.map_err(Error::from).and_then(|()| transfer.follow(awaited, staging));
        if let Some(session) = lock(&self.sessions).remove(&id) {
            session.busy.values().for_each(Stop::stop);
        }
        match &done {
            Ok(items) => (receiver.tell)(Event::Received { peer: &peer, items }),
            Err(error) => (receiver.tell)(Event::Failed { peer: Some(&peer), error }),
        }
        Ok(())
    }

    fn ask(
        &self,
        receiver: &Receiver,
        peer: &Peer,
        question: Question,
        caller: &Caller,
        room: &Room,
    ) -> Result<(), Error> {
        lock(&self.asking).insert(caller.id, caller.stop.clone());
        let answer = receiver.is_yes(peer, question, &caller.tcp, room);
        lock(&self.asking).remove(&caller.id);
        if answer? { Ok(()) } else { Err(Error::Declined) }
    }

    /// One file of a transfer that was said yes to.
    fn take_in(
        &self,
        head: &Head,
        line: &mut Connection,
        chunk: &mut Vec<u8>,
        query: &str,
        caller: &Caller,
    ) -> Result<Vec<u8>, Error> {
        let session = asked(query, "sessionId").ok_or(Error::Declined)?;
        let token = asked(query, "token").ok_or(Error::Declined)?;
        let (awaited, news) = {
            let mut sessions = lock(&self.sessions);
            let session = sessions.get_mut(session).filter(|session| session.from == caller.id);
            let session = session.ok_or(Error::Declined)?;
            let awaited = session.awaited.remove(token).ok_or(Error::Declined)?;
            session.busy.insert(token.to_owned(), caller.stop.clone());
            (awaited, session.news.clone())
        };
        // Nobody hears it when the transfer has just ended. That also ends this connection.
        let tell = |what| drop(news.send(what));
        tell(News::Begun);
        let mut moved = 0;
        let landed = awaited.receive(head, line, chunk, |count| {
            moved += count;
            tell(News::Moved(count));
        });
        if let Some(session) = lock(&self.sessions).get_mut(session) {
            session.busy.remove(token);
            if landed.is_err() {
                session.awaited.insert(token.to_owned(), awaited);
            }
        }
        if let Err(error) = landed {
            tell(News::Broke(moved));
            return Err(error);
        }
        let (safe, is_safe) = mpsc::channel();
        tell(News::Landed(safe));
        is_safe.recv().map(|()| Vec::new()).map_err(|_| Error::Stopped)
    }

    fn cancel(&self, query: &str, caller: &Caller) {
        let sessions = lock(&self.sessions);
        let session = asked(query, "sessionId").and_then(|id| sessions.get(id));
        match session.filter(|session| session.from == caller.id) {
            Some(session) => drop(session.news.send(News::Cancelled)),
            // Before the answer it has no name for the transfer. This takes the question down.
            None => drop(lock(&self.asking).remove(&caller.id).inspect(Stop::stop)),
        }
    }
}

impl Session {
    /// `staging` has a place for each of `entries`, which are those of `offer`: its files are the last of them, in the
    /// same order. Also answers what allows sending each file, by the name its sender has for it.
    fn new(
        offer: &Offer,
        entries: &[Entry],
        staging: &Staging,
        from: DeviceId,
        news: mpsc::Sender<News>,
    ) -> Result<(Self, BTreeMap<String, String>), Error> {
        let folders = entries.len() - offer.files.len();
        let (mut awaited, mut tokens) = (HashMap::new(), BTreeMap::new());
        for (index, (id, Described { size, sha256, .. })) in offer.files.iter().enumerate() {
            let (token, index) = (secret()?, folders + index);
            let (path, kind) = (staging.path(index), entries[index].kind.clone());
            tokens.insert(id.clone(), token.clone());
            awaited.insert(token, Awaited { path, kind, size: *size, sha256: sha256.clone() });
        }
        Ok((Self { from, awaited, busy: HashMap::new(), news }, tokens))
    }
}

impl Awaited {
    /// Takes in one file, all of it or nothing.
    fn receive(
        &self,
        head: &Head,
        line: &mut Connection,
        chunk: &mut Vec<u8>,
        mut moved: impl FnMut(u64),
    ) -> Result<(), Error> {
        chunk.resize(CHUNK, 0);
        let mut file = File::create(&self.path)?;
        let mut hash = self.sha256.as_ref().map(|_| Context::new(&SHA256));
        let mut body = head.body(line)?;
        let received = pump(&mut body, &mut file, self.size, chunk, |part| {
            if let Some(hash) = &mut hash {
                hash.update(part);
            }
            moved(part.len() as u64);
        });
        let is_all = received.and_then(|()| Ok(body.read(&mut [0])? == 0));
        let found =
            hash.map(|hash| hash.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        let is_same =
            found.as_ref().zip(self.sha256.as_ref()).is_none_or(|(found, said)| found.eq_ignore_ascii_case(said));
        let kept = match is_all {
            Ok(true) if is_same => self.kind.dress(&file).map_err(Error::from),
            Ok(_) => Err(Error::ArrivedDamaged(Vec::new())),
            Err(error) => Err(error.into()),
        };
        if kept.is_err() {
            let _ = fs::remove_file(&self.path);
        }
        kept
    }
}

/// A transfer as the person here sees it.
struct Transfer<'a> {
    receiver: &'a Receiver,
    peer: &'a Peer,
    size: u64,
    stop: &'a Stop,
    heard: mpsc::Receiver<News>,
}

impl Transfer<'_> {
    /// Until every one of `awaited` files is here and all are where the person looks for them, or it is over.
    fn follow(&self, mut awaited: usize, staging: Staging) -> Result<Vec<PathBuf>, Error> {
        let (mut coming, mut done, mut last) = (0, 0, Instant::now());
        let ended = loop {
            if self.stop.is_stopped() {
                break Error::Stopped;
            }
            let news = match self.heard.recv_timeout(STOP_CHECKED_EVERY) {
                Ok(news) => news,
                Err(RecvTimeoutError::Timeout) if coming > 0 || last.elapsed() < BETWEEN_FILES => continue,
                Err(_) => break Error::HungUp,
            };
            last = Instant::now();
            match news {
                News::Begun => coming += 1,
                News::Moved(count) => done += count,
                News::Broke(count) => {
                    coming -= 1;
                    done -= count;
                }
                News::Landed(safe) => {
                    coming -= 1;
                    awaited -= 1;
                    if awaited == 0 {
                        let items = staging.deliver()?;
                        // Gone already is no matter: it has sent all of it.
                        let _ = safe.send(());
                        return Ok(items);
                    }
                    let _ = safe.send(());
                }
                News::Cancelled => break Error::HungUp,
            }
            (self.receiver.tell)(Event::Progress { peer: self.peer, done, size: self.size });
        };
        // It can't carry on from the middle, so there is nothing to keep.
        staging.discard();
        Err(ended)
    }
}

fn refuse(line: &mut Connection, error: &Error) -> io::Result<()> {
    let why = serde_json::json!({ "message": error.to_string() }).to_string();
    write_answer(line.get_mut(), status_of(error), why.as_bytes(), true)
}

fn json(what: &impl Serialize) -> Result<Vec<u8>, Error> {
    Ok(serde_json::to_vec(what)?)
}

/// What nobody can guess.
fn secret() -> Result<String, Error> {
    let mut secret = [0; 16];
    getrandom::fill(&mut secret).map_err(|error| Error::Io(error.into()))?;
    Ok(secret.iter().map(|byte| format!("{byte:02x}")).collect())
}
