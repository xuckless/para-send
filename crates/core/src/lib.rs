//! Para Send's engine: identity, discovery, pairing and transfers. It knows no UI: whoever embeds it answers its
//! [`Question`]s and shows its [`Event`]s.

mod discovery;
mod entries;
mod error;
mod identity;
mod limits;
mod link;
mod pair;
mod receive;
mod send;
pub mod store;
mod text;
pub mod this_computer;
mod trust;
mod wire;

pub use discovery::{Announcement, Found, Watch, announce, browse, resolve, watch};
pub use entries::{Collected, Entry, Kind, Source, collect, total_size};
pub use error::Error;
pub use identity::{DeviceId, Identity};
pub use limits::Limits;
pub use link::{ANSWER_WITHIN, Line, Peer, Stop, Target, meet};
pub use pair::pair;
pub use receive::{Accepts, Event, Question, Receiver};
pub use send::{send, send_text};
pub use text::{bytes, clean};
pub use this_computer::Form;
pub use trust::Trust;

/// Tried first when listening, so a device can be reached by address alone across a VPN.
pub const PORT: u16 = 53420;
