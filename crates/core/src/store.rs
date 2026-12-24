//! Small things kept as JSON files.

use std::{fs, io::ErrorKind, path::Path};

use serde::{Serialize, de::DeserializeOwned};

use crate::Error;

/// What is kept at `path`; nothing yet is the default.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T, Error> {
    match fs::read(path) {
        Ok(json) => serde_json::from_slice(&json).map_err(|_| Error::Damaged(path.to_owned())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

/// Replaces what is kept at `path` in one step, so a crash leaves the old or the new, never half.
pub fn write(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let next = path.with_extension("json.new");
    fs::write(&next, serde_json::to_vec_pretty(value)?)?;
    Ok(fs::rename(next, path)?)
}
