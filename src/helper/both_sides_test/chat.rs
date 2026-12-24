//! Chat from command to event: what is sent, in which order, and what is reported.

use super::*;
use crate::mls::VALID_FOR;

mod faults;
mod updates;

/// A length of text that needs 12 lines.
const TWELVE_LINES: usize = 2900;
/// The number of lines of an offer.
const OFFER: usize = 11;

pub(super) fn send(id: u64, text: &str) -> String {
    json!({"type": "send_chat", "id": id, "text": text}).to_string()
}

fn disconnected() -> String {
    json!({"type": "irc_state", "connected": false, "target": NICK, "prefix_len": null}).to_string()
}

fn status(id: u64, status: &str) -> (u64, String) {
    (id, status.to_owned())
}

pub(super) fn shown(seq: u64, text: &str) -> Value {
    json!({"type": "chat", "seq": seq, "text": text, "late": false})
}

impl World {
    /// Both sides are connected, and nothing is on its way.
    fn ready(root: &Path, pace: Pace) -> Self {
        let mut world = Self::with_pace(root, NONE, pace);
        for side in [A, B] {
            world.say(side, &connected());
            world.say(side, START);
        }
        world.settle();
        world.assert_connected();
        // All lines that the pace saves up can be used again.
        world.time += Duration::from_secs(100);
        world.forget();
        world
    }

    fn forget(&mut self) {
        self.sent.clear();
        for side in &mut self.sides {
            side.events.clear();
            side.lines.clear();
        }
    }

    /// Lets time pass for one side, and nothing arrives.
    fn wait(&mut self, side: usize, seconds: u64) {
        for _ in 0..seconds {
            self.time += Duration::from_secs(1);
            let now = self.now();
            let Side {
                running, output, ..
            } = &mut self.sides[side];
            must(running.poll(now, output));
            self.collect(side);
        }
    }

    /// How many lines of each message a side has sent in a row.
    fn runs_of(&self, side: usize) -> Vec<usize> {
        counts(&self.sides[side].lines)
    }

    /// The ids and what was reported about them, and that there is a reason if needed.
    fn statuses(&self, side: usize) -> Vec<(u64, String)> {
        let events = self.sides[side].events.iter();
        events
            .filter(|event| event["type"] == "chat_status")
            .map(|event| {
                let status = event["status"].as_str().unwrap();
                assert_eq!(event["reason"].is_null(), status == "sent", "{event}");
                (event["id"].as_u64().unwrap(), status.to_owned())
            })
            .collect()
    }

    fn reasons(&self, side: usize) -> Vec<String> {
        let events = self.sides[side].events.iter();
        events
            .filter_map(|event| event["reason"].as_str())
            .map(str::to_owned)
            .collect()
    }

    /// Chat that is shown, and gaps.
    pub(super) fn chat(&self, side: usize) -> Vec<Value> {
        let events = self.sides[side].events.iter();
        events
            .filter(|event| ["chat", "gap"].contains(&event["type"].as_str().unwrap()))
            .cloned()
            .collect()
    }

    fn errors(&self, side: usize) -> Vec<Value> {
        let events = self.sides[side].events.iter();
        events
            .filter(|event| event["type"] == "error")
            .map(|event| event["code"].clone())
            .collect()
    }

    fn file(&self, side: usize) -> Vec<u8> {
        fs::read(self.sides[side].path.join(crate::store::FILE)).unwrap()
    }
}

const REKEY: &str = r#"{"type":"rekey"}"#;

#[test]
fn a_short_message_is_sent_at_once() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    for (from, to) in [(A, B), (B, A)] {
        world.forget();
        world.say(from, &send(7, "hi"));
        assert_eq!(world.sent.len(), 1);
        assert_eq!(world.statuses(from), [status(7, "sent")]);
        world.settle();
        assert_eq!(world.chat(to), [shown(1, "hi")]);
        assert_eq!(world.sides[from].events.len(), 1);
        assert_eq!(world.sides[to].events.len(), 1);
    }
}

