// SPDX-License-Identifier: Apache-2.0

//! How much room the data directory has, and how much the episodes in it
//! take: what the UI turns into "time left at this rate".
//!
//! Sizes are the files' lengths, summed over each episode folder and over
//! the staging folder, where the episode being recorded grows. Free space is
//! what the file system leaves to Kapto's user (`statvfs`'s `f_bavail`), not
//! counting the share it keeps for root.
//!
//! The page asks once a second, so a finalised episode's size is counted
//! once and kept until its folder changes: what is written into one after
//! finalisation (its summary, its checks' results) is renamed into it,
//! which changes the folder's modification time. The staging folder is
//! counted every time, since it grows while an episode is recorded.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use kapto_capture::disk::DiskLimits;
use kapto_capture::finalise::STAGING_DIR;
use kapto_core::{ErrorCode, KaptoError};
use kapto_store::BIN_DIR;
use kapto_store::db::finalised_folders;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The data directory's room and use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Storage {
    /// The data directory.
    pub data_dir: String,
    /// The size of the file system it is on, in bytes.
    pub total_bytes: u64,
    /// The bytes Kapto may still write there.
    pub free_bytes: u64,
    /// Finalised episodes in it.
    pub episodes: u64,
    /// What they take, in bytes.
    pub episodes_bytes: u64,
    /// What episodes being recorded, or never finalised, take so far, in
    /// bytes. It grows while an episode is recorded.
    pub staging_bytes: u64,
    /// What the episodes deleted by hand take in the bin until it is
    /// emptied, in bytes; counted apart from `episodes_bytes`.
    #[serde(default)]
    pub bin_bytes: u64,
    /// Below this many free bytes, Kapto warns the disk is running low
    /// (`capture.disk_warn_below`).
    pub warn_below_bytes: u64,
    /// Below this many free bytes, an episode is finalised and none is
    /// started (`capture.disk_stop_below`).
    pub stop_below_bytes: u64,
}

/// Measures `data_dir`, whose disk is watched against `limits`.
///
/// # Errors
///
/// `server.storage_unreadable` if the file system's size can't be read,
/// e.g. because the data directory doesn't exist.
pub fn measure(data_dir: &Path, limits: DiskLimits) -> Result<Storage, KaptoError> {
    let (total_bytes, free_bytes) = room(data_dir).map_err(|error| {
        KaptoError::new(ErrorCode::ServerStorageUnreadable)
            .detail(error.to_string())
            .context("data directory", data_dir.display().to_string())
    })?;
    let bin = data_dir.join(BIN_DIR);
    // Those in the bin are counted apart.
    let folders: Vec<_> = finalised_folders(data_dir)
        .into_iter()
        .filter(|folder| !folder.starts_with(&bin))
        .collect();
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let mut seen = HashSet::with_capacity(folders.len());
    let episodes_bytes = folders
        .iter()
        .map(|folder| kept.size(folder, &mut seen))
        .sum();
    let bin_bytes = std::fs::read_dir(&bin).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .map(|entry| match entry.file_type() {
                Ok(kind) if kind.is_dir() => kept.size(&entry.path(), &mut seen),
                Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |data| data.len()),
                _ => 0,
            })
            .sum()
    });
    kept.forget_others(data_dir, &seen);
    drop(kept);
    Ok(Storage {
        data_dir: data_dir.display().to_string(),
        total_bytes,
        free_bytes,
        episodes: folders.len() as u64,
        episodes_bytes,
        staging_bytes: size(&data_dir.join(STAGING_DIR)),
        bin_bytes,
        warn_below_bytes: limits.warn_below,
        stop_below_bytes: limits.stop_below,
    })
}

/// Each folder counted, with its modification time when it was: one
/// server measures one data directory, though tests measure several.
static KEPT: Mutex<Kept> = Mutex::new(Kept(None));

struct Kept(Option<HashMap<PathBuf, (SystemTime, u64)>>);

impl Kept {
    /// `folder`'s size, counted again only if it changed since it last
    /// was; `folder` is added to `seen`. One whose time can't be read is
    /// counted every time.
    fn size(&mut self, folder: &Path, seen: &mut HashSet<PathBuf>) -> u64 {
        seen.insert(folder.to_path_buf());
        let Ok(modified) = std::fs::metadata(folder).and_then(|data| data.modified()) else {
            return size(folder);
        };
        let sizes = self.0.get_or_insert_with(HashMap::new);
        match sizes.get(folder) {
            Some(&(when, bytes)) if when == modified => bytes,
            _ => {
                let bytes = size(folder);
                sizes.insert(folder.to_path_buf(), (modified, bytes));
                bytes
            }
        }
    }

    /// Forgets the folders in `data_dir` not in `seen`: episodes deleted,
    /// or moved into or out of the bin.
    fn forget_others(&mut self, data_dir: &Path, seen: &HashSet<PathBuf>) {
        if let Some(sizes) = &mut self.0 {
            sizes.retain(|folder, _| !folder.starts_with(data_dir) || seen.contains(folder));
        }
    }
}

/// The file system's size and the bytes left to unprivileged users.
fn room(path: &Path) -> std::io::Result<(u64, u64)> {
    let stats = rustix::fs::statvfs(path)?;
    Ok((
        stats.f_blocks.saturating_mul(stats.f_frsize),
        stats.f_bavail.saturating_mul(stats.f_frsize),
    ))
}

/// The lengths of every file under `path`, which may not exist. Links
/// aren't followed, so nothing is counted twice or outside the folder.
fn size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |data| data.len()),
            _ => 0,
        })
        .sum()
}
