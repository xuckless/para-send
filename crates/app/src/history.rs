//! What was sent and received, newest first.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use para_send_core::DeviceId;
use rust_i18n::t;
use serde::{Deserialize, Serialize};

/// Enough to find last month's file; not a log of a life.
pub const KEPT: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub at: SystemTime,
    pub device: String,
    #[serde(default)]
    pub id: Option<DeviceId>,
    pub title: String,
    pub way: Way,
    /// Where the things received were put, or the things sent were.
    pub items: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Way {
    Sent,
    Received,
}

/// `5 min ago`.
pub fn ago(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    let words = match (minutes, minutes / 60, minutes / 60 / 24) {
        (0, ..) => t!("ago.now"),
        (minutes, 0, _) => t!("ago.minutes", n = minutes),
        (_, hours, 0) => t!("ago.hours", n = hours),
        (.., 1) => t!("ago.yesterday"),
        (.., days) => t!("ago.days", n = days),
    };
    words.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_speech() {
        for (seconds, expected) in [
            (59, "just now"),
            (60, "1 min ago"),
            (3599, "59 min ago"),
            (3600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "yesterday"),
            (172_800, "2 days ago"),
        ] {
            assert_eq!(ago(Duration::from_secs(seconds)), expected);
        }
    }
}
