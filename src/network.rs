//! What the helper does with IRC: received lines become messages, and waiting messages
//! become lines. It is given the time, and never reads a clock.

use crate::chat::{Queue, Text, Unreported};
use crate::error::{Code, Failure};
use crate::frame::{self, Rejected, Room};
use crate::outbox::{Action, Outbox, Pace};
use crate::protocol::{ChatStatus, Event};
use crate::reassembly::{Damaged, Reassembly};
use crate::reports::Reports;
use std::time::Instant;

/// What a line from the peer leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    /// Something to tell the user.
    Report(Event),
    /// A message is complete. Nothing in it can be trusted yet.
    Message(Vec<u8>),
}

/// Both directions of the connection to the peer.
#[derive(Debug)]
pub struct Network {
    /// What waits to be sent.
    pub(crate) outbox: Outbox,
    /// Chat of the user that is not sent yet.
    chat: Queue,
    /// When the pace allows the next chat message, if it waits only for that.
    chat_due: Option<Instant>,
    reassembly: Reassembly,
    reports: Reports,
}

impl Network {
    /// Not connected, with nothing to send.
    pub fn new(pace: Pace) -> Self {
        Self {
            outbox: Outbox::new(pace),
            chat: Queue::default(),
            chat_due: None,
            reassembly: Reassembly::default(),
            reports: Reports::default(),
        }
    }

    /// Notes whether lines can be sent, and how long they can be.
    pub fn set_irc(
        &mut self,
        connected: bool,
        target: &str,
        prefix_len: Option<u16>,
    ) -> Option<Event> {
        let room = connected.then(|| Room::new(prefix_len, target)).flatten();
        self.outbox.set_room(room);
        (connected && room.is_none()).then(|| {
            Event::warning(
                Code::Refused,
                "your address on this IRC server and your peer's nick are so long that \
                 nothing fits in a line, so chut sends nothing",
            )
        })
    }

    /// Reads a line from the peer, or from anyone who pretends to be the peer.
    pub fn receive(&mut self, text: &str, now: Instant) -> Option<Received> {
        const DAMAGED: (Code, &str) = (
            Code::BadFrame,
            "a damaged or invalid chut line arrived and was ignored",
        );
        let (code, reason) = match frame::parse(text)? {
            Err(Rejected::Version) => (
                Code::UnsupportedVersion,
                "a line of another chut version arrived and was ignored. You and your peer \
                 must use the same version",
            ),
            Err(Rejected::Malformed) => DAMAGED,
            Ok(frame) => match self.reassembly.add(frame, now)? {
                Err(Damaged) => DAMAGED,
                Ok(message) => return Some(Received::Message(message)),
            },
        };
        let failure = Failure::new(code, format!("{reason} ({} bytes)", text.len()));
        self.refuse(failure, now).map(Received::Report)
    }

    /// Reports that something from the network was refused, but not too often.
    pub fn refuse(&mut self, failure: Failure, now: Instant) -> Option<Event> {
        self.reports.add(failure, now).map(Event::from)
    }

    /// Adds chat at the end of the queue. Returns why not, if it is refused.
    pub fn add_chat(&mut self, id: u64, text: Text) -> Option<Event> {
        let reason = "50 messages are waiting already";
        (!self.chat.add(id, text)).then(|| Event::chat_status(id, ChatStatus::Refused, reason))
    }

    /// The chat whose first line can be sent now, and the room in a line. To be called
    /// after `poll`, because everything else is sent first.
    pub fn next_chat(&mut self, now: Instant) -> Option<(&Text, Room)> {
        let text = self.chat.next();
        let free_at = text.and_then(|_| self.outbox.free_at(now));
        self.chat_due = free_at.filter(|at| *at > now);
        text.zip(self.outbox.room())
            .filter(|_| free_at == Some(now))
    }

    /// Sends the chat from `next_chat`, which is encrypted now.
    pub fn send_chat(&mut self, message: Vec<u8>) {
        self.chat.begin();
        self.outbox.send_chat(message);
    }

    /// Gives up the chat from `next_chat`.
    pub fn refuse_chat(&mut self, reason: &'static str) -> Option<Event> {
        let id = self.chat.skip()?;
        Some(Event::chat_status(id, ChatStatus::Refused, reason))
    }

