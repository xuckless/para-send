//! One encrypted connection to one device, whose id is proven before anything else is said.

use std::{
    io::{self, IoSlice, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs as _},
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};

use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
    version::TLS13,
};

use crate::{
    DeviceId, Error, Form, Identity, PORT, clean,
    wire::{Hello, read_message, write_message},
};

const ALPN: &[u8] = b"parasend/1";
const CONNECTING: Duration = Duration::from_secs(3);
/// A stranger that connects and says nothing is dropped after this.
const GREETING: Duration = Duration::from_secs(10);
/// Long enough for a person to answer a question, or for a disk to re-read a large partial file before resuming.
const WORKING: Duration = Duration::from_secs(300);
/// How long a person has to answer before the other side stops waiting for it.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(280);

/// A device has a few addresses. More than this is someone making us knock on doors.
const MOST_ADDRESSES: usize = 16;

/// The device at the other end. The id is proven; the rest is only what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub id: DeviceId,
    pub name: String,
    pub os: String,
    pub form: Form,
}

/// The connection to a device whose question a person is thinking about.
pub struct Line<'a>(pub &'a TcpStream);

impl Line<'_> {
    /// Whether it still waits for the answer.
    pub fn is_open(&self) -> bool {
        // Nothing else uses the connection while its thread asks.
        let _ = self.0.set_nonblocking(true);
        let there = self.0.peek(&mut [0]);
        let _ = self.0.set_nonblocking(false);
        match there {
            Ok(count) => count > 0,
            Err(error) => error.kind() == io::ErrorKind::WouldBlock,
        }
    }
}

/// Where to connect, and who must answer there.
#[derive(Clone, Debug)]
pub struct Target {
    pub addresses: Vec<SocketAddr>,
    /// `None` when the person gave only an address.
    pub expected: Option<DeviceId>,
}

impl Target {
    /// Whoever is at an address written by a person: `10.0.0.5`, `studio.example` or either with `:port`. Asking the
    /// network for a name's address can take a while.
    pub fn at(address: &str) -> Option<Self> {
        let address = address.trim();
        let found = match address.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, PORT)],
            Err(_) => match address.to_socket_addrs().or_else(|_| (address, PORT).to_socket_addrs()) {
                Ok(found) => found.collect(),
                Err(_) => return None,
            },
        };
        Some(Self { addresses: found, expected: None })
    }
}

/// A connection used from several places at once. It is shared, not copied with `try_clone`: Windows can take a copy made
/// right after connecting for one that isn't connected, and then refuses to end it.
#[derive(Clone, Debug)]
pub struct Wire(Arc<TcpStream>);

impl Deref for Wire {
    type Target = TcpStream;

