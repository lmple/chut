//! Rebuilds messages from their lines (WIRE-3, WIRE-5, WIRE-6).

use crate::frame::{Frame, MessageId};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How many incomplete messages are kept.
const MAX_PARTIAL: usize = 4;

/// How long an incomplete message is kept after its last new line. Longer than the
/// longest time between two attempts to send it.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);

/// All lines of a message are there, but it is not the one that its id names: at least
/// one of them was changed on the way or forged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// The incomplete messages. Nothing in them is authenticated.
#[derive(Debug, Default)]
pub struct Reassembly {
    /// The one that has gone longest without a new line comes first.
    partial: Vec<Partial>,
}

#[derive(Debug)]
struct Partial {
    id: MessageId,
    count: u8,
    payloads: BTreeMap<u8, Vec<u8>>,
    changed: Instant,
}

impl Partial {
    fn new(frame: Frame, now: Instant) -> Self {
        Self {
            id: frame.id,
            count: frame.count,
            payloads: BTreeMap::from([(frame.index, frame.payload)]),
            changed: now,
        }
    }

    /// Whether this line belongs to another message or another way to split it.
    fn contradicts(&self, frame: &Frame) -> bool {
        self.count != frame.count
            || self
                .payloads
                .get(&frame.index)
                .is_some_and(|payload| *payload != frame.payload)
    }
}

impl Reassembly {
    /// Adds a line. Returns the message if this was its last missing line, each time
    /// that it is received completely.
    pub fn add(&mut self, frame: Frame, now: Instant) -> Option<Result<Vec<u8>, Damaged>> {
        self.partial
            .retain(|partial| now.duration_since(partial.changed) < MAX_AGE);
        let same_id = |partial: &Partial| partial.id == frame.id;
        let partial = match self.partial.iter().position(same_id) {
            None => Partial::new(frame, now),
            Some(position) => {
                let known = self.partial.get(position)?;
                let contradicts = known.contradicts(&frame);
                if !contradicts && known.payloads.contains_key(&frame.index) {
                    return None;
                }
                let mut partial = self.partial.remove(position);
                if contradicts {
                    // Either could be the forged one. Keeping the new one means that
                    // sending the message twice always completes it.
                    Partial::new(frame, now)
                } else {
                    partial.payloads.insert(frame.index, frame.payload);
                    partial.changed = now;
                    partial
                }
            }
        };
        if partial.payloads.len() < usize::from(partial.count) {
            if self.partial.len() == MAX_PARTIAL {
                self.partial.remove(0);
            }
            self.partial.push(partial);
            return None;
        }
        let message: Vec<u8> = partial.payloads.into_values().flatten().collect();
        Some(if MessageId::of(&message) == partial.id {
            Ok(message)
        } else {
            Err(Damaged)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Room, parse, split};
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::Index;

    /// The lines of a message, with `size` bytes in each but the last.
    fn lines(message: &[u8], size: u16) -> Vec<Frame> {
        // 48 bytes fit if the prefix has 403.
        let room = Room::new(Some(403 - (size - 48) / 3 * 4), "peer").unwrap();
        split(message, room)
            .unwrap()
            .iter()
            .map(|text| parse(text.as_str()).unwrap().unwrap())
            .collect()
    }

    /// A message of `count` lines, different for each `seed`.
    fn message(seed: u8, count: usize) -> Vec<u8> {
        vec![seed; count * 48]
    }

    fn add_all(
        reassembly: &mut Reassembly,
        frames: impl IntoIterator<Item = Frame>,
        now: Instant,
    ) -> Vec<Result<Vec<u8>, Damaged>> {
        frames
            .into_iter()
            .filter_map(|frame| reassembly.add(frame, now))
            .collect()
    }

    #[test]
    fn a_message_is_complete_with_its_last_missing_line() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let frames = lines(&message(1, 7), 48);
        for (position, frame) in frames.iter().enumerate() {
            if position != 2 {
                assert_eq!(reassembly.add(frame.clone(), now), None);
            }
        }
        for frame in &frames[..2] {
            assert_eq!(reassembly.add(frame.clone(), now), None);
        }
        let complete = reassembly.add(frames[2].clone(), now);
        assert_eq!(complete, Some(Ok(message(1, 7))));
        assert!(reassembly.partial.is_empty());
    }

    #[test]
    fn lines_in_reverse_order_are_put_in_order() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let text: Vec<u8> = (0..=255).cycle().take(20 * 48 + 5).collect();
        let frames = lines(&text, 48);
        let complete = add_all(&mut reassembly, frames.into_iter().rev(), now);
        assert_eq!(complete, [Ok(text)]);
    }

