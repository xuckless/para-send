//! What a person does, from the press to the file on the other computer: the real view and the real engine, over real
//! sockets, with only the OS's part (pointer, clipboard, file picker) played.

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use para_send_core::{
    Accepts, Event, Form, Found, Identity, Limits, Question, Receiver, Stop, Target, Trust, collect, send, send_text,
};
use parallax::{
    gpui::{
        ClipboardEntry, ClipboardItem, ClipboardKind, ExternalPaths, FileDropEvent, KeyDownEvent, KeyUpEvent,
        Keystroke, Modifiers, TestAppContext, VisualTestContext,
    },
    prelude::*,
    widgets::Root,
};
use tempfile::TempDir;

use crate::{
    devices::{self, Devices},
    history::Way,
    hub::{About, Hub, JobState, Place},
    theme::{self, Colour},
};

/// The other computer, and what its person does.
struct Other {
    home: TempDir,
    me: Arc<Identity>,
    texts: Arc<Mutex<Vec<String>>>,
    at: SocketAddr,
}

impl Other {
    fn new(says_yes: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::named("Studio", says_yes)
    }

    fn named(name: &str, says_yes: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let home = tempfile::tempdir().unwrap();
        let me = Arc::new(Identity::load(home.path(), name.to_owned()).unwrap());
        let texts = Arc::<Mutex<Vec<String>>>::default();
        let (inbox, told) = (home.path().join("inbox"), texts.clone());
        fs::create_dir(&inbox).unwrap();
        let receiver = Arc::new(Receiver {
            me: me.clone(),
            trust: Trust::new(home.path()),
            destination: Box::new(move || inbox.clone()),
            ask: Box::new(move |_: Question, _| says_yes()),
            tell: Box::new(move |event| {
                if let Event::Text { text, .. } = event {
                    told.lock().unwrap().push(text.to_owned());
                }
            }),
            accepts: Box::new(Accepts::default),
            limits: Limits::default(),
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        thread::spawn(move || receiver.serve(&listener));
        Self { home, me, texts, at }
    }

    fn found(&self) -> Found {
        let (id, name) = (self.me.id, self.me.name());
        Found { id, name, os: "linux".to_owned(), form: Form::Desktop, addresses: vec![self.at] }
    }
}

struct Here {
    home: TempDir,
    hub: Entity<Hub>,
    cx: VisualTestContext,
    _theme: Option<Subscription>,
}

/// The app with one device nearby.
fn app(other: &Other, cx: &mut TestAppContext) -> Here {
    cx.executor().allow_parking();
    let home = tempfile::tempdir().unwrap();
    let place =
        Place { home: home.path().to_owned(), downloads: home.path().join("downloads"), name: "Here".to_owned() };
    fs::create_dir(&place.downloads).unwrap();
    cx.update(|cx| {
        parallax::widgets::init(cx);
        devices::bind_keys(cx);
    });
    let hub = cx.new(|cx| Hub::new(Ok(place), cx));
    hub.update(cx, |hub, _| hub.near = vec![other.found()]);
    let mut theme = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        theme = theme::follow(window, cx);
        let devices = cx.new(|cx| Devices::new(hub.clone(), window, cx));
        // As in the real windows: it is what makes Tab move.
        Root::new(devices, window, cx)
    });
    cx.run_until_parked_with_frame();
    Here { home, hub, cx, _theme: theme }
}

