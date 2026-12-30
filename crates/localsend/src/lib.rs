//! Talks to devices that run LocalSend and not Para Send. LocalSend has no code to compare, so pairing with one goes one
//! way: this device takes from it without asking, and the person there can do the same with a favourite. The certificate that is this device in Para Send is its fingerprint here, so whoever
//! speaks both sees one device.

mod http;
mod messages;
mod send;
mod serve;

use std::{
    collections::{BTreeMap, HashMap},
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use para_send_core::{DeviceId, Error, Found, Identity, Limits, Peer, Receiver, Stop, Target, Trust, this_computer};
use socket2::{Domain, Protocol, Socket, Type};

use crate::{messages::Info, send::Line, serve::Session};

/// LocalSend's own, tried first: some networks carry no multicast, and there it knocks on this one everywhere.
const PORT: u16 = 53317;
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);

/// When to say this device is here, from the start on: one word gets lost easily. After those, [`REPEATED`].
const ANNOUNCED: [Duration; 3] = [Duration::from_millis(100), Duration::from_millis(500), Duration::from_secs(2)];
/// LocalSend says nothing when it leaves. So everyone is asked again this often, and one that has been silent for
/// [`GONE`] is.
const REPEATED: Duration = Duration::from_secs(60);
const GONE: Duration = Duration::from_secs(150);
/// Announcements come in bursts, and one answer is enough.
const ANSWERED: Duration = Duration::from_secs(4);
/// A device has a few addresses. More is someone filling our list.
const MOST_ADDRESSES: usize = 8;
const MOST_DEVICES: usize = 200;

type Changed = dyn Fn(Vec<Found>) + Send + Sync;

/// This device among the LocalSend devices, for as long as the program runs.
pub struct LocalSend {
    me: Arc<Identity>,
    /// `None` for one that only sends: it turns everything down.
    receiver: Option<Arc<Receiver>>,
    /// Counts who is connected when there is no receiver to.
    limits: Limits,
    port: u16,
    /// Announcements come in on one and go out on the other: what is bound to the group can't send.
    hears: UdpSocket,
    says: UdpSocket,
    /// Whether an address is this computer's own. A LocalSend on it is not another device: neither sees the other.
    is_here: fn(IpAddr) -> bool,
    seen: Mutex<BTreeMap<DeviceId, (Found, Instant)>>,
    /// Called with everyone who is there, each time that changes.
    changed: Box<Changed>,
    /// Transfers to here, by the name each was given.
    sessions: Mutex<HashMap<String, Session>>,
    /// Those whose question is on screen. They can take it back.
    asking: Mutex<HashMap<DeviceId, Stop>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LocalSend {
    pub fn start(
        me: Arc<Identity>,
        receiver: Option<Arc<Receiver>>,
        changed: impl Fn(Vec<Found>) + Send + Sync + 'static,
    ) -> Result<Arc<Self>, Error> {
        let this = Self::open(me, receiver, this_computer::is_here, changed)?;
        let listening = this.clone();
        thread::Builder::new().spawn(move || listening.listen())?;
        Ok(this)
    }

    /// Answers those who know the address, without looking for anyone.
    fn open(
        me: Arc<Identity>,
        receiver: Option<Arc<Receiver>>,
        is_here: fn(IpAddr) -> bool,
        changed: impl Fn(Vec<Found>) + Send + Sync + 'static,
    ) -> Result<Arc<Self>, Error> {
        let listener = this_computer::listen(PORT)?;
        let this = Arc::new(Self {
            me,
            receiver,
            limits: Limits::default(),
            port: listener.local_addr()?.port(),
            hears: hearing()?,
            says: UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?,
            is_here,
            seen: Mutex::default(),
            changed: Box::new(changed),
            sessions: Mutex::default(),
            asking: Mutex::default(),
        });
        let serving = this.clone();
        thread::Builder::new().spawn(move || serving.serve(&listener))?;
        Ok(this)
    }

    pub fn near(&self) -> Vec<Found> {
        lock(&self.seen).values().map(|(found, _)| found.clone()).collect()
    }

    /// Forgets who is there, and asks again.
    pub fn look_again(&self) {
        lock(&self.seen).clear();
        (self.changed)(Vec::new());
        self.announce();
    }

    /// Takes from the device at `target` without asking from now on, whatever it calls itself, once it has proven that it
    /// is there. It isn't told.
    pub fn pair(&self, trust: &Trust, target: &Target, stop: &Stop) -> Result<Peer, Error> {
        let id = target.expected.ok_or(Error::NoCertificate)?;
        let info = stop.explain(|| Line::new(self, target, stop).ask("register", &self.info()))?;
        let info: Info = serde_json::from_slice(&info)?;
        let peer = info.peer(id);
        trust.add(&peer)?;
        Ok(peer)
    }

    fn info(&self) -> Info {
        Info::of(&self.me, self.port, self.receiver.is_none())
    }

    /// Says this device is here. Everyone who hears it answers with who they are, by [`Info`] to our server.
    fn announce(&self) {
        let Ok(json) = serde_json::to_vec(&self.info().announced()) else { return };
        let says = socket2::SockRef::from(&self.says);
        // For other computers only.
        let _ = says.set_multicast_loop_v4(false);
        // Each time anew: networks come and go. One that can't be used now may be the next time.
        for address in this_computer::addresses() {
            let _ = self.hears.join_multicast_v4(&GROUP, &address);
            let _ = says.set_multicast_if_v4(&address).and_then(|()| self.says.send_to(&json, (GROUP, PORT)));
        }
    }

    /// Hears others announce themselves, and announces this one when it is time to.
    fn listen(&self) {
        let mut waits = ANNOUNCED.into_iter();
        let mut next = Instant::now() + waits.next().unwrap_or(REPEATED);
        let mut heard = [0; 4096];
        loop {
            let wait = next.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.announce();
                self.forget_the_gone();
                next = Instant::now() + waits.next().unwrap_or(REPEATED);
                continue;
            }
            match self.hears.set_read_timeout(Some(wait)).and_then(|()| self.hears.recv_from(&mut heard)) {
                Ok((length, from)) => self.hear(&heard[..length], from.ip()),
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                // The next try may fail at once too, and would spin.
                Err(_) => thread::sleep(Duration::from_secs(1)),
            }
        }
    }

