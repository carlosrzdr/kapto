// SPDX-License-Identifier: Apache-2.0

//! SHA-256 digests in lowercase hex, as `sha256sum` writes them: of bytes
//! in memory, and of a file read a chunk at a time.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::hex;

/// How much of a file is read at a time to hash it, in one buffer per file.
pub const HASH_BUFFER_BYTES: usize = 256 * 1024;

/// The SHA-256 of `bytes`, in lowercase hex.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Why hashing a file stopped short.
#[derive(Debug)]
pub enum HashStopped<E> {
    /// The file couldn't be read.
    Read(io::Error),
    /// What is called between chunks said to stop.
    Between(E),
}

/// The size and SHA-256 of the file at `path`, read [`HASH_BUFFER_BYTES`]
/// at a time, calling `between` after each chunk (to stop a long job, or
/// pace one).
///
/// # Errors
///
/// When the file can't be read, or `between` returns an error.
pub fn hash_file<E>(
    path: &Path,
    between: &mut dyn FnMut() -> Result<(), E>,
) -> Result<(u64, String), HashStopped<E>> {
    let mut file = File::open(path).map_err(HashStopped::Read)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; HASH_BUFFER_BYTES];
    let mut bytes = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(HashStopped::Read)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes += read as u64;
        between().map_err(HashStopped::Between)?;
    }
    Ok((bytes, hex(&hasher.finalize())))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests fail loudly")]

    use std::convert::Infallible;

    use super::*;

    /// A file in the system's temporary folder, removed when dropped.
    struct Temporary(std::path::PathBuf);

    impl Temporary {
        fn new(name: &str, contents: &[u8]) -> Self {
            let path =
                std::env::temp_dir().join(format!("kapto-digest-{}-{name}", std::process::id()));
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }
    }

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn bytes_hash_as_sha256sum_gives() {
        // Reference values from `sha256sum`.
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_file_of_several_chunks_hashes_as_its_bytes_do() {
        let contents: Vec<u8> = (0..=250).cycle().take(HASH_BUFFER_BYTES * 2 + 7).collect();
        let file = Temporary::new("chunks", &contents);
        let mut chunks = 0;
        let hashed = hash_file(&file.0, &mut || {
            chunks += 1;
            Ok::<_, Infallible>(())
        })
        .unwrap();
        assert_eq!(hashed, (contents.len() as u64, sha256(&contents)));
        assert_eq!(chunks, 3);
    }

    #[test]
    fn hashing_stops_when_told_to_or_when_the_file_cant_be_read() {
        let file = Temporary::new("stop", b"abc");
        let stopped = hash_file(&file.0, &mut || Err("stop"));
        assert!(matches!(stopped, Err(HashStopped::Between("stop"))));
        let missing = hash_file(&file.0.with_extension("missing"), &mut || {
            Ok::<_, Infallible>(())
        });
        assert!(matches!(missing, Err(HashStopped::Read(_))));
    }
}
