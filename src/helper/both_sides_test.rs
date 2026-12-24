//! Two helpers with one session between them, over a bad network and through crashes.
//!
//! The time is made up, because the peers wait up to 10 minutes between two attempts.

use super::*;
use crate::crash::testing::{child_dir, child_finishes};
use crate::frame::{MessageId, Room, parse, split};
use crate::init::init;
use crate::psk;
use crate::store::kill_test::add_points;
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;

mod chat;

const T: u64 = 2_000_000_000;
const A: usize = 0;
const B: usize = 1;
/// As long as a nick can be on most networks.
const NICK: &str = "ninechars";
const START: &str = r#"{"type":"start"}"#;
/// Much longer than it takes in almost every case.
const PATIENCE: Duration = Duration::from_secs(24 * 3600);

fn connected() -> String {
    json!({"type": "irc_state", "connected": true, "target": NICK, "prefix_len": null}).to_string()
}

fn irc_line(text: &str) -> String {
    json!({"type": "irc_line", "text": text}).to_string()
}

fn pace() -> Pace {
    Pace::new(20, 1).unwrap()
}

fn must<T>(result: Result<T, Ended>) -> T {
    result.unwrap_or_else(|ended| match ended {
        Ended::Failed(failure) => panic!("{failure:?}"),
        Ended::Disconnected(error) => panic!("{error}"),
    })
}

fn say(running: &mut Running, command: &str, now: Now, output: &mut impl Write) {
    let command = protocol::parse(&Line::Complete(command.into())).unwrap();
    assert!(must(running.handle(command, now, output)));
    must(running.poll(now, output));
}

/// The texts of the lines to send, and all other events.
fn sorted(output: &[u8]) -> (Vec<String>, Vec<Value>) {
    let (lines, others): (Vec<Value>, Vec<Value>) = output
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .partition(|event: &Value| event["type"] == "send_line");
    let text = |line: Value| line["text"].as_str().unwrap().to_owned();
    (lines.into_iter().map(text).collect(), others)
}

/// Two state directories that trust each other, the one of role A first.
fn pair() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let new = |name| init(&root.path().join(name)).unwrap();
    let (one, two) = (new("one"), new("two"));
    let (a, b) = if one < two {
        ("one", "two")
    } else {
        ("two", "one")
    };
    for (old, name, peer) in [(a, NAMES[A], one.max(two)), (b, NAMES[B], one.min(two))] {
        let path = root.path().join(name);
        fs::rename(root.path().join(old), &path).unwrap();
        pin::save(&path, peer).unwrap();
    }
    root
}

const NAMES: [&str; 2] = ["a", "b"];

fn copy(root: &Path) -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    for name in NAMES {
        let to = copy.path().join(name);
        fs::create_dir(&to).unwrap();
        fs::set_permissions(&to, fs::Permissions::from_mode(0o700)).unwrap();
        for entry in fs::read_dir(root.join(name)).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
    copy
}

/// One of the two helpers.
struct Side {
    path: PathBuf,
    running: Running,
    output: Vec<u8>,
    /// Everything reported that is not a line to send.
    events: Vec<Value>,
    /// The lines to send.
    lines: Vec<String>,
}

impl Side {
    fn run(path: PathBuf, pace: Pace, now: Now) -> Self {
        let mut output = Vec::new();
        let opened = open(&path).unwrap();
        let running = must(Running::begin(
            opened,
            Network::new(pace),
            Schedule::default(),
            now,
            &mut output,
        ));
        Self {
            path,
            running,
            output,
            events: Vec::new(),
            lines: Vec::new(),
        }
    }

    fn status(&self) -> Value {
        let status = self.running.session.status(&self.running.store).unwrap();
        serde_json::to_value(status).unwrap()
    }

    fn state(&self) -> Value {
        self.status()["state"].clone()
    }

    fn epoch(&self) -> Value {
        self.status()["epoch"].clone()
    }

    /// The control message, the acknowledgement and the update that are saved.
    fn saved(&self) -> Vec<Vec<u8>> {
        messages(&self.running.store)
    }

    fn current(&self) -> Option<Vec<u8>> {
        self.running
            .store
            .read(|store| store.query_row("SELECT current FROM session", [], |row| row.get(0)))
            .unwrap()
    }
}

fn messages(store: &Store) -> Vec<Vec<u8>> {
    let sql = "SELECT control, ack, rekeying FROM session";
    let messages: [Option<_>; 3] = store
        .read(|store| store.query_row(sql, [], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?])))
        .unwrap();
    messages.into_iter().flatten().collect()
}

fn lines_of(message: &[u8]) -> Vec<String> {
    let lines = split(message, Room::new(None, NICK).unwrap()).unwrap();
    lines.iter().map(|line| line.as_str().to_owned()).collect()
}

