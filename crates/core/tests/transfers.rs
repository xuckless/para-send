//! Two devices on this computer, over real sockets.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use para_send_core::{
    Accepts, Error, Event, Identity, Limits, Line, Question, Receiver, Source, Stop, Target, Trust, collect, pair,
    send, send_text,
};
use tempfile::TempDir;

struct Device {
    home: TempDir,
    me: Arc<Identity>,
    accepts: Accepts,
}

impl Device {
    fn new(name: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let me = Arc::new(Identity::load(home.path(), name.to_owned()).unwrap());
        Self { home, me, accepts: Accepts::default() }
    }

    fn trust(&self) -> Trust {
        Trust::new(self.home.path())
    }

    fn inbox(&self) -> PathBuf {
        self.home.path().join("inbox")
    }

    /// Receives, answering every question with `yes`. What it was asked and told arrives as text.
    fn receive(&self, yes: bool) -> (Target, mpsc::Receiver<String>) {
        self.receive_and(move |_| yes)
    }

    /// As [`Self::receive`], with someone who does more than say yes or no.
    fn receive_and(&self, answer: impl Fn(&Line) -> bool + Send + Sync + 'static) -> (Target, mpsc::Receiver<String>) {
        fs::create_dir_all(self.inbox()).unwrap();
        let (said, heard) = mpsc::channel();
        let told = said.clone();
        let receiver = Arc::new(Receiver {
            me: self.me.clone(),
            trust: self.trust(),
            destination: Box::new({
                let inbox = self.inbox();
                move || inbox.clone()
            }),
            ask: Box::new(move |question, line| {
                let _ = said.send(match question {
                    Question::SameCode { code, .. } => format!("code {code}"),
                    Question::AcceptText { peer, .. } => format!("accept text from {}", peer.name),
                    Question::Accept { peer, size, .. } => format!("accept {size} from {}", peer.name),
                });
                answer(line)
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
            accepts: Box::new({
                let accepts = self.accepts;
                move || accepts
            }),
            limits: Limits::default(),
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
    assert_eq!(fs::read_dir(b.inbox()).unwrap().count(), 0, "a declined transfer leaves nothing");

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
        let paired = pair(&a.me, &a.trust(), &target, &Stop::default(), |_, code, _| {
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

#[test]
fn a_question_nobody_waits_for_can_be_taken_down() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let (asked, was_asked) = mpsc::channel();
    let (gone, went) = mpsc::channel();
    let (target, _heard) = b.receive_and(move |line| {
        asked.send(line.is_open()).unwrap();
        while line.is_open() {
            thread::sleep(Duration::from_millis(5));
        }
        gone.send(()).unwrap();
        false
    });
    let stop = Stop::default();
    let stopper = stop.clone();
    let sending = thread::spawn(move || send_text(&a.me, &target, "hi", &stop));
    assert!(was_asked.recv().unwrap(), "open while the sender waits");
    stopper.stop();
    went.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(sending.join().unwrap(), Err(Error::Stopped)));
}

#[test]
fn a_file_that_changes_on_the_way_is_not_sent() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let sources = things(from.path(), 5_000_000);
    let big = from.path().join("big.bin");
    let (target, _heard) = b.receive(true);
    let whole = fs::read(&big).unwrap();
    let date = fs::metadata(&big).unwrap().modified().unwrap();
    for (name, change) in [("shorter", &whole[..900_000]), ("longer", &[&whole[..], b"x"].concat())] {
        let mut waiting = Some(change);
        let sent = send(&a.me, &target, &sources, &Stop::default(), |done| {
            if done > 500_000
                && let Some(change) = waiting.take()
            {
                fs::write(&big, change).unwrap();
            }
        });
        assert!(matches!(&sent, Err(Error::Changed(path)) if path.ends_with("big.bin")), "{name}: {sent:?}");
        assert!(!b.inbox().join("big.bin").exists(), "{name}");
        fs::write(&big, &whole).unwrap();
        let sources = collect(std::slice::from_ref(&big)).unwrap().sources;
        send(&a.me, &target, &sources, &Stop::default(), |_| {}).unwrap();
        assert_eq!(fs::read(b.inbox().join("big.bin")).unwrap(), whole, "{name}: sent again");
        fs::remove_file(b.inbox().join("big.bin")).unwrap();
        fs::File::options().write(true).open(&big).unwrap().set_modified(date).unwrap();
    }
}

#[test]
fn a_missing_folder_is_not_made_anew() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let (target, _heard) = b.receive(true);
    fs::remove_dir(b.inbox()).unwrap();
    let sent = send(&a.me, &target, &things(from.path(), 10), &Stop::default(), |_| {});
    assert!(matches!(&sent, Err(Error::Refused(why)) if why.contains("folder")), "{sent:?}");
    assert!(!b.inbox().exists());
}

#[test]
fn abandoned_transfers_are_cleared_out() {
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    let (old, recent) = (b.inbox().join(".para-send/old"), b.inbox().join(".para-send/recent"));
    for (transfer, days) in [(&old, 8), (&recent, 6)] {
        fs::create_dir_all(transfer.join("files")).unwrap();
        let lock = fs::File::create(transfer.join("lock")).unwrap();
        lock.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60)).unwrap();
    }
    let (target, _heard) = b.receive(true);
    send(&a.me, &target, &things(from.path(), 10), &Stop::default(), |_| {}).unwrap();
    assert!(!old.exists() && recent.exists());
}

#[test]
fn many_at_once_all_arrive() {
    let b = Device::new("b");
    let (target, _heard) = b.receive(true);
    let senders: Vec<_> = (0..12)
        .map(|_| {
            let (target, a) = (target.clone(), Device::new("a"));
            // Asked one at a time from one address, so they are paired first.
            pair_directly(&a, &b);
            thread::spawn(move || {
                let from = tempfile::tempdir().unwrap();
                send(&a.me, &target, &things(from.path(), 300_000), &Stop::default(), |_| {})
            })
        })
        .collect();
    for sender in senders {
        sender.join().unwrap().unwrap();
    }
    let names: Vec<_> = fs::read_dir(b.inbox()).unwrap().map(|item| item.unwrap().file_name()).collect();
    assert_eq!(names.len(), 24, "{names:?}");
}

/// As if two people had compared the code.
fn pair_directly(a: &Device, b: &Device) {
    let list = b.home.path().join("paired.json");
    let mut paired = b.trust().all().unwrap();
    paired.insert(a.me.id, a.me.name());
    para_send_core::store::write(&list, &paired).unwrap();
}

#[cfg(unix)]
#[test]
fn a_program_stays_a_program() {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = (Device::new("a"), Device::new("b"));
    let from = tempfile::tempdir().unwrap();
    for (name, mode) in [("run", 0o755), ("read", 0o644)] {
        fs::write(from.path().join(name), "#!/bin/sh").unwrap();
        fs::set_permissions(from.path().join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    let (target, _heard) = b.receive(true);
    let sources = collect(&[from.path().join("run"), from.path().join("read")]).unwrap().sources;
    send(&a.me, &target, &sources, &Stop::default(), |_| {}).unwrap();
    let is_program = |name| fs::metadata(b.inbox().join(name)).unwrap().permissions().mode() & 0o100 != 0;
    assert!(is_program("run") && !is_program("read"));
}

#[test]
fn who_is_taken_from_without_asking_is_up_to_the_person() {
    use Accepts::{Everyone, Nobody, Paired};
    for (accepts, is_paired, file, text) in [
        (Nobody, true, false, false),
        (Paired, true, true, true),
        (Paired, false, false, false),
        (Everyone, false, true, false),
        (Everyone, true, true, true),
    ] {
        let (a, b) = (Device::new("a"), Device { accepts, ..Device::new("b") });
        if is_paired {
            pair_directly(&a, &b);
        }
        let from = tempfile::tempdir().unwrap();
        // Whoever is asked says no, so only what isn't asked about arrives.
        let (target, _heard) = b.receive(false);
        let sent = send(&a.me, &target, &things(from.path(), 10), &Stop::default(), |_| {}).is_ok();
        let told = send_text(&a.me, &target, "hi", &Stop::default()).is_ok();
        assert_eq!((sent, told), (file, text), "{accepts:?}, paired: {is_paired}");
    }
}
