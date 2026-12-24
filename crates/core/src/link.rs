//! One encrypted connection to one device, whose id is proven before anything else is said.

use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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
    DeviceId, Error, Identity, clean,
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

/// The device at the other end. The id is proven; the name and OS are only what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub id: DeviceId,
    pub name: String,
    pub os: String,
}

/// Where to connect, and who must answer there.
#[derive(Clone, Debug)]
pub struct Target {
    pub addresses: Vec<SocketAddr>,
    /// `None` when the person gave only an address.
    pub expected: Option<DeviceId>,
}

/// Ends one request from another thread, whatever it is waiting for.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<Mutex<Stopping>>);

#[derive(Debug, Default)]
enum Stopping {
    #[default]
    NotConnected,
    Connected(TcpStream),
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

    fn watch(&self, tcp: &TcpStream) -> Result<(), Error> {
        let mut state = self.state();
        if matches!(*state, Stopping::Stopped) {
            return Err(Error::Stopped);
        }
        *state = Stopping::Connected(tcp.try_clone()?);
        Ok(())
    }

    /// Runs a request, then lets go of its connection, and says who ended it when it ended early.
    pub(crate) fn explain<T>(&self, request: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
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

pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub(crate) struct Link {
    pub stream: Box<dyn Stream>,
    pub peer: Peer,
}

impl Link {
    pub fn connect(me: &Identity, target: &Target, stop: &Stop) -> Result<Self, Error> {
        let mut last = Error::from(io::Error::from(io::ErrorKind::AddrNotAvailable));
        for address in &target.addresses {
            let tcp = match TcpStream::connect_timeout(address, CONNECTING) {
                Ok(tcp) => tcp,
                Err(error) => {
                    last = error.into();
                    continue;
                }
            };
            stop.watch(&tcp)?;
            // Someone else may answer at one of its addresses. Nothing has been asked yet, so the next one is safe.
            match Self::greet_as_caller(me, tcp, target.expected) {
                Ok(link) => return Ok(link),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    fn greet_as_caller(me: &Identity, mut tcp: TcpStream, expected: Option<DeviceId>) -> Result<Self, Error> {
        prepare(&tcp)?;
        let any = Arc::new(AnyDevice(rustls::crypto::aws_lc_rs::default_provider().into()));
        let mut config = ClientConfig::builder_with_provider(any.0.clone())
            .with_protocol_versions(&[&TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(any)
            .with_client_auth_cert(vec![me.certificate.clone()], me.key.clone_key())?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.enable_sni = false;
        let name = ServerName::IpAddress(tcp.peer_addr()?.ip().into());
        let mut tls = ClientConnection::new(config.into(), name)?;
        while tls.is_handshaking() {
            tls.complete_io(&mut tcp)?;
        }
        let id = proven_id(tls.peer_certificates())?;
        // Before the first message, so a device in the wrong place learns nothing.
        if let Some(expected) = expected.filter(|expected| *expected != id) {
            return Err(Error::WrongDevice { expected, found: id });
        }
        let timeouts = tcp.try_clone()?;
        Self::hello(me, Box::new(StreamOwned::new(tls, tcp)), id, &timeouts)
    }

    pub fn accept(me: &Identity, mut tcp: TcpStream, stop: &Stop) -> Result<Self, Error> {
        stop.watch(&tcp)?;
        prepare(&tcp)?;
        let any = Arc::new(AnyDevice(rustls::crypto::aws_lc_rs::default_provider().into()));
        let mut config = ServerConfig::builder_with_provider(any.0.clone())
            .with_protocol_versions(&[&TLS13])?
            .with_client_cert_verifier(any)
            .with_single_cert(vec![me.certificate.clone()], me.key.clone_key())?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.send_tls13_tickets = 0;
        let mut tls = ServerConnection::new(config.into())?;
        while tls.is_handshaking() {
            tls.complete_io(&mut tcp)?;
        }
        let id = proven_id(tls.peer_certificates())?;
        let timeouts = tcp.try_clone()?;
        Self::hello(me, Box::new(StreamOwned::new(tls, tcp)), id, &timeouts)
    }

    fn hello(me: &Identity, mut stream: Box<dyn Stream>, id: DeviceId, tcp: &TcpStream) -> Result<Self, Error> {
        write_message(&mut stream, &Hello { name: me.name.clone(), os: std::env::consts::OS.to_owned() })?;
        let hello: Hello = read_message(&mut stream)?;
        set_timeouts(tcp, WORKING)?;
        Ok(Self { stream, peer: Peer { id, name: clean(&hello.name), os: clean(&hello.os) } })
    }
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
