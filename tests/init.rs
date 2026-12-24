//! `chut init` as the user runs it.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use chut::identity::Identity;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Runs chut in `root`, which is also its home directory.
fn chut(root: &Path, arguments: &[&OsStr], state_home: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chut"));
    command
        .args(arguments)
        .current_dir(root)
        .env("HOME", root)
        .env_remove("XDG_STATE_HOME");
    if let Some(path) = state_home {
        command.env("XDG_STATE_HOME", path);
    }
    command.output().unwrap()
}

fn is_fingerprint_line(text: &[u8]) -> bool {
    text.len() == 65
        && text.ends_with(b"\n")
        && text
            .iter()
            .take(64)
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn init_prints_only_the_fingerprint_and_works_once() {
    let root = tempfile::tempdir().unwrap();
    let arguments = ["init", "--state-dir", "state"].map(OsStr::new);

    let first = chut(root.path(), &arguments, None);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert!(is_fingerprint_line(&first.stdout), "{first:?}");
    assert!(first.stderr.is_empty(), "{first:?}");

    let identity = fs::read(root.path().join("state/identity")).unwrap();
    let second = chut(root.path(), &arguments, None);
    assert_eq!(second.status.code(), Some(1));
    assert!(second.stdout.is_empty());
    let message = String::from_utf8(second.stderr).unwrap();
    assert!(message.contains("identity, session.db"), "{message}");
    assert_eq!(
        fs::read(root.path().join("state/identity")).unwrap(),
        identity
    );
}

#[test]
fn the_default_directory_follows_the_environment() {
    let root = tempfile::tempdir().unwrap();
    let state_home = root.path().join("elsewhere");
    for (variable, expected) in [
        (None, ".local/state/chut/identity"),
        (Some(state_home.as_path()), "elsewhere/chut/identity"),
    ] {
        let output = chut(root.path(), &[OsStr::new("init")], variable);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(root.path().join(expected).exists(), "{expected}");
    }
}

#[test]
fn an_open_umask_does_not_expose_the_state() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new("sh")
        .args(["-c", "umask 000; exec \"$0\" init --state-dir state"])
        .arg(env!("CARGO_BIN_EXE_chut"))
        .current_dir(root.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let state = root.path().join("state");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&state), 0o700);
    let files: Vec<_> = fs::read_dir(&state)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files.iter().all(|path| mode(path) == 0o600), "{files:?}");
}

#[test]
fn wrong_arguments_change_nothing() {
    for arguments in [
        &[][..],
        &["other"],
        &["init", "extra"],
        &["init", "--state-dir"],
        &["init", "--state-dir", ""],
        &["init", "--state-dir", "state", "extra"],
        &["init", "--other", "state"],
        &["init", "--burst", "4"],
        &["init", "--interval", "2"],
        &["init", "--state-dir", "state", "--state-dir", "other"],
        &["helper", "--burst"],
        &["helper", "--burst", ""],
        &["helper", "--burst", "0"],
        &["helper", "--burst", "21"],
        &["helper", "--burst", "260"],
        &["helper", "--burst", "-1"],
        &["helper", "--burst", "x"],
        &["helper", "--interval", "0"],
        &["helper", "--interval", "11"],
        &["helper", "--interval", "1.5"],
        &["helper", "--burst", "4", "--burst", "4"],
        &["helper", "--interval", "2", "--interval", "2"],
        &["helper", "--burst", "4", "--interval"],
    ] {
        let root = tempfile::tempdir().unwrap();
        let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
        let output = chut(root.path(), &arguments, None);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains("usage: chut init"), "{message}");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

#[test]
fn only_one_of_several_inits_at_once_succeeds() {
    for _ in 0..20 {
        let root = tempfile::tempdir().unwrap();
        let children: Vec<_> = (0..8)
            .map(|_| {
                Command::new(env!("CARGO_BIN_EXE_chut"))
                    .args(["init", "--state-dir", "state"])
                    .current_dir(root.path())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let outputs: Vec<Output> = children
            .into_iter()
            .map(|child| child.wait_with_output().unwrap())
            .collect();
        let shown: Vec<&[u8]> = outputs
            .iter()
            .map(|output| output.stdout.trim_ascii())
            .filter(|text| !text.is_empty())
            .collect();
        assert_eq!(shown.len(), 1, "{outputs:?}");
        // The one that was shown must also be the one that was saved.
        let saved = Identity::load(&root.path().join("state")).unwrap();
        assert_eq!(shown[0], saved.fingerprint().to_string().as_bytes());
    }
}