#[test]
fn a_long_message_is_queued_and_then_sent() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    let long = "x".repeat(TWELVE_LINES);
    world.say(A, &send(1, &long));
    assert_eq!(world.sent.len(), 4);
    assert_eq!(world.statuses(A), [status(1, "queued")]);
    let before = world.file(A);
    world.say(A, &send(2, "next"));
    assert_eq!(world.statuses(A)[1..], [status(2, "queued")]);
    world.wait(A, 15);
    assert!(world.file(A) == before);
    assert_eq!((world.sent.len(), world.statuses(A).len()), (11, 2));
    world.wait(A, 1);
    assert_eq!(world.sent.len(), 12);
    assert_eq!(world.statuses(A)[2..], [status(1, "sent")]);
    world.settle();
    assert_eq!(world.statuses(A)[3..], [status(2, "sent")]);
    assert_eq!(counts(&world.sent), [12, 1]);
    assert_eq!(world.chat(B), [shown(1, &long), shown(2, "next")]);
    let reasons = world.reasons(A);
    assert!(reasons[0].contains("one by one"), "{reasons:?}");
    assert!(reasons[1].contains("before it"), "{reasons:?}");
}

#[test]
fn chat_waits_for_irc_without_being_encrypted() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    world.say(A, &disconnected());
    let before = world.file(A);
    for id in 1..=51 {
        world.say(A, &send(id, &format!("text {id}")));
    }
    // It is not in the file either, and the state is still active.
    assert!(world.file(A) == before);
    assert_eq!(world.sent.len(), 0);
    let mut expected: Vec<_> = (1..=50).map(|id| status(id, "queued")).collect();
    expected.push(status(51, "refused"));
    assert_eq!(world.statuses(A), expected);
    let reasons = world.reasons(A);
    assert!(reasons[0].contains("IRC connection"), "{reasons:?}");
    assert!(reasons[50].contains("50"), "{reasons:?}");
    world.say(A, r#"{"type":"status"}"#);
    let session = world.sides[A].events.pop().unwrap();
    assert_eq!(session["state"], "active");
    assert_eq!(session["chat_paused"], false);

    world.say(A, &connected());
    world.settle();
    let sent: Vec<_> = (1..=50).map(|id| status(id, "sent")).collect();
    assert_eq!(world.statuses(A)[51..], sent);
    let texts: Vec<_> = (1..=50)
        .map(|id| shown(id, &format!("text {id}")))
        .collect();
    assert_eq!(world.chat(B), texts);
}

#[test]
fn chat_that_cannot_be_sent_is_refused_and_leaves_no_gap() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    let before = world.file(A);
    world.say(A, &send(1, ""));
    world.say(A, &send(2, &"x".repeat(4097)));
    // With this prefix a line has room for only 48 bytes.
    let narrow = json!({"type": "irc_state", "connected": true, "target": NICK,
        "prefix_len": 512 - 2 - 64 - 29 - 10 - NICK.len()});
    world.say(A, &narrow.to_string());
    world.say(A, &send(3, &"x".repeat(4096)));
    assert_eq!(world.sent.len(), 0);
    assert!(world.file(A) == before);
    let refused = [1, 2, 3].map(|id| status(id, "refused"));
    assert_eq!(world.statuses(A), refused);
    let reasons = world.reasons(A);
    assert!(reasons[0].contains("4096 bytes") && reasons[1].contains("4096 bytes"));
    assert!(reasons[2].contains("lines"), "{reasons:?}");
    world.say(A, &send(4, "fits"));
    world.settle();
    assert_eq!(world.statuses(A).last(), Some(&status(4, "sent")));
    assert_eq!(world.chat(B), [shown(1, "fits")]);
}

