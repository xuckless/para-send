//! What the command line and the app both need to know about the computer they are on.

use std::{
    env, io,
    net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket},
    path::PathBuf,
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};

use crate::Error;

/// Where the identity and the paired devices are kept, the same for every Para Send program. `PARA_SEND_HOME` moves it.
pub fn home() -> Result<PathBuf, Error> {
    let home = env::var_os("PARA_SEND_HOME").map(PathBuf::from).or_else(|| Some(dirs::data_dir()?.join("para-send")));
    Ok(home.ok_or_else(|| io::Error::other("this system has no data folder; set PARA_SEND_HOME"))?)
}

/// Where things are received unless the person says otherwise. `PARA_SEND_TO` moves it.
pub fn downloads() -> Result<PathBuf, Error> {
    let folder = env::var_os("PARA_SEND_TO").map(PathBuf::from).or_else(dirs::download_dir);
    Ok(folder.ok_or_else(|| io::Error::other("this system has no downloads folder"))?)
}

/// What others see. `PARA_SEND_NAME` changes it.
pub fn name() -> String {
    let name = env::var_os("PARA_SEND_NAME").unwrap_or_else(gethostname::gethostname);
    // A Mac's name ends in the network's suffix, which helps nobody.
    name.to_string_lossy().trim_end_matches(".local").to_owned()
}

/// Listens on `port`, or on any when something else has it: discovery tells others which one it is.
pub fn listen(port: u16) -> Result<TcpListener, Error> {
    let any = Ipv4Addr::UNSPECIFIED;
    Ok(TcpListener::bind((any, port)).or_else(|_| TcpListener::bind((any, 0)))?)
}

/// Where others can reach this computer, for adding it by address: the likeliest first.
pub fn addresses() -> Vec<Ipv4Addr> {
    let networks = if_addrs::get_if_addrs().unwrap_or_default();
    // The one that leads out of here. Choosing a way sends nothing, and the address is one nobody has (RFC 5737).
    let usual = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|socket| socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).and_then(|()| socket.local_addr()))
        .map(|address| address.ip());
    let mut addresses: Vec<_> = networks
        .iter()
        // Containers leave networks behind that nothing is on.
        .filter(|network| network.is_oper_up())
        .filter_map(|network| match network.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => Some(ip),
            _ => None,
        })
        .collect();
    addresses.sort_by_key(|ip| (usual.as_ref().ok() != Some(&IpAddr::V4(*ip)), !ip.is_private(), *ip));
    addresses.dedup();
    addresses
}

/// Whether `ip` is this computer, by any of its networks.
pub fn is_here(ip: IpAddr) -> bool {
    ip.is_loopback() || if_addrs::get_if_addrs().unwrap_or_default().iter().any(|network| network.ip() == ip)
}

/// What a device looks like. To add one: a row in [`FORMS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    Laptop,
    Desktop,
    Phone,
    Tablet,
}

const FORMS: [(Form, &str); 4] =
    [(Form::Laptop, "laptop"), (Form::Desktop, "desktop"), (Form::Phone, "phone"), (Form::Tablet, "tablet")];

impl Form {
    /// A computer with a battery is a laptop.
    pub(crate) fn of_this_computer() -> Self {
        static FORM: OnceLock<Form> = OnceLock::new();
        *FORM.get_or_init(|| {
            let batteries = starship_battery::Manager::new().and_then(|manager| manager.batteries());
            if batteries.is_ok_and(|mut found| found.next().is_some()) { Self::Laptop } else { Self::Desktop }
        })
    }

    pub(crate) fn word(self) -> &'static str {
        FORMS.iter().find(|(form, _)| *form == self).map_or("desktop", |(_, word)| word)
    }

    /// One from a newer version, which this one doesn't know, is drawn as a desktop.
    pub(crate) fn from_word(word: &str) -> Self {
        FORMS.iter().find(|(_, known)| *known == word).map_or(Self::Desktop, |(form, _)| *form)
    }
}
