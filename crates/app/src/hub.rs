//! What the app knows: who is near, what is moving, and what waits for an answer. The engine's threads send
//! [`Signal`]s; the main thread turns them into this state, and the views draw it.

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread::{self, ThreadId},
    time::{Duration, Instant, SystemTime},
};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt as _;
use para_send_core::{
    ANSWER_WITHIN, Announcement, DeviceId, Error, Event, Form, Found, Identity, PORT, Peer, Question, Receiver, Stop,
    Target, Trust, Watch, announce, clean, collect, pair, send, send_text, store, this_computer, total_size, watch,
};
use parallax::{gpui::ClipboardItem, prelude::*};
use serde::{Deserialize, Serialize};

use crate::history::{KEPT, Record, Way};

const HISTORY: &str = "history.json";
const SETTINGS: &str = "settings.json";

/// Something to do with a device.
#[derive(Clone, Debug, PartialEq)]
pub enum Errand {
    Files(Vec<PathBuf>),
    Text(String),
    Pair,
}

impl Errand {
    pub fn title(&self) -> String {
        match self {
            Self::Files(paths) => {
                let names = paths.iter().map(|path| path.file_name().unwrap_or(path.as_os_str()).to_string_lossy());
                titled(names.map(|name| clean(&name)))
            }
            Self::Text(text) => clean(text.trim()),
            Self::Pair => "Pairing".to_owned(),
        }
    }
}

/// `trip`, or `trip and 2 more`.
fn titled(names: impl Iterator<Item = String>) -> String {
    let names: Vec<_> = names.collect();
    match &names[..] {
        [] => "nothing".to_owned(),
        [only] => only.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

/// One errand under way, or just over. Each runs on a thread of its own, whose id names it.
pub struct Job {
    pub id: ThreadId,
    pub device: Found,
    pub title: String,
    pub state: JobState,
    pub stop: Stop,
    /// What to do again if it fails. `None` when it came from the other device.
    pub errand: Option<Errand>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    /// Connecting, or the other person hasn't answered yet.
    Waiting,
    Moving {
        done: u64,
        size: u64,
    },
    /// Asked to stop; the thread hasn't let go yet.
    Stopping,
    Done {
        /// Where the things received are.
        items: Vec<PathBuf>,
        /// How many things could not be sent: links, and names that aren't text.
        left_out: usize,
    },
    Failed(String),
    Stopped,
}

/// What can happen to a job.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Moved { done: u64, size: u64 },
    Stop,
    Finished { items: Vec<PathBuf>, left_out: usize },
    Failed(String),
    Stopped,
}

impl JobState {
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Done { .. } | Self::Failed(_) | Self::Stopped)
    }

    /// Every change of a job is a row here.
    fn on(self, step: Step) -> Self {
        match (self, step) {
            (over, _) if over.is_over() => over,
            // It got there before the stop did.
            (_, Step::Finished { items, left_out }) => Self::Done { items, left_out },
            (_, Step::Stopped) => Self::Stopped,
            // Asked to end, and it did; how doesn't matter any more.
            (Self::Stopping, Step::Failed(_)) => Self::Stopped,
            (Self::Stopping, Step::Moved { .. } | Step::Stop) => Self::Stopping,
            (_, Step::Failed(why)) => Self::Failed(why),
            (_, Step::Stop) => Self::Stopping,
            (_, Step::Moved { done, size }) => Self::Moving { done, size },
        }
    }
}

/// A question from the engine, whose thread waits for `reply`.
pub struct Ask {
    pub id: ThreadId,
    pub peer: Peer,
    pub about: About,
    reply: mpsc::Sender<bool>,
}

pub enum About {
    SameCode(String),
    Files { title: String, size: u64 },
    Text(String),
}

/// Worth telling the person even when nothing is on screen.
pub enum News {
    Asked(String),
    Received { from: String, title: String },
    Copied { from: String },
    Failed { from: String, why: String },
}