#[test]
fn chat_needs_a_session_or_a_start() {
    let root = pair();
    let mut world = World::with_pace(root.path(), NONE, Pace::default());
    for side in [A, B] {
        world.say(side, &connected());
        world.say(side, &send(1, "too early"));
        world.say(side, START);
        world.say(side, &send(2, "early"));
        world.say(side, &send(3, "also early"));
        let expected = [
            status(1, "refused"),
            status(2, "queued"),
            status(3, "queued"),
        ];
        assert_eq!(world.statuses(side), expected);
        let reasons = world.reasons(side);
        assert!(reasons[0].contains("run start"), "{reasons:?}");
        assert!(reasons[1].contains("session"), "{reasons:?}");
    }
    world.settle();
    world.assert_connected();
    for side in [A, B] {
        let sent = [status(2, "sent"), status(3, "sent")];
        assert_eq!(world.statuses(side)[3..], sent);
        assert_eq!(
            world.chat(side),
            [shown(1, "early"), shown(2, "also early")]
        );
    }
}

/// SES-11 and SES-28: a message that is half sent is finished in the old session, and the
/// others are sent in the new one.
#[test]
fn start_finishes_one_message_and_keeps_the_others() {
    for (disconnects, side) in [(false, A), (true, A), (false, B), (true, B)] {
        let root = pair();
        let mut world = World::ready(root.path(), Pace::default());
        let old = world.sides[side].current();
        let long = "x".repeat(TWELVE_LINES);
        world.say(side, &send(1, &long));
        world.say(side, &send(2, "two"));
        world.say(side, &send(3, "three"));
        world.wait(side, 2);
        assert_eq!(world.sent.len(), 5);
        if disconnects {
            world.say(side, &disconnected());
        }
        world.say(side, START);
        world.say(1 - side, START);
        if disconnects {
            world.wait(side, 100);
            world.say(side, &connected());
        }
        world.settle();
        world.assert_connected();
        assert_ne!(world.sides[side].current(), old);

        let of_side = world.runs_of(side);
        // After a disconnect, all 12 lines are sent again.
        let first = if disconnects { 5 + 12 } else { 12 };
        let control = if side == A { 17 } else { OFFER };
        assert_eq!(of_side[..2], [first, control]);
        assert_eq!(of_side[of_side.len() - 2..], [1, 1]);
        let expected = [shown(1, &long), shown(1, "two"), shown(2, "three")];
        assert_eq!(world.chat(1 - side), expected);
        let sent = [1, 2, 3].map(|id| status(id, "sent"));
        assert_eq!(world.statuses(side)[3..], sent);
        assert_eq!(world.errors(side), [] as [Value; 0]);
    }
}

#[test]
fn a_new_pin_refuses_all_chat_and_stops_in_the_middle() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    world.say(A, &send(1, &"x".repeat(TWELVE_LINES)));
    world.say(A, &send(2, "two"));
    world.say(A, &send(3, "three"));
    world.wait(A, 2);
    assert_eq!(world.sent.len(), 5);
    let pin = json!({"type": "pin", "fingerprint": "f".repeat(64)}).to_string();
    world.say(A, &pin);
    let refused = [1, 2, 3].map(|id| status(id, "refused"));
    assert_eq!(world.statuses(A)[3..], refused);
    world.say(A, START);
    world.wait(A, 1000);
    assert_eq!(world.sent.len(), 5);
    assert_eq!(world.statuses(A).len(), 6);
}

