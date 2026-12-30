use std::path::PathBuf;

use crate::DeviceId;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("could not reach it; is it awake, on this network, and running Para Send? ({0})")]
    Unreachable(std::io::Error),
    #[error("could not agree on a secure connection: {0}")]
    Tls(#[from] rustls::Error),
    #[error("could not create this device's certificate: {0}")]
    Certificate(#[from] rcgen::Error),
    #[error("{0} is damaged; delete it to start over")]
    Damaged(PathBuf),
    #[error("discovery failed: {0}")]
    Discovery(#[from] mdns_sd::Error),
    #[error("the other device sent something this version doesn't understand: {0}")]
    Protocol(#[from] serde_json::Error),
    #[error("too much for one message; send fewer files at a time, or zip them first")]
    MessageTooLong,
    #[error("the other device didn't prove who it is")]
    NoCertificate,
    #[error("expected device {expected}, but {found} answered; not sending")]
    WrongDevice { expected: DeviceId, found: DeviceId },
    #[error("that is this same computer")]
    Myself,
    #[error("the pairing code was not made fairly; someone may be in the middle")]
    BrokenCommitment,
    #[error("no device called \"{0}\" was found; is it on this network, with Para Send receiving?")]
    NotFound(String),
    #[error("several devices match \"{0}\"; use the id shown by `list`")]
    Ambiguous(String),
    #[error("the other device declined")]
    Declined,
    #[error("the other device can't take it: {0}")]
    Refused(String),
    #[error("stopped")]
    Stopped,
    #[error("the other device stopped, or the connection was lost; send again to carry on from here")]
    HungUp,
    #[error("not enough space: {needed} bytes needed, {free} free")]
    NoSpace { needed: u64, free: u64 },
    #[error("the folder things are saved to is gone; choose another in the settings")]
    NoFolder,
    #[error("too many requests at once; try again in a minute")]
    Busy,
    #[error("the other device wants to resume from an impossible place")]
    BadResume,
    #[error("two of the things to send are both called \"{0}\"; rename one or send them separately")]
    SameName(String),
    #[error("{0} has no name to send it under")]
    NoName(PathBuf),
    #[error("{0} changed while it was being sent; send it again")]
    Changed(PathBuf),
    #[error("these files arrived damaged; send again to repeat just those: {}", .0.join(", "))]
    ArrivedDamaged(Vec<String>),
    #[error("refused a file list with an unsafe or impossible name: {0:?}")]
    UnsafePath(String),
    #[error("refused a file list whose sizes make no sense")]
    ImpossibleSize,
    #[error("this same transfer is already running")]
    AlreadyRunning,
}
