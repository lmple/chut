//! `chut helper` as the WeeChat script talks to it.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

const HELLO: &str = r#"{"type":"hello","v":1}"#;
const LOWEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const HIGHEST: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

struct Helper {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Helper {
    fn start(state: &Path) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_chut"))
            .args(["helper", "--state-dir"])
            .arg(state)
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

    fn event(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn ask(&mut self, line: &str) -> Value {
        writeln!(self.input, "{line}").unwrap();
        self.event()
    }

    /// Closes the input and returns the remaining events and the exit code.
    fn finish(self) -> (Vec<Value>, i32) {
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

/// Everything a helper says to this input, and its exit code.
fn talk_bytes(state: &Path, input: &[u8]) -> (Vec<Value>, i32) {
    let mut helper = Helper::start(state);
    // The helper may exit before it has read everything.
    let _ = helper.input.write_all(input);
    helper.finish()
}

fn talk(state: &Path, lines: &[&str]) -> (Vec<Value>, i32) {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    talk_bytes(state, input.as_bytes())
}

/// A directory with a new identity, and its fingerprint.
fn new_state() -> (TempDir, PathBuf, String) {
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

fn pin(fingerprint: &str) -> String {
    json!({"type": "pin", "fingerprint": fingerprint}).to_string()
}

/// The code of an error event, and whether it is fatal.
fn error(event: &Value) -> (&str, bool) {
    assert_eq!(event["type"], "error", "{event}");
    assert!(!event["message"].as_str().unwrap().is_empty());
    (
        event["code"].as_str().unwrap(),
        event["fatal"].as_bool().unwrap(),
    )
}

fn snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect()
}

#[test]
fn hello_gives_the_fingerprint_and_the_role_once_pinned() {
    let (_root, state, fingerprint) = new_state();
    let (events, code) = talk(&state, &[HELLO]);
    assert_eq!(
        events,
        [json!({"type": "hello", "v": 1, "fingerprint": fingerprint})]
    );
    assert_eq!(code, 0);

    talk(&state, &[HELLO, &pin(HIGHEST)]);
    let (events, _) = talk(&state, &[HELLO]);
    assert_eq!(
        events,
        [json!({"type": "hello", "v": 1, "fingerprint": fingerprint, "role": "A"})]
    );
}

#[test]
fn anything_before_hello_ends_the_helper() {
    let (_root, state, _) = new_state();
    let before = snapshot(&state);
    let long = "x".repeat(70_000);
    for first in [
        r#"{"type":"status"}"#,
        r#"{"type":"shutdown"}"#,
        r#"{"type":"hello"}"#,
        r#"{"type":"hello","v":"1"}"#,
        r#"{"type":"hello","v":1,"other":1}"#,
        "",
        "hello",
        &long,
    ] {
        let (events, code) = talk(&state, &[first, HELLO]);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(error(&events[0]), ("bad_command", true));
        assert_eq!(code, 1);
    }
    assert_eq!(snapshot(&state), before);
}

#[test]
fn another_version_ends_the_helper_without_touching_the_state() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing");
    // A later version may have fields that this one does not know.
    for hello in [
        r#"{"type":"hello","v":2,"new":true}"#,
        r#"{"type":"hello","v":0}"#,
    ] {
        let (events, code) = talk(&missing, &[hello]);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(error(&events[0]), ("version_mismatch", true));
        assert_eq!(code, 1);
        assert!(!missing.exists());
    }
}

#[test]
fn without_an_identity_nothing_is_created() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing");
    let empty = root.path().join("empty");
    fs::create_dir(&empty).unwrap();
    for state in [&missing, &empty] {
        let (events, code) = talk(state, &[HELLO]);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(error(&events[0]), ("no_identity", true));
        assert_eq!(code, 1);
    }
    assert!(!missing.exists());
    assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
}

#[test]
fn a_second_helper_is_refused_and_the_first_goes_on() {
    let (_root, state, _) = new_state();
    let mut first = Helper::start(&state);
    first.ask(HELLO);
    let (events, code) = talk(&state, &[HELLO]);
    assert_eq!(error(&events[0]), ("state_locked", true));
    assert_eq!((events.len(), code), (1, 1));
    assert_eq!(first.ask(r#"{"type":"status"}"#)["type"], "session");
    assert_eq!(first.finish(), (vec![], 0));
    assert_eq!(talk(&state, &[HELLO]).1, 0);
}

#[test]
fn exposed_or_damaged_state_ends_the_helper_and_stays_as_it_is() {
    let (_root, state, _) = new_state();
    talk(&state, &[HELLO, &pin(HIGHEST)]);
    for name in ["identity", "pin", "session.db"] {
        let path = state.join(name);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let (events, code) = talk(&state, &[HELLO]);
        assert_eq!(error(&events[0]), ("state_exposed", true), "{name}");
        assert_eq!((events.len(), code), (1, 1));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        let good = fs::read(&path).unwrap();
        let mut digit_changed = good.clone();
        digit_changed[20] ^= 1;
        for bad in [Vec::new(), good[..good.len() - 1].to_vec(), digit_changed] {
            // A changed byte in the middle of the database is not always damage.
            if name == "session.db" && bad.len() == good.len() {
                continue;
            }
            fs::write(&path, &bad).unwrap();
            let (events, code) = talk(&state, &[HELLO]);
            assert_eq!(error(&events[0]), ("state_damaged", true), "{name}");
            assert_eq!((events.len(), code), (1, 1));
            assert_eq!(fs::read(&path).unwrap(), bad, "{name}");
        }
        fs::write(&path, good).unwrap();
    }
    assert_eq!(talk(&state, &[HELLO]).1, 0);
}

#[test]
fn both_sides_agree_on_their_roles() {
    let (_root_1, state_1, fingerprint_1) = new_state();
    let (_root_2, state_2, fingerprint_2) = new_state();
    let role = |state: &Path, peer: &str| {
        let (events, _) = talk(state, &[HELLO, &pin(peer)]);
        assert_eq!(events[1]["type"], "pinned");
        assert_eq!(events[1]["fingerprint"], peer);
        events[1]["role"].as_str().unwrap().to_owned()
    };
    let roles = [
        role(&state_1, &fingerprint_2),
        role(&state_2, &fingerprint_1),
    ];
    let expected = if fingerprint_1 < fingerprint_2 {
        ["A", "B"]
    } else {
        ["B", "A"]
    };
    assert_eq!(roles, expected);
}

#[test]
fn a_pin_changes_only_by_a_valid_pin_command() {
    let (_root, state, own) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    let pinned = json!({"type": "pinned", "fingerprint": LOWEST, "role": "B"});
    assert_eq!(helper.ask(&pin(LOWEST)), pinned);
    let saved = fs::read(state.join("pin")).unwrap();
    assert_eq!(helper.ask(&pin(LOWEST)), pinned);

    assert_eq!(error(&helper.ask(&pin(&own))), ("refused", false));
    for wrong in [&HIGHEST[..16], &HIGHEST.to_uppercase(), "", "é"] {
        assert_eq!(error(&helper.ask(&pin(wrong))), ("bad_command", false));
    }
    helper.ask(r#"{"type":"start"}"#);
    assert_eq!(fs::read(state.join("pin")).unwrap(), saved);

    let replaced = helper.ask(&pin(HIGHEST));
    assert_eq!(
        (&replaced["fingerprint"], &replaced["role"]),
        (&json!(HIGHEST), &json!("A"))
    );
    assert_eq!(helper.finish(), (vec![], 0));
    assert_eq!(talk(&state, &[HELLO]).0[0]["role"], "A");
}

#[test]
fn without_a_session_nothing_is_sent() {
    let (_root, state, _) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    let none = json!({"type": "session", "state": "none", "epoch": null, "chat_paused": false});
    assert_eq!(helper.ask(r#"{"type":"status"}"#), none);

    let start = helper.ask(r#"{"type":"start"}"#);
    assert_eq!(error(&start), ("refused", false));
    assert!(start["message"].as_str().unwrap().contains("pin"));
    helper.ask(&pin(LOWEST));
    let start = helper.ask(r#"{"type":"start"}"#);
    assert_eq!(error(&start), ("refused", false));
    assert!(
        start["message"]
            .as_str()
            .unwrap()
            .contains("not implemented")
    );

    assert_eq!(
        error(&helper.ask(r#"{"type":"rekey"}"#)),
        ("refused", false)
    );
    assert_eq!(
        error(&helper.ask(r#"{"type":"irc_line","text":"chut1:x"}"#)),
        ("refused", false)
    );
    let chat = helper.ask(r#"{"type":"send_chat","id":7,"text":"hi"}"#);
    assert_eq!(
        (&chat["type"], &chat["id"], &chat["status"]),
        (&json!("chat_status"), &json!(7), &json!("refused"))
    );
    assert!(!chat["reason"].as_str().unwrap().is_empty());
    writeln!(
        helper.input,
        r#"{{"type":"irc_state","connected":true,"target":"peer","prefix_len":60}}"#
    )
    .unwrap();
    assert_eq!(helper.ask(r#"{"type":"status"}"#), none);
    assert_eq!(helper.finish(), (vec![], 0));
}

#[test]
fn a_bad_command_has_no_effect_and_is_not_repeated() {
    let (_root, state, _) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    let long = format!(r#"{{"type":"pin","fingerprint":"{}"}}"#, "0".repeat(70_000));
    for bad in [
        HELLO,
        "",
        "[]",
        r#"{"type":"secretword"}"#,
        r#"{"type":"send_chat","id":"x","text":"secretword"}"#,
        r#"{"type":"send_chat","id":1,"text":"a","secretword":1}"#,
        &long,
    ] {
        let event = helper.ask(bad);
        assert_eq!(error(&event), ("bad_command", false), "{bad:.80}");
        assert!(!event.to_string().contains("secretword"), "{event}");
    }
    assert_eq!(helper.ask(r#"{"type":"status"}"#)["type"], "session");
    assert_eq!(helper.finish(), (vec![], 0));
    assert!(!state.join("pin").exists());

    let input = [HELLO.as_bytes(), b"\n{\"type\":\"\xff\"}\n"].concat();
    let (events, code) = talk_bytes(&state, &input);
    assert_eq!(error(&events[1]), ("bad_command", false));
    assert_eq!((events.len(), code), (2, 0));
}

#[test]
fn shutdown_and_end_of_input_stop_the_helper() {
    let (_root, state, _) = new_state();
    let (events, code) = talk(
        &state,
        &[HELLO, r#"{"type":"shutdown"}"#, r#"{"type":"status"}"#],
    );
    assert_eq!((events.len(), code), (1, 0));
    assert_eq!(talk(&state, &[]), (vec![], 0));

    // The last line may be cut short, so it is not carried out.
    let input = format!("{HELLO}\n{}", pin(LOWEST));
    let (events, code) = talk_bytes(&state, input.as_bytes());
    assert_eq!((events.len(), code), (1, 0));
    assert!(!state.join("pin").exists());
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn an_unclean_stop_is_reported_once() {
    let (_root, state, _) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    helper.process.kill().unwrap();
    helper.process.wait().unwrap();

    let (events, code) = talk(&state, &[HELLO]);
    assert_eq!(events[0]["type"], "hello");
    assert_eq!(error(&events[1]), ("unclean_stop", false));
    assert_eq!((events.len(), code), (2, 0));
    for last in [r#"{"type":"shutdown"}"#, r#"{"type":"status"}"#] {
        let (events, _) = talk(&state, &[HELLO, last]);
        assert!(
            events.iter().all(|event| event["type"] != "error"),
            "{events:?}"
        );
    }
}

#[test]
fn a_missing_session_file_is_reported_once_and_costs_nothing_else() {
    let (_root, state, _) = new_state();
    talk(&state, &[HELLO, &pin(LOWEST)]);
    let mut before = snapshot(&state);
    fs::remove_file(state.join("session.db")).unwrap();
    before.remove(&state.join("session.db"));

    let (events, code) = talk(&state, &[HELLO, r#"{"type":"status"}"#]);
    assert_eq!(events[0]["role"], "B");
    assert_eq!(error(&events[1]), ("session_lost", false));
    assert_eq!(events[2]["state"], "none");
    assert_eq!((events.len(), code), (3, 0));

    let mut after = snapshot(&state);
    assert!(after.remove(&state.join("session.db")).is_some());
    assert_eq!(after, before);
    assert_eq!(talk(&state, &[HELLO]).0.len(), 1);
}

#[test]
fn a_kill_after_a_lost_session_is_reported() {
    let (_root, state, _) = new_state();
    fs::remove_file(state.join("session.db")).unwrap();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    assert_eq!(error(&helper.event()), ("session_lost", false));
    // The answer shows that the file was created again.
    helper.ask(r#"{"type":"status"}"#);
    helper.process.kill().unwrap();
    helper.process.wait().unwrap();

    let (events, _) = talk(&state, &[HELLO]);
    assert_eq!(error(&events[1]), ("unclean_stop", false));
    assert_eq!(events.len(), 2);
}

#[test]
fn a_pin_that_cannot_be_saved_ends_the_helper_and_keeps_the_old_one() {
    let (_root, state, _) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    helper.ask(&pin(LOWEST));
    let saved = fs::read(state.join("pin")).unwrap();
    // Nothing can be created or renamed in a directory without write permission.
    set_mode(&state, 0o500);
    let event = helper.ask(&pin(HIGHEST));
    assert_eq!(error(&event), ("save_failed", true));
    assert_eq!(helper.finish(), (vec![], 1));
    set_mode(&state, 0o700);
    assert_eq!(fs::read(state.join("pin")).unwrap(), saved);
}

#[test]
fn a_database_that_cannot_be_saved_ends_the_helper() {
    let (_root, state, _) = new_state();
    let before = snapshot(&state);
    set_mode(&state, 0o500);
    let (events, code) = talk(&state, &[HELLO]);
    set_mode(&state, 0o700);
    assert_eq!(error(&events[0]), ("save_failed", true));
    assert_eq!((events.len(), code), (1, 1));
    assert_eq!(snapshot(&state), before);
}

#[test]
fn a_script_that_disappears_is_an_unclean_stop() {
    let (_root, state, _) = new_state();
    let mut helper = Helper::start(&state);
    helper.ask(HELLO);
    drop(helper.output);
    // Another test that is starting a process can hold a copy of the output for a
    // moment, so the first answer may still seem to arrive.
    let status = loop {
        let _ = writeln!(helper.input, r#"{{"type":"status"}}"#);
        if let Some(status) = helper.process.try_wait().unwrap() {
            break status;
        }
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(status.code(), Some(1));
    let (events, _) = talk(&state, &[HELLO]);
    assert_eq!(error(&events[1]), ("unclean_stop", false));
}