#[test]
fn an_expired_start_refuses_chat_only_without_a_session() {
    let root = pair();
    let mut world = World::with_pace(root.path(), NONE, Pace::default());
    // Only B's offer has a date. It never arrives.
    world.say(B, START);
    world.say(B, &send(1, "early"));
    world.time += Duration::from_secs(VALID_FOR);
    world.wait(B, 1);
    assert_eq!(world.errors(B), ["expired"]);
    let expected = [status(1, "queued"), status(1, "refused")];
    assert_eq!(world.statuses(B), expected);
    assert_eq!(world.sent.len(), 0);

    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    world.say(B, &disconnected());
    world.say(B, START);
    world.say(B, &send(1, "old session"));
    world.time += Duration::from_secs(VALID_FOR);
    world.wait(B, 1);
    assert_eq!(world.errors(B), ["expired"]);
    assert_eq!(world.statuses(B), [status(1, "queued")]);
    world.say(B, &connected());
    world.say(A, r#"{"type":"status"}"#);
    let line = world.sent.pop().unwrap();
    assert_eq!(world.sent.len(), 0);
    world.say(A, &irc_line(&line));
    assert_eq!(world.chat(A), [shown(1, "old session")]);
    assert_eq!(world.statuses(B)[1..], [status(1, "sent")]);
}

#[test]
fn lines_that_become_shorter_in_the_middle_leave_a_gap() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    world.say(A, &send(1, &"x".repeat(4096)));
    assert_eq!(world.sent.len(), 4);
    let narrow = json!({"type": "irc_state", "connected": true, "target": NICK,
        "prefix_len": 512 - 2 - 64 - 29 - 10 - NICK.len()});
    world.say(A, &narrow.to_string());
    let expected = [status(1, "queued"), status(1, "refused")];
    assert_eq!(world.statuses(A), expected);
    world.say(A, &send(2, "next"));
    world.settle();
    assert_eq!(
        world.chat(B),
        [json!({"type": "gap", "count": 1}), shown(2, "next")]
    );
}

#[test]
fn chat_that_cannot_be_encrypted_is_refused_and_the_next_one_follows() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    let session = world.sides[A].current().unwrap().try_into().unwrap();
    let identity = Identity::load(&world.sides[A].path).unwrap();
    let store = &mut world.sides[A].running.store;
    let blocked = store.save(|connection| {
        crate::mls::Mls::new(connection, &identity)?.block(session);
        Ok::<_, crate::mls::Error>(())
    });
    assert!(blocked.is_ok());
    let before = world.file(A);
    world.say(A, &disconnected());
    world.say(A, &send(1, "secretword"));
    world.say(A, &send(2, "secretword"));
    world.say(A, &connected());
    let refused = [status(1, "refused"), status(2, "refused")];
    assert_eq!(world.statuses(A)[2..], refused);
    assert_eq!(world.errors(A), ["refused", "refused"]);
    assert!(!format!("{:?}", world.sides[A].events).contains("secretword"));
    assert_eq!(world.sent.len(), 0);
    assert!(world.file(A) == before);
}

/// Otherwise the helper would use a whole processor until the peer answers.
#[test]
fn chat_that_is_held_back_does_not_wake_the_helper() {
    let root = pair();
    let mut world = World::with_pace(root.path(), NONE, Pace::default());
    world.say(A, &connected());
    world.say(A, START);
    world.say(A, &send(1, "early"));
    assert_eq!(world.statuses(A), [status(1, "queued")]);
    assert_eq!(world.sides[A].running.network.deadline(), None);

    // With a session, it wakes when the pace allows the next line.
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    for id in 1..=4 {
        world.say(A, &send(id, "hi"));
    }
    let before = world.file(A);
    world.say(A, &send(5, "hi"));
    // It is not encrypted before its line can be sent.
    assert!(world.file(A) == before);
    assert_eq!(world.statuses(A)[4..], [status(5, "queued")]);
    let deadline = world.sides[A].running.network.deadline();
    assert_eq!(deadline, Some(world.now().instant + Duration::from_secs(2)));
}

#[test]
fn nothing_is_sent_if_saving_fails() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    let before = world.file(A);
    let now = world.now();
    let Side {
        running, output, ..
    } = &mut world.sides[A];
    running.store.read(|connection| {
        let trigger = "CREATE TEMP TRIGGER fail BEFORE UPDATE ON main.session
                       BEGIN SELECT RAISE(ABORT, 'full'); END";
        connection.execute_batch(trigger).unwrap();
    });
    let command = protocol::parse(&Line::Complete(send(1, "hi").into())).unwrap();
    assert!(must(running.handle(command, now, output)));
    let Err(Ended::Failed(failure)) = running.poll(now, output) else {
        panic!("the helper goes on");
    };
    assert_eq!(failure.code, Code::SaveFailed);
    assert!(output.is_empty());
    assert!(world.file(A) == before);
}
