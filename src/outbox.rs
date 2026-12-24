//! Decides which line is sent when (WIRE-8, WIRE-9).

use crate::frame::{FrameText, Room, split};
use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// After the first attempt to send a control message. It doubles after each attempt.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);

/// After this many attempts the user is told.
const ATTEMPTS: u32 = 5;

/// How fast lines may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    burst: u8,
    interval: Duration,
}

impl Pace {
    /// How many lines may be sent at once.
    pub const BURST: RangeInclusive<u8> = 1..=20;
    /// The seconds until another line may be sent. With more than 10, a lost line of a
    /// long message could be sent again too late (WIRE-6).
    pub const INTERVAL: RangeInclusive<u8> = 1..=10;
    /// How many lines may be sent at once if the user says nothing.
    pub const DEFAULT_BURST: u8 = 4;
    /// The seconds until another line if the user says nothing.
    pub const DEFAULT_INTERVAL: u8 = 2;

    /// None if a value is outside its limits.
    pub fn new(burst: u8, interval: u8) -> Option<Self> {
        (Self::BURST.contains(&burst) && Self::INTERVAL.contains(&interval)).then(|| Self {
            burst,
            interval: Duration::from_secs(interval.into()),
        })
    }
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            burst: Self::DEFAULT_BURST,
            interval: Duration::from_secs(Self::DEFAULT_INTERVAL.into()),
        }
    }
}

/// What has to be done now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send this line.
    Send(FrameText),
    /// Tell the user that the peer has not confirmed the control message for a while.
    Unconfirmed,
    /// Tell the user that a message needs too many lines. A control message is kept and
    /// tried again when lines can be longer.
    TooLong,
    /// The last line of the chat message was sent.
    ChatSent,
    /// The chat message needs too many lines now, and the rest of it is not sent.
    ChatTooLong,
}

/// Everything that waits to be sent.
#[derive(Debug)]
pub struct Outbox {
    pace: Pace,
    /// When every line sent so far would have been sent at one per interval.
    paid: Option<Instant>,
    /// None while nothing can be sent.
    room: Option<Room>,
    /// The first one is being sent.
    queue: VecDeque<Item>,
    /// The rest of the lines of the first one, or none if it has not started.
    lines: VecDeque<FrameText>,
    control: Option<Control>,
    /// The chat message is complete, but the caller does not know yet.
    chat_is_sent: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Item {
    /// The control message.
    Control,
    /// Another message, which is sent once.
    Once(Vec<u8>),
    /// The one chat message that is being sent.
    Chat(Vec<u8>),
}

/// The control message that the peer has not confirmed yet.
#[derive(Debug)]
struct Control {
    message: Vec<u8>,
    /// How often its first line was reached.
    attempts: u32,
    reported: bool,
    /// The wait after the next attempt.
    wait: Duration,
    /// When it is sent again. None while it is queued or does not fit.
    due: Option<Instant>,
}

impl Outbox {
    /// An empty outbox, which sends nothing before it knows the room in a line.
    pub fn new(pace: Pace) -> Self {
        Self {
            pace,
            paid: None,
            room: None,
            queue: VecDeque::new(),
            lines: VecDeque::new(),
            control: None,
            chat_is_sent: false,
        }
    }

    /// The room in a line, unless nothing can be sent.
    pub fn room(&self) -> Option<Room> {
        self.room
    }

    /// When the first line of another message could be sent, `now` at the earliest. None if
    /// nothing can be sent, or if other lines have to be sent first.
    pub fn free_at(&self, now: Instant) -> Option<Instant> {
        self.room?;
        let next = self.next_line().map_or(now, |next| next.max(now));
        self.queue.is_empty().then_some(next)
    }

    /// Forgets everything that waits, also the rest of a message that is half sent.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.lines.clear();
        self.control = None;
        self.chat_is_sent = false;
    }

