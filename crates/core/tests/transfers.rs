//! Two devices on this computer, over real sockets.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use para_send_core::{
    Error, Event, Identity, Question, Receiver, Source, Stop, Target, Trust, collect, pair, send, send_text,
};
use tempfile::TempDir;

struct Device {
    home: TempDir,
    me: Arc<Identity>,
}

impl Device {
    fn new(name: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let me = Arc::new(Identity::load(home.path(), name.to_owned()).unwrap());
        Self { home, me }
    }

    fn trust(&self) -> Trust {
        Trust::new(self.home.path())
    }

    fn inbox(&self) -> PathBuf {
        self.home.path().join("inbox")
    }

    /// Receives, answering every question with `yes`. What it was asked and told arrives as text.
    fn receive(&self, yes: bool) -> (Target, mpsc::Receiver<String>) {
        let (said, heard) = mpsc::channel();
        let told = said.clone();
        let receiver = Arc::new(Receiver {
            me: self.me.clone(),
            trust: self.trust(),
            destination: Box::new({
                let inbox = self.inbox();
                move || inbox.clone()
            }),
            ask: Box::new(move |question| {
                let _ = said.send(match question {
                    Question::SameCode { code, .. } => format!("code {code}"),
                    Question::AcceptText { peer, .. } => format!("accept text from {}", peer.name),
                    Question::Accept { peer, size, .. } => format!("accept {size} from {}", peer.name),
                });
                yes
            }),
            tell: Box::new(move |event| {
                let _ = told.send(match event {
                    Event::Progress { .. } | Event::Started { .. } => return,
                    Event::Text { text, .. } => format!("text {text}"),
                    Event::Paired(peer) => format!("paired {}", peer.name),
                    Event::Received { items, .. } => format!("received {}", items.len()),
                    Event::Failed { error, .. } => format!("failed {error:?}"),
                });
            }),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || receiver.serve(&listener));
        (Target { addresses: vec![address], expected: Some(self.me.id) }, heard)
    }
}

/// A folder with a nested file, an empty file, an empty folder and a file of `size` bytes.
fn things(dir: &Path, size: usize) -> Vec<Source> {
    let trip = dir.join("trip");
    fs::create_dir_all(trip.join("day 1/raw")).unwrap();
    fs::write(trip.join("day 1/note.txt"), "hello").unwrap();
    fs::write(trip.join("empty"), "").unwrap();
    let big: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
    fs::write(dir.join("big.bin"), big).unwrap();
    collect(&[trip, dir.join("big.bin")]).unwrap().sources
}

/// Everything under `dir`: path, contents, and time of change.
fn contents(dir: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let sources = collect(&[dir.to_owned()]).unwrap().sources;
    let root = dir.file_name().unwrap().to_str().unwrap().len();
    sources
        .iter()
        .map(|s| (s.entry.path[root..].to_owned(), s.from.is_file().then(|| fs::read(&s.from).unwrap())))
        .collect()
}

/// Passes one connection on to `to`, and cuts it after `limit` bytes from the caller.
fn cut_after(limit: u64, to: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (caller, _) = listener.accept().unwrap();
        let receiver = TcpStream::connect(to).unwrap();
        let (mut back_from, mut back_to) = (receiver.try_clone().unwrap(), caller.try_clone().unwrap());
        thread::spawn(move || std::io::copy(&mut back_from, &mut back_to));
        let _ = std::io::copy(&mut (&caller).take(limit), &mut &receiver);
        let _ = (&receiver).flush();
        let _ = receiver.shutdown(std::net::Shutdown::Both);
        let _ = caller.shutdown(std::net::Shutdown::Both);
    });
    address
}

/// The files of a transfer that hasn't finished.
fn partial(inbox: &Path) -> PathBuf {
    let transfer = fs::read_dir(inbox.join(".para-send")).unwrap().next().unwrap().unwrap();
    transfer.path().join("files")
}

#[test]
fn a_stranger_is_asked_about_and_nothing_is_overwritten() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let sources = things(from.path(), 700_000);

    let (target, heard) = b.receive(false);
    assert!(matches!(send(&a.me, &target, &sources, &Stop::default(), |_| {}), Err(Error::Declined)));
    assert_eq!(heard.recv().unwrap(), "accept 700005 from a");
    assert!(!b.inbox().exists(), "a declined transfer leaves nothing");

    let (target, heard) = b.receive(true);
    let mut last = 0;
    for _ in 0..2 {
        send(&a.me, &target, &sources, &Stop::default(), |done| last = done).unwrap();
        assert_eq!(heard.recv().unwrap(), "accept 700005 from a");
        assert_eq!(heard.recv().unwrap(), "received 2");
    }
    assert_eq!(last, 700_005);
    for copy in ["trip", "trip (2)"] {
        assert_eq!(contents(&b.inbox().join(copy)), contents(&from.path().join("trip")), "{copy}");
    }
    for copy in ["big.bin", "big (2).bin"] {
        let (sent, got) = (from.path().join("big.bin"), b.inbox().join(copy));
        assert_eq!(fs::read(&got).unwrap(), fs::read(&sent).unwrap(), "{copy}");
        let changed = |path: &Path| {
            let time = fs::metadata(path).unwrap().modified().unwrap();
            time.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
        };
        assert_eq!(changed(&got), changed(&sent), "{copy} keeps its date");
    }
    assert!(!b.inbox().join(".para-send").exists(), "nothing is left behind");
}

