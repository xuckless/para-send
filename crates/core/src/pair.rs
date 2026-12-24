//! Pairing: two people check that both screens show the same six digits.
//!
//! The caller commits to a nonce before it sees the other's, so someone in the middle gets one guess at a matching
//! code instead of being able to search for one.

use crate::{
    DeviceId, Error, Identity, Peer, Stop, Target, Trust,
    link::{Line, Link, Stream},
    wire::{Request, read_message, write_message},
};

/// Pairs with the device at `target`. `same` shows the code and answers whether the other screen shows it too.
/// `Ok(None)` when either person said no.
pub fn pair(
    me: &Identity,
    trust: &Trust,
    target: &Target,
    stop: &Stop,
    same: impl FnOnce(&Peer, &str, &Line) -> bool,
) -> Result<Option<Peer>, Error> {
    stop.explain(|| {
        let mut link = Link::connect(me, target, stop)?;
        let mine = nonce()?;
        write_message(&mut link.stream, &Request::Pair { commitment: commit(&mine) })?;
        let theirs: [u8; 32] = read_message(&mut link.stream)?;
        write_message(&mut link.stream, &mine)?;
        let code = code([&me.id, &link.peer.id], [&mine, &theirs]);
        let said = same(&link.peer, &code, &Line(&link.tcp));
        settle(&mut link, trust, said).map(|paired| paired.then_some(link.peer))
    })
}

/// The other side of [`pair`], after the caller's commitment has arrived.
pub(crate) fn answer(
    me: &Identity,
    trust: &Trust,
    link: &mut Link,
    commitment: [u8; 32],
    same: impl FnOnce(&Peer, &str, &Line) -> bool,
) -> Result<bool, Error> {
    let mine = nonce()?;
    write_message(&mut link.stream, &mine)?;
    let theirs: [u8; 32] = read_message(&mut link.stream)?;
    if commit(&theirs) != commitment {
        return Err(Error::BrokenCommitment);
    }
    let code = code([&link.peer.id, &me.id], [&theirs, &mine]);
    let said = same(&link.peer, &code, &Line(&link.tcp));
    settle(link, trust, said)
}

/// Tells the other side what the person here said, and trusts it only if both said yes.
fn settle(link: &mut Link, trust: &Trust, said: bool) -> Result<bool, Error> {
    let stream: &mut dyn Stream = &mut *link.stream;
    // Someone who said no hangs up at once, which can arrive as a lost connection on either: only a yes is a yes.
    let told = write_message(stream, &said).is_ok();
    let paired = said && told && matches!(read_message(stream), Ok(true));
    if paired {
        trust.add(&link.peer)?;
    }
    Ok(paired)
}

fn nonce() -> Result<[u8; 32], Error> {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(std::io::Error::from)?;
    Ok(nonce)
}

fn commit(nonce: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key("para-send 1 pairing commitment", nonce)
}

/// Caller first in both, so the two sides compute the same thing.
fn code(ids: [&DeviceId; 2], nonces: [&[u8; 32]; 2]) -> String {
    let all = [ids[0].as_bytes(), ids[1].as_bytes(), nonces[0], nonces[1]].map(|part| &part[..]).concat();
    let digest = blake3::derive_key("para-send 1 pairing code", &all);
    let number = digest[..8].iter().fold(0u64, |number, byte| number << 8 | u64::from(*byte));
    format!("{:06}", number % 1_000_000)
}