    /// Sets the room in a line, or none while nothing can be sent. If it changes, the
    /// message that is being sent starts again.
    pub fn set_room(&mut self, room: Option<Room>) {
        if room == self.room {
            return;
        }
        let reconnected = self.room.is_none();
        self.room = room;
        self.lines.clear();
        if let Some(control) = &mut self.control
            && (reconnected || control.due.is_none())
        {
            if reconnected {
                control.wait = FIRST_WAIT;
            }
            control.due = None;
            self.enqueue(Item::Control);
        }
    }

    /// Sends a message once.
    pub fn send(&mut self, message: Vec<u8>) {
        self.enqueue(Item::Once(message));
    }

    /// Sends a chat message once, and says when it is done. To be called only when `free_at`
    /// allows it.
    pub fn send_chat(&mut self, message: Vec<u8>) {
        self.enqueue(Item::Chat(message));
    }

    /// Sends a message again and again until it is confirmed. It replaces the one before.
    pub fn set_control(&mut self, message: Vec<u8>) {
        self.confirm();
        self.control = Some(Control {
            message,
            attempts: 0,
            reported: false,
            wait: FIRST_WAIT,
            due: None,
        });
        self.enqueue(Item::Control);
    }

    /// The control message has arrived, so it is not sent any further.
    pub fn confirm(&mut self) {
        self.control = None;
        if self.queue.front() == Some(&Item::Control) {
            self.lines.clear();
        }
        self.queue.retain(|item| *item != Item::Control);
    }

    fn enqueue(&mut self, item: Item) {
        if !self.queue.contains(&item) {
            self.queue.push_back(item);
        }
    }

    /// The next thing to do now. To be called until there is none.
    pub fn poll(&mut self, now: Instant) -> Option<Action> {
        if std::mem::take(&mut self.chat_is_sent) {
            return Some(Action::ChatSent);
        }
        let room = self.room?;
        if let Some(control) = &mut self.control
            && control.due.is_some_and(|due| due <= now)
        {
            control.due = None;
            self.enqueue(Item::Control);
        }
        if self.lines.is_empty()
            && let Err(action) = self.start(room)?
        {
            return Some(action);
        }
        if self.next_line().is_some_and(|next| next > now) {
            return None;
        }
        let line = self.lines.pop_front()?;
        self.paid = Some(self.paid.map_or(now, |paid| paid.max(now)) + self.pace.interval);
        if self.lines.is_empty() {
            match (self.queue.pop_front(), &mut self.control) {
                (Some(Item::Control), Some(control)) => {
                    control.due = Some(now + control.wait);
                    control.wait = LONGEST_WAIT.min(control.wait * 2);
                }
                (Some(Item::Chat(_)), _) => self.chat_is_sent = true,
                _ => {}
            }
        }
        Some(Action::Send(line))
    }

    /// Splits the first message of the queue, if there is one. Or says what has to be
    /// done instead.
    fn start(&mut self, room: Room) -> Option<Result<(), Action>> {
        let message = match self.queue.front()? {
            Item::Control => &self.control.as_ref()?.message,
            Item::Once(message) | Item::Chat(message) => message,
        };
        let Some(lines) = split(message, room) else {
            let action = match self.queue.pop_front() {
                Some(Item::Chat(_)) => Action::ChatTooLong,
                _ => Action::TooLong,
            };
            return Some(Err(action));
        };
        if self.queue.front() == Some(&Item::Control)
            && let Some(control) = &mut self.control
        {
            if control.attempts == ATTEMPTS && !control.reported {
                control.reported = true;
                return Some(Err(Action::Unconfirmed));
            }
            control.attempts += 1;
        }
        self.lines = lines.into();
        Some(Ok(()))
    }

    /// When the pace allows the next line. None if it always did.
    fn next_line(&self) -> Option<Instant> {
        let ahead = self.pace.interval * u32::from(self.pace.burst - 1);
        self.paid?.checked_sub(ahead)
    }

    /// When `poll` has something to do next, once it has nothing to do now.
    pub fn deadline(&self) -> Option<Instant> {
        self.room?;
        let line = (!self.queue.is_empty()).then(|| self.next_line()).flatten();
        let control = self.control.as_ref().and_then(|control| control.due);
        line.into_iter().chain(control).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, parse};
    use crate::reassembly::Reassembly;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    /// Room for this many bytes in a line, a multiple of 3 from 48.
    fn room(bytes: u16) -> Option<Room> {
        Some(Room::new(Some(403 - (bytes - 48) / 3 * 4), "peer").unwrap())
    }