    fn deref(&self) -> &TcpStream {
        &self.0
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buffer)
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&*self.0).write(bytes)
    }

    /// What TLS sends with: many records in one go.
    fn write_vectored(&mut self, bytes: &[IoSlice]) -> io::Result<usize> {
        (&*self.0).write_vectored(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// Ends one request from another thread, whatever it is waiting for.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<Mutex<Stopping>>);

#[derive(Debug, Default)]
enum Stopping {
    #[default]
    NotConnected,
    Connected(Wire),
    Stopped,
}

impl Stop {
    pub fn stop(&self) {
        let before = std::mem::replace(&mut *self.state(), Stopping::Stopped);
        if let Stopping::Connected(tcp) = before {
            // Wakes the thread blocked on it. Already closed is as good.
            let _ = tcp.shutdown(Shutdown::Both);
        }
    }

    pub fn is_stopped(&self) -> bool {
        matches!(*self.state(), Stopping::Stopped)
    }

    fn watch(&self, tcp: &Wire) -> Result<(), Error> {
        let mut state = self.state();
        if matches!(*state, Stopping::Stopped) {
            return Err(Error::Stopped);
        }
        *state = Stopping::Connected(tcp.clone());
        Ok(())
    }

    /// Runs a request, then lets go of its connection, and says who ended it when it ended early.
    pub fn explain<T>(&self, request: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, UnexpectedEof};
        let done = request();
        let mut state = self.state();
        if matches!(*state, Stopping::Connected(_)) {
            *state = Stopping::NotConnected;
        }
        done.map_err(|error| match error {
            _ if matches!(*state, Stopping::Stopped) => Error::Stopped,
            Error::Io(cause)
                if matches!(
                    cause.kind(),
                    BrokenPipe | ConnectionAborted | ConnectionReset | NotConnected | UnexpectedEof
                ) =>
            {
                Error::HungUp
            }
            other => other,
        })
    }

    fn state(&self) -> MutexGuard<'_, Stopping> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub(crate) struct Link {
    pub stream: Box<dyn Stream>,
    pub peer: Peer,
    pub tcp: Wire,
}

impl Link {
    pub fn connect(me: &Identity, target: &Target, stop: &Stop) -> Result<Self, Error> {
        dial(me, target, stop, Some(ALPN), |proven| Self::hello(me, proven))
    }

    pub fn accept(me: &Identity, tcp: TcpStream, stop: &Stop) -> Result<Self, Error> {
        Self::hello(me, admit(me, tcp, stop, Some(ALPN))?)
    }

    fn hello(me: &Identity, Proven { mut stream, id, tcp }: Proven) -> Result<Self, Error> {
        let form = Form::of_this_computer().word().to_owned();
        write_message(&mut stream, &Hello { name: me.name(), os: std::env::consts::OS.to_owned(), form })?;
        let hello: Hello = read_message(&mut stream)?;
        set_timeouts(&tcp, WORKING)?;
        let peer = Peer { id, name: clean(&hello.name), os: clean(&hello.os), form: Form::from_word(&hello.form) };
        Ok(Self { stream, peer, tcp })
    }
}

/// An encrypted connection to a device that has proven its id, on which nothing has been said yet. It gives up on a
/// silence of [`GREETING`] until told to wait longer.
pub struct Proven {
    pub stream: Box<dyn Stream>,
    pub id: DeviceId,
    pub tcp: Wire,
}

/// Connects to the first of `target`'s addresses where the expected device answers and `begin` goes well.
pub fn dial<T>(
    me: &Identity,
    target: &Target,
    stop: &Stop,
    alpn: Option<&[u8]>,
    begin: impl Fn(Proven) -> Result<T, Error>,
) -> Result<T, Error> {
    // All at once: a computer has addresses that lead nowhere from here, and each would take its time to say so.
    let (tell, answers) = mpsc::channel();
    for address in target.addresses.iter().copied().take(MOST_ADDRESSES) {
        let tell = tell.clone();
        thread::Builder::new().spawn(move || tell.send(TcpStream::connect_timeout(&address, CONNECTING)))?;
    }
    drop(tell);
    let mut unreachable = io::ErrorKind::AddrNotAvailable.into();
    let mut refused = None;
    for answer in answers {
        let tcp = match answer {
            Ok(tcp) => Wire(Arc::new(tcp)),
            Err(error) => {
                unreachable = error;
                continue;
            }
        };
        stop.watch(&tcp)?;
        // Someone else may answer at one of its addresses. Nothing has been asked yet, so the next one is safe.
        match greet(me, tcp, target.expected, alpn).and_then(&begin) {
            Ok(begun) => return Ok(begun),
            Err(error) => refused = Some(error),
        }
    }
    Err(refused.unwrap_or(Error::Unreachable(unreachable)))
}

fn greet(me: &Identity, mut tcp: Wire, expected: Option<DeviceId>, alpn: Option<&[u8]>) -> Result<Proven, Error> {
    prepare(&tcp)?;
    let any = Arc::new(AnyDevice(rustls::crypto::aws_lc_rs::default_provider().into()));
    let mut config = ClientConfig::builder_with_provider(any.0.clone())
        .with_protocol_versions(&[&TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(any)
        .with_client_auth_cert(vec![me.certificate.clone()], me.key.clone_key())?;
    config.alpn_protocols = alpn.map(<[u8]>::to_vec).into_iter().collect();
    config.enable_sni = false;
    let name = ServerName::IpAddress(tcp.peer_addr()?.ip().into());
    let mut tls = ClientConnection::new(config.into(), name)?;
    while tls.is_handshaking() {
        tls.complete_io(&mut tcp)?;
    }
    let id = proven_id(tls.peer_certificates())?;
    if id == me.id {
        return Err(Error::Myself);
    }
    // Before the first message, so a device in the wrong place learns nothing.
    if let Some(expected) = expected.filter(|expected| *expected != id) {
        return Err(Error::WrongDevice { expected, found: id });
    }
    let same = tcp.clone();
    Ok(Proven { stream: Box::new(StreamOwned::new(tls, tcp)), id, tcp: same })
}

/// The other end of [`dial`].
pub fn admit(me: &Identity, tcp: TcpStream, stop: &Stop, alpn: Option<&[u8]>) -> Result<Proven, Error> {
    let mut tcp = Wire(Arc::new(tcp));
    stop.watch(&tcp)?;
    prepare(&tcp)?;
    let any = Arc::new(AnyDevice(rustls::crypto::aws_lc_rs::default_provider().into()));
    let mut config = ServerConfig::builder_with_provider(any.0.clone())
        .with_protocol_versions(&[&TLS13])?
        .with_client_cert_verifier(any)
        .with_single_cert(vec![me.certificate.clone()], me.key.clone_key())?;
    config.alpn_protocols = alpn.map(<[u8]>::to_vec).into_iter().collect();
    config.send_tls13_tickets = 0;
    let mut tls = ServerConnection::new(config.into())?;
    while tls.is_handshaking() {
        tls.complete_io(&mut tcp)?;
    }
    let id = proven_id(tls.peer_certificates())?;
    let same = tcp.clone();
    Ok(Proven { stream: Box::new(StreamOwned::new(tls, tcp)), id, tcp: same })
}

/// Who is at `target`. Asks nothing of the person there.
pub fn meet(me: &Identity, target: &Target) -> Result<Peer, Error> {
    Link::connect(me, target, &Stop::default()).map(|link| link.peer)
}

fn prepare(tcp: &TcpStream) -> io::Result<()> {
    tcp.set_nodelay(true)?;
    set_timeouts(tcp, GREETING)
}

fn set_timeouts(tcp: &TcpStream, limit: Duration) -> io::Result<()> {
    tcp.set_read_timeout(Some(limit))?;
    tcp.set_write_timeout(Some(limit))
}

fn proven_id(certificates: Option<&[CertificateDer]>) -> Result<DeviceId, Error> {
    certificates.and_then(<[_]>::first).map(DeviceId::of).ok_or(Error::NoCertificate)
}

/// Accepts any certificate but checks that the other side holds its key. Whether that device is trusted is decided
/// afterwards, by its id: there is no authority to ask.
#[derive(Debug)]
struct AnyDevice(Arc<CryptoProvider>);

/// Both verifier traits want these same three methods.
macro_rules! check_signatures {
    () => {
        fn verify_tls12_signature(
            &self,
            message: &[u8],
            certificate: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            verify_tls12_signature(message, certificate, signature, &self.0.signature_verification_algorithms)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            certificate: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            verify_tls13_signature(message, certificate, signature, &self.0.signature_verification_algorithms)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    };
}

impl ServerCertVerifier for AnyDevice {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    check_signatures!();
}

impl ClientCertVerifier for AnyDevice {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    check_signatures!();
}
