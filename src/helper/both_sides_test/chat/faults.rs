//! Chat over a bad network, and with helpers that are killed while they send or receive.

use super::*;
use crate::frame::Frame;
use std::collections::BTreeMap;

/// The number of chat messages that a side has saved as sent and as received.
fn numbers(dir: &Path) -> (u64, u64) {
    let sql = "SELECT chat_sent, chat_received FROM session";
    let numbers = Store::open(dir)
        .unwrap()
        .read(|store| store.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?))));
    let (sent, received): (i64, i64) = numbers.unwrap();
    (sent.cast_unsigned(), received.cast_unsigned())
}

fn texts(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|event| event["type"] == "chat")
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect()
}

/// What happened to all chat of one direction.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Totals {
    shown: u64,
    late: u64,
    missing: u64,
    refused: u64,
    /// Neither sent nor refused when the helper crashed.
    dropped: u64,
    sessions: u64,
}

/// Checks everything that both users were told about the chat that one of them entered,
/// where each text begins with its id.
fn check(world: &World, from: usize, entered: &BTreeMap<u64, String>) -> Totals {
    let mut totals = Totals::default();

    // The sender: each message is sent or refused once, unless the helper crashes before.
    let mut open = BTreeSet::new();
    let mut done: BTreeMap<u64, bool> = BTreeMap::new();
    for event in &world.sides[from].events {
        if event["type"] == CRASHED {
            totals.dropped += open.len() as u64;
            done.extend(open.iter().map(|id| (*id, true)));
            open.clear();
        }
        if event["type"] != "chat_status" {
            continue;
        }
        let id = event["id"].as_u64().unwrap();
        assert!(!done.contains_key(&id), "a second end: {event}");
        match event["status"].as_str().unwrap() {
            "queued" => assert!(open.insert(id), "queued twice: {event}"),
            "sent" => {
                open.remove(&id);
                done.insert(id, true);
            }
            "refused" => {
                let reason = event["reason"].as_str().unwrap();
                assert!(reason.contains("run start"), "{event}");
                assert!(!open.contains(&id));
                done.insert(id, false);
                totals.refused += 1;
            }
            _ => panic!("{event}"),
        }
    }
    assert!(open.is_empty(), "without an end: {open:?}");
    assert!(done.keys().eq(entered.keys()));

    // The receiver: in each session, what is shown and what is missing add up.
    let mut seen = BTreeSet::new();
    let mut session: BTreeMap<u64, u64> = BTreeMap::new();
    let (mut highest, mut missing, mut gap) = (0, 0, 0);
    for event in &world.sides[1 - from].events {
        match event["type"].as_str().unwrap() {
            INSTALLED => {
                totals.missing += missing;
                totals.sessions += 1;
                session.clear();
                (highest, missing) = (0, 0);
            }
            "gap" => {
                assert_eq!(gap, 0, "two gaps in a row");
                gap = event["count"].as_u64().unwrap();
                assert!(gap > 0);
            }
            "chat" => {
                let seq = event["seq"].as_u64().unwrap();
                let text = event["text"].as_str().unwrap();
                let id = text.split(' ').next().unwrap().parse().unwrap();
                assert_eq!(entered[&id], text);
                assert!(seen.insert(id), "shown twice: {id}");
                assert!(done[&id], "refused, but shown: {id}");
                totals.shown += 1;
                if event["late"] == true {
                    assert!(seq < highest && gap == 0, "{event}");
                    missing -= 1;
                    totals.late += 1;
                } else {
                    assert_eq!(seq, highest + gap + 1);
                    (highest, missing) = (seq, missing + gap);
                }
                gap = 0;
                assert_eq!(session.insert(seq, id), None, "number used twice: {seq}");
                assert!(session.values().is_sorted(), "{session:?}");
            }
            _ => assert_eq!(gap, 0, "a gap without chat"),
        }
    }
    assert_eq!(session.len() as u64 + missing, highest);
    // The last message has arrived, so nothing is missing without a report.
    assert_eq!(session.values().last(), entered.keys().last());
    let (sent, _) = world.numbers(from);
    let (_, received) = world.numbers(1 - from);
    assert_eq!((sent, received), (highest, highest));
    totals.missing += missing;
    totals
}

/// Checks that a side was told of every epoch once and in order, up to the one it has now.
/// Returns how many there were, and how often its own update began.
fn check_epochs(world: &World, side: usize) -> (u64, usize) {
    let events = &world.sides[side].events;
    let (mut epoch, mut count) = (1, 0);
    for event in events {
        if event["type"] == INSTALLED {
            epoch = 1;
        } else if event["type"] == "updated" {
            epoch += 1;
            count += 1;
            assert_eq!(event["epoch"], epoch);
        }
    }
    assert_eq!(world.sides[side].epoch(), epoch);
    let begun = events.iter().filter(|event| event["state"] == "updating");
    (count, begun.count())
}