/// SplitMix64: a proptest failure can be repeated from one number.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }

    fn percent(&mut self, chance: u64) -> bool {
        self.below(100) < chance
    }
}

/// How bad the network is.
#[derive(Debug, Clone, Copy)]
struct Faults {
    seed: u64,
    /// In percent, as everything here. The rest arrives after up to a minute.
    lost: u64,
    doubled: u64,
    /// A line sent any time before arrives again, at either side.
    replayed: u64,
    /// How often a helper is stopped without warning and started again.
    crashes: u64,
}

const NONE: Faults = Faults {
    seed: 0,
    lost: 0,
    doubled: 0,
    replayed: 0,
    crashes: 0,
};

/// Put between the events of a side when its helper is stopped without warning.
const CRASHED: &str = "crashed";
/// Put before the events of the command that installs another session.
const INSTALLED: &str = "installed";

/// Both helpers, and the network between them.
struct World {
    pace: Pace,
    sides: Vec<Side>,
    faults: Faults,
    random: Random,
    started: Instant,
    /// Since `started`.
    time: Duration,
    /// Which command arrives at which side at what time.
    coming: Vec<(Duration, usize, String)>,
    /// Every line that was ever sent.
    sent: Vec<String>,
}

impl World {
    fn new(root: &Path, faults: Faults) -> Self {
        Self::with_pace(root, faults, pace())
    }

    fn with_pace(root: &Path, faults: Faults, pace: Pace) -> Self {
        let started = Instant::now();
        let now = Now {
            date: T,
            instant: started,
        };
        Self {
            pace,
            sides: NAMES
                .map(|name| Side::run(root.join(name), pace, now))
                .into(),
            faults,
            random: Random(faults.seed),
            started,
            time: Duration::ZERO,
            coming: Vec::new(),
            sent: Vec::new(),
        }
    }

    fn now(&self) -> Now {
        Now {
            date: T + self.time.as_secs(),
            instant: self.started + self.time,
        }
    }

    fn after(&mut self, seconds: u64, side: usize, command: &str) {
        let time = self.time + Duration::from_secs(seconds);
        self.coming.push((time, side, command.to_owned()));
    }

    /// Up to a minute later, unless the network is perfect.
    fn deliver(&mut self, side: usize, line: &str) {
        let seconds = if self.faults.lost == 0 {
            0
        } else {
            self.random.below(60)
        };
        self.after(seconds, side, &irc_line(line));
    }

    /// Takes what a side has printed, and gives its lines to the network.
    fn collect(&mut self, side: usize) {
        let output = std::mem::take(&mut self.sides[side].output);
        let (lines, events) = sorted(&output);
        self.sides[side].events.extend(events);
        self.sides[side].lines.extend(lines.iter().cloned());
        for line in lines {
            if !self.random.percent(self.faults.lost) {
                self.deliver(1 - side, &line);
            }
            if self.random.percent(self.faults.doubled) {
                self.deliver(1 - side, &line);
            }
            self.sent.push(line);
            if self.random.percent(self.faults.replayed) {
                let any = self.random.below(self.sent.len() as u64);
                let old = self.sent[usize::try_from(any).unwrap()].clone();
                let to = usize::from(self.random.percent(50));
                self.deliver(to, &old);
            }
        }
    }

    fn say(&mut self, side: usize, command: &str) {
        let now = self.now();
        let old = self.sides[side].current();
        let Side {
            running, output, ..
        } = &mut self.sides[side];
        say(running, command, now, output);
        if self.sides[side].current() != old {
            // Chat of the message that installs a session is already of the new one.
            self.sides[side].events.push(json!({"type": INSTALLED}));
        }
        self.collect(side);
    }

    fn crash(&mut self, side: usize) {
        let now = self.now();
        let Side {
            path,
            running,
            events,
            ..
        } = self.sides.remove(side);
        // This gives the lock back, and saves nothing.
        drop(running);
        let mut new = Side::run(path, self.pace, now);
        let crashed = std::iter::once(json!({"type": CRASHED}));
        new.events.splice(0..0, events.into_iter().chain(crashed));
        self.sides.insert(side, new);
        self.collect(side);
        self.say(side, &connected());
    }

    /// Goes on until nothing is coming and neither helper waits for anything.
    fn settle(&mut self) {
        let end = self.time + PATIENCE;
        loop {
            for side in [A, B] {
                let now = self.now();
                let Side {
                    running, output, ..
                } = &mut self.sides[side];
                must(running.poll(now, output));
                self.collect(side);
            }
            let deadlines = self
                .sides
                .iter()
                .filter_map(|side| side.running.deadline(self.now()).unwrap())
                .map(|deadline| deadline.saturating_duration_since(self.started));
            let coming = self.coming.iter().map(|(time, ..)| *time);
            let Some(next) = coming.chain(deadlines).min() else {
                return;
            };
            self.time = self.time.max(next);
            assert!(self.time < end, "still {:?}", self.states());
            while let Some(i) = self.coming.iter().position(|(time, ..)| *time <= self.time) {
                let (_, side, command) = self.coming.remove(i);
                self.say(side, &command);
                if self.random.percent(self.faults.crashes) {
                    self.crash(side);
                }
            }
        }
    }

