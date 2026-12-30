//! What one address may take of this computer and of the person at it. By address and not by device, as anyone can make
//! a new device id for every try.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

const MOST_CONNECTIONS: usize = 64;
const MOST_FROM_ONE: usize = 16;
/// Strangers' questions a person can be shown at once.
const MOST_QUESTIONS: usize = 4;
/// After this many times "no", an address may not ask again until it has been quiet for [`QUIET`].
const ENOUGH: u32 = 2;
const QUIET: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Limits(Mutex<HashMap<IpAddr, Guest>>);

struct Guest {
    connections: usize,
    is_asking: bool,
    refused: u32,
    last: Instant,
}

/// Room for one connection, given back when dropped.
pub struct Room<'a> {
    limits: &'a Limits,
    from: IpAddr,
}

impl Limits {
    /// `None` when `from`, or everyone together, has as many as there is room for.
    pub fn enter(&self, from: IpAddr) -> Option<Room<'_>> {
        let mut guests = self.guests();
        guests.retain(|_, guest| guest.connections > 0 || guest.last.elapsed() < QUIET);
        let all: usize = guests.values().map(|guest| guest.connections).sum();
        let guest = guests.entry(from).or_insert_with(|| Guest {
            connections: 0,
            is_asking: false,
            refused: 0,
            last: Instant::now(),
        });
        let fits = all < MOST_CONNECTIONS && guest.connections < MOST_FROM_ONE;
        fits.then(|| {
            guest.connections += 1;
            Room { limits: self, from }
        })
    }

    fn guests(&self) -> MutexGuard<'_, HashMap<IpAddr, Guest>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Room<'_> {
    /// Runs `ask`, unless this address has asked enough. `None` when it has.
    pub fn ask(&self, ask: impl FnOnce() -> bool) -> Option<bool> {
        let mut guests = self.limits.guests();
        let asking = guests.values().filter(|guest| guest.is_asking).count();
        let guest = guests.get_mut(&self.from)?;
        let had_enough = guest.refused >= ENOUGH && guest.last.elapsed() < QUIET;
        if guest.is_asking || had_enough || asking >= MOST_QUESTIONS {
            return None;
        }
        guest.is_asking = true;
        drop(guests);

        let yes = ask();
        if let Some(guest) = self.limits.guests().get_mut(&self.from) {
            guest.is_asking = false;
            guest.refused = if yes { 0 } else { guest.refused + 1 };
            guest.last = Instant::now();
        }
        Some(yes)
    }
}

impl Drop for Room<'_> {
    fn drop(&mut self) {
        if let Some(guest) = self.limits.guests().get_mut(&self.from) {
            guest.connections -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(last: u8) -> IpAddr {
        [10, 0, 0, last].into()
    }

    #[test]
    fn one_address_cannot_take_all_the_room() {
        let limits = Limits::default();
        let mut inside: Vec<_> = (0..MOST_FROM_ONE).filter_map(|_| limits.enter(address(1))).collect();
        assert_eq!(inside.len(), MOST_FROM_ONE);
        assert!(limits.enter(address(1)).is_none(), "the first has had its share");
        inside.pop();
        assert!(limits.enter(address(1)).is_some(), "room is given back");
        inside.extend(
            (2..=5)
                .flat_map(|last| (0..MOST_FROM_ONE).map(move |_| last))
                .filter_map(|last| limits.enter(address(last))),
        );
        assert_eq!(inside.len(), MOST_CONNECTIONS);
    }

    #[test]
    fn someone_told_no_stops_being_heard() {
        let limits = Limits::default();
        let (Some(pest), Some(friend)) = (limits.enter(address(1)), limits.enter(address(2))) else {
            panic!("there is room for two")
        };
        for (who, answer, expected) in [
            (&pest, false, Some(false)),
            (&pest, true, Some(true)),
            (&pest, false, Some(false)),
            (&pest, false, Some(false)),
            (&pest, true, None),
            (&friend, true, Some(true)),
        ] {
            assert_eq!(who.ask(|| answer), expected);
        }
        assert_eq!(friend.ask(|| friend.ask(|| true).is_none()), Some(true), "one question at a time");
    }
}
