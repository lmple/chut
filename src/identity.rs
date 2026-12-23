//! The user's long-term identity key and its fingerprint.

use crate::error::{Code, Failure};
use crate::{files, hex};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::str::FromStr;
use zeroize::Zeroizing;

/// The name of the identity file in the state directory.
pub const FILE: &str = "identity";

const HEADER: &[u8] = b"chut identity 1\n";
const LENGTH: usize = HEADER.len() + 32 + 32;

/// The SHA-256 of a public identity key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// The fingerprint of a public key.
    pub fn of(public: &[u8]) -> Self {
        Self(Sha256::digest(public).into())
    }

    /// The bytes that the shown digits stand for.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<Fingerprint> for String {
    fn from(fingerprint: Fingerprint) -> Self {
        fingerprint.to_string()
    }
}

impl TryFrom<String> for Fingerprint {
    type Error = InvalidFingerprint;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

/// The text is not a fingerprint in the only accepted form.
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidFingerprint;

impl fmt::Display for InvalidFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a fingerprint is exactly 64 lowercase hexadecimal digits")
    }
}

impl std::error::Error for InvalidFingerprint {}

impl FromStr for Fingerprint {
    type Err = InvalidFingerprint;

    /// Accepts only the form in which fingerprints are shown (SES-25).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut bytes = [0; 32];
        hex::decode(text.as_bytes(), &mut bytes)
            .then_some(Self(bytes))
            .ok_or(InvalidFingerprint)
    }
}

/// The identity key. It has no `Debug`, and is wiped from memory when dropped.
pub struct Identity {
    key: SigningKey,
}

impl Identity {
    /// Makes a new key from the operating system's random numbers.
    pub fn generate() -> Result<Self, Failure> {
        let mut seed = Zeroizing::new([0; 32]);
        getrandom::fill(seed.as_mut_slice())
            .map_err(|error| Failure::new(Code::Internal, format!("no random numbers: {error}")))?;
        Ok(Self {
            key: SigningKey::from_bytes(&seed),
        })
    }

    /// The fingerprint that the peer pins.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(self.key.verifying_key().as_bytes())
    }

    /// The key itself, only for the module that signs with it.
    pub(crate) fn key(&self) -> &SigningKey {
        &self.key
    }

    /// Saves the key. The caller has checked that there is none yet.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        // With this capacity the buffer never moves and leaves no copy behind.
        let mut contents = Zeroizing::new(Vec::with_capacity(LENGTH));
        contents.extend_from_slice(HEADER);
        contents.extend_from_slice(self.key.as_bytes());
        contents.extend_from_slice(self.key.verifying_key().as_bytes());
        files::replace(dir, FILE, &contents)
    }

    /// Reads the key, and checks that it still belongs to the saved public key.
    pub fn load(dir: &Path) -> Result<Self, Failure> {
        let path = dir.join(FILE);
        let damaged = |reason: &dyn fmt::Display| {
            let message = format!("{} is damaged: {reason}", path.display());
            Failure::new(Code::StateDamaged, message)
        };
        // One more byte than needed, to notice a file that is too long.
        let mut contents = Zeroizing::new([0; LENGTH + 1]);
        let mut length = 0;
        let mut file = File::open(&path).map_err(|error| damaged(&error))?;
        while let Some(rest) = contents.get_mut(length..).filter(|rest| !rest.is_empty()) {
            match file.read(rest).map_err(|error| damaged(&error))? {
                0 => break,
                read => length += read,
            }
        }
        let parts = contents
            .get(..length)
            .and_then(|contents| contents.strip_prefix(HEADER))
            .and_then(|keys| keys.split_first_chunk::<32>());
        let Some((seed, public)) = parts else {
            return Err(damaged(&"its form is unknown"));
        };
        let key = SigningKey::from_bytes(seed);
        if key.verifying_key().as_bytes() != public {
            return Err(damaged(&"its two keys do not belong together"));
        }
        Ok(Self { key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // RFC 8032, section 7.1, test 1.
    const SEED: [u8; 32] = [
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c,
        0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae,
        0x7f, 0x60,
    ];
    // printf d75a980182b1...511a | xxd -r -p | sha256sum
    const FINGERPRINT: &str = "21fe31dfa154a261626bf854046fd2271b7bed4b6abe45aa58877ef47f9721b9";

    fn known() -> Identity {
        Identity {
            key: SigningKey::from_bytes(&SEED),
        }
    }

    #[test]
    fn the_fingerprint_is_the_hash_of_the_public_key() {
        assert_eq!(known().fingerprint().to_string(), FINGERPRINT);
    }

    #[test]
    fn only_the_shown_form_of_a_fingerprint_is_accepted() {
        assert_eq!(FINGERPRINT.parse(), Ok(known().fingerprint()));
        let spaced = format!("{} {}", &FINGERPRINT[..32], &FINGERPRINT[32..]);
        for wrong in [
            "",
            &FINGERPRINT[..16],
            &FINGERPRINT[..63],
            &format!("{FINGERPRINT}0"),
            &format!("{FINGERPRINT}00"),
            &format!("{FINGERPRINT}\n"),
            &FINGERPRINT.to_uppercase(),
            &FINGERPRINT.replace(|c: char| c.is_ascii_digit(), "g"),
            &spaced,
            &"é".repeat(32),
        ] {
            assert_eq!(
                wrong.parse::<Fingerprint>(),
                Err(InvalidFingerprint),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_saved_identity_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::generate().unwrap();
        identity.save(dir.path()).unwrap();
        let loaded = Identity::load(dir.path()).unwrap();
        assert!(loaded.key == identity.key);
        assert_eq!(loaded.fingerprint(), identity.fingerprint());
    }

    #[test]
    fn two_identities_differ() {
        let fingerprint = || Identity::generate().unwrap().fingerprint();
        assert_ne!(fingerprint(), fingerprint());
    }

    #[test]
    fn any_damage_is_noticed_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        known().save(dir.path()).unwrap();
        let good = fs::read(&path).unwrap();
        assert_eq!(good.len(), LENGTH);

        let altered = (0..LENGTH).flat_map(|i| {
            let good = &good;
            (0..8).map(move |bit| {
                let mut bad = good.clone();
                bad[i] ^= 1 << bit;
                bad
            })
        });
        let shortened = (0..LENGTH).map(|length| good[..length].to_vec());
        let longer = [[good.as_slice(), b"\0"].concat()];
        for bad in altered.chain(shortened).chain(longer) {
            fs::write(&path, &bad).unwrap();
            let code = Identity::load(dir.path()).err().map(|failure| failure.code);
            assert_eq!(code, Some(Code::StateDamaged), "{bad:?}");
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }
}