enum Signal {
    Near(Vec<Found>),
    Asked(Ask),
    /// Nobody answered in time.
    Unanswered(ThreadId),
    Arriving {
        id: ThreadId,
        peer: Peer,
        title: String,
        stop: Stop,
    },
    Step(ThreadId, Step),
    /// Something coming from `peer` failed, perhaps before it became a job.
    ArrivalFailed {
        id: ThreadId,
        peer: Peer,
        why: String,
    },
    Copied {
        peer: Peer,
        text: String,
    },
    Paired,
}

type Signals = UnboundedSender<Signal>;

/// What the person chose, kept between runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Settings {
    /// Where things land. `None` is the system's downloads folder.
    folder: Option<PathBuf>,
}

struct Engine {
    home: PathBuf,
    /// Read by the receiver at the start of each transfer.
    folder: Arc<Mutex<PathBuf>>,
    me: Arc<Identity>,
    trust: Trust,
    /// Visible to others, and seeing them, for as long as these live.
    _visible: Announcement,
    _watch: Watch,
}

pub struct Hub {
    engine: Result<Engine, String>,
    signals: Signals,
    pub near: Vec<Found>,
    pub paired: BTreeMap<DeviceId, String>,
    pub jobs: Vec<Job>,
    pub asks: VecDeque<Ask>,
    pub history: Vec<Record>,
}

impl EventEmitter<News> for Hub {}

