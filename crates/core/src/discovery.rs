//! Finding devices with mDNS. Everything heard here is a claim; only a connection proves an id.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    net::{IpAddr, SocketAddr},
    thread,
    time::{Duration, Instant},
};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::{DeviceId, Error, Form, Identity, Target, clean, this_computer::is_here};

const SERVICE: &str = "_parasend._tcp.local.";

/// How often to look for networks joined or left. Looking costs the most of anything done at rest, so not the library's
/// 5 seconds.
const NETWORKS_CHECKED_EVERY_SECS: u32 = 30;

fn daemon() -> Result<ServiceDaemon, Error> {
    let daemon = ServiceDaemon::new()?;
    daemon.set_ip_check_interval(NETWORKS_CHECKED_EVERY_SECS)?;
    Ok(daemon)
}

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
    let (id, name) = (me.id.to_string(), me.name());
    let about = [
        ("id", id.as_str()),
        ("name", name.as_str()),
        ("os", std::env::consts::OS),
        ("form", Form::of_this_computer().word()),
    ];
    let service =
        ServiceInfo::new(SERVICE, &short, &format!("{short}.local."), "", port, &about[..])?.enable_addr_auto();
    let daemon = daemon()?;
    daemon.register(service)?;
    Ok(Announcement(daemon))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: DeviceId,
    pub name: String,
    pub os: String,
    pub form: Form,
    pub addresses: Vec<SocketAddr>,
}

/// Who is there, kept up to date for as long as this lives.
pub struct Watch(ServiceDaemon);

impl Drop for Watch {
    fn drop(&mut self) {
        // Ends the thread too: its events stop. Failing means the daemon is already gone.
        let _ = self.0.shutdown();
    }
}

/// Calls `changed` with everyone who is there, from its own thread, each time that changes.
pub fn watch(changed: impl Fn(Vec<Found>) + Send + 'static) -> Result<Watch, Error> {
    let daemon = daemon()?;
    let events = daemon.browse(SERVICE)?;
    thread::Builder::new().spawn(move || {
        let mut there = BTreeMap::new();
        for event in events {
            let before = there.clone();
            hear(&mut there, event);
            if there != before {
                changed(devices(there.clone()));
            }
        }
    })?;
    Ok(Watch(daemon))
}

/// Listens for `time` and returns who is there.
pub fn browse(time: Duration) -> Result<Vec<Found>, Error> {
    let end = Instant::now() + time;
    let daemon = daemon()?;
    let events = daemon.browse(SERVICE)?;
    let mut there = BTreeMap::new();
    while let Ok(event) = events.recv_deadline(end) {
        hear(&mut there, event);
    }
    daemon.shutdown()?;
    Ok(devices(there))
}

/// One device for each id, however many announcements carry it: it may have restarted, or someone may be copying it.
/// A connection tells which address is really the device's.
fn devices(there: BTreeMap<String, Found>) -> Vec<Found> {
    let mut devices = BTreeMap::<DeviceId, Found>::new();
    for found in there.into_values() {
        match devices.entry(found.id) {
            Entry::Vacant(place) => {
                place.insert(found);
            }
            Entry::Occupied(mut known) => known.get_mut().addresses.extend(found.addresses),
        }
    }
    devices.into_values().collect()
}

/// Updates who is there, by the name their announcement has.
fn hear(there: &mut BTreeMap<String, Found>, event: ServiceEvent) {
    match event {
        ServiceEvent::ServiceResolved(service) => {
            let says = |key| service.get_property_val_str(key).unwrap_or_default();
            let Ok(id) = says("id").parse() else { return };
            let port = service.get_port();
            let mut addresses: Vec<_> =
                service.get_addresses_v4().into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
            addresses.sort();
            if is_all_here(&addresses, is_here) {
                there.remove(service.get_fullname());
                return;
            }
            let found = Found {
                id,
                name: clean(says("name")),
                os: clean(says("os")),
                form: Form::from_word(says("form")),
                addresses,
            };
            there.insert(service.get_fullname().to_owned(), found);
        }
        ServiceEvent::ServiceRemoved(_, name) => {
            there.remove(&name);
        }
        _ => {}
    }
}

/// Whether what has these addresses is on this computer, so not another device. One of them being ours is not enough:
/// every computer with containers has the same few addresses for them.
fn is_all_here(addresses: &[SocketAddr], is_here: fn(IpAddr) -> bool) -> bool {
    !addresses.is_empty() && addresses.iter().all(|address| is_here(address.ip()))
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
    fn announcements_of_one_id_are_one_device() {
        let found = |digit: &str, port: u16| Found {
            id: digit.repeat(64).parse().unwrap(),
            name: "Laptop".into(),
            os: String::new(),
            form: Form::Laptop,
            addresses: vec![([10, 0, 0, 1], port).into()],
        };
        let there = [("x", found("a", 1)), ("x (2)", found("a", 2)), ("y", found("b", 3))];
        let devices = devices(there.map(|(name, found)| (name.to_owned(), found)).into());
        let ports: Vec<Vec<_>> =
            devices.iter().map(|one| one.addresses.iter().map(SocketAddr::port).collect()).collect();
        assert_eq!(ports, [vec![1, 2], vec![3]]);
    }

    #[test]
    fn what_is_on_this_computer_is_no_other_device() {
        let (ours, containers, theirs) = ([10, 0, 0, 1], [172, 17, 0, 1], [10, 0, 0, 2]);
        for (name, addresses, expected) in [
            ("another copy here", vec![ours, containers], true),
            ("another computer", vec![theirs], false),
            ("another computer with containers", vec![containers, theirs], false),
            ("no address yet", vec![], false),
        ] {
            let addresses: Vec<_> = addresses.into_iter().map(|ip| SocketAddr::from((ip, 1))).collect();
            let is_here = |ip: IpAddr| ip == IpAddr::from([10, 0, 0, 1]) || ip == IpAddr::from([172, 17, 0, 1]);
            assert_eq!(is_all_here(&addresses, is_here), expected, "{name}");
        }
    }

    #[test]
    fn a_name_means_the_paired_device_first() {
        let id = |digit: &str| digit.repeat(64).parse::<DeviceId>().unwrap();
        let device = |digit, name: &str| Found {
            id: id(digit),
            name: name.into(),
            os: String::new(),
            form: Form::Laptop,
            addresses: vec![],
        };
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
