//! `chut init`: the only way to create an identity (SES-24).

use crate::error::{Code, Failure};
use crate::identity::{self, Fingerprint, Identity};
use crate::pin;
use crate::state_dir::{self, StateDir};
use crate::store::{self, Store};
use std::path::Path;

/// The files that show that a directory was used before.
const STATE: [&str; 3] = [identity::FILE, pin::FILE, store::FILE];

/// Creates the state directory, the identity and an empty database. Refuses if any
/// of them, or a pin, exists.
pub fn init(path: &Path) -> Result<Fingerprint, Failure> {
    // Before the directory is locked, because that would add a file to it.
    refuse_existing(path)?;
    state_dir::create(path).map_err(|error| not_saved(path, &error))?;
    fill(&StateDir::lock(path)?)
}

fn not_saved(path: &Path, error: &dyn std::fmt::Display) -> Failure {
    let message = format!("cannot save to {}: {error}", path.display());
    Failure::new(Code::SaveFailed, message)
}

fn fill(dir: &StateDir) -> Result<Fingerprint, Failure> {
    // Again, because another process may have been faster.
    refuse_existing(dir.path())?;
    let not_saved = |error: &dyn std::fmt::Display| not_saved(dir.path(), error);
    let identity = Identity::generate()?;
    // The identity comes first: a database without one would make init refuse.
    identity
        .save(dir.path())
        .map_err(|error| not_saved(&error))?;
    Store::create(dir.path()).map_err(|error| not_saved(&error))?;
    Ok(identity.fingerprint())
}

fn refuse_existing(path: &Path) -> Result<(), Failure> {
    let mut found = Vec::new();
    for name in STATE {
        let exists = path.join(name).try_exists().map_err(|error| {
            let message = format!("cannot read {}: {error}", path.display());
            Failure::new(Code::StateDamaged, message)
        })?;
        if exists {
            found.push(name);
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    Err(Failure::new(
        Code::Refused,
        format!(
            "{} already contains: {}. Nothing was changed",
            path.display(),
            found.join(", ")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes};
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Every file with its content.
    fn snapshot(path: &Path) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(path)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read(entry.path()).unwrap())
            })
            .collect()
    }

    #[test]
    fn a_new_directory_gets_an_identity_and_a_database() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state/chut");
        let fingerprint = init(&path).unwrap();
        assert_eq!(Identity::load(&path).unwrap().fingerprint(), fingerprint);
        Store::open(&path).unwrap();
        for (name, mode) in [(".", 0o700), ("identity", 0o600), ("session.db", 0o600)] {
            let found = fs::metadata(path.join(name)).unwrap().permissions().mode();
            assert_eq!(found & 0o777, mode, "{name}");
        }
    }

    #[test]
    fn init_refuses_any_existing_state_and_changes_nothing() {
        for name in STATE {
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join(name), "something").unwrap();
            let before = snapshot(root.path());
            let failure = init(root.path()).unwrap_err();
            assert_eq!(failure.code, Code::Refused);
            assert!(failure.message.contains(name), "{failure}");
            assert_eq!(snapshot(root.path()), before);
        }
    }

    #[test]
    fn state_that_appears_before_the_lock_is_not_replaced() {
        for name in STATE {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("state");
            state_dir::create(&path).unwrap();
            let dir = StateDir::lock(&path).unwrap();
            fs::write(path.join(name), "something").unwrap();
            let before = snapshot(&path);
            assert_eq!(fill(&dir).unwrap_err().code, Code::Refused);
            assert_eq!(snapshot(&path), before);
        }
    }

    #[test]
    fn child_inits() {
        if let Some(dir) = child_dir() {
            init(&dir.join("state/chut")).unwrap();
        }
    }

    #[test]
    fn a_kill_leaves_a_complete_identity_or_none() {
        let (mut none, mut complete) = (0, 0);
        for stop_at in 1.. {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("state/chut");
            let finished = child_finishes("init::tests::child_inits", root.path(), stop_at);
            if path.join(identity::FILE).exists() {
                Identity::load(&path).unwrap();
                assert_eq!(init(&path).unwrap_err().code, Code::Refused);
                complete += 1;
            } else {
                init(&path).unwrap();
                none += 1;
            }
            if finished {
                break;
            }
        }
        assert!(none > 0 && complete > 1, "none {none}, complete {complete}");
    }
}