impl Hub {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (signals, mut heard) = unbounded();
        cx.spawn(async move |this, cx| {
            while let Some(signal) = heard.next().await {
                if this.update(cx, |hub, cx| hub.hear(signal, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let engine = start(&signals).map_err(|error| error.to_string());
        let mut hub = Self {
            engine,
            signals,
            near: Vec::new(),
            paired: BTreeMap::new(),
            jobs: Vec::new(),
            asks: VecDeque::new(),
            history: Vec::new(),
        };
        hub.reread_paired();
        if let Ok(engine) = &hub.engine {
            hub.history = store::read(&engine.home.join(HISTORY)).unwrap_or_else(|error| {
                log::error!("{error}");
                Vec::new()
            });
        }
        hub
    }

    /// Why nothing works, if nothing does.
    pub fn trouble(&self) -> Option<&str> {
        self.engine.as_ref().err().map(String::as_str)
    }

    pub fn my_name(&self) -> &str {
        self.engine.as_ref().map_or("This computer", |engine| &engine.me.name)
    }

    /// Where things land.
    pub fn folder(&self) -> Option<PathBuf> {
        self.engine.as_ref().ok().map(|engine| engine.folder().clone())
    }

    pub fn set_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let Ok(engine) = &self.engine else { return };
        engine.folder().clone_from(&folder);
        engine.keep(SETTINGS, &Settings { folder: Some(folder) });
        cx.notify();
    }

    pub fn forget(&mut self, device: &DeviceId, cx: &mut Context<Self>) {
        let Ok(engine) = &self.engine else { return };
        if let Err(error) = engine.trust.forget(device) {
            log::error!("cannot forget a device: {error}");
        }
        self.reread_paired();
        cx.notify();
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        self.keep_history();
        cx.notify();
    }

    fn remember(&mut self, record: Record) {
        self.history.insert(0, record);
        self.history.truncate(KEPT);
        self.keep_history();
    }

    fn keep_history(&self) {
        if let Ok(engine) = &self.engine {
            engine.keep(HISTORY, &self.history);
        }
    }

    pub fn run(&mut self, errand: Errand, device: Found, cx: &mut Context<Self>) {
        let Ok(engine) = &self.engine else { return };
        let (me, trust, signals) = (engine.me.clone(), engine.trust.clone(), self.signals.clone());
        let target = Target { addresses: device.addresses.clone(), expected: Some(device.id) };
        let (doing, stop) = (errand.clone(), Stop::default());
        let stopper = stop.clone();
        let thread = thread::Builder::new().spawn(move || {
            let step = match carry(&doing, &me, &trust, &target, &stopper, &signals) {
                Ok(left_out) => Step::Finished { items: Vec::new(), left_out },
                Err(Error::Stopped) => Step::Stopped,
                Err(error) => Step::Failed(error.to_string()),
            };
            if doing == Errand::Pair {
                tell(&signals, Signal::Paired);
            }
            tell(&signals, Signal::Step(thread::current().id(), step));
        });
        match thread {
            Ok(thread) => {
                let (id, title) = (thread.thread().id(), errand.title());
                self.begin(Job { id, device, title, state: JobState::Waiting, stop, errand: Some(errand) });
            }
            Err(error) => cx.emit(News::Failed { from: device.name, why: error.to_string() }),
        }
        cx.notify();
    }

    pub fn stop(&mut self, id: ThreadId, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.iter().find(|job| job.id == id) {
            job.stop.stop();
        }
        self.step(id, Step::Stop, cx);
    }

    pub fn answer(&mut self, id: ThreadId, yes: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.asks.iter().position(|ask| ask.id == id)
            && let Some(ask) = self.asks.remove(index)
        {
            // The thread may have stopped waiting, which is a no already.
            let _ = ask.reply.send(yes);
            cx.notify();
        }
    }

    /// The person has seen how these ended.
    pub fn forget_finished(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|job| !job.state.is_over());
        cx.notify();
    }

    fn hear(&mut self, signal: Signal, cx: &mut Context<Self>) {
        match signal {
            Signal::Near(near) => {
                let me = self.engine.as_ref().ok().map(|engine| engine.me.id);
                self.near = near.into_iter().filter(|device| Some(device.id) != me).collect();
            }
            Signal::Asked(ask) => {
                cx.emit(News::Asked(ask.peer.name.clone()));
                // Two people are looking at a code right now; files can wait.
                match ask.about {
                    About::SameCode(_) => self.asks.push_front(ask),
                    About::Files { .. } | About::Text(_) => self.asks.push_back(ask),
                }
            }
            Signal::Unanswered(id) => self.asks.retain(|ask| ask.id != id),
            Signal::Arriving { id, peer, title, stop } => {
                let device = self.device_of(peer);
                self.begin(Job { id, device, title, state: JobState::Waiting, stop, errand: None });
            }
            Signal::Step(id, step) => self.step(id, step, cx),
            Signal::ArrivalFailed { id, peer, why } => {
                cx.emit(News::Failed { from: peer.name.clone(), why: why.clone() });
                if !self.jobs.iter().any(|job| job.id == id) {
                    let (device, title) = (self.device_of(peer), String::new());
                    let state = JobState::Waiting;
                    self.begin(Job { id, device, title, state, stop: Stop::default(), errand: None });
                }
                self.step(id, Step::Failed(why), cx);
            }
            Signal::Copied { peer, text } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.emit(News::Copied { from: peer.name });
            }
            Signal::Paired => self.reread_paired(),
        }
        cx.notify();
    }

    fn step(&mut self, id: ThreadId, step: Step, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let was_over = job.state.is_over();
        job.state = job.state.clone().on(step);
        let record = match &job.state {
            JobState::Done { items, .. } if !was_over && job.errand != Some(Errand::Pair) => Some(Record {
                at: SystemTime::now(),
                device: job.device.name.clone(),
                title: job.title.clone(),
                way: if job.errand.is_none() { Way::Received } else { Way::Sent },
                items: items.clone(),
            }),
            _ => None,
        };
        if job.state == JobState::Stopped {
            self.jobs.retain(|job| job.id != id);
        }
        if let Some(record) = record {
            if record.way == Way::Received {
                cx.emit(News::Received { from: record.device.clone(), title: record.title.clone() });
            }
            self.remember(record);
        }
        cx.notify();
    }

    /// A device shows one thing at a time: what begins takes the place of what is over.
    fn begin(&mut self, job: Job) {
        self.jobs.retain(|old| old.device.id != job.device.id || !old.state.is_over());
        self.jobs.push(job);
    }

    /// A device can send without having been seen: added by address, or not announced yet.
    fn device_of(&self, peer: Peer) -> Found {
        let Peer { id, name, os } = peer;
        let seen = self.near.iter().find(|device| device.id == id).cloned();
        seen.unwrap_or(Found { id, name, os, form: Form::Desktop, addresses: Vec::new() })
    }

    fn reread_paired(&mut self) {
        let Ok(engine) = &self.engine else { return };
        match engine.trust.all() {
            Ok(paired) => self.paired = paired,
            Err(error) => log::error!("{error}"),
        }
    }
}

impl Engine {
    fn folder(&self) -> MutexGuard<'_, PathBuf> {
        self.folder.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, name: &str, value: &impl Serialize) {
        if let Err(error) = store::write(&self.home.join(name), value) {
            log::error!("cannot keep {name}: {error}");
        }
    }
}

