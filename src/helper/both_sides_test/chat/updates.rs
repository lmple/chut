//! Replacing the keys: when it happens by itself, what is told, and how chat waits.

use super::*;
use crate::helper::tests::{EndsLater, Output, at};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

fn session(state: &str, epoch: u64) -> Value {
    json!({"type": "session", "state": state, "epoch": epoch, "chat_paused": state != "active"})
}

fn updated(epoch: u64) -> Value {
    json!({"type": "updated", "epoch": epoch})
}

impl World {
    /// A session whose keys are used since 0 seconds, now at this time.
    fn at(root: &Path, seconds: u64) -> Self {
        let mut world = Self::ready(root, pace());
        world.time = Duration::from_secs(seconds);
        world
    }

    /// Lets everything arrive that is on its way to this side.
    fn arrive(&mut self, to: usize) {
        while let Some(i) = self.coming.iter().position(|(_, side, _)| *side == to) {
            let (_, side, command) = self.coming.remove(i);
            self.say(side, &command);
        }
    }

    /// When the helper wakes up without any input, in seconds.
    fn deadline(&self, side: usize) -> Option<u64> {
        let deadline = self.sides[side].running.deadline(self.now()).unwrap()?;
        Some((deadline - self.started).as_secs())
    }

    fn is_updating(&self, side: usize) -> bool {
        self.sides[side].state() == "updating"
    }
}

/// When B begins to replace the keys by itself, if these commands come at these times.
fn daily_update(commands: &[(u64, usize, String)]) -> Option<u64> {
    let root = pair();
    let mut world = World::at(root.path(), DAY - 3 * HOUR);
    for (time, side, command) in commands {
        world.after(time - (DAY - 3 * HOUR), *side, command);
    }
    // Nothing happens after it.
    world.settle();
    world.assert_connected();
    let is_begin = |event: &&Value| event["state"] == "updating";
    let begun = world.sides[B].events.iter().filter(is_begin).count();
    assert!(begun <= 1);
    if begun == 1 {
        for side in &world.sides {
            let end = &side.events[side.events.len() - 2..];
            assert_eq!(end[0]["type"], "updated", "{end:?}");
            assert_eq!(end[1]["state"], "active", "{end:?}");
        }
    }
    (begun == 1).then_some(world.time.as_secs())
}

#[test]
fn the_daily_update_comes_in_a_pause_while_the_peer_is_there() {
    let hi = || send(1, "hi");
    let heard = (DAY - 10 * MINUTE, A, hi());
    for (commands, expected) in [
        (vec![heard.clone()], Some(DAY)),
        (vec![(DAY - MINUTE, A, hi())], Some(DAY + 4 * MINUTE)),
        (
            vec![heard.clone(), (DAY - 2 * MINUTE, B, hi())],
            Some(DAY + 3 * MINUTE),
        ),
        // Without chat of the peer there is none, but it is made up for later.
        (vec![], None),
        (vec![(DAY - 10 * MINUTE, B, hi())], None),
        (vec![(DAY - 2 * HOUR, A, hi())], None),
        (
            vec![(DAY - 2 * HOUR, A, hi()), (DAY + 2 * HOUR, A, hi())],
            Some(DAY + 2 * HOUR + 5 * MINUTE),
        ),
        // Only A's keys are new after this one.
        (
            vec![(DAY - HOUR, A, REKEY.to_owned()), heard.clone()],
            Some(DAY),
        ),
        (
            vec![
                heard.clone(),
                (DAY - 5 * MINUTE, B, disconnected()),
                (DAY + 10 * MINUTE, B, connected()),
            ],
            Some(DAY + 10 * MINUTE),
        ),
        // The chat goes first, and then there is a pause.
        (
            vec![
                heard.clone(),
                (DAY - 5 * MINUTE, B, disconnected()),
                (DAY - 4 * MINUTE, B, hi()),
                (DAY + 10 * MINUTE, B, connected()),
            ],
            Some(DAY + 15 * MINUTE),
        ),
    ] {
        assert_eq!(daily_update(&commands), expected, "{commands:?}");
    }
}

#[test]
fn the_helper_wakes_only_when_the_update_is_due() {
    let root = pair();
    let mut world = World::at(root.path(), DAY - 10 * MINUTE);
    assert_eq!([A, B].map(|side| world.deadline(side)), [None, None]);
    world.say(A, &send(1, "hi"));
    world.say(B, &send(1, "hi"));
    for side in [A, B] {
        world.arrive(side);
    }
    assert_eq!([A, B].map(|side| world.deadline(side)), [None, Some(DAY)]);
    world.say(B, &disconnected());
    assert_eq!(world.deadline(B), None);
    // Chat that waits has to be sent first.
    world.say(B, &send(2, "hi"));
    world.say(B, &connected());
    assert_eq!(world.deadline(B), Some(DAY));
    world.time = Duration::from_secs(DAY - 1);
    world.wait(B, 0);
    assert!(!world.is_updating(B));
    world.wait(B, 1);
    assert!(world.is_updating(B));
}

