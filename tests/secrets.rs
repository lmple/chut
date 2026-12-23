//! The identity key and chat never appear in anything the program prints.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

const HELLO: &str = r#"{"type":"hello","v":1}"#;
const PEER: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
/// How much of the key is enough to count as a leak.
const PART: usize = 9;

/// Runs chut and returns all it prints, on both outputs.
fn printed(command: &str, state: &Path, input: &[&str]) -> Vec<u8> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chut"))
        .args([command, "--state-dir"])
        .arg(state)
        .env("RUST_BACKTRACE", "full")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for line in input {
        // The helper may exit before it has read everything.
        let _ = writeln!(stdin, "{line}");
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    [output.stdout, output.stderr].concat()
}

fn base64(bytes: &[u8], last: [char; 2]) -> String {
    let digits: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(last)
        .collect();
    bytes
        .chunks_exact(3)
        .flat_map(|chunk| {
            let bits = u32::from_be_bytes([0, chunk[0], chunk[1], chunk[2]]);
            [18, 12, 6, 0].map(|shift| digits[(bits >> shift) as usize & 63])
        })
        .collect()
}

/// Every form in which a part of the key could be printed.
fn forms(part: &[u8]) -> Vec<Vec<u8>> {
    let hex: String = part.iter().map(|byte| format!("{byte:02x}")).collect();
    let debug = format!("{part:?}");
    vec![
        part.to_vec(),
        hex.to_uppercase().into_bytes(),
        hex.into_bytes(),
        debug.trim_matches(['[', ']']).as_bytes().to_vec(),
        debug.trim_matches(['[', ']']).replace(' ', "").into_bytes(),
        base64(part, ['+', '/']).into_bytes(),
        base64(part, ['-', '_']).into_bytes(),
    ]
}

fn contains(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|window| window == part)
}

fn leaks(text: &[u8], seed: &[u8]) -> bool {
    seed.windows(PART)
        .flat_map(forms)
        .any(|form| contains(text, &form))
}

#[test]
fn a_leak_would_be_noticed() {
    let seed: Vec<u8> = (100..132).collect();
    assert!(!leaks(b"nothing", &seed));
    for form in forms(&seed[..30]) {
        assert!(leaks(
            &[b"text ", form.as_slice(), b" text"].concat(),
            &seed
        ));
    }
}

#[test]
fn neither_the_key_nor_chat_is_printed() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let mut all = printed("init", &state, &[]);
    let identity = fs::read(state.join("identity")).unwrap();
    let seed = &identity[16..48];

    let pin = format!(r#"{{"type":"pin","fingerprint":"{PEER}"}}"#);
    let conversation = [
        HELLO,
        &pin,
        r#"{"type":"status"}"#,
        r#"{"type":"start"}"#,
        r#"{"type":"send_chat","id":1,"text":"secretword"}"#,
        r#"{"type":"send_chat","id":"1","text":"secretword"}"#,
        r#"{"type":"irc_line","text":"secretword"}"#,
        r#"{"type":"irc_line","text":"chut1:secretword"}"#,
        r#"{"type":"irc_line","text":"chut2:secretword"}"#,
        r#"{"type":"irc_line","text":"chut1:DtxudxIw1RKz3Umx:1:1:secretword"}"#,
        r#"{"type":"irc_state","connected":true,"target":"secretword","prefix_len":500}"#,
    ];
    all.extend(printed("helper", &state, &conversation));
    all.extend(printed("init", &state, &[]));

    fs::remove_file(state.join("session.db")).unwrap();
    all.extend(printed("helper", &state, &conversation));
    for name in ["identity", "pin", "session.db"] {
        let path = state.join(name);
        let good = fs::read(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        all.extend(printed("helper", &state, &conversation));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, &good[..good.len() - 1]).unwrap();
        all.extend(printed("helper", &state, &conversation));
        fs::write(&path, good).unwrap();
    }
    fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();
    all.extend(printed("helper", &state, &conversation));
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();

    let text = String::from_utf8_lossy(&all);
    for code in [
        "refused",
        "bad_command",
        "bad_frame",
        "unsupported_version",
        "session_lost",
        "state_exposed",
        "state_damaged",
        "save_failed",
    ] {
        assert!(text.contains(code), "{code} was not caused: {text}");
    }
    assert!(!leaks(&all, seed), "{text}");
    assert!(!text.contains("secretword"), "{text}");
}
