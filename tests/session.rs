//! Two running helpers, connected as by the WeeChat scripts and an IRC server.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use common::{HELLO, Helper, LOWEST, STATUS, error, irc_line, new_state, pin, set_mode};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const START: &str = r#"{"type":"start"}"#;
const REKEY: &str = r#"{"type":"rekey"}"#;
const CONNECTED: &str =
    r#"{"type":"irc_state","connected":true,"target":"peer","prefix_len":null}"#;
const FAST: &[&str] = &["--burst", "20", "--interval", "1"];
/// Longer than anything here takes.
const PATIENCE: Duration = Duration::from_secs(20);

/// A user, whose helper can be stopped and started.
struct User {
    _root: TempDir,
    state: PathBuf,
    fingerprint: String,
}

impl User {
    fn new() -> Self {
        let (root, state, fingerprint) = new_state();
        Self {
            _root: root,
            state,
            fingerprint,
        }
    }

    /// The users of role A and B.
    fn pair() -> (Self, Self) {
        let (one, two) = (Self::new(), Self::new());
        let (a, b) = if one.fingerprint < two.fingerprint {
            (one, two)
        } else {
            (two, one)
        };
        a.pin(&b.fingerprint);
        b.pin(&a.fingerprint);
        (a, b)
    }

    fn pin(&self, peer: &str) {
        let mut helper = Helper::start(&self.state);
        helper.ask(HELLO);
        assert_eq!(helper.ask(&pin(peer))["type"], "pinned");
        helper.finish();
    }

    /// A running helper that has said hello.
    fn run(&self, options: &[&str]) -> Running {
        let mut helper = Helper::start_with(&self.state, options);
        assert_eq!(helper.ask(HELLO)["type"], "hello");
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            for line in helper.output.lines() {
                let event = serde_json::from_str(&line.unwrap()).unwrap();
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        Running {
            process: helper.process,
            input: helper.input,
            events,
        }
    }
}

struct Running {
    process: Child,
    input: ChildStdin,
    events: Receiver<Value>,
}

impl Running {
    fn say(&mut self, command: &str) {
        writeln!(self.input, "{command}").unwrap();
    }

    fn hear(&mut self, lines: &[String]) {
        for line in lines {
            self.say(&irc_line(line));
        }
    }

    fn reconnect(&mut self) {
        self.say(&CONNECTED.replace("true", "false"));
        self.say(CONNECTED);
    }

    fn event(&self) -> Value {
        self.events.recv_timeout(PATIENCE).unwrap()
    }

    /// The next events: the texts of all lines before the first other event, and that one.
    fn lines(&self) -> (Vec<String>, Value) {
        let mut lines = Vec::new();
        loop {
            let event = self.event();
            if event["type"] != "send_line" {
                return (lines, event);
            }
            lines.push(event["text"].as_str().unwrap().to_owned());
        }
    }