    #[test]
    fn a_repeated_message_is_returned_again() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        for _ in 0..3 {
            let complete = add_all(&mut reassembly, lines(&message(1, 3), 48), now);
            assert_eq!(complete, [Ok(message(1, 3))]);
        }
    }

    #[test]
    fn a_forged_line_damages_the_message_only_once() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let frames = lines(&message(1, 3), 48);
        let mut forged = frames.clone();
        forged[1].payload[0] ^= 1;
        assert_eq!(add_all(&mut reassembly, forged, now), [Err(Damaged)]);
        assert!(reassembly.partial.is_empty());
        let complete = add_all(&mut reassembly, frames, now);
        assert_eq!(complete, [Ok(message(1, 3))]);
    }

    #[test]
    fn a_single_forged_line_is_damaged() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let mut frames = lines(b"abc", 48);
        frames[0].payload[0] ^= 1;
        assert_eq!(add_all(&mut reassembly, frames, now), [Err(Damaged)]);
    }

    #[test]
    fn a_contradicting_line_starts_the_message_again() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let frames = lines(&message(1, 4), 48);
        let mut forged = frames[2].clone();
        forged.payload[0] ^= 1;
        assert_eq!(reassembly.add(forged, now), None);
        // The third line drops the forged one and the two before it.
        assert_eq!(add_all(&mut reassembly, frames.clone(), now), []);
        assert_eq!(reassembly.add(frames[0].clone(), now), None);
        let complete = reassembly.add(frames[1].clone(), now);
        assert_eq!(complete, Some(Ok(message(1, 4))));
    }

    #[test]
    fn a_line_with_another_count_starts_the_message_again() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let frames = lines(&message(1, 4), 48);
        let mut forged = frames[0].clone();
        forged.count = 3;
        assert_eq!(reassembly.add(forged, now), None);
        let complete = add_all(&mut reassembly, frames, now);
        assert_eq!(complete, [Ok(message(1, 4))]);
    }

    #[test]
    fn lines_of_another_length_replace_the_old_ones() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let old = lines(&message(1, 8), 48);
        assert_eq!(add_all(&mut reassembly, old[..5].to_vec(), now), []);
        let new = lines(&message(1, 8), 96);
        assert_eq!(new.len(), 4);
        let complete = add_all(&mut reassembly, new, now);
        assert_eq!(complete, [Ok(message(1, 8))]);
    }

    #[test]
    fn a_message_expires_30_minutes_after_its_last_new_line() {
        let start = Instant::now();
        let minutes = |minutes: u64| start + Duration::from_secs(60 * minutes);
        let just_before = |time: Instant| time - Duration::from_nanos(1);
        let frames = lines(&message(1, 3), 48);
        let received = |last: Instant| {
            let mut reassembly = Reassembly::default();
            reassembly.add(frames[0].clone(), start);
            reassembly.add(frames[1].clone(), minutes(20));
            // A copy is not a new line.
            reassembly.add(frames[0].clone(), minutes(40));
            reassembly.add(frames[2].clone(), last)
        };
        assert_eq!(received(just_before(minutes(50))), Some(Ok(message(1, 3))));
        assert_eq!(received(minutes(50)), None);
    }

    #[test]
    fn a_fifth_message_replaces_the_one_longest_without_a_new_line() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        let frames: Vec<_> = (0..5).map(|seed| lines(&message(seed, 3), 48)).collect();
        for frames in &frames[..4] {
            reassembly.add(frames[0].clone(), now);
        }
        // The first gets a new line, and the second only a copy.
        reassembly.add(frames[0][1].clone(), now);
        reassembly.add(frames[1][0].clone(), now);
        reassembly.add(frames[4][0].clone(), now);

        let mut finish = |seed: usize| {
            let complete = add_all(&mut reassembly, frames[seed][1..].to_vec(), now);
            complete == [Ok(message(u8::try_from(seed).unwrap(), 3))]
        };
        assert!([0, 2, 3, 4].into_iter().all(&mut finish));
        assert!(!finish(1));
    }

    #[test]
    fn a_complete_message_replaces_none() {
        let (mut reassembly, now) = (Reassembly::default(), Instant::now());
        for seed in 0..4 {
            reassembly.add(lines(&message(seed, 2), 48).remove(0), now);
        }
        let complete = add_all(&mut reassembly, lines(b"abc", 48), now);
        assert_eq!(complete, [Ok(b"abc".to_vec())]);
        for seed in 0..4 {
            let complete = reassembly.add(lines(&message(seed, 2), 48).remove(1), now);
            assert_eq!(complete, Some(Ok(message(seed, 2))));
        }
    }

    /// A line that claims to belong to the message, and may even be genuine.
    fn forge(frames: &[Frame], (at, count, payload): (Index, Option<u8>, Option<u8>)) -> Frame {
        let mut frame = at.get(frames).clone();
        if let Some(count) = count {
            frame.count = count;
            frame.index = frame.index.min(count);
        }
        if let Some(byte) = payload {
            frame.payload = vec![byte; 48];
        }
        frame
    }

    proptest! {
        #[test]
        fn any_order_copies_and_losses_give_the_exact_message_or_none(
            sizes in vec(1_usize..700, 1..=4),
            picks in vec((any::<Index>(), any::<Index>()), 0..200),
        ) {
            let messages: Vec<Vec<u8>> = sizes
                .iter()
                .zip(0..)
                .map(|(size, seed)| (seed..=255).cycle().take(*size).collect())
                .collect();
            let frames: Vec<_> = messages.iter().map(|message| lines(message, 48)).collect();
            let (mut reassembly, now) = (Reassembly::default(), Instant::now());
            let mut missing: Vec<Vec<Frame>> = frames.clone();
            for (which, line) in picks {
                let which = which.index(messages.len());
                let frame = line.get(&frames[which]);
                missing[which].retain(|other| other != frame);
                let expected = missing[which].is_empty().then(|| Ok(messages[which].clone()));
                prop_assert_eq!(reassembly.add(frame.clone(), now), expected.clone());
                if expected.is_some() {
                    missing[which].clone_from(&frames[which]);
                }
            }
        }

        #[test]
        fn two_undisturbed_passes_complete_any_message(
            message in vec(any::<u8>(), 1..3000),
            forged in vec(
                (any::<Index>(), any::<Option<u8>>(), any::<Option<u8>>()),
                0..100,
            ),
            order in any::<u64>(),
        ) {
            let frames = lines(&message, 48);
            let (mut reassembly, now) = (Reassembly::default(), Instant::now());
            for forgery in forged {
                let forgery = (forgery.0, forgery.1.map(|count| count % 64 + 1), forgery.2);
                let result = reassembly.add(forge(&frames, forgery), now);
                prop_assert!(!matches!(result, Some(Ok(other)) if other != message));
            }
            // Each pass is in a different order.
            let pass = |factor: u64| {
                let mut frames = frames.clone();
                frames.sort_by_key(|frame| {
                    (u64::from(frame.index) * 2 + 1).wrapping_mul(factor | 1).reverse_bits()
                });
                frames
            };
            let passes = [pass(order), pass(order.rotate_left(32))].concat();
            prop_assert!(add_all(&mut reassembly, passes, now).contains(&Ok(message)));
        }

        #[test]
        fn a_flood_never_keeps_more_than_4_messages(
            seeds in vec((any::<u32>(), 1_u8..=64, 1_u8..=64), 1000..2000),
        ) {
            let (mut reassembly, now) = (Reassembly::default(), Instant::now());
            for (seed, index, count) in seeds {
                let id = MessageId::of(&seed.to_be_bytes());
                let (index, count) = (index.min(count), index.max(count));
                reassembly.add(Frame { id, index, count, payload: vec![0; 400] }, now);
                prop_assert!(reassembly.partial.len() <= MAX_PARTIAL);
            }
            prop_assert_eq!(reassembly.partial.len(), MAX_PARTIAL);
        }
    }
}
