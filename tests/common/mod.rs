//! Runs `chut helper` for the tests.

// Not every test program uses everything.
#![allow(dead_code)]

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use tempfile::TempDir;

pub const HELLO: &str = r#"{"type":"hello","v":1}"#;
pub const LOWEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const HIGHEST: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

pub struct Helper {
    pub process: Child,
    pub input: ChildStdin,
    pub output: BufReader<ChildStdout>,
}

impl Helper {
    pub fn start(state: &Path) -> Self {
        Self::start_with(state, &[])
    }

    pub fn start_with(state: &Path, options: &[&str]) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_chut"))
            .args(["helper", "--state-dir"])
            .arg(state)
            .args(options)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        Self {
            process,
            input,
            output,
        }
    }

    pub fn event(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    pub fn ask(&mut self, line: &str) -> Value {
        writeln!(self.input, "{line}").unwrap();
        self.event()
    }

    /// Closes the input and returns the remaining events and the exit code.
    pub fn finish(self) -> (Vec<Value>, i32) {
        let Self {
            mut process,
            input,
            output,
        } = self;
        drop(input);
        let events = output
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        (events, process.wait().unwrap().code().unwrap())
    }
}

/// A directory with a new identity, and its fingerprint.
pub fn new_state() -> (TempDir, PathBuf, String) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let output = Command::new(env!("CARGO_BIN_EXE_chut"))
        .args(["init", "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let fingerprint = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    (root, state, fingerprint)
}

pub fn pin(fingerprint: &str) -> String {
    json!({"type": "pin", "fingerprint": fingerprint}).to_string()
}

/// The code of an error event, and whether it is fatal.
pub fn error(event: &Value) -> (&str, bool) {
    assert_eq!(event["type"], "error", "{event}");
    assert!(!event["message"].as_str().unwrap().is_empty());
    (
        event["code"].as_str().unwrap(),
        event["fatal"].as_bool().unwrap(),
    )
}

pub fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

pub const STATUS: &str = r#"{"type":"status"}"#;

pub fn irc_line(text: &str) -> String {
    json!({"type": "irc_line", "text": text}).to_string()
}