impl World {
    /// As `numbers`, of a running helper.
    fn numbers(&self, side: usize) -> (u64, u64) {
        let sql = "SELECT chat_sent, chat_received FROM session";
        let store = &self.sides[side].running.store;
        let numbers = store.read(|store| {
            store.query_row(sql, [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
        });
        let (sent, received) = numbers.unwrap();
        (sent.cast_unsigned(), received.cast_unsigned())
    }
}

/// What the users do until both sides are silent again. All times are in seconds.
#[derive(Debug, Clone)]
struct Round {
    /// When each of them runs start, if they do.
    starts: Option<[u64; 2]>,
    /// When, which side, and how many bytes.
    chat: Vec<(u64, usize, usize)>,
    /// When and how long which side loses its IRC connection.
    breaks: Vec<(u64, usize, u64)>,
    /// When which user asks for new keys.
    rekeys: Vec<(u64, usize)>,
    /// How long nothing happens before all this.
    pause: u64,
}

fn round() -> impl Strategy<Value = Round> {
    let length = prop_oneof![3 => 10..100_usize, 2 => 100..900_usize, 1 => 900..=4096_usize];
    (
        prop_oneof![1 => Just(None), 1 => [0..540_u64, 0..540].prop_map(Some)],
        proptest::collection::vec((0..700_u64, 0..2_usize, length), 0..12),
        proptest::collection::vec((0..700_u64, 0..2_usize, 1..400_u64), 0..3),
        proptest::collection::vec((0..700_u64, 0..2_usize), 0..4),
        // After a day B replaces the keys by itself, once there was chat.
        prop_oneof![Just(1), Just(24 * 3600)],
    )
        .prop_map(|(starts, chat, breaks, rekeys, pause)| Round {
            starts,
            chat,
            breaks,
            rekeys,
            pause,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn chat_over_a_bad_network_is_shown_once_or_missing(
        faults in faults(),
        is_slow in any::<bool>(),
        begins_with_a_session in proptest::bool::weighted(0.7),
        rounds in proptest::collection::vec(round(), 1..4),
    ) {
        let root = pair();
        let pace = if is_slow { Pace::default() } else { pace() };
        let mut world = World::with_pace(root.path(), NONE, pace);
        let mut entered = [BTreeMap::new(), BTreeMap::new()];
        let mut next_id = 0;
        let mut enter = |world: &mut World, delay, side: usize, length| {
            next_id += 1;
            // The text of each message is different, and says which one it is.
            let mut text = format!("{next_id} from {side} ");
            text.extend(std::iter::repeat_n('x', length));
            text.truncate(length.max(10));
            world.after(delay, side, &send(next_id, &text));
            next_id
        };
        for side in [A, B] {
            world.say(side, &connected());
            if begins_with_a_session {
                world.say(side, START);
            }
        }
        world.settle();
        world.faults = faults;
        world.random = Random(faults.seed);
        // At the end there is always a session, whose keys both users replace amid chat.
        let quiet = Round {
            starts: Some([0, 0]),
            chat: vec![],
            breaks: vec![],
            rekeys: vec![],
            pause: 1,
        };
        let last = Round {
            starts: None,
            chat: vec![(0, A, 50), (1, B, 1500), (20, A, 1500), (90, B, 50), (300, A, 50)],
            rekeys: vec![(1, B), (30, A), (200, B)],
            ..quiet.clone()
        };
        let mut has_session = begins_with_a_session;
        for round in rounds.iter().chain([&quiet, &last]) {
            world.time += Duration::from_secs(round.pause);
            // Commands arrive in the order of their times, and so get their ids.
            let mut chat = round.chat.clone();
            chat.sort_by_key(|(delay, ..)| *delay);
            for (delay, side, length) in chat {
                let id = enter(&mut world, delay, side, length);
                let command = &world.coming.last().unwrap().2;
                let command: Value = serde_json::from_str(command).unwrap();
                entered[side].insert(id, command["text"].as_str().unwrap().to_owned());
            }
            for (delay, side) in &round.rekeys {
                world.after(*delay, *side, REKEY);
            }
            for (delay, side, length) in &round.breaks {
                world.after(*delay, *side, &disconnected());
                world.after(delay + length, *side, &connected());
            }
            if let Some(delays) = round.starts {
                for side in [A, B] {
                    world.after(delays[side], side, START);
                }
            }
            world.settle();
            has_session |= round.starts.is_some();
            if has_session {
                world.assert_connected();
            }
        }

        // One more message shows whether anything is missing at the end.
        world.faults = NONE;
        for side in [A, B] {
            let id = 1000 + side as u64;
            let text = format!("{id} is the last");
            world.say(side, &send(id, &text));
            entered[side].insert(id, text);
        }
        world.settle();
        for side in [A, B] {
            println!("{:?}", check(&world, side, &entered[side]));
            println!("{:?}", check_epochs(&world, side));
        }
        for event in world.sides.iter().flat_map(|side| &side.events) {
            let expected =
                ["unconfirmed", "rejected_message", "unknown_session", "unclean_stop"];
            // A request without a session, or while a start or an update is open.
            let is_refused = event["code"] == "refused"
                && ["no session", "start command is open", "in progress"]
                    .iter()
                    .any(|reason| event["message"].as_str().unwrap().contains(reason));
            let is_expected =
                is_refused || expected.iter().any(|code| event["code"] == *code);
            prop_assert!(event["type"] != "error" || is_expected, "{event}");
        }
    }
}

const CHILD: &str = "helper::both_sides_test::child_talks";

/// Kills `side` at the `stop_at`th point while it carries out `commands` in a copy of the
/// state. Returns whether it has finished before, the copy, and what it has printed.
pub(super) fn killed(
    root: &Path,
    side: usize,
    commands: &[String],
    stop_at: usize,
) -> (bool, TempDir, Vec<u8>) {
    let copy = copy(root);
    fs::write(copy.path().join(SCRIPT), commands.join("\n")).unwrap();
    let dir = copy.path().join(NAMES[side]);
    let finished = child_finishes(CHILD, &dir, stop_at);
    // Killed early, it has not created the file.
    let printed = fs::read(copy.path().join(PRINTED)).unwrap_or_default();
    (finished, copy, printed)
}

/// The number of messages of which any line is here, and of which all are.
fn started_and_complete(lines: &[String]) -> (usize, usize) {
    let frames: Vec<Frame> = lines
        .iter()
        .map(|line| parse(line).unwrap().unwrap())
        .collect();
    let first = frames.iter().filter(|frame| frame.index == 1).count();
    let last = frames.iter().filter(|frame| frame.index == frame.count);
    (first, last.count())
}

/// After each kill the other side gets every line that was sent, from before and after
/// it. It would refuse a second message with the same key.
#[test]
fn either_can_be_killed_while_it_sends_chat() {
    let root = pair();
    drop(World::ready(root.path(), pace()));
    let long = "x".repeat(600);
    let commands = [connected(), send(1, &long), send(2, "two")];
    for side in [A, B] {
        let (mut unsaved, mut unsent, mut partly, mut complete) = (0, 0, 0, 0);
        for stop_at in 1.. {
            let (finished, copy, printed) = killed(root.path(), side, &commands, stop_at);
            let (lines, events) = sorted(&printed);
            let (saved, _) = numbers(&copy.path().join(NAMES[side]));
            let (started, arrived) = started_and_complete(&lines);
            assert!(
                started as u64 <= saved,
                "stop {stop_at}: sent, but not saved"
            );
            let reported = events.iter().filter(|event| event["status"] == "sent");
            assert!(reported.count() <= arrived);
            match saved {
                0 => unsaved += 1,
                _ if (started as u64) < saved => unsent += 1,
                _ if arrived < started => partly += 1,
                _ => complete += 1,
            }

            let mut world = World::new(copy.path(), NONE);
            for side in [A, B] {
                world.say(side, &connected());
            }
            for line in &lines {
                world.say(1 - side, &irc_line(line));
            }
            world.say(side, &send(3, "three"));
            world.settle();
            world.assert_connected();
            let shown = texts(&world.sides[1 - side].events);
            let mut expected = vec![long.clone(), "two".to_owned()];
            expected.truncate(arrived);
            expected.push("three".to_owned());
            assert_eq!(shown, expected, "stop {stop_at}");
            let events = &world.sides[1 - side].events;
            let missing: u64 = events
                .iter()
                .filter_map(|event| event["count"].as_u64())
                .sum();
            assert_eq!(missing + arrived as u64, saved);
            // Its helper was not stopped cleanly either, before the copy.
            assert_eq!(world.errors(1 - side), ["unclean_stop"]);
            if finished {
                break;
            }
        }
        println!("{unsaved} unsaved, {unsent} unsent, {partly} partly, {complete} complete");
        assert!(unsaved > 5 && unsent > 1 && partly > 0 && complete > 0);
    }
}

/// Kills `side` everywhere while `lines` arrive. After each kill they all arrive again.
/// `confirms` says whether the first of them confirms the session.
fn kill_receiver(root: &Path, side: usize, lines: &[String], sent: &[&str], confirms: bool) {
    let arriving = lines.iter().map(|line| irc_line(line));
    let commands: Vec<String> = [connected()].into_iter().chain(arriving).collect();
    let (mut unsaved, mut unshown, mut complete) = (0, 0, 0);
    for stop_at in 1.. {
        let (finished, copy, printed) = killed(root, side, &commands, stop_at);
        let first = texts(&sorted(&printed).1);
        let (_, saved) = numbers(&copy.path().join(NAMES[side]));
        assert!(
            first.len() as u64 <= saved,
            "stop {stop_at}: shown, but not saved"
        );
        assert!(saved <= first.len() as u64 + 1);

        let mut world = World::new(copy.path(), NONE);
        for side in [A, B] {
            world.say(side, &connected());
        }
        for line in lines {
            world.say(side, &irc_line(line));
        }
        world.say(1 - side, &send(3, "three"));
        world.settle();
        world.assert_connected();
        let events = &world.sides[side].events;
        // Everything is shown once, but not what was saved just before the kill.
        let shown = [first.clone(), texts(events)].concat();
        let is_unshown = saved > first.len() as u64;
        let mut expected: Vec<&str> = [sent, &["three"]].concat();
        if is_unshown {
            expected.remove(first.len());
            assert!(world.errors(side).contains(&json!("unclean_stop")));
            // The message that confirmed the session is recognised, and dropped silently.
            let is_reported = world.errors(side).contains(&json!("rejected_message"));
            assert_eq!(is_reported, !confirms);
            unshown += 1;
        } else if first.len() < sent.len() {
            unsaved += 1;
        } else {
            complete += 1;
        }
        assert_eq!(shown, expected, "stop {stop_at}");
        assert!(events.iter().all(|event| event["type"] != "gap"));
        if finished {
            break;
        }
    }
    println!("{unsaved} unsaved, {unshown} unshown, {complete} complete");
    assert!(unsaved > 5 && unshown > 0 && complete > 0);
}

#[test]
fn either_can_be_killed_while_it_receives_chat() {
    let long = "x".repeat(600);
    for side in [A, B] {
        let root = pair();
        let mut world = World::ready(root.path(), pace());
        world.say(1 - side, &send(1, &long));
        world.say(1 - side, &send(2, "two"));
        let lines = world.sent.clone();
        drop(world);
        kill_receiver(root.path(), side, &lines, &[&long, "two"], false);
    }
}

#[test]
fn a_can_be_killed_while_chat_confirms_the_session() {
    let root = pair();
    act(root.path(), A, &start());
    let offer = act(root.path(), B, &start());
    let welcome = act(root.path(), A, &arrival(&offer));
    let now = Now {
        date: T,
        instant: Instant::now(),
    };
    let mut b = Side::run(root.path().join(NAMES[B]), pace(), now);
    for command in arrival(&welcome).iter().chain([&send(1, "first")]) {
        say(&mut b.running, command, now, &mut b.output);
    }
    let (lines, _) = sorted(&b.output);
    drop(b);
    // The acknowledgement before it is lost.
    let chat = lines.last().cloned().unwrap();
    kill_receiver(root.path(), A, &[chat], &["first"], true);
}

/// ERR-5 and ERR-9, with real chat as a pattern.
#[test]
fn a_flood_of_repeated_and_changed_chat_changes_nothing() {
    let root = pair();
    let mut world = World::ready(root.path(), pace());
    world.say(A, &send(1, "one"));
    world.settle();
    let line = world.sent[0].clone();
    let message = parse(&line).unwrap().unwrap().payload;
    let before = world.file(B);
    for i in 0..1000 {
        let mut changed = message.clone();
        let at = i % changed.len();
        changed[at] ^= 1 << (i % 8);
        world.say(B, &irc_line(&line));
        for line in lines_of(&changed) {
            world.say(B, &irc_line(&line));
        }
    }
    assert!(world.file(B) == before);
    let mut codes: Vec<String> = world.errors(B).iter().map(Value::to_string).collect();
    assert!(!codes.is_empty());
    let count = codes.len();
    codes.sort();
    codes.dedup();
    assert_eq!(codes.len(), count, "one report for each code");
    assert_eq!(world.chat(B), [shown(1, "one")]);

    world.say(A, &send(2, "two"));
    world.settle();
    assert_eq!(world.chat(B)[1..], [shown(2, "two")]);
    assert_eq!(
        world.errors(B).len(),
        2 * count,
        "and one later with the number"
    );
}