    fn connected(pace: Pace) -> Outbox {
        let mut outbox = Outbox::new(pace);
        outbox.set_room(room(48));
        outbox
    }

    fn message(seed: u8, lines: usize) -> Vec<u8> {
        vec![seed; lines * 48]
    }

    fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// Everything that is due until then, with its time. Fails if the outbox would keep
    /// the helper busy, or asks to be called too late.
    fn run(outbox: &mut Outbox, start: Instant, from: u64, until: u64) -> Vec<(u64, Action)> {
        let mut done = Vec::new();
        let mut now = start + seconds(from);
        loop {
            while let Some(action) = outbox.poll(now) {
                done.push(((now - start).as_secs(), action));
            }
            match outbox.deadline() {
                Some(next) if next <= start + seconds(until) => {
                    assert!(next > now, "nothing was done at the deadline");
                    now = next;
                }
                _ => return done,
            }
        }
    }

    fn frame(action: &Action) -> Frame {
        let Action::Send(text) = action else {
            panic!("{action:?} is not a line");
        };
        parse(text.as_str()).unwrap().unwrap()
    }

    /// The times at which the first line of a message was sent.
    fn starts(done: &[(u64, Action)]) -> Vec<u64> {
        done.iter()
            .filter(|(_, action)| matches!(action, Action::Send(_)) && frame(action).index == 1)
            .map(|(time, _)| *time)
            .collect()
    }

    fn indexes(done: &[(u64, Action)]) -> Vec<u8> {
        done.iter().map(|(_, action)| frame(action).index).collect()
    }

    #[test]
    fn the_pace_has_limits() {
        assert_eq!(Pace::new(4, 2), Some(Pace::default()));
        for (burst, interval) in [(1, 1), (20, 10)] {
            assert!(Pace::new(burst, interval).is_some());
        }
        for (burst, interval) in [(0, 2), (21, 2), (4, 0), (4, 11)] {
            assert_eq!(Pace::new(burst, interval), None);
        }
    }

    #[test]
    fn a_message_of_20_lines_takes_32_seconds() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send(message(1, 20));
        let done = run(&mut outbox, start, 0, 1000);
        let times: Vec<u64> = done.iter().map(|(time, _)| *time).collect();
        let expected: Vec<u64> = [0; 3].into_iter().chain((0..=16).map(|n| 2 * n)).collect();
        assert_eq!(times, expected);
        assert_eq!(indexes(&done), (1..=20).collect::<Vec<u8>>());