    /// What is heard is a claim. The device is there once it has proven at that address who it is.
    fn hear(&self, message: &[u8], from: IpAddr) {
        let Ok(info) = serde_json::from_slice::<Info>(message) else { return };
        let Some(id) = info.claims().filter(|_| !(self.is_here)(from)) else { return };
        let at = SocketAddr::new(from, info.port);
        let is_known = lock(&self.seen)
            .get(&id)
            .is_some_and(|(found, last)| last.elapsed() < ANSWERED && found.addresses.contains(&at));
        if is_known {
            return;
        }
        let target = Target { addresses: vec![at], expected: Some(id) };
        // One that can't be reached can't be sent to either. It may announce itself again.
        let answer = Line::new(self, &target, &Stop::default()).ask("register", &self.info());
        if let Ok(Some(answer)) = answer.map(|json| serde_json::from_slice::<Info>(&json).ok()) {
            self.note(id, &answer, at);
        }
    }

    /// `id` is proven, and it is at `at`.
    fn note(&self, id: DeviceId, info: &Info, at: SocketAddr) {
        if info.is_only_looking {
            return;
        }
        let mut seen = lock(&self.seen);
        if seen.len() >= MOST_DEVICES && !seen.contains_key(&id) {
            return;
        }
        let before = seen.get(&id).map(|(found, _)| found.clone());
        // Heard over several networks it has an address on each; on another port it has started anew.
        let mut addresses = before.as_ref().map(|found| found.addresses.clone()).unwrap_or_default();
        addresses.retain(|known| known.port() == at.port());
        if !addresses.contains(&at) && addresses.len() < MOST_ADDRESSES {
            addresses.push(at);
            addresses.sort();
        }
        let Peer { id, name, os, form } = info.peer(id);
        let found = Found { id, name, os, form, addresses };
        let is_news = before.as_ref() != Some(&found);
        seen.insert(id, (found, Instant::now()));
        drop(seen);
        if is_news {
            (self.changed)(self.near());
        }
    }

