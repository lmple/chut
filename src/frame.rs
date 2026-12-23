//! One IRC line of a message (WIRE-1 to WIRE-4, WIRE-7).

use base64ct::{Base64UrlUnpadded, Encoding};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// The most lines a message can have.
pub const MAX_COUNT: usize = 64;

/// The longest IRC line, with everything the server adds and the line end.
const MAX_LINE: usize = 512;

/// Assumed if the script does not know its own prefix: a nick of 30 characters, a user
/// name of 11 and a host name of 63, with `:`, `!`, `@` and a space.
const LONGEST_PREFIX: u16 = 108;

/// Everything in a frame except the payload, if index and count have two digits.
const HEADER: usize = "chut1:0123456789abcdef:64:64:".len();

/// With less room a message would need too many lines.
const MIN_PAYLOAD: usize = 64;

/// Recognises the lines of one message: the start of its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageId([u8; 12]);

/// A received line. It is not authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Which message it belongs to.
    pub id: MessageId,
    /// Its place in the message, from 1.
    pub index: u8,
    /// How many lines the message has.
    pub count: u8,
    /// Its part of the message.
    pub payload: Vec<u8>,
}

/// Why a line that looks like a frame is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    /// It is of another version of chut.
    Version,
    /// It does not have the exact form of a frame.
    Malformed,
}

/// The text of a line to send. Only this module can create one, so that nothing else
/// can be sent to IRC (API-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrameText(String);

