use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::{DeviceId, Error, Peer, store};

/// The devices this one is paired with, by id. Read from disk each time, so pairing in one process counts at once in
/// another that is already receiving.
#[derive(Clone)]
pub struct Trust {
    path: PathBuf,
}

impl Trust {
    pub fn new(dir: &Path) -> Self {
        Self { path: dir.join("paired.json") }
    }

    pub fn all(&self) -> Result<BTreeMap<DeviceId, String>, Error> {
        store::read(&self.path)
    }

    pub(crate) fn add(&self, peer: &Peer) -> Result<(), Error> {
        let mut all = self.all()?;
        all.insert(peer.id, peer.name.clone());
        store::write(&self.path, &all)
    }

    /// It is a stranger from now on, and asked about. It isn't told.
    pub fn forget(&self, id: &DeviceId) -> Result<(), Error> {
        let mut all = self.all()?;
        all.remove(id);
        store::write(&self.path, &all)
    }
}
