//! No key and no chat ever appears in anything the program prints.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use chut::frame::{Room, parse, split};
use rusqlite::types::Value as Column;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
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
    printed_with(&[command], state, input)
}

fn printed_with(arguments: &[&str], state: &Path, input: &[&str]) -> Vec<u8> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chut"))
        .args(arguments)
        .arg("--state-dir")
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

/// Whether the text has any part of any secret, in any form.
fn leaks(text: &[u8], secrets: &[Vec<u8>]) -> bool {
    // Sorted by length, so that the text is read only once for each length.
    let mut wanted: BTreeMap<usize, HashSet<Vec<u8>>> = BTreeMap::new();
    for part in secrets.iter().flat_map(|secret| secret.windows(PART)) {
        for form in forms(part) {
            wanted.entry(form.len()).or_default().insert(form);
        }
    }
    wanted
        .iter()
        .any(|(length, forms)| text.windows(*length).any(|window| forms.contains(window)))
}

#[test]
fn a_leak_would_be_noticed() {
    let seed: Vec<u8> = (100..132).collect();
    let secrets = [vec![0; 48], seed.clone()];
    assert!(!leaks(b"nothing", &secrets));
    for form in forms(&seed[..30]) {
        assert!(leaks(
            &[b"text ", form.as_slice(), b" text"].concat(),
            &secrets
        ));
    }
}

#[test]
fn neither_the_key_nor_chat_is_printed() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let mut all = printed("init", &state, &[]);
    let identity = fs::read(state.join("identity")).unwrap();
    let seed = identity[16..48].to_vec();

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
    assert!(!leaks(&all, &[seed]), "{text}");
    assert!(!text.contains("secretword"), "{text}");
}

/// Every list of bytes in the values of OpenMLS for which `wanted` accepts a name on the
/// way to it.
fn byte_lists(value: &Value, wanted: &impl Fn(&str) -> bool, found: bool) -> Vec<Vec<u8>> {
    match value {
        Value::Object(fields) => fields
            .iter()
            .flat_map(|(name, value)| byte_lists(value, wanted, found || wanted(name)))
            .collect(),
        Value::Array(items) => {
            let bytes: Option<Vec<u8>> = items
                .iter()
                .map(|item| item.as_u64().and_then(|byte| byte.try_into().ok()))
                .collect();
            match bytes {
                Some(bytes) if found && bytes.len() >= 16 => vec![bytes],
                Some(_) => Vec::new(),
                None => items
                    .iter()
                    .flat_map(|item| byte_lists(item, wanted, found))
                    .collect(),
            }
        }
        _ => Vec::new(),
    }
}

/// The same for everything in the tables of OpenMLS.
fn stored(state: &Path, wanted: impl Fn(&str) -> bool) -> Vec<Vec<u8>> {
    let path = state.join("session.db");
    let store = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let tables = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'openmls_%'";
    let tables: Vec<String> = store
        .prepare(tables)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut lists = Vec::new();
    for table in tables {
        let mut rows = store.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = rows.column_count();
        let mut rows = rows.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                let json = match row.get(column).unwrap() {
                    Column::Blob(json) => json,
                    Column::Text(json) => json.into_bytes(),
                    _ => continue,
                };
                if let Ok(value) = serde_json::from_slice(&json) {
                    lists.extend(byte_lists(&value, &wanted, false));
                }
            }
        }
    }
    lists
}

/// The names that OpenMLS gives to what must stay secret.
fn is_secret(name: &str) -> bool {
    [
        "secret",
        "private_key",
        "private_init_key",
        "private_encryption_key",
    ]
    .contains(&name)
}

/// The lines to send among everything printed.
fn sent(printed: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(printed)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "send_line")
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect()
}

/// The same messages with another last byte, in valid lines, so that decryption refuses them.
fn changed(lines: &[String]) -> Vec<String> {
    let frames: Vec<_> = lines
        .iter()
        .map(|line| parse(line).unwrap().unwrap())
        .collect();
    let messages = frames.chunk_by(|one, next| one.id == next.id);
    messages
        .flat_map(|frames| {
            let mut message: Vec<u8> = frames.iter().flat_map(|f| f.payload.clone()).collect();
            *message.last_mut().unwrap() ^= 1;
            split(&message, Room::new(None, "peer").unwrap()).unwrap()
        })
        .map(|line| line.as_str().to_owned())
        .collect()
}