fn start(signals: &Signals) -> Result<Engine, Error> {
    let home = this_computer::home()?;
    let me = Arc::new(Identity::load(&home, this_computer::name())?);
    let trust = Trust::new(&home);
    let listener = this_computer::listen(PORT)?;
    let port = listener.local_addr()?.port();
    let (asking, telling, near) = (signals.clone(), signals.clone(), signals.clone());
    let settings: Settings = store::read(&home.join(SETTINGS))?;
    let folder = Arc::new(Mutex::new(settings.folder.map_or_else(this_computer::downloads, Ok)?));
    let landing = folder.clone();
    let receiver = Arc::new(Receiver {
        me: me.clone(),
        trust: trust.clone(),
        destination: Box::new(move || landing.lock().unwrap_or_else(PoisonError::into_inner).clone()),
        ask: Box::new(move |question| {
            let (peer, about) = match question {
                Question::SameCode { peer, code } => (peer, About::SameCode(code.to_owned())),
                Question::AcceptText { peer, text } => (peer, About::Text(clean(text.trim()))),
                Question::Accept { peer, entries, size } => {
                    (peer, About::Files { title: titled(top_names(entries)), size })
                }
            };
            ask(&asking, peer, about)
        }),
        tell: Box::new(move |event| relay(&telling, event)),
    });
    thread::Builder::new().spawn(move || receiver.serve(&listener))?;
    let _visible = announce(&me, port)?;
    let _watch = watch(move |found| tell(&near, Signal::Near(found)))?;
    Ok(Engine { home, folder, me, trust, _visible, _watch })
}

fn top_names(entries: &[para_send_core::Entry]) -> impl Iterator<Item = String> {
    entries.iter().filter(|entry| !entry.path.contains('/')).map(|entry| clean(&entry.path))
}

/// Turns what the receiver says, on the connection's own thread, into signals.
fn relay(signals: &Signals, event: Event) {
    thread_local!(static PACE: std::cell::RefCell<Pace> = std::cell::RefCell::default());
    let id = thread::current().id();
    let signal = match event {
        Event::Progress { done, size, .. } => {
            if !PACE.with_borrow_mut(|pace| pace.is_due(done == size)) {
                return;
            }
            Signal::Step(id, Step::Moved { done, size })
        }
        Event::Started { peer, entries, stop, .. } => {
            Signal::Arriving { id, peer: peer.clone(), title: titled(top_names(entries)), stop: stop.clone() }
        }
        Event::Received { items, .. } => Signal::Step(id, Step::Finished { items: items.to_vec(), left_out: 0 }),
        Event::Text { peer, text } => Signal::Copied { peer: peer.clone(), text: text.to_owned() },
        Event::Paired(_) => Signal::Paired,
        Event::Failed { error: Error::Stopped, .. } => Signal::Step(id, Step::Stopped),
        Event::Failed { peer: Some(peer), error } => {
            Signal::ArrivalFailed { id, peer: peer.clone(), why: error.to_string() }
        }
        // Anything on the network can knock; it's no concern of the person's.
        Event::Failed { peer: None, error } => return log::debug!("a connection failed: {error}"),
    };
    tell(signals, signal);
}