    /// Gives up all chat.
    pub fn refuse_all_chat(&mut self, reason: &'static str) -> Vec<Event> {
        let refuse = |id| Event::chat_status(id, ChatStatus::Refused, reason);
        self.chat.clear().into_iter().map(refuse).collect()
    }

    /// Whether lines can be sent, and no chat waits or is half sent.
    pub fn is_idle(&self) -> bool {
        self.outbox.room().is_some() && self.chat.is_empty()
    }

    /// Reports the chat that has to wait, once for each message. If all of it is held back,
    /// `held_back` says why.
    pub fn report_waiting_chat(&mut self, held_back: Option<&'static str>) -> Vec<Event> {
        const NO_IRC: &str = "it waits for the IRC connection";
        const LINES: &str = "it waits for lines that are sent before it, one by one";
        const OWN_LINES: &str = "its lines are sent one by one";
        let Unreported { sending, waiting } = self.chat.unreported();
        let is_connected = self.outbox.room().is_some();
        let own = if is_connected { OWN_LINES } else { NO_IRC };
        let others = held_back.unwrap_or(if is_connected { LINES } else { NO_IRC });
        let sending = sending.into_iter().map(|id| (id, own));
        let waiting = waiting.into_iter().map(|id| (id, others));
        sending
            .chain(waiting)
            .map(|(id, reason)| Event::chat_status(id, ChatStatus::Queued, reason))
            .collect()
    }

    /// The next thing to tell the script now. To be called until there is none.
    pub fn poll(&mut self, now: Instant) -> Option<Event> {
        if let Some(count) = self.reports.poll(now) {
            return Some(count.into());
        }
        Some(match self.outbox.poll(now)? {
            Action::Send(text) => Event::SendLine { text },
            Action::Unconfirmed => Event::warning(
                Code::Unconfirmed,
                "your peer has not answered several attempts. chut goes on trying",
            ),
            Action::TooLong => Event::warning(
                Code::Refused,
                "a message needs too many IRC lines and was not sent",
            ),
            Action::ChatSent => Event::ChatStatus {
                id: self.chat.finish()?,
                status: ChatStatus::Sent,
                reason: None,
            },
            Action::ChatTooLong => Event::chat_status(
                self.chat.finish()?,
                ChatStatus::Refused,
                "IRC lines have become shorter, so the rest of it needs too many of them",
            ),
        })
    }