/// All that is printed, without the chat that the user is meant to see.
fn without_chat(printed: &[u8]) -> Vec<u8> {
    printed
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| {
            let event = serde_json::from_slice::<Value>(line);
            !event.is_ok_and(|event| event["type"] == "chat")
        })
        .flatten()
        .copied()
        .collect()
}

/// Everything in the files of the directory, in pieces that overlap by more than a form of
/// a part. Most of them are the same each time, and have to be searched only once.
fn pieces(state: &Path) -> Vec<Vec<u8>> {
    let pieces = |bytes: Vec<u8>| -> Vec<Vec<u8>> {
        let starts = (0..bytes.len()).step_by(4096);
        let piece = |start: usize| bytes[start..bytes.len().min(start + 4096 + 64)].to_vec();
        starts.map(piece).collect()
    };
    fs::read_dir(state)
        .unwrap()
        .flat_map(|entry| pieces(fs::read(entry.unwrap().path()).unwrap()))
        .collect()
}

#[test]
fn no_key_and_no_chat_of_a_session_is_printed_or_kept() {
    const CONNECTED: &str =
        r#"{"type":"irc_state","connected":true,"target":"peer","prefix_len":null}"#;
    const START: &str = r#"{"type":"start"}"#;
    const STATUS: &str = r#"{"type":"status"}"#;
    const REKEY: &str = r#"{"type":"rekey"}"#;

    let root = tempfile::tempdir().unwrap();
    let mut states = ["one", "two"].map(|name| root.path().join(name));
    let mut all = Vec::new();
    let mut fingerprints = states.each_ref().map(|state| {
        let printed = printed("init", state, &[]);
        all.extend(&printed);
        String::from_utf8(printed).unwrap().trim().to_owned()
    });
    if fingerprints[0] > fingerprints[1] {
        fingerprints.reverse();
        states.reverse();
    }
    // Not words, which could be in a message for the user.
    let psk: Vec<u8> = (0..32).map(|i| 11 + 7 * i).collect();
    let digits: String = psk.iter().map(|byte| format!("{byte:02x}")).collect();
    // Neither of them has a part that is in anything else. The first needs many lines.
    let long: String = (0..300).map(|i| format!("{:x}~", i * 7919)).collect();
    let texts = [long.as_str(), "zebra~quilt~4711"];
    let set_psk = |state: &Path, digits: &str| {
        let path = state.join("psk");
        fs::write(&path, digits).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    };
    let mut secrets = vec![psk];
    for (state, peer) in states.iter().zip(fingerprints.iter().rev()) {
        set_psk(state, &digits);
        let pin = json!({"type": "pin", "fingerprint": peer}).to_string();
        all.extend(printed("helper", state, &[HELLO, &pin]));
        secrets.push(fs::read(state.join("identity")).unwrap()[16..48].to_vec());
    }

    let mut kept = HashSet::new();
    // Each turn is a helper that gets these commands and lines, and ends.
    let mut turn = |side: usize, commands: &[&str], lines: &[String]| {
        let lines = lines
            .iter()
            .map(|line| json!({"type": "irc_line", "text": line}).to_string());
        let lines: Vec<String> = lines.collect();
        let input: Vec<&str> = [HELLO, CONNECTED]
            .into_iter()
            .chain(commands.iter().copied())
            .chain(lines.iter().map(String::as_str))
            .chain([STATUS])
            .collect();
        let printed = printed_with(&["helper", "--burst", "20"], &states[side], &input);
        all.extend(&printed);
        secrets.extend(stored(&states[side], is_secret));
        kept.extend(pieces(&states[side]));
        printed
    };
    let offer = sent(&turn(1, &[START], &[]));
    let public = stored(&states[1], |name| name == "init_key");
    let welcome = sent(&turn(0, &[START], &offer));
    let answer = turn(1, &[], &welcome);
    let ack = sent(&answer).last().unwrap().clone();
    let last = turn(0, &[], std::slice::from_ref(&ack));
    for printed in [&answer, &last] {
        assert!(String::from_utf8_lossy(printed).contains(r#""state":"active""#));
    }

    // Chat in both directions, also some that is never sent, refused, and changed on its way.
    let chat = |id: u64, text: &str| json!({"type": "send_chat", "id": id, "text": text});
    let chat = texts.map(|text| chat(1, text).to_string());
    let too_long = json!({"type": "send_chat", "id": 2, "text": long.repeat(4)}).to_string();
    let disconnected = CONNECTED.replace("true", "false");
    for (from, to) in [(0, 1), (1, 0)] {
        for (command, text) in chat.iter().zip(texts) {
            turn(from, &[&disconnected, command, &too_long], &[]);
            let lines = sent(&turn(from, &[command, &too_long], &[]));
            let mut damaged = lines.clone();
            damaged[0].replace_range(200..204, "AAAA");
            assert_ne!(damaged, lines);
            turn(to, &[], &damaged);
            let shown = turn(to, &[], &lines);
            assert!(leaks(&shown, &[text.into()]), "the chat is not shown");
            // The second time it is a replay.
            assert!(!leaks(&turn(to, &[], &lines), &[text.into()]));
        }
    }

    // Both users replace the keys. Each step comes also with messages that somebody has
    // changed, and at the end there is chat with the new keys.
    let secrets_of = |side: usize| HashSet::<Vec<u8>>::from_iter(stored(&states[side], is_secret));
    for first in [1, 0] {
        let old = [secrets_of(0), secrets_of(1)];
        let mut side = first;
        let mut lines = sent(&turn(side, &[REKEY], &[]));
        let waiting = secrets_of(side).difference(&old[side]).count();
        assert!(waiting > 0, "the new keys are not found");
        let mut is_updated = [false; 2];
        while !lines.is_empty() {
            side = 1 - side;
            turn(side, &[], &changed(&lines));
            let printed = turn(side, &[], &lines);
            is_updated[side] |= String::from_utf8_lossy(&printed).contains(r#""type":"updated""#);
            lines = sent(&printed);
        }
        assert_eq!(is_updated, [true; 2]);
        for (side, old) in old.iter().enumerate() {
            let new = secrets_of(side).difference(old).count();
            println!("{waiting} new secrets while it waits, {new} after it");
            assert!(new > 10);
        }
        let lines = sent(&turn(first, &[&chat[1]], &[]));
        assert!(leaks(&turn(1 - first, &[], &lines), &[texts[1].into()]));
    }

    // What is refused, with a session on both sides.
    turn(0, &[], &[ack]);
    turn(0, &[], &offer);
    turn(1, &[], &offer);
    let mut damaged = welcome.clone();
    damaged[1].replace_range(40..44, "AAAA");
    turn(1, &[], &damaged);
    // Another key on B's side, and then a file that is not one.
    let offer = sent(&turn(1, &[START], &[]));
    let welcome = sent(&turn(0, &[START], &offer));
    let other = digits.replace('0', "1");
    set_psk(&states[1], &other);
    turn(1, &[], &welcome);
    set_psk(&states[1], &digits[1..]);
    turn(1, &[START], &welcome);

    let text = String::from_utf8_lossy(&all);
    for code in ["rejected_message", "bad_frame", "psk_mismatch", "refused"] {
        assert!(text.contains(code), "{code} was not caused");
    }
    secrets.sort();
    secrets.dedup();
    println!("{} secrets, {} bytes printed", secrets.len(), all.len());
    assert!(secrets.len() > 30);
    // The search does find a key in the lines, if it is a public one.
    assert!(leaks(&all, &public));
    // Which one it is does not matter, only that the message does not repeat it.
    assert!(!leaks(&all, &secrets), "a secret is printed");
    assert!(!text.contains(&digits[..18]) && !text.contains(&other[..18]));

    // The search does find chat where it belongs.
    let chat = texts.map(|text| text.as_bytes().to_vec());
    assert!(leaks(&all, &chat));
    assert!(!leaks(&without_chat(&all), &chat), "chat is printed");
    let kept: Vec<u8> = kept.into_iter().flatten().collect();
    println!("{} bytes in files", kept.len());
    assert!(!leaks(&kept, &chat), "chat is in a file");
}