/// Does an errand. Answers how many things it had to leave out.
fn carry(
    errand: &Errand,
    me: &Identity,
    trust: &Trust,
    target: &Target,
    stop: &Stop,
    signals: &Signals,
) -> Result<usize, Error> {
    match errand {
        Errand::Files(paths) => {
            let found = collect(paths)?;
            let size = total_size(found.sources.iter().map(|source| &source.entry)).ok_or(Error::ImpossibleSize)?;
            let (id, mut pace) = (thread::current().id(), Pace::default());
            send(me, target, &found.sources, stop, |done| {
                if pace.is_due(done == size) {
                    tell(signals, Signal::Step(id, Step::Moved { done, size }));
                }
            })?;
            Ok(found.skipped.len())
        }
        Errand::Text(text) => send_text(me, target, text, stop).map(|()| 0),
        Errand::Pair => {
            let same = |peer: &Peer, code: &str| ask(signals, peer, About::SameCode(code.to_owned()));
            pair(me, trust, target, stop, same)?.map(|_| 0).ok_or(Error::Declined)
        }
    }
}

/// Asks the person, and waits. No answer is a no.
fn ask(signals: &Signals, peer: &Peer, about: About) -> bool {
    let (reply, answer) = mpsc::channel();
    let id = thread::current().id();
    tell(signals, Signal::Asked(Ask { id, peer: peer.clone(), about, reply }));
    answer.recv_timeout(ANSWER_WITHIN).unwrap_or_else(|_| {
        tell(signals, Signal::Unanswered(id));
        false
    })
}

fn tell(signals: &Signals, signal: Signal) {
    // Fails only when the app is on its way out.
    let _ = signals.unbounded_send(signal);
}

/// Lets progress through at most 30 times a second, and always the last of it.
#[derive(Default)]
struct Pace(Option<Instant>);

impl Pace {
    fn is_due(&mut self, last: bool) -> bool {
        let due = last || self.0.is_none_or(|before| before.elapsed() >= Duration::from_millis(33));
        if due {
            self.0 = Some(Instant::now());
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_a_job_leads_somewhere_sensible() {
        use JobState::*;
        let moving = || Moving { done: 1, size: 9 };
        let done = || Done { items: vec![], left_out: 0 };
        let failed = || Failed("why".to_owned());
        let moved = || Step::Moved { done: 5, size: 9 };
        let finished = || Step::Finished { items: vec![], left_out: 0 };
        let fail = || Step::Failed("why".to_owned());
        for (state, step, expected) in [
            (Waiting, moved(), Moving { done: 5, size: 9 }),
            (Waiting, finished(), done()),
            (Waiting, fail(), failed()),
            (Waiting, Step::Stop, Stopping),
            (Waiting, Step::Stopped, Stopped),
            (moving(), moved(), Moving { done: 5, size: 9 }),
            (moving(), finished(), done()),
            (moving(), fail(), failed()),
            (moving(), Step::Stop, Stopping),
            (moving(), Step::Stopped, Stopped),
            (Stopping, moved(), Stopping),
            (Stopping, finished(), done()),
            (Stopping, fail(), Stopped),
            (Stopping, Step::Stop, Stopping),
            (Stopping, Step::Stopped, Stopped),
            (done(), moved(), done()),
            (done(), Step::Stop, done()),
            (failed(), finished(), failed()),
            (failed(), Step::Stopped, failed()),
            (Stopped, moved(), Stopped),
        ] {
            let name = format!("{state:?} + {step:?}");
            assert_eq!(state.on(step), expected, "{name}");
        }
    }

    #[test]
    fn an_errand_says_what_it_carries() {
        let files = |names: &[&str]| Errand::Files(names.iter().map(PathBuf::from).collect());
        for (errand, expected) in [
            (files(&["/a/trip"]), "trip"),
            (files(&["/a/trip", "/b/x.txt", "/c"]), "trip and 2 more"),
            (Errand::Text(" hi\n".to_owned()), "hi"),
        ] {
            assert_eq!(errand.title(), expected);
        }
    }
}