    /// When `poll` has something next, once it has nothing now.
    pub fn deadline(&self) -> Option<Instant> {
        let deadlines = [
            self.reports.deadline(),
            self.outbox.deadline(),
            self.chat_due,
        ];
        deadlines.into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::split;
    use std::time::Duration;

    fn network() -> Network {
        Network::new(Pace::default())
    }

    fn code(event: &Event) -> Code {
        let Event::Error {
            code,
            message,
            fatal: false,
        } = event
        else {
            panic!("{event:?} is not a warning");
        };
        assert!(!message.is_empty());
        *code
    }

    /// The codes of the reports that these lines cause at once.
    fn receive(network: &mut Network, lines: &[&str]) -> Vec<Code> {
        let now = Instant::now();
        let events = lines.iter().filter_map(|line| report(network, line, now));
        events.map(|event| code(&event)).collect()
    }

    fn report(network: &mut Network, line: &str, now: Instant) -> Option<Event> {
        match network.receive(line, now)? {
            Received::Report(event) => Some(event),
            Received::Message(message) => panic!("{message:?}"),
        }
    }

    fn lines(message: &[u8]) -> Vec<String> {
        split(message, Room::new(None, "peer").unwrap())
            .unwrap()
            .iter()
            .map(|line| line.as_str().to_owned())
            .collect()
    }

    #[test]
    fn text_without_the_marker_is_ignored() {
        let mut network = network();
        assert_eq!(receive(&mut network, &["", "hi", "chut is nice"]), []);
        assert_eq!(network.deadline(), None);
    }

    #[test]
    fn the_last_line_completes_the_message() {
        let lines = lines(&[7; 1000]);
        assert_eq!(lines.len(), 4);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut network = network();
        assert_eq!(receive(&mut network, &lines[1..]), []);
        let message = network.receive(lines[0], Instant::now());
        assert_eq!(message, Some(Received::Message(vec![7; 1000])));
    }

    #[test]
    fn invalid_lines_are_reported_by_their_code() {
        let damaged = lines(b"abc")[0].replace("YWJj", "YWJk");
        for (line, expected) in [
            ("chut1:x", Code::BadFrame),
            (&damaged, Code::BadFrame),
            ("chut2:x", Code::UnsupportedVersion),
        ] {
            assert_eq!(receive(&mut network(), &[line]), [expected], "{line}");
        }
    }

    #[test]
    fn a_flood_gives_one_report_and_later_a_count_without_its_text() {
        let (mut network, start) = (network(), Instant::now());
        let line = "chut1:secretword";
        let first = report(&mut network, line, start).unwrap();
        assert_eq!(code(&first), Code::BadFrame);
        for _ in 1..1000 {
            assert_eq!(report(&mut network, line, start), None);
        }
        let later = network.deadline().unwrap();
        assert_eq!(later, start + Duration::from_secs(60));
        let count = network.poll(later).unwrap();
        assert_eq!(code(&count), Code::BadFrame);
        assert!(format!("{count:?}").contains("999"), "{count:?}");
        assert_eq!(network.poll(later), None);
        assert!(!format!("{first:?}{count:?}").contains("secretword"));
    }

    #[test]
    fn a_waiting_message_is_sent_once_connected() {
        let (mut network, now) = (network(), Instant::now());
        network.outbox.send(vec![7; 100]);
        assert_eq!(network.poll(now), None);
        assert_eq!(network.set_irc(false, "peer", None), None);
        assert_eq!(network.poll(now), None);
        assert_eq!(network.set_irc(true, "peer", None), None);
        let Some(Event::SendLine { text }) = network.poll(now) else {
            panic!("no line was sent");
        };
        assert_eq!(text.as_str(), lines(&[7; 100])[0]);
        assert_eq!(network.poll(now), None);
    }

    #[test]
    fn the_prefix_and_the_target_limit_the_line() {
        for (target, prefix_len, expected) in [
            ("peer", None, 354 + 5),
            ("peer", Some(60), 354 + 5 + 48),
            ("averylongnick", Some(60), 354 + 5 + 48 - 9),
        ] {
            let mut network = network();
            network.outbox.send(vec![7; 1000]);
            assert_eq!(network.set_irc(true, target, prefix_len), None);
            let Some(Event::SendLine { text }) = network.poll(Instant::now()) else {
                panic!("no line was sent");
            };
            let payload = text.as_str().rsplit(':').next().unwrap().len();
            assert!((expected - 3..=expected).contains(&payload), "{payload}");
        }
    }

    #[test]
    fn too_little_room_is_reported_and_nothing_is_sent() {
        let (mut network, now) = (network(), Instant::now());
        network.outbox.send(vec![7; 100]);
        let event = network.set_irc(true, "peer", Some(404)).unwrap();
        assert_eq!(code(&event), Code::Refused);
        assert_eq!(network.poll(now), None);
        assert_eq!(network.set_irc(false, "peer", Some(404)), None);
        assert_eq!(network.set_irc(true, "peer", Some(403)), None);
        assert!(network.poll(now).is_some());
    }

    #[test]
    fn the_user_is_told_what_cannot_be_sent_or_is_not_confirmed() {
        let (mut network, start) = (network(), Instant::now());
        network.set_irc(true, "peer", None);
        network.outbox.send(vec![7; 100_000]);
        assert_eq!(code(&network.poll(start).unwrap()), Code::Refused);
        network.outbox.set_control(vec![7; 100]);
        let mut now = start;
        let mut codes = Vec::new();
        while now < start + Duration::from_secs(3600) {
            while let Some(event) = network.poll(now) {
                if !matches!(event, Event::SendLine { .. }) {
                    codes.push(code(&event));
                }
            }
            now = network.deadline().unwrap();
        }
        assert_eq!(codes, [Code::Unconfirmed]);
    }
}
