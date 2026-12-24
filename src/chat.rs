//! Chat between the two users: its text, and what waits to be sent.

use serde::Serialize;
use std::collections::VecDeque;
use std::fmt;

/// The longest text, in bytes (WIRE-4).
pub const MAX_TEXT: usize = 4096;

/// Chat of 1 to 4096 bytes. Its debug form shows only the length, so that no error
/// message or log can contain it (INV-6).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Text(String);

impl Text {
    /// None if it is empty or too long.
    pub fn new(text: String) -> Option<Self> {
        (1..=MAX_TEXT).contains(&text.len()).then_some(Self(text))
    }

    /// The chat itself.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Text({} bytes)", self.0.len())
    }
}

/// How many messages can wait to be encrypted (SES-15).
pub const MAX_WAITING: usize = 50;

/// One `send_chat` command that is neither sent nor refused yet.
#[derive(Debug)]
struct Entry {
    id: u64,
    /// Whether the user knows that it waits.
    is_reported: bool,
}

/// The chat that the user has entered, in this order. It is kept only in memory.
#[derive(Debug, Default)]
pub struct Queue {
    /// Encrypted, and not all of its lines are sent yet.
    sending: Option<Entry>,
    waiting: VecDeque<(Entry, Text)>,
}

/// The messages that the user does not know to be waiting.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unreported {
    /// The one of which some lines are left.
    pub sending: Option<u64>,
    /// The others.
    pub waiting: Vec<u64>,
}

impl Queue {
    /// Adds a message at the end. Returns false if too many wait already.
    pub fn add(&mut self, id: u64, text: Text) -> bool {
        let has_room = self.waiting.len() < MAX_WAITING;
        if has_room {
            let is_reported = false;
            self.waiting.push_back((Entry { id, is_reported }, text));
        }
        has_room
    }

    /// Whether nothing waits, and nothing is being sent.
    pub fn is_empty(&self) -> bool {
        self.sending.is_none() && self.waiting.is_empty()
    }

    /// The text whose turn it is.
    pub fn next(&self) -> Option<&Text> {
        self.waiting.front().map(|(_, text)| text)
    }

    /// The next message was encrypted, and its lines follow. The one before must be done.
    pub fn begin(&mut self) {
        self.sending = self.waiting.pop_front().map(|(entry, _)| entry);
    }

    /// The message that is being sent is done, one way or the other. Returns its id.
    pub fn finish(&mut self) -> Option<u64> {
        self.sending.take().map(|entry| entry.id)
    }

    /// Takes the next message out. Returns its id.
    pub fn skip(&mut self) -> Option<u64> {
        self.waiting.pop_front().map(|(entry, _)| entry.id)
    }

    /// Takes everything out, also what is being sent. Returns the ids.
    pub fn clear(&mut self) -> Vec<u64> {
        let waiting = self.waiting.drain(..).map(|(entry, _)| entry);
        let entries = self.sending.take().into_iter().chain(waiting);
        entries.map(|entry| entry.id).collect()
    }

    /// What has to be reported as waiting. Each message is returned only once.
    pub fn unreported(&mut self) -> Unreported {
        let report = |entry: &mut Entry| {
            let is_news = !std::mem::replace(&mut entry.is_reported, true);
            is_news.then_some(entry.id)
        };
        Unreported {
            sending: self.sending.as_mut().and_then(report),
            waiting: self
                .waiting
                .iter_mut()
                .filter_map(|(entry, _)| report(entry))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Text {
        Text::new(text.to_owned()).unwrap()
    }

    #[test]
    fn the_queue_keeps_the_order_and_its_limit() {
        let mut queue = Queue::default();
        for id in 0..50 {
            assert!(queue.add(id, text(&id.to_string())));
        }
        assert!(!queue.add(50, text("one too many")));
        for id in 0..50 {
            assert_eq!(queue.next().unwrap().as_str(), id.to_string());
            if id % 2 == 0 {
                queue.begin();
                assert_eq!(queue.finish(), Some(id));
            } else {
                assert_eq!(queue.skip(), Some(id));
            }
            assert_eq!(queue.finish(), None);
        }
        assert_eq!(queue.next(), None);
        assert_eq!(queue.skip(), None);
    }

    #[test]
    fn each_message_is_reported_once_and_leaves_the_queue_once() {
        let mut queue = Queue::default();
        assert!(queue.is_empty());
        for id in [7, 8, 9] {
            queue.add(id, text("a"));
            assert!(!queue.is_empty());
        }
        queue.begin();
        let expected = Unreported {
            sending: Some(7),
            waiting: vec![8, 9],
        };
        assert_eq!(queue.unreported(), expected);
        assert_eq!(queue.unreported(), Unreported::default());
        queue.add(10, text("a"));
        assert_eq!(queue.unreported().waiting, [10]);
        assert_eq!(queue.clear(), [7, 8, 9, 10]);
        assert!(queue.clear().is_empty());
        assert_eq!(queue.next(), None);
        assert_eq!(queue.finish(), None);

        queue.add(11, text("a"));
        queue.begin();
        assert!(!queue.is_empty());
        queue.finish();
        assert!(queue.is_empty());
    }

    #[test]
    fn the_length_is_limited_in_bytes() {
        let accepts = |text: String| Text::new(text).is_some();
        assert!(!accepts(String::new()));
        assert!(accepts("a".to_owned()));
        assert!(accepts("a".repeat(4096)));
        assert!(!accepts("a".repeat(4097)));
        // Two bytes each.
        assert!(accepts("é".repeat(2048)));
        assert!(!accepts("é".repeat(2049)));
    }

    #[test]
    fn the_debug_form_hides_the_text() {
        let text = Text::new("secretword".to_owned()).unwrap();
        assert_eq!(format!("{text:?}"), "Text(10 bytes)");
    }
}