    fn forget_the_gone(&self) {
        let mut seen = lock(&self.seen);
        let before = seen.len();
        seen.retain(|_, (_, last)| last.elapsed() < GONE);
        let is_news = seen.len() != before;
        drop(seen);
        if is_news {
            (self.changed)(self.near());
        }
    }
}

/// Shares the port with a LocalSend on this computer, and with other copies of this. On a Mac an older one keeps the port
/// for every address to itself, but not the group's own address; Windows can't be bound to that one.
fn hearing() -> io::Result<UdpSocket> {
    let at = if cfg!(windows) { Ipv4Addr::UNSPECIFIED } else { GROUP };
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(at, PORT).into())?;
    Ok(socket.into())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
        time::UNIX_EPOCH,
    };

    use para_send_core::{Accepts, Event, Question, Source, collect};
    use tempfile::TempDir;

    use super::*;
    use crate::messages::{Accepted, Offer};

    /// A device on this computer, and what its person hears.
    struct Device {
        home: TempDir,
        here: Arc<LocalSend>,
        heard: Arc<Mutex<Vec<String>>>,
    }

    /// What its person does when asked.
    type Answer = fn(&para_send_core::Line) -> bool;

    fn device(name: &str, answer: Answer, stops: bool) -> Device {
        let home = tempfile::tempdir().unwrap();
        let me = Arc::new(Identity::load(home.path(), name.to_owned()).unwrap());
        let inbox = home.path().join("inbox");
        fs::create_dir(&inbox).unwrap();
        let heard = Arc::<Mutex<Vec<String>>>::default();
        let telling = heard.clone();
        let receiver = Receiver {
            me: me.clone(),
            trust: Trust::new(home.path()),
            destination: Box::new(move || inbox.clone()),
            ask: Box::new(move |_: Question, line| answer(line)),
            tell: Box::new(move |event| {
                let said = match event {
                    Event::Started { stop, .. } if stops => return stop.stop(),
                    Event::Progress { .. } | Event::Started { .. } | Event::Paired(_) => return,
                    Event::Text { peer, text } => format!("{}: {text}", peer.name),
                    Event::Received { items, .. } => {
                        let names = items.iter().map(|item| item.file_name().unwrap().to_string_lossy());
                        format!("received {}", names.collect::<Vec<_>>().join(", "))
                    }
                    Event::Failed { error, .. } => format!("failed: {error}"),
                };
                lock(&telling).push(said);
            }),
            accepts: Box::new(Accepts::default),
            limits: Limits::default(),
        };
        Device { here: LocalSend::open(me, Some(Arc::new(receiver)), |_| false, |_| {}).unwrap(), home, heard }
    }

    impl Device {
        fn target(&self) -> Target {
            Target { addresses: vec![([127, 0, 0, 1], self.here.port).into()], expected: Some(self.here.me.id) }
        }

        fn inbox(&self) -> std::path::PathBuf {
            self.home.path().join("inbox")
        }

        fn waits_to_hear(&self, expected: &str) {
            let begun = Instant::now();
            while !lock(&self.heard).iter().any(|said| said.starts_with(expected)) {
                assert!(begun.elapsed() < Duration::from_secs(5), "never {expected:?}, but {:?}", lock(&self.heard));
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// Nothing of a transfer is left, not even out of sight.
        fn has_nothing(&self) -> bool {
            fs::read_dir(self.inbox()).unwrap().next().is_none()
        }
    }

    fn things(at: &Path) -> Vec<Source> {
        fs::create_dir_all(at.join("trip/deep")).unwrap();
        fs::create_dir_all(at.join("trip/empty")).unwrap();
        fs::write(at.join("trip/deep/Zoë 電腦.txt"), "hello").unwrap();
        fs::write(at.join("trip/nothing"), "").unwrap();
        fs::write(at.join("big.bin"), vec![7; 3_000_000]).unwrap();
        let file = fs::File::options().write(true).open(at.join("big.bin")).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)).unwrap();
        collect(&[at.join("trip"), at.join("big.bin")]).unwrap().sources
    }

    #[test]
    fn files_arrive_whole_and_never_replace_any() {
        let (a, b) = (device("A", |_| true, false), device("B", |_| true, false));
        let sources = things(&a.home.path().join("out"));
        let mut done = 0;
        for _ in 0..2 {
            let left_out = a.here.send(&b.target(), &sources, &Stop::default(), |now| done = now).unwrap();
            assert_eq!((left_out, done), (1, 3_000_005), "all but the empty folder");
        }
        b.waits_to_hear("received trip (2), big (2).bin");
        for place in ["trip", "trip (2)"] {
            assert_eq!(fs::read_to_string(b.inbox().join(place).join("deep/Zoë 電腦.txt")).unwrap(), "hello");
            assert_eq!(fs::read(b.inbox().join(place).join("nothing")).unwrap(), b"");
        }
        let modified = |path: std::path::PathBuf| fs::metadata(path).unwrap().modified().unwrap();
        assert_eq!(fs::read(b.inbox().join("big (2).bin")).unwrap(), vec![7; 3_000_000]);
        assert_eq!(modified(b.inbox().join("big.bin")), modified(a.home.path().join("out/big.bin")));
        assert_eq!(fs::read_dir(b.inbox()).unwrap().count(), 4, "nothing but what was sent");
    }

    #[test]
    fn text_arrives_as_text() {
        let (a, b) = (device("A", |_| true, false), device("B", |_| true, false));
        a.here.send_text(&b.target(), "https://example.com/?q=zoë\n", &Stop::default()).unwrap();
        b.waits_to_hear("A: https://example.com/?q=zoë\n");
        assert!(b.has_nothing());
    }

    #[test]
    fn a_no_is_a_no() {
        let (a, b) = (device("A", |_| true, false), device("B", |_| false, false));
        let sources = things(&a.home.path().join("out"));
        let send = |target: &Target| a.here.send(target, &sources, &Stop::default(), |_| {});
        assert!(matches!(send(&b.target()), Err(Error::Declined)));
        assert!(matches!(a.here.send_text(&b.target(), "hi", &Stop::default()), Err(Error::Declined)));
        assert!(matches!(send(&b.target()), Err(Error::Busy)), "it has said no often enough");
        let home = tempfile::tempdir().unwrap();
        let me = Arc::new(Identity::load(home.path(), "C".to_owned()).unwrap());
        let only_sends = LocalSend::open(me, None, |_| false, |_| {}).unwrap();
        let c = Target { addresses: vec![([127, 0, 0, 1], only_sends.port).into()], expected: None };
        assert!(matches!(send(&c), Err(Error::Declined)));
        let meets_b = |here: &LocalSend| {
            Line::new(here, &b.target(), &Stop::default()).ask("register", &here.info()).unwrap();
            b.here.near().len()
        };
        assert_eq!(meets_b(&only_sends), 0, "there is no one there to send to");
        assert_eq!(meets_b(&a.here), 1);
        let wrong = Target { expected: Some(a.here.me.id), ..b.target() };
        assert!(matches!(send(&wrong), Err(Error::WrongDevice { .. })));
        assert!(matches!(send(&a.target()), Err(Error::Myself)));
        assert!(b.has_nothing());
    }

    #[test]
    fn a_paired_device_is_not_asked_about() {
        let (a, b) = (device("A", |_| true, false), device("B", |_| false, false));
        let trust = Trust::new(b.home.path());
        let send = || a.here.send_text(&b.target(), "hi", &Stop::default());
        assert!(matches!(send(), Err(Error::Declined)));
        b.here.pair(&trust, &a.target(), &Stop::default()).unwrap();
        assert_eq!(trust.all().unwrap()[&a.here.me.id], "A");
        send().unwrap();
        trust.forget(&a.here.me.id).unwrap();
        assert!(matches!(send(), Err(Error::Declined)));
    }

    #[test]
    fn the_receiver_can_stop_it() {
        let (a, b) = (device("A", |_| true, false), device("B", |_| true, true));
        let sources = things(&a.home.path().join("out"));
        a.here.send(&b.target(), &sources, &Stop::default(), |_| {}).unwrap_err();
        b.waits_to_hear("failed: stopped");
        assert!(b.has_nothing());
    }

    #[test]
    fn a_question_nobody_waits_for_is_taken_down() {
        static ASKED: AtomicBool = AtomicBool::new(false);
        let waits: Answer = |line| {
            ASKED.store(true, Ordering::Relaxed);
            while line.is_open() {
                thread::sleep(Duration::from_millis(5));
            }
            false
        };
        let (a, b) = (device("A", |_| true, false), device("B", waits, false));
        let (stop, target) = (Stop::default(), b.target());
        thread::scope(|threads| {
            let sending = threads.spawn(|| a.here.send_text(&target, "hi", &stop));
            while !ASKED.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
            stop.stop();
            assert!(matches!(sending.join().unwrap(), Err(Error::Stopped)));
        });
        assert!(lock(&b.heard).is_empty());
    }

    /// What a careless or hostile sender does, which ours never would.
    #[test]
    fn only_what_was_agreed_is_taken_in() {
        let (a, b, c) = (device("A", |_| true, false), device("B", |_| true, false), device("C", |_| true, false));
        let (target, stop) = (b.target(), Stop::default());
        let offer = |name: &str, sha256: &str| -> Offer {
            let file = serde_json::json!({ "id": "f", "fileName": name, "size": 5, "fileType": "", "sha256": sha256 });
            serde_json::from_value(serde_json::json!({ "info": a.here.info(), "files": { "f": file } })).unwrap()
        };
        for name in ["../up", "/etc/x", "a//b", ""] {
            let answer = Line::new(&a.here, &target, &stop).ask("prepare-upload", &offer(name, ""));
            assert!(matches!(answer, Err(Error::Refused(_))), "{name:?}");
        }
        let sum = "5994471ABB01112AFCC18159F6CC74B4F511B99806DA59B3CAF5A9C173CACFC5";
        let answer = Line::new(&a.here, &target, &stop).ask("prepare-upload", &offer("a.txt", sum)).unwrap();
        let Accepted { session_id, files } = serde_json::from_slice(&answer).unwrap();
        let upload = |from: &Device, token: &str, what: &str| {
            let path = format!("upload?sessionId={session_id}&fileId=f&token={token}");
            // The question is sent as JSON, so what arrives is the text between its quotes, and those.
            Line::new(&from.here, &target, &stop)
                .ask(&path, &serde_json::value::RawValue::from_string(what.to_owned()).unwrap())
        };
        for (name, from, token, what, is_fine) in [
            ("a guess", &a, "0", "12345", false),
            ("someone else", &c, &*files["f"], "12345", false),
            ("too short", &a, &*files["f"], "123", false),
            ("too long", &a, &*files["f"], "1234567", false),
            ("damaged", &a, &*files["f"], "54321", false),
        ] {
            assert_eq!(upload(from, token, what).is_ok(), is_fine, "{name}");
            assert!(!b.inbox().join("a.txt").exists(), "{name}");
        }
        upload(&a, &files["f"], "12345").unwrap();
        assert_eq!(fs::read(b.inbox().join("a.txt")).unwrap(), b"12345", "the same file once more, and whole");
        fs::remove_file(b.inbox().join("a.txt")).unwrap();

        let answer = Line::new(&a.here, &target, &stop).ask("prepare-upload", &offer("b.txt", "")).unwrap();
        let Accepted { session_id, .. } = serde_json::from_slice(&answer).unwrap();
        Line::new(&a.here, &target, &stop).ask(&format!("cancel?sessionId={session_id}"), &()).unwrap();
        b.waits_to_hear("failed: the other device stopped");
        assert!(b.has_nothing());
    }
}