    fn states(&self) -> [Value; 2] {
        [A, B].map(|side| self.sides[side].state())
    }

    fn assert_connected(&self) {
        assert_eq!(self.states(), ["active", "active"]);
        let [a, b] = [A, B].map(|side| self.sides[side].current());
        assert!(a.is_some());
        assert_eq!(a, b);
        assert_eq!(self.sides[A].epoch(), self.sides[B].epoch());
    }
}

fn set_psk(root: &Path) {
    for name in NAMES {
        let path = root.join(name).join(psk::FILE);
        fs::write(&path, "01".repeat(32)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn a_new_session_needs_this_many_lines() {
    let root = pair();
    set_psk(root.path());
    let mut world = World::new(root.path(), NONE);
    for side in [A, B] {
        world.say(side, &connected());
        world.say(side, START);
    }
    world.settle();
    world.assert_connected();
    assert_eq!(world.time, Duration::ZERO);

    assert_eq!(counts(&world.sent), [11, 17, 1]);
}

/// How many lines of each message were sent in a row.
fn counts(lines: &[String]) -> Vec<usize> {
    let mut messages: Vec<(MessageId, usize)> = Vec::new();
    for line in lines {
        assert!(line.len() <= 512);
        let id = parse(line).unwrap().unwrap().id;
        match messages.last_mut() {
            Some((last, count)) if *last == id => *count += 1,
            _ => messages.push((id, 1)),
        }
    }
    messages.into_iter().map(|(_, count)| count).collect()
}

fn faults() -> impl Strategy<Value = Faults> {
    (any::<u64>(), 1..50_u64, 0..30_u64, 0..30_u64, 0..3_u64).prop_map(
        |(seed, lost, doubled, replayed, crashes)| Faults {
            seed,
            lost,
            doubled,
            replayed,
            crashes,
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_bad_network_only_delays_the_session(
        faults in faults(),
        // Up to 9 minutes, because later a second start makes another offer.
        delays in [0..540_u64, 0..540, 0..540, 0..540],
        replaces in any::<bool>(),
    ) {
        let root = pair();
        let mut world = World::new(root.path(), NONE);
        let mut old = None;
        if replaces {
            for side in [A, B] {
                world.say(side, &connected());
                world.say(side, START);
            }
            world.settle();
            old = world.sides[A].current();
            world.time += Duration::from_secs(1);
        }
        world.faults = faults;
        world.random = Random(faults.seed);
        for side in [A, B] {
            world.after(delays[side], side, &connected());
            world.after(delays[side + 2], side, START);
        }
        // Once this ends, both sides are silent.
        world.settle();
        world.assert_connected();
        prop_assert_ne!(world.sides[A].current(), old);

        for side in &world.sides {
            for event in side.events.iter().filter(|event| event["type"] == "error") {
                // Messages of the session before are among those that come again.
                let expected = [
                    "unconfirmed",
                    "rejected_message",
                    "unknown_session",
                    "unclean_stop",
                ];
                prop_assert!(expected.iter().any(|code| event["code"] == *code), "{event}");
                prop_assert_eq!(&event["fatal"], false);
            }
        }
    }
}

const SCRIPT: &str = "script";
const PRINTED: &str = "printed";

/// Carries out the commands in one file, writes all events to another, and can be
/// killed at every changed row, before and after every commit, and after every event.
#[test]
fn child_talks() {
    let Some(dir) = child_dir() else { return };
    let files = dir.parent().unwrap();
    let commands = fs::read_to_string(files.join(SCRIPT)).unwrap();
    let mut output = File::create(files.join(PRINTED)).unwrap();
    let now = Now {
        date: T,
        instant: Instant::now(),
    };
    let mut opened = open(&dir).unwrap();
    add_points(&mut opened.saved.as_mut().unwrap().0);
    let mut running = must(Running::begin(
        opened,
        Network::new(pace()),
        Schedule::default(),
        now,
        &mut output,
    ));
    for command in commands.lines() {
        say(&mut running, command, now, &mut output);
    }
}

/// What the kills of one step left behind.
#[derive(Debug, Default)]
struct Counts {
    /// The step was not saved.
    old: usize,
    /// It was saved, but nothing of its message was sent.
    unsent: usize,
    /// Only a part of its message was sent.
    partly: usize,
    /// All of its message was sent, or it has none.
    complete: usize,
}

/// Kills `side` everywhere while it carries out `commands`. Each time, nothing may be
/// sent that is not saved, and both sides must reach the same session afterwards, with one of
/// these epochs: the first if the step was not saved, and otherwise the second.
fn kill_everywhere(root: &Path, side: usize, commands: &[String], epochs: [u64; 2]) -> Counts {
    let saved = |root: &Path| messages(&Store::open(&root.join(NAMES[side])).unwrap());
    let before = saved(root);
    let mut counts = Counts::default();
    let mut stop_at = 0;
    loop {
        stop_at += 1;
        let copy = copy(root);
        let dir = copy.path().join(NAMES[side]);
        fs::write(copy.path().join(SCRIPT), commands.join("\n")).unwrap();
        let finished = child_finishes("helper::both_sides_test::child_talks", &dir, stop_at);

        // Killed early, it has not created the file.
        let printed = fs::read(copy.path().join(PRINTED)).unwrap_or_default();
        let (sent, _) = sorted(&printed);
        let after = saved(copy.path());
        let lines = |messages: &[Vec<u8>]| -> BTreeSet<String> {
            messages
                .iter()
                .flat_map(|message| lines_of(message))
                .collect()
        };
        let (old, all_new) = (lines(&before), lines(&after));
        let new: BTreeSet<_> = all_new.difference(&old).collect();
        for line in &sent {
            assert!(
                old.contains(line) || new.contains(line),
                "stop {stop_at}: sent, but not saved"
            );
        }
        let sent_new = sent.iter().filter(|line| new.contains(line)).count();
        if after == before {
            counts.old += 1;
        } else if sent_new == new.len() {
            counts.complete += 1;
        } else if sent_new == 0 {
            counts.unsent += 1;
        } else {
            counts.partly += 1;
        }

        let mut world = World::new(copy.path(), NONE);
        for side in [A, B] {
            world.say(side, &connected());
            // What the user would do, seeing that the command had no effect.
            if world.sides[side].state() == "none" {
                world.say(side, START);
            }
        }
        world.settle();
        world.assert_connected();
        let epoch = epochs[usize::from(after != before)];
        assert_eq!(world.sides[A].epoch(), epoch, "stop {stop_at}");
        // The same epoch means the same keys.
        for side in [A, B] {
            world.say(side, &chat::send(1, "hi"));
        }
        world.settle();
        for side in [A, B] {
            assert_eq!(world.chat(side), [chat::shown(1, "hi")], "stop {stop_at}");
        }
        if finished {
            return counts;
        }
    }
}

/// Lets `side` carry out a command without being killed.
fn act(root: &Path, side: usize, commands: &[String]) -> Vec<u8> {
    let now = Now {
        date: T,
        instant: Instant::now(),
    };
    let mut side = Side::run(root.join(NAMES[side]), pace(), now);
    for command in commands {
        say(&mut side.running, command, now, &mut side.output);
    }
    side.saved().pop().unwrap_or_default()
}

/// The commands with which a message arrives.
fn arrival(message: &[u8]) -> Vec<String> {
    let lines = lines_of(message);
    [connected()]
        .into_iter()
        .chain(lines.iter().map(|line| irc_line(line)))
        .collect()
}

fn start() -> Vec<String> {
    vec![connected(), START.to_owned()]
}

#[test]
fn b_can_be_killed_while_it_starts() {
    let counts = kill_everywhere(pair().path(), B, &start(), [1, 1]);
    println!("{counts:?}");
    assert!(
        counts.old > 5 && counts.unsent > 0 && counts.partly == 10,
        "{counts:?}"
    );
}

#[test]
fn a_can_be_killed_while_it_answers() {
    for a_is_first in [true, false] {
        let root = pair();
        let mut commands = arrival(&act(root.path(), B, &start()));
        if a_is_first {
            act(root.path(), A, &start());
        } else {
            commands.push(START.to_owned());
        }
        let counts = kill_everywhere(root.path(), A, &commands, [1, 1]);
        println!("{counts:?}");
        assert!(
            counts.old > 5 && counts.unsent > 0 && counts.partly == 16,
            "{counts:?}"
        );
    }
}

#[test]
fn either_can_be_killed_while_it_installs_the_session() {
    let root = pair();
    act(root.path(), A, &start());
    let offer = act(root.path(), B, &start());
    let welcome = act(root.path(), A, &arrival(&offer));

    let counts = kill_everywhere(root.path(), B, &arrival(&welcome), [1, 1]);
    println!("{counts:?}");
    assert!(
        counts.old > 5 && counts.unsent > 0 && counts.complete > 0,
        "{counts:?}"
    );

    let ack = act(root.path(), B, &arrival(&welcome));
    let counts = kill_everywhere(root.path(), A, &arrival(&ack), [1, 1]);
    println!("{counts:?}");
    assert!(counts.old > 5 && counts.complete > 0, "{counts:?}");
}