        // An idle outbox gains no more than 4 lines.
        outbox.send(message(2, 6));
        let done = run(&mut outbox, start, 5000, 6000);
        let times: Vec<u64> = done.iter().map(|(time, _)| *time).collect();
        assert_eq!(times, [5000, 5000, 5000, 5000, 5002, 5004]);
    }

    #[test]
    fn a_waiting_message_is_not_queued_twice() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        for seed in [1, 2, 1, 2] {
            outbox.send(message(seed, 5));
        }
        assert_eq!(starts(&run(&mut outbox, start, 0, 1000)).len(), 2);
        outbox.send(message(1, 5));
        assert_eq!(starts(&run(&mut outbox, start, 1000, 2000)).len(), 1);
    }

    #[test]
    fn nothing_is_sent_while_disconnected() {
        let (mut outbox, start) = (Outbox::new(Pace::default()), Instant::now());
        outbox.send(message(1, 1));
        outbox.set_control(message(2, 1));
        assert_eq!(outbox.deadline(), None);
        assert_eq!(run(&mut outbox, start, 0, 10_000), []);
        outbox.set_room(room(48));
        assert_eq!(run(&mut outbox, start, 10_000, 10_010).len(), 2);
        outbox.set_room(None);
        assert_eq!(outbox.deadline(), None);
        assert_eq!(run(&mut outbox, start, 10_010, 90_000), []);
    }

    #[test]
    fn a_message_interrupted_by_a_disconnect_starts_again() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send(message(1, 12));
        assert_eq!(indexes(&run(&mut outbox, start, 0, 2)), [1, 2, 3, 4, 5]);
        outbox.set_room(None);
        assert_eq!(run(&mut outbox, start, 3, 100), []);
        outbox.set_room(room(48));
        let done = run(&mut outbox, start, 100, 1000);
        assert_eq!(indexes(&done), (1..=12).collect::<Vec<u8>>());
    }

    #[test]
    fn a_new_line_length_starts_the_message_again() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send(message(1, 12));
        run(&mut outbox, start, 0, 2);
        // The same length changes nothing.
        outbox.set_room(room(48));
        assert_eq!(indexes(&run(&mut outbox, start, 4, 4)), [6]);
        outbox.set_room(room(96));
        let done = run(&mut outbox, start, 5, 1000);
        assert_eq!(indexes(&done), [1, 2, 3, 4, 5, 6]);
        assert_eq!(frame(&done[0].1).count, 6);
    }

    #[test]
    fn a_message_that_does_not_fit_is_reported_and_blocks_nothing() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send(message(1, 65));
        outbox.set_control(message(2, 65));
        outbox.send(message(3, 1));
        let done = run(&mut outbox, start, 0, 10_000);
        assert_eq!(done[..2], [(0, Action::TooLong), (0, Action::TooLong)]);
        assert_eq!(indexes(&done[2..]), [1]);

        // Only the control message is kept until lines can be longer.
        outbox.set_room(room(96));
        let done = run(&mut outbox, start, 10_000, 10_010);
        assert_eq!(starts(&done), [10_000]);
        assert_eq!(frame(&done[0].1).count, 33);
        assert_eq!(frame(&done[0].1).payload[0], 2);
    }

    #[test]
    fn a_control_message_that_no_longer_fits_is_reported_once() {
        let (mut outbox, start) = (Outbox::new(Pace::default()), Instant::now());
        outbox.set_room(room(96));
        outbox.set_control(message(1, 66));
        assert_eq!(run(&mut outbox, start, 0, 60).len(), 33);
        outbox.set_room(None);
        outbox.set_room(room(48));
        let done = run(&mut outbox, start, 61, 10_000);
        assert_eq!(done, [(61, Action::TooLong)]);
    }

    #[test]
    fn a_control_message_is_sent_again_after_longer_and_longer_waits() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.set_control(message(1, 6));
        let done = run(&mut outbox, start, 0, 4000);
        // Six lines take 4 seconds, and the wait starts after the last one.
        let expected = [0, 34, 98, 222, 466, 950, 1554, 2158, 2762, 3366, 3970];
        assert_eq!(starts(&done), expected);
        let reports: Vec<_> = done
            .iter()
            .filter(|(_, action)| *action == Action::Unconfirmed)
            .collect();
        assert_eq!(reports, [&(950, Action::Unconfirmed)]);
        let sent: Vec<_> = done
            .iter()
            .filter(|(_, action)| *action != Action::Unconfirmed)
            .collect();
        for (position, (_, action)) in sent.iter().enumerate() {
            assert_eq!(*action, sent[position % 6].1);
        }
    }

    #[test]
    fn a_reconnect_sends_it_at_once_and_starts_the_waits_again() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.set_control(message(1, 1));
        assert_eq!(starts(&run(&mut outbox, start, 0, 250)), [0, 30, 90, 210]);
        outbox.set_room(None);
        outbox.set_room(room(48));
        assert_eq!(starts(&run(&mut outbox, start, 260, 400)), [260, 290, 350]);
    }

    #[test]
    fn an_unstable_connection_does_not_hide_that_nothing_is_confirmed() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.set_control(message(1, 12));
        let mut done = Vec::new();
        for round in 0..10 {
            done.extend(run(&mut outbox, start, round * 100, round * 100 + 5));
            outbox.set_room(None);
            outbox.set_room(room(48));
        }
        done.retain(|(_, action)| *action == Action::Unconfirmed);
        assert_eq!(done, [(500, Action::Unconfirmed)]);
    }

    #[test]
    fn a_confirmation_ends_it_even_in_the_middle() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.set_control(message(1, 12));
        outbox.send(message(2, 2));
        assert_eq!(run(&mut outbox, start, 0, 2).len(), 5);
        outbox.confirm();
        let done = run(&mut outbox, start, 3, 100_000);
        assert_eq!(indexes(&done), [1, 2]);
        assert_eq!(frame(&done[0].1).payload[0], 2);

        outbox.set_control(message(3, 1));
        run(&mut outbox, start, 100_000, 100_001);
        outbox.confirm();
        assert_eq!(outbox.deadline(), None);
        // A confirmation must not stop another message in the middle.
        outbox.send(message(4, 6));
        assert_eq!(
            indexes(&run(&mut outbox, start, 200_000, 200_000)),
            [1, 2, 3, 4]
        );
        outbox.confirm();
        assert_eq!(indexes(&run(&mut outbox, start, 200_002, 200_100)), [5, 6]);
    }

    #[test]
    fn a_new_control_message_replaces_the_old_one() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.set_control(message(1, 12));
        run(&mut outbox, start, 0, 940);
        outbox.set_control(message(2, 1));
        let done = run(&mut outbox, start, 950, 1100);
        assert_eq!(starts(&done), [950, 980, 1040]);
        assert!(done.iter().all(|(_, action)| frame(action).payload[0] == 2));
    }

    #[test]
    fn the_last_line_of_chat_is_reported_after_it() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send(message(1, 1));
        outbox.send_chat(message(2, 5));
        outbox.set_control(message(3, 1));
        let done = run(&mut outbox, start, 0, 10);
        let kinds: Vec<_> = done
            .iter()
            .map(|(time, action)| match action {
                Action::Send(_) => (*time, frame(action).payload[0]),
                Action::ChatSent => (*time, 0),
                other => panic!("{other:?}"),
            })
            .collect();
        let expected = [
            (0, 1),
            (0, 2),
            (0, 2),
            (0, 2),
            (2, 2),
            (4, 2),
            (4, 0),
            (6, 3),
        ];
        assert_eq!(kinds, expected);
    }

    #[test]
    fn interrupted_chat_is_reported_only_when_it_is_complete() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send_chat(message(1, 12));
        assert_eq!(run(&mut outbox, start, 0, 2).len(), 5);
        outbox.set_room(None);
        assert_eq!(run(&mut outbox, start, 3, 100), []);
        outbox.set_room(room(48));
        let mut done = run(&mut outbox, start, 100, 1000);
        assert_eq!(done.pop(), Some((116, Action::ChatSent)));
        assert_eq!(indexes(&done), (1..=12).collect::<Vec<u8>>());

        // Lines that become too short in the middle.
        outbox.set_room(room(96));
        outbox.send_chat(message(1, 65));
        assert_eq!(run(&mut outbox, start, 2000, 2000).len(), 4);
        outbox.set_room(room(48));
        let done = run(&mut outbox, start, 2001, 3000);
        assert_eq!(done, [(2001, Action::ChatTooLong)]);
    }

    #[test]
    fn another_message_can_start_only_when_nothing_waits_and_the_pace_allows_it() {
        let (mut outbox, start) = (Outbox::new(Pace::default()), Instant::now());
        assert_eq!(outbox.free_at(start), None);
        outbox.set_room(room(48));
        assert_eq!(outbox.free_at(start), Some(start));
        outbox.send(message(1, 5));
        assert_eq!(outbox.free_at(start), None);
        run(&mut outbox, start, 0, 0);
        assert_eq!(outbox.free_at(start + seconds(1)), None);
        run(&mut outbox, start, 2, 2);
        let next = Some(start + seconds(4));
        assert_eq!(outbox.free_at(start + seconds(2)), next);
        assert_eq!(outbox.free_at(start + seconds(4)), next);
        assert_eq!(outbox.free_at(start + seconds(9)), Some(start + seconds(9)));
        outbox.set_room(None);
        assert_eq!(outbox.free_at(start + seconds(9)), None);
    }

    #[test]
    fn nothing_is_left_after_clearing() {
        let (mut outbox, start) = (connected(Pace::default()), Instant::now());
        outbox.send_chat(message(1, 12));
        outbox.set_control(message(2, 3));
        outbox.send(message(3, 3));
        run(&mut outbox, start, 0, 2);
        outbox.clear();
        assert_eq!(outbox.deadline(), None);
        assert_eq!(run(&mut outbox, start, 3, 10_000), []);
        // The lines already sent still count.
        assert_eq!(outbox.free_at(start + seconds(3)), Some(start + seconds(4)));
    }

    #[test]
    fn the_slowest_pace_completes_the_longest_message() {
        let mut outbox = connected(Pace::new(1, 10).unwrap());
        outbox.set_control(message(1, 64));
        let start = Instant::now();
        let mut done = run(&mut outbox, start, 0, 10_000);
        done.retain(|(_, action)| matches!(action, Action::Send(_)));
        // The longest wait comes after the 6th attempt. Of that attempt only the first
        // line arrives, and of the 7th all but the first.
        let lines = [&done[5 * 64..=5 * 64], &done[6 * 64 + 1..7 * 64]].concat();
        assert_eq!(lines[1].0 - lines[0].0, 1240);
        let mut reassembly = Reassembly::default();
        let complete = lines
            .iter()
            .filter_map(|(time, action)| reassembly.add(frame(action), start + seconds(*time)));
        assert_eq!(complete.collect::<Vec<_>>(), [Ok(message(1, 64))]);
    }

    /// A simple source of random numbers that a seed repeats.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            (mixed ^ (mixed >> 27)) % limit
        }

        fn percent(&mut self, chance: u64) -> bool {
            self.below(100) < chance
        }
    }

    struct Side {
        outbox: Outbox,
        reassembly: Reassembly,
        /// Control messages that the other side has not confirmed yet.
        to_send: Vec<Vec<u8>>,
        received: Vec<Vec<u8>>,
    }

    /// Two sides send each other control messages over a channel that loses, repeats,
    /// delays and forges lines, and disconnects them. Returns what each side received,
    /// without repetitions, and whether everything was confirmed within the time.
    fn talk(seed: u64, loss: u64, resend: bool, hours: u64) -> ([Vec<Vec<u8>>; 2], bool) {
        let mut random = Random(seed);
        let start = Instant::now();
        let end = start + seconds(hours * 3600);
        // Nobody can forge for ever, or nothing would have to arrive.
        let calm = start + seconds(3600);
        let mut sides = [1, 2].map(|name: u8| {
            let mut to_send: Vec<Vec<u8>> = (0..3)
                .map(|number| [vec![b'C', name, number], vec![name; 700]].concat())
                .collect();
            let mut outbox = connected(Pace::default());
            let first = to_send.remove(0);
            if resend {
                outbox.set_control(first.clone());
                to_send.insert(0, first);
            } else {
                outbox.send(first);
            }
            Side {
                outbox,
                reassembly: Reassembly::default(),
                to_send,
                received: Vec::new(),
            }
        });
        // Lines on their way: when they arrive, a number to tell them apart, and to whom.
        let mut channel: BTreeMap<(Instant, u64), (usize, String)> = BTreeMap::new();
        let mut number = 0;
        let mut now = start;
        while now < end {
            for (from, side) in sides.iter_mut().enumerate() {
                if now < calm && random.percent(2) {
                    side.outbox.set_room(None);
                    side.outbox.set_room(room(
                        [48, 96, 144][usize::try_from(random.below(3)).unwrap()],
                    ));
                }
                while let Some(action) = side.outbox.poll(now) {
                    let Action::Send(line) = action else {
                        continue;
                    };
                    let line = line.as_str().to_owned();
                    let mut copies = Vec::new();
                    if !random.percent(loss) {
                        copies.push(line.clone());
                    }
                    if random.percent(10) {
                        copies.push(line.clone());
                    }
                    if now < calm && random.percent(10) {
                        let end = line.len() - 8;
                        copies.push(format!("{}AAAAAAAA", &line[..end]));
                    }
                    for copy in copies {
                        number += 1;
                        let arrives = now + Duration::from_millis(1 + random.below(20_000));
                        channel.insert((arrives, number), (1 - from, copy));
                    }
                }
            }
            let next = sides.iter().filter_map(|side| side.outbox.deadline()).min();
            let arrival = channel.keys().next().map(|(time, _)| *time);
            let Some(next) = next.into_iter().chain(arrival).min() else {
                break;
            };
            assert!(next > now, "nothing was done at the deadline");
            now = next;
            while let Some(entry) = channel.first_entry()
                && entry.key().0 <= now
            {
                let (to, line) = entry.remove();
                let side = &mut sides[to];
                let frame = parse(&line).unwrap().unwrap();
                let Some(Ok(message)) = side.reassembly.add(frame, now) else {
                    continue;
                };
                if message[0] == b'C' {
                    // Like the real one, it fits in one line (SES-17).
                    side.outbox
                        .send([&[b'A', message[1], message[2]], [0; 40].as_slice()].concat());
                    if !side.received.contains(&message) {
                        side.received.push(message);
                    }
                } else if side
                    .to_send
                    .first()
                    .is_some_and(|sent| sent[1..3] == message[1..3])
                {
                    side.to_send.remove(0);
                    side.outbox.confirm();
                    if let Some(next) = side.to_send.first() {
                        side.outbox.set_control(next.clone());
                    }
                }
            }
        }
        let confirmed = sides.iter().all(|side| side.to_send.is_empty());
        (sides.map(|side| side.received), confirmed)
    }

    /// The three control messages of a side, in order.
    fn all_of(name: u8) -> Vec<Vec<u8>> {
        (0..3)
            .map(|number| [vec![b'C', name, number], vec![name; 700]].concat())
            .collect()
    }

    #[test]
    fn without_resending_the_bad_channel_loses_messages() {
        let lost = (0..100)
            .filter(|seed| talk(*seed, 10, false, 24).0.iter().any(Vec::is_empty))
            .count();
        assert!(lost > 50, "{lost}");
    }

    proptest! {
        #[test]
        fn every_control_message_arrives_in_the_end(seed in any::<u64>(), loss in 0_u64..50) {
            let (received, confirmed) = talk(seed, loss, true, 48);
            prop_assert!(received == [all_of(2), all_of(1)], "not all received");
            prop_assert!(confirmed);
        }

        #[test]
        fn the_pace_is_never_exceeded_and_messages_do_not_mix(
            burst in Pace::BURST,
            interval in Pace::INTERVAL,
            steps in vec((0_u8..6, 1_usize..30, 0_u64..60), 1..40),
        ) {
            let mut outbox = connected(Pace::new(burst, interval).unwrap());
            let start = Instant::now();
            let (mut now, mut done) = (0, Vec::new());
            for (seed, (step, lines, wait)) in (0..).zip(steps) {
                match step {
                    0 => outbox.set_room(None),
                    1 => outbox.set_room(room(48)),
                    2 => outbox.set_room(room(96)),
                    3 => outbox.set_control(message(seed, lines)),
                    4 => outbox.confirm(),
                    _ => outbox.send(message(seed, lines)),
                }
                done.extend(run(&mut outbox, start, now, now + wait));
                now += wait + 1;
            }
            done.retain(|(_, action)| matches!(action, Action::Send(_)));
            for (position, (first, _)) in done.iter().enumerate() {
                for (count, (last, _)) in (1..).zip(&done[position..]) {
                    let allowed = u64::from(burst) + (last - first) / u64::from(interval);
                    prop_assert!(count <= allowed);
                }
            }
            for pair in done.windows(2) {
                let (before, after) = (frame(&pair[0].1), frame(&pair[1].1));
                let continues = after.id == before.id
                    && after.count == before.count
                    && after.index == before.index + 1;
                prop_assert!(continues || after.index == 1);
            }
        }
    }
}
