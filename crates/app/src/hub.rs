//! What the app knows: who is near, what is moving, and what waits for an answer. The engine's threads send
//! [`Signal`]s; the main thread turns them into this state, and the views draw it.

use std::{
    collections::{BTreeMap, VecDeque},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant, SystemTime},
};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt as _;
use para_send_core::{
    ANSWER_WITHIN, Accepts, Announcement, DeviceId, Error, Event, Form, Found, Identity, Limits, Line, PORT, Peer,
    Question, Receiver, Stop, Target, Trust, Watch, announce, clean, collect, meet, pair, send, send_text, store,
    this_computer, total_size, watch,
};
use para_send_localsend::LocalSend;
use parallax::{
    gpui::{ClipboardItem, ClipboardKind},
    prelude::*,
};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::{
    history::{KEPT, Record, Way},
    theme::Taste,
    words::explain,
};

const HISTORY: &str = "history.json";
const SETTINGS: &str = "settings.json";
/// While a question is on screen, how often to see whether the other side still waits.
const LINE_CHECKED_EVERY: Duration = Duration::from_secs(1);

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
            Self::Pair => t!("card.pair").into_owned(),
        }
    }
}

/// `trip`, or `trip and 2 more`.
fn titled(names: impl Iterator<Item = String>) -> String {
    let names: Vec<_> = names.collect();
    match &names[..] {
        [] => t!("title.nothing").into_owned(),
        [only] => only.clone(),
        [first, rest @ ..] => t!("title.more", first = first, count = rest.len()).into_owned(),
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
    Asked(ThreadId),
    /// Answered, or nobody waits for the answer any more.
    Settled(ThreadId),
    Received {
        from: String,
        title: String,
    },
    Copied {
        from: String,
    },
    Failed {
        from: String,
        why: String,
    },
}

enum Signal {
    Near(Vec<Found>),
    /// Those with LocalSend.
    Others(Vec<Found>),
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
        id: ThreadId,
        peer: Peer,
        text: String,
    },
    Paired,
    Added(Result<Added, String>),
}

type Signals = UnboundedSender<Signal>;

/// What the person chose, kept between runs. Each is off, or `None`, for how the app is meant to be.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// What others see. `None` is the computer's own name.
    name: Option<String>,
    /// Where things land. `None` is the system's downloads folder.
    pub folder: Option<PathBuf>,
    pub accepts: Accepts,
    pub forgets_history: bool,
    pub taste: Taste,
    /// `None` is the system's.
    pub language: Option<String>,
    /// Whether closing the window ends the app, instead of leaving it in the tray.
    pub ends_with_window: bool,
    pub added: Vec<Added>,
    tray: Option<TraySpot>,
}

/// Where the tray icon was last clicked, in pixels, and how many of those make a point there. Only a click tells, so it
/// is kept for the shortcut, next time too.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TraySpot {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f32,
}

/// A device at an address, for networks that don't carry discovery: a VPN, mostly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Added {
    pub id: DeviceId,
    pub name: String,
    os: String,
    form: Form,
    pub address: String,
}

/// How adding the last address went.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Adding {
    #[default]
    Idle,
    Looking,
    Failed(String),
}

/// Where a hub keeps its things and who it is. The app has one; tests make their own.
pub struct Place {
    pub home: PathBuf,
    pub downloads: PathBuf,
    pub name: String,
}

impl Place {
    pub fn of_this_computer() -> Result<Self, Error> {
        Ok(Self { home: this_computer::home()?, downloads: this_computer::downloads()?, name: this_computer::name() })
    }
}

struct Engine {
    home: PathBuf,
    downloads: PathBuf,
    /// The computer's own.
    name: String,
    /// Read by the receiver at the start of each transfer.
    landing: Arc<Mutex<Landing>>,
    me: Arc<Identity>,
    trust: Trust,
    port: u16,
    receiver: Arc<Receiver>,
}

struct Landing {
    folder: PathBuf,
    accepts: Accepts,
}

pub struct Hub {
    engine: Result<Engine, String>,
    signals: Signals,
    /// Visible to others, and seeing them, for as long as this lives.
    visible: Option<(Announcement, Watch)>,
    /// The same among LocalSend devices, once this has appeared. Missing where it can't run.
    localsend: Option<Arc<LocalSend>>,
    settings: Settings,
    /// Never started before on this computer.
    pub is_new: bool,
    pub adding: Adding,
    /// Heard on this network.
    heard: Vec<Found>,
    others: Vec<Found>,
    /// Everyone there is to send to: heard, added by address, and those with LocalSend.
    pub near: Vec<Found>,
    pub paired: BTreeMap<DeviceId, String>,
    pub jobs: Vec<Job>,
    pub asks: VecDeque<Ask>,
    pub history: Vec<Record>,
}

