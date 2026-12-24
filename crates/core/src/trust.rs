use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::{DeviceId, Error, Peer};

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
        match fs::read(&self.path) {
            Ok(json) => serde_json::from_slice(&json).map_err(|_| Error::Damaged(self.path.clone())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn add(&self, peer: &Peer) -> Result<(), Error> {
        let mut all = self.all()?;
        all.insert(peer.id, peer.name.clone());
        let next = self.path.with_extension("json.new");
        fs::write(&next, serde_json::to_vec_pretty(&all)?)?;
        Ok(fs::rename(next, &self.path)?)
    }
}