#[test]
fn the_daily_update_does_not_begin_while_a_message_is_half_sent() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    world.time = Duration::from_secs(DAY - 10 * MINUTE);
    world.say(A, &send(1, "hi"));
    world.arrive(B);
    // The update becomes due in the middle of this message.
    world.time = Duration::from_secs(world.deadline(B).unwrap() - 5);
    world.say(B, &send(1, &"x".repeat(TWELVE_LINES)));
    assert_eq!(world.statuses(B), [status(1, "queued")]);
    world.wait(B, 15);
    assert!(!world.is_updating(B));
    world.wait(B, 1);
    assert_eq!(world.statuses(B)[1..], [status(1, "sent")]);
    // The pause begins with its last line.
    world.wait(B, 5 * MINUTE - 1);
    assert!(!world.is_updating(B));
    world.wait(B, 1);
    assert!(world.is_updating(B));
}

#[test]
fn a_restart_forgets_that_the_peer_was_there() {
    let root = pair();
    let mut world = World::at(root.path(), DAY - 10 * MINUTE);
    world.say(A, &send(1, "hi"));
    world.arrive(B);
    assert_eq!(world.deadline(B), Some(DAY));
    world.crash(B);
    assert_eq!(world.deadline(B), None);
    // Anyone can send the old chat again, so what is refused does not count.
    let old = world.sent[0].clone();
    world.say(B, &irc_line(&old));
    assert_eq!(world.errors(B), ["unclean_stop", "rejected_message"]);
    assert_eq!(world.deadline(B), None);
    world.time = Duration::from_secs(DAY);
    world.say(A, &send(2, "hi"));
    world.arrive(B);
    assert_eq!(world.deadline(B), Some(DAY + 5 * MINUTE));
}

#[test]
fn a_date_from_a_wrong_clock_does_not_put_the_update_off() {
    let root = pair();
    let mut world = World::at(root.path(), HOUR);
    let year = i64::try_from(365 * DAY).unwrap();
    let saved = world.sides[B]
        .running
        .store
        .save(|connection| connection.execute("UPDATE session SET rekeyed = rekeyed + ?1", [year]));
    assert_eq!(saved, Ok(1));
    world.say(A, &send(1, "hi"));
    world.settle();
    world.assert_connected();
    assert_eq!(world.time.as_secs(), HOUR + 5 * MINUTE);
    assert_eq!(world.sides[B].events.last(), Some(&session("active", 2)));
}