impl EventEmitter<News> for Hub {}

impl Hub {
    pub fn new(place: Result<Place, Error>, cx: &mut Context<Self>) -> Self {
        let (signals, mut heard) = unbounded();
        cx.spawn(async move |this, cx| {
            while let Some(signal) = heard.next().await {
                if this.update(cx, |hub, cx| hub.hear(signal, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let is_new = place.as_ref().is_ok_and(|place| !place.home.join(SETTINGS).exists());
        let started = place.and_then(|place| start(place, &signals));
        let (engine, settings) = match started {
            Ok((engine, settings)) => (Ok(engine), settings),
            Err(error) => (Err(explain(&error)), Settings::default()),
        };
        // Says goodbye to the others at once, instead of standing there until they give up on it.
        cx.on_app_quit(|hub, _| {
            hub.visible = None;
            async {}
        })
        .detach();
        let mut hub = Self {
            engine,
            signals,
            visible: None,
            localsend: None,
            settings,
            is_new,
            adding: Adding::Idle,
            heard: Vec::new(),
            others: Vec::new(),
            near: Vec::new(),
            paired: BTreeMap::new(),
            jobs: Vec::new(),
            asks: VecDeque::new(),
            history: Vec::new(),
        };
        hub.reread_paired();
        hub.reckon_near();
        if hub.is_new {
            hub.keep_settings();
        }
        if let Ok(engine) = &hub.engine {
            hub.history = store::read(&engine.home.join(HISTORY)).unwrap_or_else(|error| {
                log::error!("{error}");
                Vec::new()
            });
        }
        hub
    }

    /// Lets others see this computer, and looks for them.
    pub fn appear(&mut self) {
        let Ok(engine) = &self.engine else { return };
        let near = self.signals.clone();
        let visible = announce(&engine.me, engine.port)
            .and_then(|announced| Ok((announced, watch(move |found| tell(&near, Signal::Near(found)))?)));
        match visible {
            Ok(visible) => self.visible = Some(visible),
            Err(error) => return self.engine = Err(explain(&error)),
        }
        if let Some(localsend) = &self.localsend {
            return localsend.look_again();
        }
        let others = self.signals.clone();
        let started = LocalSend::start(engine.me.clone(), Some(engine.receiver.clone()), move |found| {
            tell(&others, Signal::Others(found));
        });
        // Para Send devices are all there without it.
        self.localsend = started.inspect_err(|error| log::warn!("nothing with LocalSend: {error}")).ok();
    }

    /// Whether LocalSend is the only way to a device. Pairing with one goes one way: it is accepted from.
    pub fn is_by_localsend(&self, device: &DeviceId) -> bool {
        self.others.iter().any(|other| other.id == *device)
            && !self
                .heard
                .iter()
                .map(|own| own.id)
                .chain(self.settings.added.iter().map(|own| own.id))
                .any(|id| id == *device)
    }

    /// Forgets who was heard, and asks again who is there.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(visible) = self.visible.take() else { return };
        self.heard.clear();
        self.reckon_near();
        cx.notify();
        cx.spawn(async move |this, cx| {
            // First, or its goodbye would take the new announcement along. It can take a moment.
            cx.background_spawn(async move { drop(visible) }).await;
            let _ = this.update(cx, |hub, cx| {
                hub.appear();
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub fn my_id(&self) -> Option<DeviceId> {
        self.engine.as_ref().ok().map(|engine| engine.me.id)
    }

    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.engine.as_ref().map(|engine| engine.port).unwrap_or_default()
    }

    /// The job to show for a device: the one under way, or else the last.
    pub fn job_of(&self, device: &DeviceId) -> Option<&Job> {
        let mut jobs = self.jobs.iter().rev().filter(|job| job.device.id == *device);
        let last = jobs.clone().next();
        jobs.find(|job| !job.state.is_over()).or(last)
    }

    /// Why nothing works, if nothing does.
    pub fn trouble(&self) -> Option<&str> {
        self.engine.as_ref().err().map(String::as_str)
    }

    pub fn my_name(&self) -> String {
        self.engine.as_ref().map_or_else(|_| t!("this_computer").into_owned(), |engine| engine.me.name())
    }

    /// Nothing gives the computer its own name back.
    pub fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        let Ok(engine) = &self.engine else { return };
        let name = Some(clean(name.trim())).filter(|name| !name.is_empty() && *name != engine.name);
        if name == self.settings.name {
            return cx.notify();
        }
        engine.me.set_name(name.clone().unwrap_or_else(|| engine.name.clone()));
        self.change(|settings| settings.name = name, cx);
        self.look_again(cx);
    }

    /// Where another network can reach this computer.
    pub fn my_addresses(&self) -> String {
        let port = self.engine.as_ref().map_or(PORT, |engine| engine.port);
        let written = |ip| if port == PORT { format!("{ip}") } else { format!("{ip}:{port}") };
        this_computer::addresses().into_iter().take(2).map(written).collect::<Vec<_>>().join(", ")
    }

    /// Where things land.
    pub fn folder(&self) -> Option<PathBuf> {
        self.engine.as_ref().ok().map(|engine| engine.landing().folder.clone())
    }

    fn keep_settings(&self) {
        if let Ok(engine) = &self.engine {
            engine.keep(SETTINGS, &self.settings);
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        if let Ok(engine) = &self.engine {
            *engine.landing() = Landing::of(&self.settings, &engine.downloads);
        }
        self.keep_settings();
        self.reckon_near();
        cx.notify();
    }

    pub fn tray_spot(&self) -> Option<TraySpot> {
        self.settings.tray
    }

    pub fn set_tray_spot(&mut self, spot: TraySpot) {
        if self.settings.tray != Some(spot) {
            self.settings.tray = Some(spot);
            self.keep_settings();
        }
    }

    /// Looks who is at `address`, and keeps them.
    pub fn add(&mut self, address: String, cx: &mut Context<Self>) {
        let Ok(engine) = &self.engine else { return };
        if self.adding == Adding::Looking || address.trim().is_empty() {
            return;
        }
        let (me, signals) = (engine.me.clone(), self.signals.clone());
        let looking = thread::Builder::new().spawn(move || {
            let found = Target::at(&address).ok_or(Error::NotFound(address.clone())).and_then(|at| meet(&me, &at));
            let found = found.map_err(|error| explain(&error));
            let added = found.map(|Peer { id, name, os, form }| Added { id, name, os, form, address });
            tell(&signals, Signal::Added(added));
        });
        self.adding = match looking {
            Ok(_) => Adding::Looking,
            Err(error) => Adding::Failed(error.to_string()),
        };
        cx.notify();
    }

    /// Someone heard here and also added is one device, with both ways to reach it.
    fn reckon_near(&mut self) {
        self.near.clone_from(&self.heard);
        for Added { id, name, os, form, address } in &self.settings.added {
            // An address by name is looked up again for every errand, as it may move.
            let addresses: Vec<_> = address.parse().map(|ip: IpAddr| SocketAddr::new(ip, PORT)).into_iter().collect();
            match self.near.iter_mut().find(|device| device.id == *id) {
                Some(device) => device.addresses.extend(addresses),
                None => {
                    let (id, name, os, form) = (*id, name.clone(), os.clone(), *form);
                    self.near.push(Found { id, name, os, form, addresses });
                }
            }
        }
        // One that has both is one device, and Para Send is the better way to it.
        let others = self.others.iter().filter(|other| self.is_by_localsend(&other.id)).cloned().collect::<Vec<_>>();
        self.near.extend(others);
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
        if self.settings.forgets_history {
            return;
        }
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
        let known = self.settings.added.iter().find(|added| added.id == device.id).map(|added| added.address.clone());
        let mut target = Target { addresses: device.addresses.clone(), expected: Some(device.id) };
        let localsend = self.localsend.clone().filter(|_| self.is_by_localsend(&device.id));
        let (doing, stop) = (errand.clone(), Stop::default());
        let stopper = stop.clone();
        let thread = thread::Builder::new().spawn(move || {
            target
                .addresses
                .extend(known.and_then(|address| Target::at(&address)).into_iter().flat_map(|at| at.addresses));
            let step = match carry(&doing, &me, &trust, &target, localsend.as_deref(), &stopper, &signals) {
                Ok(left_out) => Step::Finished { items: Vec::new(), left_out },
                Err(Error::Stopped) => Step::Stopped,
                Err(error) => Step::Failed(explain(&error)),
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
            cx.emit(News::Settled(id));
            if let (true, About::Files { title, .. }) = (yes, ask.about) {
                // So that a yes is seen at once, and so is anything that goes wrong after it.
                let (device, state, stop) = (self.device_of(ask.peer), JobState::Waiting, Stop::default());
                self.begin(Job { id, device, title, state, stop, errand: None });
            }
            cx.notify();
        }
    }

    /// The person has read how this one ended.
    pub fn dismiss(&mut self, id: ThreadId, cx: &mut Context<Self>) {
        self.jobs.retain(|job| job.id != id || !job.state.is_over());
        cx.notify();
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
                self.heard = near.into_iter().filter(|device| Some(device.id) != me).collect();
                self.reckon_near();
            }
            Signal::Others(others) => {
                self.others = others;
                self.reckon_near();
            }
            Signal::Asked(ask) => {
                let id = ask.id;
                // Two people are looking at a code right now; files can wait.
                match ask.about {
                    About::SameCode(_) => self.asks.push_front(ask),
                    About::Files { .. } | About::Text(_) => self.asks.push_back(ask),
                }
                cx.emit(News::Asked(id));
            }
            Signal::Unanswered(id) => {
                self.asks.retain(|ask| ask.id != id);
                cx.emit(News::Settled(id));
            }
            Signal::Arriving { id, peer, title, stop } => {
                let device = self.device_of(peer);
                self.begin(Job { id, device, title, state: JobState::Waiting, stop, errand: None });
            }
            Signal::Step(id, step) => self.step(id, step, cx),
            Signal::ArrivalFailed { id, peer, why } => {
                if !self.jobs.iter().any(|job| job.id == id) {
                    if !self.paired.contains_key(&peer.id) {
                        // A stranger nobody said yes to. Nothing was lost that anyone here wanted.
                        return log::debug!("something from {} failed: {why}", peer.name);
                    }
                    let (device, title, state) = (self.device_of(peer.clone()), String::new(), JobState::Waiting);
                    self.begin(Job { id, device, title, state, stop: Stop::default(), errand: None });
                }
                cx.emit(News::Failed { from: peer.name, why: why.clone() });
                self.step(id, Step::Failed(why), cx);
            }
            Signal::Added(Ok(added)) => {
                self.adding = Adding::Idle;
                self.settings.added.retain(|old| old.id != added.id);
                self.settings.added.push(added);
                self.keep_settings();
                self.reckon_near();
            }
            Signal::Added(Err(why)) => self.adding = Adding::Failed(why),
            Signal::Copied { id, peer, text } => {
                cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(text));
                cx.emit(News::Copied { from: peer.name.clone() });
                let (device, title) = (self.device_of(peer), t!("title.pasted").into_owned());
                let state = JobState::Done { items: Vec::new(), left_out: 0 };
                self.begin(Job { id, device, title, state, stop: Stop::default(), errand: None });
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
                id: Some(job.device.id),
                title: match &job.errand {
                    // What was copied can be a password; that it was sent is enough.
                    Some(Errand::Text(_)) => t!("title.text").into_owned(),
                    _ => job.title.clone(),
                },
                way: if job.errand.is_none() { Way::Received } else { Way::Sent },
                items: match &job.errand {
                    Some(Errand::Files(paths)) => paths.clone(),
                    _ => items.clone(),
                },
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
        self.jobs.retain(|old| old.id != job.id && (old.device.id != job.device.id || !old.state.is_over()));
        self.jobs.push(job);
    }

    /// A device can send without having been seen: added by address, or not announced yet.
    fn device_of(&self, peer: Peer) -> Found {
        let Peer { id, name, os, form } = peer;
        let seen = self.near.iter().find(|device| device.id == id).cloned();
        seen.unwrap_or(Found { id, name, os, form, addresses: Vec::new() })
    }

    fn reread_paired(&mut self) {
        let Ok(engine) = &self.engine else { return };
        match engine.trust.all() {
            Ok(paired) => self.paired = paired,
            Err(error) => log::error!("{error}"),
        }
    }
}

impl Landing {
    fn of(settings: &Settings, downloads: &Path) -> Self {
        Self { folder: settings.folder.clone().unwrap_or_else(|| downloads.to_owned()), accepts: settings.accepts }
    }
}

impl Engine {
    fn landing(&self) -> MutexGuard<'_, Landing> {
        self.landing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, name: &str, value: &impl Serialize) {
        if let Err(error) = store::write(&self.home.join(name), value) {
            log::error!("cannot keep {name}: {error}");
        }
    }
}

fn start(place: Place, signals: &Signals) -> Result<(Engine, Settings), Error> {
    let Place { home, downloads, name } = place;
    let trust = Trust::new(&home);
    let listener = this_computer::listen(PORT)?;
    let port = listener.local_addr()?.port();
    let (asking, telling) = (signals.clone(), signals.clone());
    let settings: Settings = store::read(&home.join(SETTINGS)).unwrap_or_else(|error| {
        // Not worth refusing to run for.
        log::error!("{error}");
        Settings::default()
    });
    let me = Arc::new(Identity::load(&home, settings.name.clone().unwrap_or_else(|| name.clone()))?);
    let landing = Arc::new(Mutex::new(Landing::of(&settings, &downloads)));
    let (folder, accepts) = (landing.clone(), landing.clone());
    let receiver = Arc::new(Receiver {
        me: me.clone(),
        trust: trust.clone(),
        destination: Box::new(move || folder.lock().unwrap_or_else(PoisonError::into_inner).folder.clone()),
        accepts: Box::new(move || accepts.lock().unwrap_or_else(PoisonError::into_inner).accepts),
        limits: Limits::default(),
        ask: Box::new(move |question, line| {
            let (peer, about) = match question {
                Question::SameCode { peer, code } => (peer, About::SameCode(code.to_owned())),
                Question::AcceptText { peer, text } => (peer, About::Text(clean(text.trim()))),
                Question::Accept { peer, entries, size } => {
                    (peer, About::Files { title: titled(top_names(entries)), size })
                }
            };
            ask(&asking, peer, about, line)
        }),
        tell: Box::new(move |event| relay(&telling, event)),
    });
    let serving = receiver.clone();
    thread::Builder::new().spawn(move || serving.serve(&listener))?;
    Ok((Engine { home, downloads, name, landing, me, trust, port, receiver }, settings))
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
        Event::Text { peer, text } => Signal::Copied { id, peer: peer.clone(), text: text.to_owned() },
        Event::Paired(_) => Signal::Paired,
        Event::Failed { error: Error::Stopped, .. } => Signal::Step(id, Step::Stopped),
        Event::Failed { peer: Some(peer), error } => {
            Signal::ArrivalFailed { id, peer: peer.clone(), why: explain(error) }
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
    localsend: Option<&LocalSend>,
    stop: &Stop,
    signals: &Signals,
) -> Result<usize, Error> {
    match errand {
        Errand::Files(paths) => {
            let found = collect(paths)?;
            let size = total_size(found.sources.iter().map(|source| &source.entry)).ok_or(Error::ImpossibleSize)?;
            let (id, mut pace) = (thread::current().id(), Pace::default());
            let moved = |done| {
                if pace.is_due(done == size) {
                    tell(signals, Signal::Step(id, Step::Moved { done, size }));
                }
            };
            let left_out = match localsend {
                Some(localsend) => localsend.send(target, &found.sources, stop, moved)?,
                None => send(me, target, &found.sources, stop, moved).map(|()| 0)?,
            };
            Ok(found.skipped.len() + left_out)
        }
        Errand::Text(text) => match localsend {
            Some(localsend) => localsend.send_text(target, text, stop).map(|()| 0),
            None => send_text(me, target, text, stop).map(|()| 0),
        },
        Errand::Pair if let Some(localsend) = localsend => localsend.pair(trust, target, stop).map(|_| 0),
        Errand::Pair => {
            let same =
                |peer: &Peer, code: &str, line: &Line| ask(signals, peer, About::SameCode(code.to_owned()), line);
            pair(me, trust, target, stop, same)?.map(|_| 0).ok_or(Error::Declined)
        }
    }
}

/// Asks the person, and waits for as long as the other side does. No answer is a no.
fn ask(signals: &Signals, peer: &Peer, about: About, line: &Line) -> bool {
    let (reply, answer) = mpsc::channel();
    let id = thread::current().id();
    tell(signals, Signal::Asked(Ask { id, peer: peer.clone(), about, reply }));
    let asked = Instant::now();
    while asked.elapsed() < ANSWER_WITHIN && line.is_open() {
        match answer.recv_timeout(LINE_CHECKED_EVERY) {
            Ok(yes) => return yes,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
    tell(signals, Signal::Unanswered(id));
    false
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
