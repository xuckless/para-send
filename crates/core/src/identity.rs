use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::Path,
    str::FromStr,
    sync::{Mutex, PoisonError},
};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde::{Deserialize, Serialize};

use crate::Error;

/// Who a device is: the SHA-256 of its certificate, which it proves it owns on every connection.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct DeviceId([u8; 32]);

impl DeviceId {
    pub(crate) fn of(certificate: &CertificateDer) -> Self {
        let mut id = [0; 32];
        id.copy_from_slice(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificate).as_ref());
        Self(id)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Enough to tell devices apart on screen, never to decide trust.
    pub fn short(&self) -> String {
        self.to_string()[..12].to_owned()
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl FromStr for DeviceId {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // blake3's hash is also 32 bytes, and its hex parser is strict and already here.
        blake3::Hash::from_hex(text).map(|hash| Self(*hash.as_bytes())).map_err(|_| "a device id is 64 hex digits")
    }
}

impl From<DeviceId> for String {
    fn from(id: DeviceId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for DeviceId {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// This device: its certificate, its key, and the name it shows to others.
pub struct Identity {
    pub id: DeviceId,
    name: Mutex<String>,
    pub(crate) certificate: CertificateDer<'static>,
    pub(crate) key: PrivateKeyDer<'static>,
}

impl Identity {
    /// Reads the identity kept in `dir`, making one the first time.
    pub fn load(dir: &Path, name: String) -> Result<Self, Error> {
        let path = dir.join("identity.pem");
        let pem = match fs::read(&path) {
            Ok(pem) => pem,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let made = rcgen::generate_simple_self_signed(vec!["para-send".to_owned()])?;
                let pem = made.cert.pem() + &made.signing_key.serialize_pem();
                fs::create_dir_all(dir)?;
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                options.open(&path)?.write_all(pem.as_bytes())?;
                pem.into_bytes()
            }
            Err(error) => return Err(error.into()),
        };
        let certificate = CertificateDer::from_pem_slice(&pem).map_err(|_| Error::Damaged(path.clone()))?;
        let key = PrivateKeyDer::from_pem_slice(&pem).map_err(|_| Error::Damaged(path))?;
        Ok(Self { id: DeviceId::of(&certificate), name: Mutex::new(name), certificate, key })
    }

    pub fn name(&self) -> String {
        self.name.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// From the next connection on. Those who only heard it announced need a new announcement.
    pub fn set_name(&self, name: String) {
        *self.name.lock().unwrap_or_else(PoisonError::into_inner) = name;
    }
}