impl Here {
    fn wait(&mut self, what: &str, done: impl Fn(&Hub) -> bool) {
        let begun = Instant::now();
        loop {
            self.cx.run_until_parked_with_frame();
            if self.hub.read_with(&self.cx, |hub, _| done(hub)) {
                // It may have come after the frame was drawn.
                return self.cx.run_until_parked_with_frame();
            }
            assert!(begun.elapsed() < Duration::from_secs(10), "waited too long for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn click_device(&mut self) {
        self.click("device Studio");
    }

    fn click(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).unwrap().center();
        self.cx.simulate_click(at, Modifiers::default());
        self.cx.run_until_parked_with_frame();
    }

    fn paste(&mut self, item: ClipboardItem) {
        self.cx.update(|_, cx| cx.write_clipboard(ClipboardKind::Standard, item));
        self.cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" });
        self.cx.run_until_parked_with_frame();
    }

    /// Presses keys and lets them go; the letting go is what presses a button.
    fn press(&mut self, keys: &'static str) {
        for key in keys.split(' ') {
            let keystroke = Keystroke::parse(key).unwrap();
            self.cx.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            self.cx.simulate_event(KeyUpEvent { keystroke });
        }
    }

    fn state(&self) -> JobState {
        self.hub.read_with(&self.cx, |hub, _| hub.jobs[0].state.clone())
    }

    fn target(&self, id: para_send_core::DeviceId) -> Target {
        let port = self.hub.read_with(&self.cx, |hub, _| hub.port());
        Target { addresses: vec![([127, 0, 0, 1], port).into()], expected: Some(id) }
    }
}

fn is_done(hub: &Hub) -> bool {
    matches!(hub.jobs.first().map(|job| &job.state), Some(JobState::Done { .. }))
}

fn picture(dir: &Path) -> PathBuf {
    let path = dir.join("beach.jpg");
    fs::write(&path, vec![7; 300_000]).unwrap();
    path
}

#[parallax::gpui::test]
fn files_are_sent_by_picking_dropping_and_pasting(cx: &mut TestAppContext) {
    type Do = fn(&mut Here, PathBuf);
    let ways: [(&str, Do); 3] = [
        ("picked", |here, path| {
            here.click_device();
            here.cx.platform().simulate_path_prompt_response(|_| Some(vec![path]));
        }),
        ("dropped", |here, path| {
            let position = here.cx.debug_bounds("device Studio").unwrap().center();
            here.cx.simulate_event(FileDropEvent::Entered {
                position,
                paths: ExternalPaths([path].into_iter().collect()),
            });
            here.cx.simulate_event(FileDropEvent::Submit { position });
        }),
        ("pasted", |here, path| {
            let files = ClipboardEntry::ExternalPaths(ExternalPaths([path].into_iter().collect()));
            here.paste(ClipboardItem { entries: vec![files] });
            here.click_device();
        }),
    ];
    for (name, way) in ways {
        let other = Other::new(|| true);
        let mut here = app(&other, cx);
        let path = picture(here.home.path());
        way(&mut here, path.clone());
        here.wait(name, is_done);
        assert_eq!(fs::read(other.home.path().join("inbox/beach.jpg")).unwrap(), fs::read(&path).unwrap(), "{name}");
        here.hub.read_with(&here.cx, |hub, _| {
            assert_eq!((hub.history.len(), hub.history[0].way), (1, Way::Sent), "{name}");
            assert_eq!(hub.history[0].items, [path], "{name}: can be sent again");
        });
    }
}

#[parallax::gpui::test]
fn pasted_text_reaches_the_other_clipboard(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let mut here = app(&other, cx);
    here.paste(ClipboardItem::new_string("https://example.com".to_owned()));
    here.click_device();
    here.wait("the text", is_done);
    assert_eq!(*other.texts.lock().unwrap(), ["https://example.com"]);
    here.hub.read_with(&here.cx, |hub, _| assert_eq!(hub.history[0].title, "Text", "what it said is not kept"));
}

#[parallax::gpui::test]
fn a_decline_is_said_and_can_be_tried_again(cx: &mut TestAppContext) {
    let answers = Mutex::new(vec![true, false]);
    let other = Other::new(move || answers.lock().unwrap().pop().unwrap());
    let mut here = app(&other, cx);
    let path = picture(here.home.path());
    here.click_device();
    here.cx.platform().simulate_path_prompt_response(|_| Some(vec![path]));
    here.wait("the decline", |hub| hub.jobs.first().is_some_and(|job| job.state.is_over()));
    assert_eq!(here.state(), JobState::Failed("The other device declined.".to_owned()));

    let again = here.cx.debug_bounds("offer Studio").unwrap().center();
    here.cx.simulate_click(again, Modifiers::default());
    here.wait("the second try", is_done);
}

#[parallax::gpui::test]
fn what_a_stranger_sends_waits_for_a_yes(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let from = tempfile::tempdir().unwrap();
    let path = picture(from.path());
    for (yes, sent) in [(false, "Err(Declined)"), (true, "Ok(())")] {
        let mut here = app(&other, cx);
        let me = here.hub.read_with(&here.cx, |hub, _| hub.my_id()).unwrap();
        let (target, caller, path) = (here.target(me), other.me.clone(), path.clone());
        let sending = thread::spawn(move || {
            let sources = collect(&[path]).unwrap().sources;
            format!("{:?}", send(&caller, &target, &sources, &Stop::default(), |_| {}))
        });
        here.wait("the question", |hub| !hub.asks.is_empty());
        let asked = here.hub.read_with(&here.cx, |hub, _| match &hub.asks[0].about {
            About::Files { title, size } => (title.clone(), *size),
            _ => panic!("not about files"),
        });
        assert_eq!(asked, ("beach.jpg".to_owned(), 300_000));

        let button = here.cx.debug_bounds(if yes { "choice yes" } else { "choice no" }).unwrap().center();
        here.cx.simulate_click(button, Modifiers::default());
        if yes {
            here.wait("the file", is_done);
            here.hub.read_with(&here.cx, |hub, _| assert_eq!(hub.history[0].way, Way::Received));
        }
        assert_eq!(sending.join().unwrap(), sent);
        assert_eq!(here.home.path().join("downloads/beach.jpg").exists(), yes);
        here.hub.read_with(&here.cx, |hub, _| assert!(hub.asks.is_empty()));
    }
}

#[parallax::gpui::test]
fn a_question_goes_when_its_sender_does(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let mut here = app(&other, cx);
    let me = here.hub.read_with(&here.cx, |hub, _| hub.my_id()).unwrap();
    let (target, caller, stop) = (here.target(me), other.me.clone(), Stop::default());
    let stopper = stop.clone();
    let sending = thread::spawn(move || send_text(&caller, &target, "hello", &stop));
    here.wait("the question", |hub| !hub.asks.is_empty());
    stopper.stop();
    here.wait("the question to go", |hub| hub.asks.is_empty());
    assert!(sending.join().unwrap().is_err());
    here.hub.read_with(&here.cx, |hub, _| assert!(hub.jobs.is_empty(), "nothing the person said yes to was lost"));
}

#[parallax::gpui::test]
fn a_device_is_added_by_address_and_kept(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let mut here = app(&other, cx);
    let near = |hub: &Hub| hub.near.iter().map(|device| device.name.clone()).collect::<Vec<_>>();
    here.hub.update(&mut here.cx, |hub, cx| {
        hub.near.clear();
        hub.add(other.at.to_string(), cx);
    });
    here.wait("the device", |hub| !hub.near.is_empty());
    let place =
        Place { home: here.home.path().to_owned(), downloads: here.home.path().to_owned(), name: "Here".to_owned() };
    let next_time = here.cx.new(|cx| Hub::new(Ok(place), cx));
    next_time.read_with(&here.cx, |hub, _| assert_eq!((near(hub), hub.is_new), (vec!["Studio".to_owned()], false)));

    let path = picture(here.home.path());
    let device = next_time.read_with(&here.cx, |hub, _| hub.near[0].clone());
    here.hub = next_time;
    here.hub.update(&mut here.cx, |hub, cx| hub.run(crate::hub::Errand::Files(vec![path]), device, cx));
    here.wait("the file", is_done);
}

#[parallax::gpui::test]
fn text_that_arrives_is_ready_to_paste_and_shown_over_an_old_failure(cx: &mut TestAppContext) {
    let other = Other::new(|| false);
    let mut here = app(&other, cx);
    here.paste(ClipboardItem::new_string("no thanks".to_owned()));
    here.click_device();
    here.wait("the decline", |hub| matches!(hub.jobs.first().map(|job| &job.state), Some(JobState::Failed(_))));

    let me = here.hub.read_with(&here.cx, |hub, _| hub.my_id()).unwrap();
    let (target, caller) = (here.target(me), other.me.clone());
    let sending = thread::spawn(move || send_text(&caller, &target, "hello", &Stop::default()).is_ok());
    here.wait("the question", |hub| !hub.asks.is_empty());
    let button = here.cx.debug_bounds("choice yes").unwrap().center();
    here.cx.simulate_click(button, Modifiers::default());
    here.wait("the text", |hub| hub.jobs.len() == 1 && is_done(hub));
    assert!(sending.join().unwrap());
    assert_eq!(
        here.cx.update(|_, cx| cx.read_clipboard(ClipboardKind::Standard)).and_then(|item| item.text()).as_deref(),
        Some("hello")
    );
}

#[parallax::gpui::test]
fn everything_can_be_done_from_the_keyboard(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let mut here = app(&other, cx);
    here.paste(ClipboardItem::new_string("sent by keys".to_owned()));
    here.press("tab enter");
    here.wait("the text", is_done);
    assert_eq!(*other.texts.lock().unwrap(), ["sent by keys"]);

    let me = here.hub.read_with(&here.cx, |hub, _| hub.my_id()).unwrap();
    let (target, caller) = (here.target(me), other.me.clone());
    let sending = thread::spawn(move || format!("{:?}", send_text(&caller, &target, "hello", &Stop::default())));
    here.wait("the question", |hub| !hub.asks.is_empty());
    // Past the device to "Decline", which comes before "Copy".
    here.press("tab enter");
    here.wait("the answer", |hub| hub.asks.is_empty());
    assert_eq!(sending.join().unwrap(), "Err(Declined)");
}

#[parallax::gpui::test]
fn something_written_goes_to_one_device_after_another(cx: &mut TestAppContext) {
    let (studio, laptop) = (Other::new(|| true), Other::named("Laptop", || true));
    let mut here = app(&studio, cx);
    here.hub.update(&mut here.cx, |hub, cx| {
        hub.near.push(laptop.found());
        cx.notify();
    });
    here.cx.run_until_parked_with_frame();
    here.click("desk.text");
    here.cx.simulate_input("meet at 5");
    here.click("device Studio");
    here.click("device Laptop");
    here.wait("both", |hub| {
        hub.jobs.len() == 2 && hub.jobs.iter().all(|job| matches!(job.state, JobState::Done { .. }))
    });
    for other in [studio, laptop] {
        assert_eq!(*other.texts.lock().unwrap(), ["meet at 5"]);
    }
}

#[parallax::gpui::test]
fn what_is_set_is_kept_and_taken_back(cx: &mut TestAppContext) {
    let other = Other::new(|| true);
    let mut here = app(&other, cx);
    let folder = here.home.path().join("elsewhere");
    here.hub.update(&mut here.cx, |hub, cx| {
        hub.rename("  Kitchen ", cx);
        hub.change(|settings| settings.folder = Some(folder.clone()), cx);
        hub.change(|settings| settings.accepts = Accepts::Everyone, cx);
        hub.change(|settings| settings.taste.colour = Colour::Pink, cx);
    });
    let place = || Place {
        home: here.home.path().to_owned(),
        downloads: here.home.path().join("downloads"),
        name: "Here".to_owned(),
    };
    let next_time = cx.new(|cx| Hub::new(Ok(place()), cx));
    next_time.update(cx, |hub, cx| {
        assert_eq!((hub.my_name(), hub.folder()), ("Kitchen".to_owned(), Some(folder)));
        assert_eq!((hub.settings().accepts, hub.settings().taste.colour), (Accepts::Everyone, Colour::Pink));
        hub.rename("", cx);
        assert_eq!(hub.my_name(), "Here", "nothing is the computer's own name");
    });
}
