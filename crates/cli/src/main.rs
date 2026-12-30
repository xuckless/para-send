use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use clap::{Parser, Subcommand};
use para_send_core::{
    Accepts, Error, Event, Found, Identity, Kind, Limits, PORT, Peer, Question, Receiver, Source, Stop, Target, Trust,
    announce, browse, bytes, clean, collect, pair, resolve, send, send_text, this_computer, total_size,
};
use para_send_localsend::LocalSend;

/// Send files between your computers over the local network.
///
/// PARA_SEND_HOME moves where the identity and paired devices are kept; PARA_SEND_NAME changes the name others see.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Be visible to other devices and receive what they send
    Receive {
        /// The folder to receive into [default: Downloads]
        #[arg(long)]
        to: Option<PathBuf>,
        #[arg(long, default_value_t = PORT)]
        port: u16,
    },
    /// Show the devices on this network
    List,
    /// Pair with a device that is receiving, so it accepts from this one without asking
    Pair {
        /// Its name, the start of its id, or its address
        device: String,
    },
    /// Send files and folders
    Send {
        /// Its name, the start of its id, or its address
        device: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Send text or a link to a device's clipboard
    Text {
        /// Its name, the start of its id, or its address
        device: String,
        text: String,
    },
    /// Show this device's name and id
    Id,
}

const LOOKING: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("para-send: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<(), Error> {
    let home = this_computer::home()?;
    let me = Arc::new(Identity::load(&home, this_computer::name())?);
    let trust = Trust::new(&home);

    match args.command {
        Command::Receive { to, port } => {
            let destination = to.map_or_else(this_computer::downloads, Ok)?;
            receive(me, trust, destination, port)
        }
        Command::List => {
            let paired = trust.all()?;
            for Found { id, os, name, .. } in &Near::look(&me)?.all() {
                let pairing = if paired.contains_key(id) { "paired" } else { "" };
                println!("{}  {os:9} {pairing:7} {name}", id.short());
            }
            Ok(())
        }
        Command::Pair { device } => {
            let near = Near::look_unless_address(&device, &me)?;
            let target = find(&device, &trust, || Ok(near.all()))?;
            if let Some(localsend) = near.by_localsend(&target) {
                if confirm("It has LocalSend, which has no code to compare. Always accept what it sends?") {
                    let peer = localsend.pair(&trust, &target, &Stop::default())?;
                    println!("Always accepting from {}.", peer.name);
                }
                return Ok(());
            }
            match pair(&me, &trust, &target, &Stop::default(), |peer, code, _| confirm(&same_code(peer, code)))? {
                Some(peer) => println!("Paired with {}.", peer.name),
                None => println!("Not paired."),
            }
            Ok(())
        }
        Command::Send { device, paths } => {
            let found = collect(&paths)?;
            for path in &found.skipped {
                eprintln!("skipped {} (a link, or not a file)", shown(path));
            }
            let size = size_of(&found.sources)?;
            let near = Near::look_unless_address(&device, &me)?;
            let target = find(&device, &trust, || Ok(near.all()))?;
            let mut progress = Progress::new(size);
            match near.by_localsend(&target) {
                Some(localsend) => {
                    let show = |done| progress.show(done);
                    let left_out = localsend.send(&target, &found.sources, &Stop::default(), show)?;
                    if left_out > 0 {
                        eprintln!("{left_out} left out (an empty folder, or not wanted there)");
                    }
                }
                None => send(&me, &target, &found.sources, &Stop::default(), |done| progress.show(done))?,
            }
            progress.finish();
            Ok(())
        }
        Command::Text { device, text } => {
            let near = Near::look_unless_address(&device, &me)?;
            let target = find(&device, &trust, || Ok(near.all()))?;
            match near.by_localsend(&target) {
                Some(localsend) => localsend.send_text(&target, &text, &Stop::default()),
                None => send_text(&me, &target, &text, &Stop::default()),
            }
        }
        Command::Id => {
            println!("{}\n{}", me.name(), me.id);
            Ok(())
        }
    }
}

fn receive(me: Arc<Identity>, trust: Trust, destination: PathBuf, port: u16) -> Result<(), Error> {
    std::fs::create_dir_all(&destination)?;
    let listener = this_computer::listen(port)?;
    let port = listener.local_addr()?.port();
    let _visible = announce(&me, port)?;
    println!("{} is receiving into {} (port {port})", me.name(), destination.display());
    let receiver = Arc::new(Receiver {
        me: me.clone(),
        trust,
        destination: Box::new(move || destination.clone()),
        ask: Box::new(|question, _| {
            confirm(&match question {
                Question::SameCode { peer, code } => same_code(peer, code),
                Question::AcceptText { peer, text } => {
                    format!("{} wants to send {} of text. Accept?", describe(peer), bytes(text.len() as u64))
                }
                Question::Accept { peer, entries, size } => {
                    let files = entries.iter().filter(|entry| matches!(entry.kind, Kind::File { .. })).count();
                    let first = entries.first().map(|entry| clean(&entry.path)).unwrap_or_default();
                    let peer = describe(peer);
                    format!("{peer} wants to send {files} file(s), {}, starting with {first}. Accept?", bytes(size))
                }
            })
        }),
        tell: Box::new(|event| match event {
            Event::Paired(peer) => println!("Paired with {}.", peer.name),
            // The sender's screen shows it; several arrivals at once would garble this one.
            Event::Started { .. } | Event::Progress { .. } => {}
            // A terminal has no clipboard of its own, so the text is the output.
            Event::Text { peer, text } => println!("{}: {}", peer.name, clean(text)),
            Event::Received { peer, items } => {
                items.iter().for_each(|item| println!("{} from {}", shown(item), peer.name));
            }
            Event::Failed { peer, error } => {
                eprintln!("{}: {error}", peer.map_or("a connection", |peer| &peer.name));
            }
        }),
        accepts: Box::new(|| Accepts::Paired),
        limits: Limits::default(),
    });
    let _visible = LocalSend::start(me, Some(receiver.clone()), |_| {})
        .inspect_err(|error| eprintln!("LocalSend devices can't see this one: {error}"));
    receiver.serve(&listener)
}