#[test]
fn a_cut_transfer_resumes_and_damage_is_caught() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let sources = things(from.path(), 5_000_000);
    let (target, heard) = b.receive(true);
    let cut = || Target { addresses: vec![cut_after(2_000_000, target.addresses[0])], ..target.clone() };
    let wait_for_failure = || while !heard.recv().unwrap().starts_with("failed") {};

    assert!(send(&a.me, &cut(), &sources, &Stop::default(), |_| {}).is_err());
    wait_for_failure();
    assert!(!b.inbox().join("big.bin").exists(), "a partial file is not shown as received");
    let mut first = None;
    send(&a.me, &target, &sources, &Stop::default(), |done| first = first.or(Some(done))).unwrap();
    assert!(first.unwrap() > 1_000_000, "resumed at {first:?}");
    assert_eq!(fs::read(b.inbox().join("big.bin")).unwrap(), fs::read(from.path().join("big.bin")).unwrap());

    assert!(send(&a.me, &cut(), &sources, &Stop::default(), |_| {}).is_err());
    wait_for_failure();
    let broken = partial(&b.inbox()).join("big.bin");
    let mut bytes = fs::read(&broken).unwrap();
    bytes[10] ^= 1;
    fs::write(&broken, bytes).unwrap();
    match send(&a.me, &target, &sources, &Stop::default(), |_| {}) {
        Err(Error::ArrivedDamaged(names)) => assert_eq!(names, ["big.bin"]),
        other => panic!("{other:?}"),
    }
    assert!(!b.inbox().join("big (2).bin").exists(), "a damaged file is not shown as received");
    send(&a.me, &target, &sources, &Stop::default(), |_| {}).unwrap();
    assert_eq!(fs::read(b.inbox().join("big (2).bin")).unwrap(), fs::read(from.path().join("big.bin")).unwrap());
}

#[test]
fn pairing_needs_both_people_and_then_sending_needs_neither() {
    for (caller_says, answerer_says) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("{caller_says} {answerer_says}");
        let (a, b) = (Device::new("a"), Device::new("b"));
        let (target, heard) = b.receive(answerer_says);
        let shown = Mutex::new(String::new());
        let paired = pair(&a.me, &a.trust(), &target, &Stop::default(), |_, code| {
            *shown.lock().unwrap() = format!("code {code}");
            caller_says
        });
        assert_eq!(heard.recv().unwrap(), *shown.lock().unwrap(), "{case}: both see one code");

        let both = caller_says && answerer_says;
        assert_eq!(paired.unwrap().is_some(), both, "{case}");
        if both {
            assert_eq!(heard.recv().unwrap(), "paired a", "{case}");
        }
        assert_eq!(a.trust().all().unwrap().contains_key(&b.me.id), both, "{case}: caller's list");
        assert_eq!(b.trust().all().unwrap().contains_key(&a.me.id), both, "{case}: answerer's list");

        let from = tempfile::tempdir().unwrap();
        send(&a.me, &target, &things(from.path(), 10), &Stop::default(), |_| {}).ok();
        let first = heard.recv().unwrap();
        assert_eq!(first, if both { "received 2" } else { "accept 15 from a" }, "{case}");
    }
}

#[test]
fn another_device_at_the_address_gets_nothing() {
    let (a, b, impostor) = (Device::new("a"), Device::new("b"), Device::new("b"));
    let (at_impostor, heard) = impostor.receive(true);
    let target = Target { expected: Some(b.me.id), addresses: at_impostor.addresses.clone() };
    let from = tempfile::tempdir().unwrap();
    let sent = send(&a.me, &target, &things(from.path(), 10), &Stop::default(), |_| {});
    assert!(matches!(sent, Err(Error::WrongDevice { .. })), "{sent:?}");
    assert!(heard.recv().unwrap().starts_with("failed"));

    // Claiming b's name and id must not keep others from reaching b either.
    let (at_b, heard) = b.receive(true);
    let both = Target { addresses: [at_impostor.addresses, at_b.addresses].concat(), expected: Some(b.me.id) };
    send_text(&a.me, &both, "hi", &Stop::default()).unwrap();
    assert_eq!(heard.iter().take(2).collect::<Vec<_>>(), ["accept text from a", "text hi"]);
}

#[test]
fn an_identity_is_kept_and_private() {
    let device = Device::new("a");
    let again = Identity::load(device.home.path(), "renamed".to_owned()).unwrap();
    assert_eq!(again.id, device.me.id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(device.home.path().join("identity.pem")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn text_is_asked_about_like_files() {
    let a = Device::new("a");
    for (yes, expected) in [(false, "Err(Declined)"), (true, "Ok(())")] {
        let b = Device::new("b");
        let (target, heard) = b.receive(yes);
        let sent = send_text(&a.me, &target, "https://example.com", &Stop::default());
        assert_eq!(format!("{sent:?}"), expected);
        assert_eq!(heard.recv().unwrap(), "accept text from a");
        assert!(!yes || heard.recv().unwrap() == "text https://example.com");
    }
}

#[test]
fn the_sender_can_stop_and_hears_why_it_was_refused() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let mut sources = things(from.path(), 5_000_000);
    let (target, heard) = b.receive(true);

    let stop = Stop::default();
    let sent = send(&a.me, &target, &sources, &stop, |done| {
        if done > 1_000_000 {
            stop.stop();
        }
    });
    assert!(matches!(sent, Err(Error::Stopped)), "stopped midway: {sent:?}");
    assert_eq!(heard.recv().unwrap(), "accept 5000005 from a");
    assert_eq!(heard.recv().unwrap(), "failed HungUp");
    let sent = send(&a.me, &target, &sources, &stop, |_| {});
    assert!(matches!(sent, Err(Error::Stopped)), "stopped before it began: {sent:?}");

    sources[0].entry.path = "../outside".to_owned();
    let sent = send(&a.me, &target, &sources, &Stop::default(), |_| {});
    assert!(matches!(&sent, Err(Error::Refused(why)) if why.contains("outside")), "{sent:?}");
}
