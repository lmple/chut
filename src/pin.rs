//! The peer's pinned fingerprint, and the role that follows from it.

use crate::error::{Code, Failure};
use crate::files;
use crate::identity::Fingerprint;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

/// The name of the pin file in the state directory.
pub const FILE: &str = "pin";

/// Which of the two sides this one is (SES-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Role {
    /// The side with the lower fingerprint. Only it commits.
    A,
    /// The other side.
    B,
}

impl Role {
    /// The role of `own` against `peer`, or none if they are the same.
    pub fn of(own: Fingerprint, peer: Fingerprint) -> Option<Self> {
        match own.cmp(&peer) {
            Ordering::Less => Some(Self::A),
            Ordering::Greater => Some(Self::B),
            Ordering::Equal => None,
        }
    }
}

/// A changed digit would still be a valid fingerprint, so its hash is saved as well.
fn encode(fingerprint: Fingerprint) -> String {
    let text = fingerprint.to_string();
    let hash: String = Sha256::digest(&text)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("chut pin 1\n{text}\n{hash}\n")
}

/// Saves the pin, replacing any earlier one.
pub fn save(dir: &Path, fingerprint: Fingerprint) -> io::Result<()> {
    files::replace(dir, FILE, encode(fingerprint).as_bytes())
}

/// Reads the pin, if there is one.
pub fn load(dir: &Path) -> Result<Option<Fingerprint>, Failure> {
    let path = dir.join(FILE);
    let damaged = |reason: &str| {
        let message = format!("{} is damaged: {reason}", path.display());
        Failure::new(Code::StateDamaged, message)
    };
    let contents = match fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        result => result.map_err(|error| damaged(&error.to_string()))?,
    };
    std::str::from_utf8(&contents)
        .ok()
        .and_then(|text| text.lines().nth(1))
        .and_then(|line| line.parse().ok())
        // Comparing the whole content leaves no other form that is accepted.
        .filter(|fingerprint| encode(*fingerprint).as_bytes() == contents)
        .map(Some)
        .ok_or_else(|| damaged("its content is not a pin"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn a_saved_pin_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        let peer = PEER.parse().unwrap();
        save(dir.path(), peer).unwrap();
        assert_eq!(load(dir.path()).unwrap(), Some(peer));
    }

    #[test]
    fn any_damage_is_noticed_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let good = encode(PEER.parse().unwrap()).into_bytes();
        let altered = (0..good.len()).flat_map(|i| {
            let good = &good;
            (0..8).map(move |bit| {
                let mut bad = good.clone();
                bad[i] ^= 1 << bit;
                bad
            })
        });
        let shortened = (0..good.len()).map(|length| good[..length].to_vec());
        let longer = [[good.as_slice(), b"\n"].concat()];
        for bad in altered.chain(shortened).chain(longer) {
            fs::write(&path, &bad).unwrap();
            let code = load(dir.path()).err().map(|failure| failure.code);
            assert_eq!(code, Some(Code::StateDamaged), "{bad:?}");
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }
}
