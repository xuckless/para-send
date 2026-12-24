//! Para Send's engine: identity, discovery, pairing and transfers. It knows no UI: whoever embeds it answers its
//! [`Question`]s and shows its [`Event`]s.

mod discovery;
mod entries;
mod error;
mod identity;
mod link;
mod pair;
mod receive;
mod send;
mod trust;
mod wire;

pub use discovery::{Announcement, Found, announce, browse, resolve};
pub use entries::{Collected, Entry, Kind, Source, collect, total_size};
pub use error::Error;
pub use identity::{DeviceId, Identity};
pub use link::{Peer, Target};
pub use pair::pair;
pub use receive::{Event, Question, Receiver};
pub use send::send;
pub use trust::Trust;
pub use wire::clean;

/// Tried first when listening, so a device can be reached by address alone across a VPN.
pub const PORT: u16 = 53420;