/// The other devices with Para Send.
fn own(me: &Identity) -> Result<Vec<Found>, Error> {
    let mut found = browse(LOOKING)?;
    found.retain(|found| found.id != me.id);
    Ok(found)
}

/// Who is on this network.
struct Near {
    own: Vec<Found>,
    /// Missing when it can't run here, which is no reason not to send to the others.
    localsend: Option<Arc<LocalSend>>,
}

impl Near {
    fn look(me: &Arc<Identity>) -> Result<Self, Error> {
        let localsend = LocalSend::start(me.clone(), None, |_| {});
        let localsend = localsend.inspect_err(|error| eprintln!("can't look for LocalSend devices: {error}")).ok();
        Ok(Self { own: own(me)?, localsend })
    }

    /// Looks for nobody when `device` says where it is.
    fn look_unless_address(device: &str, me: &Arc<Identity>) -> Result<Self, Error> {
        if is_address(device) { Ok(Self { own: Vec::new(), localsend: None }) } else { Self::look(me) }
    }

    /// One that has both is one device, and Para Send is the better way to it.
    fn all(&self) -> Vec<Found> {
        let mut all = self.own.clone();
        let others = self.localsend.iter().flat_map(|localsend| localsend.near());
        all.extend(others.filter(|other| self.own.iter().all(|own| own.id != other.id)));
        all
    }

    /// The way to a device that has only LocalSend.
    fn by_localsend(&self, target: &Target) -> Option<&LocalSend> {
        let is_own = self.own.iter().any(|own| Some(own.id) == target.expected);
        self.localsend.as_deref().filter(|_| target.expected.is_some() && !is_own)
    }
}

/// A bare name is no address: some networks answer for any name at all.
fn is_address(device: &str) -> bool {
    device.contains(['.', ':'])
}

fn find(device: &str, trust: &Trust, near: impl FnOnce() -> Result<Vec<Found>, Error>) -> Result<Target, Error> {
    if is_address(device)
        && let Some(target) = Target::at(device)
    {
        return Ok(target);
    }
    resolve(device, &near()?, &trust.all()?)
}

fn describe(peer: &Peer) -> String {
    format!("{} ({}, {}, not paired)", peer.name, peer.os, peer.id.short())
}

fn same_code(peer: &Peer, code: &str) -> String {
    format!("Pairing with {}. Does its screen show {} {}?", peer.name, &code[..3], &code[3..])
}

/// Asks on the terminal, one question at a time. No terminal, or no answer, is a no.
fn confirm(question: &str) -> bool {
    static ASKING: Mutex<()> = Mutex::new(());
    let _asking = ASKING.lock().unwrap_or_else(PoisonError::into_inner);
    print!("{question} [y/N] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok() && matches!(answer.trim(), "y" | "Y" | "yes")
}

fn shown(path: &Path) -> String {
    clean(&path.to_string_lossy())
}

fn size_of(sources: &[Source]) -> Result<u64, Error> {
    total_size(sources.iter().map(|source| &source.entry)).ok_or(Error::ImpossibleSize)
}

struct Progress {
    size: u64,
    started: Instant,
    shown: Instant,
    /// Where the count began, so that a resumed transfer doesn't claim an impossible speed.
    first: Option<u64>,
    done: u64,
}

impl Progress {
    fn new(size: u64) -> Self {
        let now = Instant::now();
        Self { size, started: now, shown: now, first: None, done: 0 }
    }

    fn show(&mut self, done: u64) {
        if self.first.is_none() {
            (self.first, self.started) = (Some(done), Instant::now());
        }
        self.done = done;
        if io::stderr().is_terminal() && self.shown.elapsed() > Duration::from_millis(100) {
            self.shown = Instant::now();
            eprint!("\r\x1b[K{} of {}, {}/s", bytes(done), bytes(self.size), bytes(self.speed()));
        }
    }

    fn speed(&self) -> u64 {
        ((self.done - self.first.unwrap_or(0)) as f64 / self.started.elapsed().as_secs_f64().max(0.001)) as u64
    }

    fn finish(&self) {
        let start = if io::stderr().is_terminal() { "\r\x1b[K" } else { "" };
        eprintln!("{start}Sent {} at {}/s", bytes(self.size), bytes(self.speed()));
    }
}
