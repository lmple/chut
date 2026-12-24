//! The directory that holds the identity, the pin and the session.

use crate::crash;
use crate::error::{Code, Failure};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LOCK: &str = "lock";

/// The default directory, from the values of `XDG_STATE_HOME` and `HOME`.
pub fn default_path(state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    // The XDG specification says that a relative path must be ignored.
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(state_home)
        .or_else(|| absolute(home).map(|home| home.join(".local/state")))
        .map(|state| state.join("chut"))
}

/// A state directory that only this process uses, until it is dropped.
pub struct StateDir {
    path: PathBuf,
    lock: File,
}

impl StateDir {
    /// Checks that only the user can access the directory and everything in it, and
    /// locks it. Changes no mode.
    pub fn lock(path: &Path) -> Result<Self, Failure> {
        check_modes(path)?;
        let unusable = |error: io::Error| {
            let message = format!("cannot lock {}: {error}", path.display());
            Failure::new(Code::Internal, message)
        };
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path.join(LOCK))
            .map_err(unusable)?;
        match lock.try_lock() {
            Ok(()) => Ok(Self {
                path: path.to_owned(),
                lock,
            }),
            Err(TryLockError::WouldBlock) => Err(Failure::new(
                Code::StateLocked,
                format!("{} is in use by another chut process", path.display()),
            )),
            Err(TryLockError::Error(error)) => Err(unusable(error)),
        }
    }

    /// Where the directory is.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StateDir {
    fn drop(&mut self) {
        // Closing the file would also unlock it, but not while a process that is
        // just being started still has a copy. Nothing can be done if this fails.
        let _ = self.lock.unlock();
    }
}

/// Creates the directory and its missing parents, all private to the user.
pub fn create(path: &Path) -> io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("/"));
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {
            crash::point();
            File::open(parent)?.sync_all()
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound && parent != path => {
            create(parent)?;
            create(path)
        }
        Err(error) => Err(error),
    }
}

fn check_modes(path: &Path) -> Result<(), Failure> {
    let unreadable = |error: io::Error| {
        let message = format!("cannot read {}: {error}", path.display());
        Failure::new(Code::StateDamaged, message)
    };
    check_mode(path, "700")?;
    for entry in fs::read_dir(path).map_err(unreadable)? {
        check_mode(&entry.map_err(unreadable)?.path(), "600")?;
    }
    Ok(())
}

/// Refuses a file or directory that other users can access.
pub(crate) fn check_mode(path: &Path, wanted: &str) -> Result<(), Failure> {
    let path_text = path.display();
    let mode = fs::metadata(path)
        .map_err(|error| {
            Failure::new(
                Code::StateDamaged,
                format!("cannot read {path_text}: {error}"),
            )
        })?
        .permissions()
        .mode();
    if mode & 0o077 == 0 {
        return Ok(());
    }
    Err(Failure::new(
        Code::StateExposed,
        format!(
            "other users can access {path_text}, so its keys may be known to them. \
             If you are sure they are not: chmod {wanted} {path_text}"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes};
    use tempfile::TempDir;

    fn code(result: Result<StateDir, Failure>) -> Option<Code> {
        result.err().map(|failure| failure.code)
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn private_dir() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        set_mode(dir.path(), 0o700);
        dir
    }

    #[test]
    fn the_default_path_follows_the_environment() {
        let path = |state: Option<&str>, home: Option<&str>| {
            default_path(state.map(OsString::from), home.map(OsString::from))
        };
        assert_eq!(path(Some("/s"), Some("/h")), Some("/s/chut".into()));
        assert_eq!(path(None, Some("/h")), Some("/h/.local/state/chut".into()));
        for ignored in ["", "relative"] {
            assert_eq!(
                path(Some(ignored), Some("/h")),
                Some("/h/.local/state/chut".into())
            );
        }
        assert_eq!(path(None, Some("relative")), None);
        assert_eq!(path(None, None), None);
    }

    #[test]
    fn missing_parents_are_created_private() {
        let dir = private_dir();
        let path = dir.path().join("one/two");
        create(&path).unwrap();
        create(&path).unwrap();
        assert_eq!(mode(&path), 0o700);
        assert_eq!(mode(&dir.path().join("one")), 0o700);
    }

    #[test]
    fn a_file_is_not_taken_for_the_directory() {
        let dir = private_dir();
        let path = dir.path().join("file");
        fs::write(&path, "").unwrap();
        assert!(create(&path).is_err());
    }

    #[test]
    fn exposed_state_is_refused_and_left_alone() {
        for exposed in [0o640, 0o604, 0o620, 0o602, 0o610, 0o601] {
            for name in [
                "identity",
                "pin",
                "session.db",
                "session.db-journal",
                "lock",
            ] {
                let dir = private_dir();
                let path = dir.path().join(name);
                fs::write(&path, "").unwrap();
                set_mode(&path, exposed);
                assert_eq!(code(StateDir::lock(dir.path())), Some(Code::StateExposed));
                assert_eq!(mode(&path), exposed);
            }
            let dir = private_dir();
            let exposed = exposed | 0o100;
            set_mode(dir.path(), exposed);
            assert_eq!(code(StateDir::lock(dir.path())), Some(Code::StateExposed));
            assert_eq!(mode(dir.path()), exposed);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn child_finds_it_locked() {
        if let Some(dir) = child_dir() {
            assert_eq!(code(StateDir::lock(&dir)), Some(Code::StateLocked));
        }
    }

    #[test]
    fn a_second_process_is_refused_until_the_first_ends() {
        let dir = private_dir();
        let held = StateDir::lock(dir.path()).unwrap();
        assert_eq!(mode(&dir.path().join(LOCK)), 0o600);
        assert!(child_finishes(
            "state_dir::tests::child_finds_it_locked",
            dir.path(),
            usize::MAX
        ));
        drop(held);
        StateDir::lock(dir.path()).unwrap();
    }

    #[test]
    fn child_locks_and_is_killed() {
        if let Some(dir) = child_dir() {
            let _held = StateDir::lock(&dir).unwrap();
            crash::point();
        }
    }

    #[test]
    fn the_lock_ends_when_its_holder_is_killed() {
        let dir = private_dir();
        assert!(!child_finishes(
            "state_dir::tests::child_locks_and_is_killed",
            dir.path(),
            1
        ));
        StateDir::lock(dir.path()).unwrap();
    }
}
