//! The optional pre-shared key, a file that the user creates.

use crate::error::{Code, Failure};
use crate::{hex, state_dir};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use zeroize::Zeroizing;

/// The name of the file in the state directory.
pub const FILE: &str = "psk";

/// The pre-shared key. It has no `Debug`, and is wiped from memory when dropped.
pub struct Psk(Zeroizing<[u8; 32]>);

impl Psk {
    /// Reads the key, or none if there is no file.
    pub fn load(dir: &Path) -> Result<Option<Self>, Failure> {
        let path = dir.join(FILE);
        let refused = |reason: &dyn fmt::Display| {
            let message = format!(
                "{} {reason}. It must contain exactly 64 lowercase hexadecimal digits, made \
                 with: openssl rand -hex 32",
                path.display()
            );
            Failure::new(Code::Refused, message)
        };
        let unreadable = |error| refused(&format!("cannot be read: {error}"));
        let mut file = match File::open(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            result => result.map_err(unreadable)?,
        };
        state_dir::check_mode(&path, "600")?;
        // One more byte than needed, to notice a file that is too long.
        let mut contents = Zeroizing::new([0; 66]);
        let mut length = 0;
        while let Some(rest) = contents.get_mut(length..).filter(|rest| !rest.is_empty()) {
            match file.read(rest).map_err(unreadable)? {
                0 => break,
                read => length += read,
            }
        }
        let contents = contents.get(..length).unwrap_or_default();
        let digits = contents.strip_suffix(b"\n").unwrap_or(contents);
        let mut key = Zeroizing::new([0; 32]);
        if !hex::decode(digits, &mut key) {
            return Err(refused(&"has another form"));
        }
        Ok(Some(Self(key)))
    }

    /// The key itself, only for the module that gives it to MLS.
    pub(crate) fn key(&self) -> &[u8; 32] {
        &self.0
    }

    /// Tells one key from another without keeping it.
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.0.as_slice()).into()
    }

    /// A key for tests.
    #[cfg(test)]
    pub(crate) fn new(key: [u8; 32]) -> Self {
        Self(Zeroizing::new(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    const DIGITS: &str = "00112233445566778899aabbccddeeff0123456789abcdef0123456789abcdef";

    fn load(contents: &[u8], mode: u32) -> Result<Option<Psk>, Failure> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        fs::write(&path, contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        Psk::load(dir.path())
    }

    #[test]
    fn no_file_means_no_key() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Psk::load(dir.path()).unwrap().is_none());
    }

    #[test]
    fn exactly_64_digits_are_accepted_with_or_without_a_newline() {
        for contents in [DIGITS.to_owned(), format!("{DIGITS}\n")] {
            let psk = load(contents.as_bytes(), 0o600).unwrap().unwrap();
            assert_eq!(psk.key()[..4], [0x00, 0x11, 0x22, 0x33]);
            assert_eq!(psk.key()[28..], [0x89, 0xab, 0xcd, 0xef]);
        }
    }

    #[test]
    fn anything_else_is_refused_without_showing_it() {
        for contents in [
            String::new(),
            "\n".to_owned(),
            "correct horse battery staple".to_owned(),
            DIGITS[..63].to_owned(),
            DIGITS[..62].to_owned(),
            format!("{DIGITS}0"),
            format!("{DIGITS}00"),
            format!("{DIGITS}\n\n"),
            format!("{DIGITS}\r\n"),
            format!(" {DIGITS}"),
            DIGITS.to_uppercase(),
            DIGITS.replace('f', "g"),
            DIGITS.repeat(100),
        ] {
            let failure = load(contents.as_bytes(), 0o600).err().unwrap();
            assert_eq!(failure.code, Code::Refused, "{contents:?}");
            assert!(failure.message.contains("64 lowercase"), "{failure}");
            for shown in ["00112233", "horse", "AABB"] {
                assert!(!failure.message.contains(shown), "{failure}");
            }
        }
    }

    #[test]
    fn a_file_that_others_can_read_is_refused() {
        for mode in [0o640, 0o604, 0o644] {
            let failure = load(DIGITS.as_bytes(), mode).err().unwrap();
            assert_eq!(failure.code, Code::StateExposed);
        }
    }

    #[test]
    fn something_that_is_not_a_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(FILE)).unwrap();
        fs::set_permissions(dir.path().join(FILE), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(Psk::load(dir.path()).err().unwrap().code, Code::Refused);
    }

    #[test]
    fn different_keys_have_different_digests() {
        assert_ne!(Psk::new([1; 32]).digest(), Psk::new([2; 32]).digest());
        assert_ne!(Psk::new([1; 32]).digest(), [1; 32]);
    }
}
