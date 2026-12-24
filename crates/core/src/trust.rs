use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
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
        self.change(|all| all.insert(peer.id, peer.name.clone()))
    }

    /// It is a stranger from now on, and asked about. It isn't told.
    pub fn forget(&self, id: &DeviceId) -> Result<(), Error> {
        self.change(|all| all.remove(id))
    }

    fn change<T>(&self, change: impl FnOnce(&mut BTreeMap<DeviceId, String>) -> T) -> Result<(), Error> {
        /// Two connections can pair at once, and neither may lose the other's.
        static CHANGING: Mutex<()> = Mutex::new(());
        let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = self.all()?;
        change(&mut all);
        store::write(&self.path, &all)
    }
}