/// The other tests give the helper its time, so none of them would notice if it slept too long.
#[test]
fn the_daily_update_needs_no_input() {
    let root = pair();
    drop(World::ready(root.path(), pace()));
    let mut schedule = Schedule::default();
    let heard = Instant::now().checked_sub(Duration::from_secs(5 * MINUTE - 1));
    schedule.received(heard.unwrap());
    let commands = [r#"{"type":"hello","v":1}"#, &connected(), ""].join("\n");
    let (sender, receiver) = mpsc::channel();
    let input = io::Read::chain(io::Cursor::new(commands), EndsLater(receiver));
    let mut output = Output(Vec::new(), sender);
    let start = Instant::now();
    run_with(
        &root.path().join(NAMES[B]),
        Network::new(pace()),
        schedule,
        at(T + DAY),
        io::BufReader::new(input),
        &mut output,
    )
    .unwrap();
    let (lines, events) = sorted(&output.0);
    let took = start.elapsed().as_millis();
    assert!((500..9000).contains(&took), "{took}");
    assert_eq!(counts(&lines), [6]);
    assert_eq!(events.last(), Some(&session("updating", 1)));
}

#[test]
fn both_users_can_replace_the_keys_and_both_are_told() {
    let root = pair();
    let mut world = World::ready(root.path(), pace());
    world.say(B, REKEY);
    world.settle();
    world.assert_connected();
    let of_b = [session("updating", 1), updated(2), session("active", 2)];
    let of_a = [session("updating", 2), updated(2), session("active", 2)];
    assert_eq!(world.sides[B].events, of_b);
    assert_eq!(world.sides[A].events, of_a);
    assert_eq!(counts(&world.sent), [6, 16, 1]);

    world.time += Duration::from_secs(100);
    world.forget();
    world.say(A, REKEY);
    world.settle();
    world.assert_connected();
    let of_a = [session("updating", 3), updated(3), session("active", 3)];
    assert_eq!(world.sides[A].events, of_a);
    assert_eq!(world.sides[B].events, of_a[1..]);
    assert_eq!(counts(&world.sent), [16, 1]);
}

/// The README names both numbers.
#[test]
fn an_update_takes_this_long_at_the_default_speed() {
    let root = pair();
    let mut world = World::ready(root.path(), Pace::default());
    let start = world.time;
    world.say(B, REKEY);
    world.settle();
    world.assert_connected();
    assert_eq!((world.time - start).as_secs(), 28);
    assert_eq!(world.sent.len(), 6 + 16 + 1);
}

#[test]
fn a_second_request_is_refused_and_the_update_goes_on() {
    for side in [A, B] {
        let root = pair();
        let mut world = World::ready(root.path(), pace());
        world.say(side, REKEY);
        let sent = world.sent.clone();
        world.say(side, REKEY);
        assert_eq!(world.errors(side), ["refused"]);
        assert!(
            world.sides[side].events[1]
                .to_string()
                .contains("in progress")
        );
        assert_eq!(world.sent, sent);
        world.settle();
        world.assert_connected();
        assert_eq!(world.sides[side].events.last(), Some(&session("active", 2)));
    }
}

/// SES-29: one message is finished with the old keys, and the others wait for the new ones.
#[test]
fn an_update_finishes_one_message_and_keeps_the_others() {
    for (side, update) in [(A, &[16][..]), (B, &[6, 1])] {
        let root = pair();
        let mut world = World::ready(root.path(), Pace::default());
        let long = "x".repeat(TWELVE_LINES);
        world.say(side, &send(1, &long));
        world.say(side, &send(2, "two"));
        world.wait(side, 2);
        assert_eq!(world.sent.len(), 5);
        world.say(side, REKEY);
        world.say(side, &send(3, "three"));
        let reasons = world.reasons(side);
        assert!(reasons[2].contains("keys are replaced"), "{reasons:?}");
        world.settle();
        world.assert_connected();

        assert_eq!(world.runs_of(side), [&[12], update, &[1, 1]].concat());
        let expected = [shown(1, &long), shown(2, "two"), shown(3, "three")];
        assert_eq!(world.chat(1 - side), expected);
        let sent = [1, 2, 3].map(|id| status(id, "sent"));
        assert_eq!(world.statuses(side)[3..], sent);
        assert_eq!(world.errors(side), [] as [Value; 0]);

        // The user sees that the keys are new before the chat that uses them.
        let events = &world.sides[side].events;
        let position = |wanted: &Value| events.iter().position(|event| event == wanted);
        let two = json!({"type": "chat_status", "id": 2, "status": "sent", "reason": null});
        assert!(position(&updated(2)).unwrap() < position(&two).unwrap());
    }
}

#[test]
fn an_update_waits_for_a_peer_that_is_away_and_so_does_chat() {
    for side in [A, B] {
        let root = pair();
        let mut world = World::ready(root.path(), Pace::default());
        world.say(side, REKEY);
        world.say(side, &send(1, "hi"));
        world.wait(side, HOUR);
        assert_eq!(world.errors(side), ["unconfirmed"]);
        assert_eq!(world.statuses(side), [status(1, "queued")]);
        world.coming.clear();
        world.settle();
        world.assert_connected();
        assert_eq!(world.statuses(side)[1..], [status(1, "sent")]);
        assert_eq!(world.chat(1 - side), [shown(1, "hi")]);
    }
}

#[test]
fn after_a_restart_the_same_update_goes_on_and_chat_still_waits() {
    for side in [A, B] {
        let root = pair();
        let mut world = World::ready(root.path(), pace());
        world.say(side, REKEY);
        world.coming.clear();
        let sent = std::mem::take(&mut world.sent);
        world.time += Duration::from_secs(20);
        world.crash(side);
        assert_eq!(world.sent, sent);
        world.say(side, &send(1, "hi"));
        assert_eq!(world.statuses(side), [status(1, "queued")]);
        let reasons = world.reasons(side);
        assert!(reasons[0].contains("keys are replaced"), "{reasons:?}");
        world.settle();
        world.assert_connected();
        assert_eq!(world.chat(1 - side), [shown(1, "hi")]);
    }
}

#[test]
fn a_message_lost_before_the_update_is_still_missing_after_it() {
    for (from, to) in [(A, B), (B, A)] {
        let root = pair();
        let mut world = World::ready(root.path(), pace());
        for id in 1..=5 {
            world.say(from, &send(id, "hi"));
            if id < 5 {
                world.arrive(to);
            }
        }
        world.coming.clear();
        world.say(B, REKEY);
        world.settle();
        world.say(from, &send(6, "new"));
        world.settle();
        world.assert_connected();
        let gap = json!({"type": "gap", "count": 1});
        assert_eq!(world.chat(to)[4..], [gap, shown(6, "new")]);
    }
}

#[test]
fn chat_with_the_new_keys_confirms_the_update_and_is_shown_after_it() {
    let root = pair();
    let mut world = World::ready(root.path(), pace());
    world.say(B, REKEY);
    world.arrive(A);
    world.arrive(B);
    // The acknowledgement.
    assert_eq!(world.coming.len(), 1);
    world.coming.clear();
    world.say(B, &send(1, "hi"));
    world.arrive(A);
    let expected = [
        session("updating", 2),
        updated(2),
        session("active", 2),
        shown(1, "hi"),
    ];
    assert_eq!(world.sides[A].events, expected);
    assert_eq!(world.deadline(A), None);
}
