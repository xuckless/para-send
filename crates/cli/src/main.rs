use std::{
    io::{self, IsTerminal, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, ToSocketAddrs},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use clap::{Parser, Subcommand};
use para_send_core::{
    Error, Event, Identity, Kind, PORT, Peer, Question, Receiver, Source, Target, Trust, announce, browse, clean,
    collect, pair, resolve, send, total_size,
};

/// Send files between your computers over the local network.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Where this device's identity and paired devices are kept
    #[arg(long, global = true, env = "PARA_SEND_HOME")]
    home: Option<PathBuf>,
    /// The name other devices see [default: this computer's name]
    #[arg(long, global = true, env = "PARA_SEND_NAME")]
    name: Option<String>,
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
    let missing = |what| io::Error::other(format!("this system has no {what} folder; give one"));
    let home = args.home.or_else(|| Some(dirs::data_dir()?.join("para-send"))).ok_or_else(|| missing("data"))?;
    let name = args.name.unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());
    // A Mac's name ends in the network's suffix, which helps nobody.
    let me = Arc::new(Identity::load(&home, name.trim_end_matches(".local").to_owned())?);
    let trust = Trust::new(&home);

    match args.command {
        Command::Receive { to, port } => {
            let destination = to.or_else(dirs::download_dir).ok_or_else(|| missing("downloads"))?;
            receive(me, trust, destination, port)
        }
        Command::List => {
            let paired = trust.all()?;
            for device in browse(LOOKING)?.iter().filter(|device| device.id != me.id) {
                let pairing = if paired.contains_key(&device.id) { "paired" } else { "" };
                println!("{}  {:8} {:7} {}", device.id.short(), device.os, pairing, device.name);
            }
            Ok(())
        }
        Command::Pair { device } => {
            let target = find(&device, &me, &trust)?;
            match pair(&me, &trust, &target, |peer, code| confirm(&same_code(peer, code)))? {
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
            let target = find(&device, &me, &trust)?;
            let mut progress = Progress::new(size);
            send(&me, &target, &found.sources, |done| progress.show(done))?;
            progress.finish();
            Ok(())
        }
        Command::Id => {
            println!("{}\n{}", me.name, me.id);
            Ok(())
        }
    }
}

fn receive(me: Arc<Identity>, trust: Trust, destination: PathBuf, port: u16) -> Result<(), Error> {
    // Another copy may have the usual port; discovery tells others which one this is.
    let listener =
        TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))?;
    let port = listener.local_addr()?.port();
    let _visible = announce(&me, port)?;
    println!("{} is receiving into {} (port {port})", me.name, destination.display());
    let receiver = Receiver {
        me,
        trust,
        destination,
        ask: Box::new(|question| {
            confirm(&match question {
                Question::SameCode { peer, code } => same_code(peer, code),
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
            Event::Progress { .. } => {}
            Event::Received { peer, items } => {
                items.iter().for_each(|item| println!("{} from {}", shown(item), peer.name));
            }
            Event::Failed { peer, error } => {
                eprintln!("{}: {error}", peer.map_or("a connection", |peer| &peer.name));
            }
        }),
    };
    Arc::new(receiver).serve(&listener)
}

fn find(device: &str, me: &Identity, trust: &Trust) -> Result<Target, Error> {
    let address = device.parse().ok().map(|ip| SocketAddr::new(ip, PORT));
    if let Some(address) = address {
        return Ok(Target { addresses: vec![address], expected: None });
    }
    if let Ok(addresses) = device.to_socket_addrs() {
        return Ok(Target { addresses: addresses.collect(), expected: None });
    }
    let mut found = browse(LOOKING)?;
    found.retain(|found| found.id != me.id);
    resolve(device, &found, &trust.all()?)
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

fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let step = (count.max(1).ilog10() / 3).min(4);
    format!("{:.*} {}", usize::from(step > 0), count as f64 / 1000f64.powi(step as i32), UNITS[step as usize])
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
