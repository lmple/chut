//! Files that are replaced as a whole or not at all.

use crate::crash;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Where the next content of `name` is prepared. A crash can leave this file
/// behind; it is never read.
pub fn temporary(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.new"))
}

/// Creates an empty file that only its owner can use. It must not exist yet,
/// because an existing file would keep its own mode.
pub fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Removes a file that may not exist.
pub fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Gives the prepared and synced content of `name` its real name.
pub fn publish(dir: &Path, name: &str) -> io::Result<()> {
    fs::rename(temporary(dir, name), dir.join(name))?;
    crash::point();
    // Without this, a power cut could undo the rename.
    File::open(dir)?.sync_all()?;
    crash::point();
    Ok(())
}

/// Replaces the content of `name`, or creates it. After a crash at any point the
/// file has either its old content or all of the new one.
pub fn replace(dir: &Path, name: &str, contents: &[u8]) -> io::Result<()> {
    let temporary = temporary(dir, name);
    remove_if_present(&temporary)?;
    crash::point();
    let mut file = create_private(&temporary)?;
    crash::point();
    file.write_all(contents)?;
    crash::point();
    file.sync_all()?;
    crash::point();
    publish(dir, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes};
    use std::os::unix::fs::PermissionsExt;

    const OLD: &[u8] = b"old content";
    const NEW: &[u8] = b"new content, which is longer";

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn child_replaces() {
        if let Some(dir) = child_dir() {
            replace(&dir, "file", NEW).unwrap();
        }
    }

    #[test]
    fn a_kill_leaves_the_old_or_the_new_content() {
        let (mut old, mut new) = (0, 0);
        for stop_at in 1.. {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("file");
            replace(dir.path(), "file", OLD).unwrap();

            let finished = child_finishes("files::tests::child_replaces", dir.path(), stop_at);

            match fs::read(&path).unwrap().as_slice() {
                OLD => old += 1,
                NEW => new += 1,
                other => panic!("mixed content after stop {stop_at}: {other:?}"),
            }
            for entry in fs::read_dir(dir.path()).unwrap() {
                assert_eq!(mode(&entry.unwrap().path()), 0o600);
            }
            replace(dir.path(), "file", b"later").unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"later");
            if finished {
                break;
            }
        }
        assert!(old > 0 && new > 1, "old {old}, new {new}");
    }

    #[test]
    fn a_leftover_does_not_pass_on_its_mode() {
        let dir = tempfile::tempdir().unwrap();
        let leftover = dir.path().join("file.new");
        fs::write(&leftover, "from an earlier crash").unwrap();
        fs::set_permissions(&leftover, fs::Permissions::from_mode(0o644)).unwrap();

        replace(dir.path(), "file", NEW).unwrap();

        assert_eq!(mode(&dir.path().join("file")), 0o600);
        assert!(!leftover.exists());
    }
}