impl FrameText {
    /// The text of the line.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How many payload characters fit in a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room(usize);

impl MessageId {
    /// The id of a complete message.
    pub fn of(message: &[u8]) -> Self {
        let hash: [u8; 32] = Sha256::digest(message).into();
        let mut id = [0; 12];
        id.iter_mut().zip(hash).for_each(|(to, from)| *to = from);
        Self(id)
    }
}

impl Room {
    /// The room in a line to `target`. The prefix is what the server adds in front,
    /// from the colon to the space. None if there is too little room to send.
    pub fn new(prefix_len: Option<u16>, target: &str) -> Option<Self> {
        let used = usize::from(prefix_len.unwrap_or(LONGEST_PREFIX))
            + "PRIVMSG ".len()
            + target.len()
            + " :".len()
            + HEADER
            + "\r\n".len();
        let room = MAX_LINE.checked_sub(used)?;
        (room >= MIN_PAYLOAD).then_some(Self(room))
    }
}

/// Reads a line. None if it is not marked as a frame, and so not for chut.
pub fn parse(text: &str) -> Option<Result<Frame, Rejected>> {
    let rest = text.strip_prefix("chut")?;
    if !rest.starts_with(|first: char| first.is_ascii_digit()) {
        return None;
    }
    // First, so that the rest never handles more than one line.
    if text.len() > MAX_LINE {
        return Some(Err(Rejected::Malformed));
    }
    Some(match rest.split_once(':') {
        Some(("1", fields)) => parse_fields(fields).ok_or(Rejected::Malformed),
        Some((version, _)) if is_digits(version) => Err(Rejected::Version),
        _ => Err(Rejected::Malformed),
    })
}

fn parse_fields(fields: &str) -> Option<Frame> {
    let mut fields = fields.split(':');
    let id = decode(fields.next()?)?.try_into().ok()?;
    let index = number(fields.next()?)?;
    let count = number(fields.next()?)?;
    let payload = decode(fields.next()?)?;
    let complete = fields.next().is_none();
    let in_range = index <= count && usize::from(count) <= MAX_COUNT;
    (complete && in_range && !payload.is_empty()).then_some(Frame {
        id: MessageId(id),
        index,
        count,
        payload,
    })
}

fn is_digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

/// A number from 1 without leading zeros. Rust would also accept a plus sign.
fn number(text: &str) -> Option<u8> {
    (is_digits(text) && !text.starts_with('0'))
        .then(|| text.parse().ok())
        .flatten()
}

/// Refuses padding, and bits left over at the end.
fn decode(text: &str) -> Option<Vec<u8>> {
    Base64UrlUnpadded::decode_vec(text).ok()
}

/// Splits a message into lines. None if it is empty or needs more than `MAX_COUNT`.
pub fn split(message: &[u8], room: Room) -> Option<Vec<FrameText>> {
    let id = MessageId::of(message);
    let payloads = message.chunks(room.0 * 3 / 4);
    let count = payloads.len();
    (1..=MAX_COUNT).contains(&count).then(|| {
        payloads
            .zip(1..)
            .map(|(payload, index)| frame_text(&id, index, count, payload))
            .collect()
    })
}

fn frame_text(id: &MessageId, index: usize, count: usize, payload: &[u8]) -> FrameText {
    let id = Base64UrlUnpadded::encode_string(&id.0);
    let payload = Base64UrlUnpadded::encode_string(payload);
    FrameText(format!("chut1:{id}:{index}:{count}:{payload}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::collection::vec;
    use proptest::prelude::*;

    // The SHA-256 of "abc" is a published test vector.
    const ABC: &str = "chut1:ungWv48Bz-pBQUDe:1:1:YWJj";

    fn room() -> Room {
        Room::new(None, "peer").unwrap()
    }

    #[test]
    fn a_short_message_is_one_known_frame() {
        let frames = split(b"abc", room()).unwrap();
        assert_eq!(frames, [FrameText(ABC.to_owned())]);
        let frame = parse(ABC).unwrap().unwrap();
        assert_eq!((frame.index, frame.count), (1, 1));
        assert_eq!(frame.payload, b"abc");
        assert_eq!(frame.id, MessageId::of(b"abc"));
    }

    #[test]
    fn text_without_the_marker_is_not_a_frame() {
        for text in [
            "", "c", "chut", "chut:", "chut:1", "chute 1", "chut 1:", "Chut1:", " chut1:", "hi",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn another_version_is_recognised() {
        let long = format!("chut{}:", "9".repeat(100));
        for text in [
            "chut2:",
            "chut0:x",
            "chut01:",
            "chut11:",
            "chut2:a:b",
            &long,
        ] {
            assert_eq!(parse(text), Some(Err(Rejected::Version)), "{text}");
        }
    }

    #[test]
    fn anything_else_is_malformed() {
        for text in [
            "chut1",
            "chut1:",
            "chut2",
            "chut3 people came",
            "chut1x:",
            // id
            "chut1::1:1:YWJj",
            "chut1:ungWv48Bz-pBQUD:1:1:YWJj",
            "chut1:ungWv48Bz-pBQUDee:1:1:YWJj",
            "chut1:ungWv48Bz+pBQUDe:1:1:YWJj",
            // index and count
            "chut1:ungWv48Bz-pBQUDe:0:1:YWJj",
            "chut1:ungWv48Bz-pBQUDe:2:1:YWJj",
            "chut1:ungWv48Bz-pBQUDe:1:65:YWJj",
            "chut1:ungWv48Bz-pBQUDe:1:300:YWJj",
            "chut1:ungWv48Bz-pBQUDe:01:1:YWJj",
            "chut1:ungWv48Bz-pBQUDe:1:01:YWJj",
            "chut1:ungWv48Bz-pBQUDe:+1:1:YWJj",
            "chut1:ungWv48Bz-pBQUDe::1:YWJj",
            "chut1:ungWv48Bz-pBQUDe:1:1",
            "chut1:ungWv48Bz-pBQUDe:1:1:YWJj:",
            // payload
            "chut1:ungWv48Bz-pBQUDe:1:1:",
            "chut1:ungWv48Bz-pBQUDe:1:1:Y",
            "chut1:ungWv48Bz-pBQUDe:1:1:YQ==",
            "chut1:ungWv48Bz-pBQUDe:1:1:YWJj ",
            "chut1:ungWv48Bz-pBQUDe:1:1:YWJ\u{e9}",
        ] {
            assert_eq!(parse(text), Some(Err(Rejected::Malformed)), "{text}");
        }
    }

    #[test]
    fn only_one_spelling_of_the_same_bytes_is_accepted() {
        // Both end in the byte "a", but the second has a bit left over.
        assert!(parse("chut1:ungWv48Bz-pBQUDe:1:1:YQ").unwrap().is_ok());
        assert_eq!(
            parse("chut1:ungWv48Bz-pBQUDe:1:1:YR"),
            Some(Err(Rejected::Malformed))
        );
    }

    #[test]
    fn a_frame_has_at_most_512_bytes() {
        // With this start, 512 and 513 bytes both leave a valid base64 text.
        let start = "chut1:ungWv48Bz-pBQUDe:10:10:";
        let frame = |length: usize| format!("{start}{}", "A".repeat(length - start.len()));
        assert!(parse(&frame(512)).unwrap().is_ok());
        for length in [513, 514, 515, 516, 60_000] {
            assert_eq!(parse(&frame(length)), Some(Err(Rejected::Malformed)));
        }
    }

    #[test]
    fn the_longest_prefix_is_assumed_if_it_is_unknown() {
        assert_eq!(Room::new(None, "peer"), Room::new(Some(108), "peer"));
        assert_ne!(Room::new(None, "peer"), Room::new(Some(107), "peer"));
    }

    #[test]
    fn less_than_64_payload_characters_are_refused() {
        // 512 = prefix + "PRIVMSG " + target + " :" + 29 + 64 + CRLF
        assert_eq!(Room::new(Some(403), "peer"), Some(Room(64)));
        assert_eq!(Room::new(Some(404), "peer"), None);
        assert_eq!(Room::new(Some(u16::MAX), "peer"), None);
        assert_eq!(Room::new(Some(0), &"x".repeat(1000)), None);
    }

    #[test]
    fn a_message_has_at_most_64_frames() {
        let room = Room::new(Some(403), "peer").unwrap();
        let most = vec![7; 64 * 48];
        assert_eq!(split(&most, room).unwrap().len(), 64);
        assert_eq!(split(&[most, vec![7]].concat(), room), None);
    }

    #[test]
    fn an_empty_message_cannot_be_sent() {
        assert_eq!(split(b"", room()), None);
    }

    /// The line as the receiver gets it from the server.
    fn delivered(prefix_len: usize, target: &str, frame: &FrameText) -> usize {
        let prefix = format!(":{} ", "p".repeat(prefix_len - 2));
        format!("{prefix}PRIVMSG {target} :{}\r\n", frame.0).len()
    }

    proptest! {
        #[test]
        fn a_message_is_split_into_full_lines_and_back(
            message in vec(any::<u8>(), 1..20_000),
            prefix_len in 2_u16..500,
            target in "[a-z\u{e9}]{1,60}",
        ) {
            let Some(room) = Room::new(Some(prefix_len), &target) else {
                prop_assert!(usize::from(prefix_len) + target.len() > 407);
                return Ok(());
            };
            let Some(frames) = split(&message, room) else {
                prop_assert!(message.len() > 64 * (room.0 * 3 / 4));
                return Ok(());
            };
            let (last, full) = frames.split_last().unwrap();
            prop_assert!(delivered(prefix_len.into(), &target, last) <= 512);
            for frame in full {
                let length = delivered(prefix_len.into(), &target, frame);
                // Up to 2 characters for shorter numbers, and 1 that holds no whole byte.
                prop_assert!((509..=512).contains(&length), "{length}");
            }
            let mut rebuilt = Vec::new();
            for (position, text) in frames.iter().enumerate() {
                let frame = parse(&text.0).unwrap().unwrap();
                prop_assert_eq!(usize::from(frame.index), position + 1);
                prop_assert_eq!(usize::from(frame.count), frames.len());
                prop_assert_eq!(&frame.id, &MessageId::of(&message));
                rebuilt.extend(frame.payload);
            }
            prop_assert_eq!(rebuilt, message);
        }

        #[test]
        fn whatever_is_accepted_has_only_this_spelling(
            text in prop_oneof![
                any::<String>(),
                "chut[0-9]{1,3}:?.{0,80}",
                "chut1:[A-Za-z0-9_-]{16}:[0-9]{1,2}:[0-9]{1,2}:[A-Za-z0-9_-]{1,9}",
                "chut1:[A-Za-z0-9_+-]{15,17}:[+0-9]{0,3}:[0-9]{0,3}:[A-Za-z0-9_=:-]{0,9}",
            ],
        ) {
            if let Some(Ok(frame)) = parse(&text) {
                prop_assert_eq!(
                    frame_text(&frame.id, frame.index.into(), frame.count.into(), &frame.payload).0,
                    text
                );
                prop_assert!(1 <= frame.index && frame.index <= frame.count && frame.count <= 64);
            }
        }

        #[test]
        fn a_slightly_changed_frame_is_never_taken_for_the_original(
            payload in vec(any::<u8>(), 1..60),
            position in any::<prop::sample::Index>(),
            new in prop_oneof![any::<char>(), "[A-Za-z0-9_:-]".prop_map(|c| c.chars().next().unwrap())],
            change in 0..3,
        ) {
            let original = split(&payload, room()).unwrap().remove(0).0;
            let mut characters: Vec<char> = original.chars().collect();
            let position = position.index(characters.len());
            match change {
                0 => characters[position] = new,
                1 => drop(characters.remove(position)),
                _ => characters.insert(position, new),
            }
            let changed: String = characters.into_iter().collect();
            if changed != original {
                prop_assert_ne!(parse(&changed), parse(&original));
            }
        }
    }
}
