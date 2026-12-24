//! Finding devices with mDNS. Everything heard here is a claim; only a connection proves an id.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::{DeviceId, Error, Identity, Target, wire::clean};

const SERVICE: &str = "_parasend._tcp.local.";

/// This device is visible to others for as long as this lives.
pub struct Announcement(ServiceDaemon);

impl Drop for Announcement {
    fn drop(&mut self) {
        // Says goodbye on the way out. Failing means the daemon is already gone.
        if let Ok(stopped) = self.0.shutdown() {
            let _ = stopped.recv_timeout(Duration::from_secs(1));
        }
    }
}

pub fn announce(me: &Identity, port: u16) -> Result<Announcement, Error> {
    let short = me.id.short();
    let id = me.id.to_string();
    let about = [("id", id.as_str()), ("name", &me.name), ("os", std::env::consts::OS)];
    let service =
        ServiceInfo::new(SERVICE, &short, &format!("{short}.local."), "", port, &about[..])?.enable_addr_auto();
    let daemon = ServiceDaemon::new()?;
    daemon.register(service)?;
    Ok(Announcement(daemon))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: DeviceId,
    pub name: String,
    pub os: String,
    pub addresses: Vec<SocketAddr>,
}

/// Listens for `time` and returns who is there.
pub fn browse(time: Duration) -> Result<Vec<Found>, Error> {
    let end = Instant::now() + time;
    let daemon = ServiceDaemon::new()?;
    let events = daemon.browse(SERVICE)?;
    let mut found = BTreeMap::new();
    while let Ok(event) = events.recv_deadline(end) {
        let ServiceEvent::ServiceResolved(service) = event else { continue };
        let says = |key| service.get_property_val_str(key).unwrap_or_default();
        let Ok(id) = says("id").parse() else { continue };
        let port = service.get_port();
        let addresses = service.get_addresses_v4().into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
        found.insert(id, Found { id, name: clean(says("name")), os: clean(says("os")), addresses });
    }
    daemon.shutdown()?;
    Ok(found.into_values().collect())
}

/// Which device the person means by `wanted`: a name, or the start of an id. A paired device's name means that device
/// and no other, so nobody can take its place by using its name while it is away.
pub fn resolve(wanted: &str, found: &[Found], paired: &BTreeMap<DeviceId, String>) -> Result<Target, Error> {
    let is_wanted = |id: &DeviceId, name: &str| {
        name.eq_ignore_ascii_case(wanted) || (wanted.len() >= 6 && id.to_string().starts_with(&wanted.to_lowercase()))
    };
    let known: Vec<_> = paired.iter().filter(|(id, name)| is_wanted(id, name)).map(|(id, _)| *id).collect();
    let mut matches = found.iter().filter(|device| match &known[..] {
        [] => is_wanted(&device.id, &device.name),
        known => known.contains(&device.id),
    });
    match (matches.next(), matches.next()) {
        (Some(device), None) => Ok(Target { addresses: device.addresses.clone(), expected: Some(device.id) }),
        (None, _) => Err(Error::NotFound(wanted.to_owned())),
        (Some(_), Some(_)) => Err(Error::Ambiguous(wanted.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_means_the_paired_device_first() {
        let id = |digit: &str| digit.repeat(64).parse::<DeviceId>().unwrap();
        let device =
            |digit, name: &str| Found { id: id(digit), name: name.into(), os: String::new(), addresses: vec![] };
        let (a, b) = (device("a", "Laptop"), device("b", "Laptop"));
        let none = BTreeMap::new();
        let paired_a = BTreeMap::from([(id("a"), "Laptop".to_owned())]);
        for (name, wanted, found, paired, expected) in [
            ("by name, any case", "laptop", vec![a.clone()], &none, Ok("a")),
            ("by start of id", "BBBBBB", vec![a.clone(), b.clone()], &none, Ok("b")),
            ("too little of an id", "bbbbb", vec![b.clone()], &none, Err("NotFound")),
            ("nobody there", "laptop", vec![], &none, Err("NotFound")),
            ("two strangers", "laptop", vec![a.clone(), b.clone()], &none, Err("Ambiguous")),
            ("paired beside an impostor", "laptop", vec![a, b.clone()], &paired_a, Ok("a")),
            ("impostor while the paired one is away", "laptop", vec![b], &paired_a, Err("NotFound")),
        ] {
            match (resolve(wanted, &found, paired), expected) {
                (Ok(target), Ok(digit)) => assert_eq!(target.expected, Some(id(digit)), "{name}"),
                (Err(error), Err(kind)) => assert!(format!("{error:?}").starts_with(kind), "{name}: {error:?}"),
                (got, _) => panic!("{name}: {got:?}"),
            }
        }
    }
}