    /// The lines that are sent now, which must be all of the message.
    fn message(&mut self) -> Vec<String> {
        let mut lines = vec![];
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < PATIENCE, "nothing was sent");
            // Sending comes before the next command, so the answer comes after it.
            self.say(STATUS);
            lines.extend(self.lines().0);
            if let Some(count) = lines.first().map(|line| count(line)) {
                assert_eq!(lines.len(), count);
                return lines;
            }
        }
    }

    /// Closes the input. Returns what was left to read, and the exit code.
    fn finish(self) -> (Vec<Value>, i32) {
        let Self {
            mut process,
            input,
            events,
        } = self;
        drop(input);
        let events = events.iter().collect();
        (events, process.wait().unwrap().code().unwrap())
    }

    fn kill(mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

/// How many lines the message of this line has.
fn count(line: &str) -> usize {
    line.split(':').nth(3).unwrap().parse().unwrap()
}

fn session(state: &str, epoch: Option<u64>, chat_paused: bool) -> Value {
    json!({"type": "session", "state": state, "epoch": epoch, "chat_paused": chat_paused})
}

/// Carries lines between the two until both have an active session. Returns all other
/// events of each.
fn connect(a: &mut Running, b: &mut Running) -> [Vec<Value>; 2] {
    let mut others = [Vec::new(), Vec::new()];
    let start = Instant::now();
    let is_active = |events: &Vec<Value>| events.last().is_some_and(|e| e["state"] == "active");
    while !others.iter().all(is_active) {
        assert!(start.elapsed() < PATIENCE, "{others:?}");
        for (side, others) in others.iter_mut().enumerate() {
            let (from, to) = if side == 0 {
                (&*a, &mut *b)
            } else {
                (&*b, &mut *a)
            };
            while let Ok(event) = from.events.recv_timeout(Duration::from_millis(5)) {
                if event["type"] == "send_line" {
                    to.say(&irc_line(event["text"].as_str().unwrap()));
                } else {
                    others.push(event);
                }
            }
        }
    }
    others
}

#[test]
fn both_users_start_and_get_one_session() {
    let (user_a, user_b) = User::pair();
    for a_is_first in [true, false] {
        // The second time, the session is replaced.
        let old = (!a_is_first).then_some(1);
        let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
        a.say(CONNECTED);
        b.say(CONNECTED);
        if a_is_first {
            a.say(START);
            assert_eq!(a.event(), session("waiting_for_offer", old, true));
            b.say(START);
        } else {
            b.say(START);
            assert_eq!(b.event(), session("offered", old, true));
            for line in b.message() {
                a.say(&irc_line(&line));
            }
            let offer = a.event();
            assert_eq!(offer["type"], "offer");
            assert_eq!(offer["fingerprint"], user_b.fingerprint);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            // It can be a second ahead, because it is later than the last one.
            let difference = now.abs_diff(offer["created"].as_u64().unwrap());
            assert!(difference < 60, "{difference}");
            a.say(START);
        }
        let [from_a, from_b] = connect(&mut a, &mut b);
        let active = session("active", Some(1), false);
        assert_eq!(from_a, [session("welcoming", old, true), active.clone()]);
        let expected = [session("offered", old, true), active.clone()];
        assert_eq!(from_b, expected[usize::from(!a_is_first)..]);

        // Nothing is left to be sent.
        for mut side in [a, b] {
            side.say(STATUS);
            assert_eq!(side.event(), active);
            assert_eq!(side.finish(), (vec![], 0));
        }
    }
}

#[test]
fn nothing_is_sent_if_it_cannot_be_saved() {
    let (user_a, user_b) = User::pair();
    let mut b = user_b.run(FAST);
    b.say(CONNECTED);
    // SQLite cannot create its journal then.
    set_mode(&user_b.state, 0o500);
    b.say(START);
    let (lines, event) = b.lines();
    assert_eq!(error(&event), ("save_failed", true));
    assert_eq!(lines.len(), 0);
    assert_eq!(b.finish(), (vec![], 1));
    set_mode(&user_b.state, 0o700);

    let mut b = user_b.run(FAST);
    assert_eq!(error(&b.event()), ("unclean_stop", false));
    b.say(STATUS);
    assert_eq!(b.event(), session("none", None, false));
    b.say(CONNECTED);
    b.say(START);
    b.event();
    let offer = b.message();

    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    a.say(START);
    a.event();
    set_mode(&user_a.state, 0o500);
    for line in &offer {
        a.say(&irc_line(line));
    }
    let (lines, event) = a.lines();
    assert_eq!(error(&event), ("save_failed", true));
    assert_eq!(lines.len(), 0);
    assert_eq!(a.finish(), (vec![], 1));
    set_mode(&user_a.state, 0o700);
}

#[test]
fn the_same_bytes_are_sent_after_a_restart_and_the_start_stays_open() {
    let (user_a, user_b) = User::pair();
    let mut b = user_b.run(FAST);
    b.say(CONNECTED);
    b.say(START);
    b.event();
    let offer = b.message();
    assert_eq!(b.finish(), (vec![], 0));

    let mut b = user_b.run(FAST);
    b.say(STATUS);
    assert_eq!(b.event(), session("offered", None, true));
    b.say(CONNECTED);
    assert_eq!(b.message(), offer);
    b.kill();

    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    a.say(START);
    a.event();
    for line in &offer {
        a.say(&irc_line(line));
    }
    let (_, event) = a.lines();
    assert_eq!(event, session("welcoming", None, true));
    let welcome = a.message();
    a.kill();

    let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
    for side in [&mut a, &mut b] {
        assert_eq!(error(&side.event()), ("unclean_stop", false));
        side.say(CONNECTED);
    }
    assert_eq!(a.message(), welcome);
    assert_eq!(b.message(), offer);
    for line in &welcome {
        b.say(&irc_line(line));
    }
    let active = session("active", Some(1), false);
    assert_eq!(
        connect(&mut a, &mut b),
        [vec![active.clone()], vec![active]]
    );
}

/// What arrives of these lines the first time: not all, from last to first, and twice.
fn badly(lines: &[String]) -> Vec<String> {
    let arriving = lines.iter().enumerate().filter(|(i, _)| i % 3 != 1);
    let backwards = arriving.rev().map(|(_, line)| line.clone());
    backwards.flat_map(|line| [line.clone(), line]).collect()
}

/// The other lines, when all are sent again.
fn missing(lines: &[String]) -> Vec<String> {
    let arrived = badly(lines);
    let missing = lines.iter().filter(|line| !arrived.contains(line));
    missing.cloned().collect()
}

#[test]
fn lost_shuffled_and_doubled_lines_still_give_a_session() {
    let (user_a, user_b) = User::pair();
    let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
    for side in [&mut a, &mut b] {
        side.say(CONNECTED);
        side.say(START);
        side.event();
    }
    let offer = b.message();
    a.hear(&badly(&offer));
    a.say(STATUS);
    assert_eq!(a.event(), session("waiting_for_offer", None, true));
    // Sooner than after 30 seconds, it is sent again only after a new connection.
    b.reconnect();
    assert_eq!(b.message(), offer);
    a.hear(&missing(&offer));
    assert_eq!(a.event(), session("welcoming", None, true));

    let welcome = a.message();
    b.hear(&badly(&welcome));
    b.say(STATUS);
    assert_eq!(b.event(), session("offered", None, true));
    // A's burst is used up, unless it starts again.
    a.finish();
    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    assert_eq!(a.message(), welcome);
    b.hear(&missing(&welcome));
    let active = session("active", Some(1), false);
    assert_eq!(b.event(), active);

    // The acknowledgement is lost. Without a restart, the next one takes 10 seconds.
    let ack = b.message();
    for side in [a, b] {
        side.finish();
    }
    let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
    a.say(CONNECTED);
    b.say(CONNECTED);
    let again = a.message();
    assert_eq!(again, welcome);
    b.hear(&again);
    assert_eq!(b.message(), ack);
    a.hear(&ack);
    assert_eq!(a.event(), active);
}

#[test]
fn lines_are_sent_at_the_given_pace() {
    for (burst, interval) in [("3", "1"), ("7", "10")] {
        let user = User::new();
        // Against the lowest fingerprint this side has role B, which makes the offer.
        user.pin(LOWEST);
        let mut b = user.run(&["--burst", burst, "--interval", interval]);
        b.say(CONNECTED);
        b.say(START);
        b.event();
        let start = Instant::now();
        b.say(STATUS);
        let (lines, _) = b.lines();
        assert_eq!(lines.len(), burst.parse::<usize>().unwrap());
        let next = b.events.recv_timeout(Duration::from_millis(3000));
        assert_eq!(next.is_ok(), interval == "1");
        if next.is_ok() {
            assert!(start.elapsed() > Duration::from_millis(900));
        }
    }
}

#[test]
fn a_new_pin_stops_the_sending() {
    let user = User::new();
    user.pin(LOWEST);
    let mut b = user.run(&["--burst", "1", "--interval", "1"]);
    b.say(CONNECTED);
    b.say(START);
    b.event();
    b.say(&pin(&format!("{}1", &LOWEST[1..])));
    assert_eq!(b.lines().1["type"], "pinned");
    assert_eq!(b.event(), session("none", None, false));
    let later = b.events.recv_timeout(Duration::from_millis(1500));
    assert!(later.is_err(), "{later:?}");
}

#[test]
fn a_flood_of_offers_from_another_key_gives_one_report() {
    let (user_a, _) = User::pair();
    let (_, stranger) = User::pair();
    let mut other = stranger.run(FAST);
    other.say(CONNECTED);
    other.say(START);
    other.event();
    let offer = other.message();

    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    a.say(START);
    let waiting = session("waiting_for_offer", None, true);
    assert_eq!(a.event(), waiting);
    for _ in 0..50 {
        for line in &offer {
            a.say(&irc_line(line));
        }
    }
    let report = a.event();
    assert_eq!(error(&report), ("unpinned_identity", false));
    let message = report["message"].as_str().unwrap();
    assert!(message.contains(&stranger.fingerprint), "{message}");
    a.say(STATUS);
    assert_eq!(a.event(), waiting);
    assert_eq!(a.finish(), (vec![], 0));
}

#[test]
fn a_pre_shared_key_that_others_can_read_ends_the_helper() {
    let (user_a, _) = User::pair();
    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    let path = user_a.state.join("psk");
    std::fs::write(&path, "0".repeat(64)).unwrap();
    set_mode(&path, 0o644);
    a.say(START);
    assert_eq!(error(&a.event()), ("state_exposed", true));
    assert_eq!(a.finish(), (vec![], 1));

    let mut a = Helper::start(&user_a.state);
    assert_eq!(error(&a.ask(HELLO)), ("state_exposed", true));
    assert_eq!(a.finish(), (vec![], 1));
}

#[test]
fn both_users_can_replace_the_keys() {
    let (user_a, user_b) = User::pair();
    let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
    for side in [&mut a, &mut b] {
        side.say(CONNECTED);
        side.say(START);
    }
    connect(&mut a, &mut b);
    let updated = |epoch: u64| json!({"type": "updated", "epoch": epoch});
    let updating = |epoch| session("updating", Some(epoch), true);
    let active = |epoch| session("active", Some(epoch), false);

    b.say(REKEY);
    let [from_a, from_b] = connect(&mut a, &mut b);
    assert_eq!(from_b, [updating(1), updated(2), active(2)]);
    assert_eq!(from_a, [updating(2), updated(2), active(2)]);

    a.say(REKEY);
    let [from_a, from_b] = connect(&mut a, &mut b);
    assert_eq!(from_a, [updating(3), updated(3), active(3)]);
    assert_eq!(from_b, [updated(3), active(3)]);

    // The new keys are still there after a restart.
    assert_eq!(a.finish(), (vec![], 0));
    let mut a = user_a.run(FAST);
    a.say(CONNECTED);
    a.say(r#"{"type":"send_chat","id":1,"text":"hi"}"#);
    let (line, event) = a.lines();
    assert_eq!(event["status"], "sent");
    b.hear(&line);
    let chat = json!({"type": "chat", "seq": 1, "text": "hi", "late": false});
    assert_eq!(b.event(), chat);
    for side in [a, b] {
        assert_eq!(side.finish(), (vec![], 0));
    }
}

#[test]
fn chat_is_sent_in_order_without_any_further_command() {
    let (user_a, user_b) = User::pair();
    let (mut a, mut b) = (user_a.run(FAST), user_b.run(FAST));
    for side in [&mut a, &mut b] {
        side.say(CONNECTED);
        side.say(START);
    }
    connect(&mut a, &mut b);
    assert_eq!(a.finish().1, 0);

    // The session is still there after a restart.
    let mut a = user_a.run(&["--burst", "4", "--interval", "1"]);
    a.say(CONNECTED);
    let long = "é".repeat(700);
    for (id, text) in [(1, long.as_str()), (2, "short")] {
        a.say(&json!({"type": "send_chat", "id": id, "text": text}).to_string());
    }
    let (first, event) = a.lines();
    assert_eq!((first.len(), &event["status"]), (4, &json!("queued")));
    let (none, event) = a.lines();
    assert_eq!((none.len(), &event["status"]), (0, &json!("queued")));
    let (rest, event) = a.lines();
    assert_eq!(first.len() + rest.len(), count(&first[0]));
    let sent = |id| json!({"type": "chat_status", "id": id, "status": "sent", "reason": null});
    assert_eq!(event, sent(1));
    let (last, event) = a.lines();
    assert_eq!((last.len(), event), (1, sent(2)));

    for lines in [first, rest, last] {
        b.hear(&lines);
    }
    let chat = |seq, text| json!({"type": "chat", "seq": seq, "text": text, "late": false});
    assert_eq!(b.event(), chat(1, long.as_str()));
    assert_eq!(b.event(), chat(2, "short"));
    b.say(r#"{"type":"send_chat","id":1,"text":"answer"}"#);
    let (answer, event) = b.lines();
    assert_eq!(event, sent(1));
    a.hear(&answer);
    assert_eq!(a.event(), chat(1, "answer"));
    for side in [a, b] {
        assert_eq!(side.finish(), (vec![], 0));
    }
}
