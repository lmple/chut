//! The JSON lines between the WeeChat script and the helper.

use crate::chat::Text;
use crate::error::{Code, Failure};
use crate::frame::FrameText;
use crate::identity::Fingerprint;
use crate::pin::Role;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

/// The version of the protocol.
pub const VERSION: u64 = 1;

/// The longest line that is accepted, without its newline (API-1).
pub const MAX_LINE: usize = 65536;

/// What the script can ask for (API-3).
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Always the first command.
    Hello {
        /// The version that the script speaks.
        v: u64,
    },
    /// The IRC connection changed.
    IrcState {
        /// Whether messages can be sent.
        connected: bool,
        /// The peer's nick.
        target: String,
        /// How many bytes the server adds in front of a line, or null if the script does
        /// not know it yet. Serde would also accept it missing without this attribute.
        #[serde(deserialize_with = "Option::deserialize")]
        prefix_len: Option<u16>,
    },
    /// The peer sent a line.
    IrcLine {
        /// Its text.
        text: String,
    },
    /// Trust this fingerprint, and no other.
    Pin {
        /// The peer's fingerprint.
        fingerprint: Fingerprint,
    },
    // Serde would ignore unknown fields of commands declared without braces.
    /// Agree to a new session.
    Start {},
    /// Replace the session's keys.
    Rekey {},
    /// Send chat to the peer.
    SendChat {
        /// Chosen by the script, to recognise the answers.
        id: u64,
        /// The chat.
        text: String,
    },
    /// Ask for a `session` event.
    Status {},
    /// Stop the helper.
    Shutdown {},
}

/// What the helper reports (API-4), as far as it is used now.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The answer to `hello`.
    Hello {
        /// The version that the helper speaks.
        v: u64,
        /// The user's own fingerprint.
        fingerprint: Fingerprint,
        /// Only if a peer is pinned.
        #[serde(skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
    },
    /// The answer to `pin`, once it is saved.
    Pinned {
        /// The peer's fingerprint.
        fingerprint: Fingerprint,
        /// This side's role.
        role: Role,
    },
    /// The peer wants a new session, and the user has not agreed yet.
    Offer {
        /// The peer's fingerprint.
        fingerprint: Fingerprint,
        /// When the peer made the offer, in seconds since 1970.
        created: u64,
    },
    /// The state of the session.
    Session {
        /// Where the session stands.
        state: SessionState,
        /// The epoch, if there is a session.
        epoch: Option<u64>,
        /// Whether chat is queued instead of sent.
        chat_paused: bool,
    },
    /// An update of the keys is complete (API-12).
    Updated {
        /// The new epoch.
        epoch: u64,
    },
    /// Chat of the peer.
    Chat {
        /// Its place among all chat of the peer in this session, from 1.
        seq: u64,
        /// The chat.
        text: Text,
        /// Whether newer chat was shown before it.
        late: bool,
    },
    /// Chat of the peer is missing before the next `chat` event. It may still arrive.
    Gap {
        /// How many messages.
        count: u64,
    },
    /// What happened to chat.
    ChatStatus {
        /// The `id` of the `send_chat` command.
        id: u64,
        /// What happened.
        status: ChatStatus,
        /// Why, unless it was sent.
        reason: Option<&'static str>,
    },
    /// A line for the peer, and the only text that may be sent to IRC (API-6).
    SendLine {
        /// The line.
        text: FrameText,
    },
    /// Something failed.
    Error {
        /// Which kind of failure.
        code: Code,
        /// What happened, for the user.
        message: String,
        /// Whether the helper exits.
        fatal: bool,
    },
}

impl From<Failure> for Event {
    fn from(failure: Failure) -> Self {
        Self::warning(failure.code, failure.message)
    }
}

impl Event {
    /// What happened to chat.
    pub fn chat_status(id: u64, status: ChatStatus, reason: &'static str) -> Self {
        let reason = Some(reason);
        Self::ChatStatus { id, status, reason }
    }

    /// An error after which the helper goes on.
    pub fn warning(code: Code, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
            fatal: false,
        }
    }
}

/// Where the session stands (API-5).
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// There is no session.
    None,
    /// A: the user has started, and there is no offer to answer yet.
    WaitingForOffer,
    /// B: the user has started, and A has not answered the offer.
    Offered,
    /// A: the offer is answered, and B has not confirmed the new session.
    Welcoming,
    /// There is a session.
    Active,
    /// There is a session, whose keys are being replaced.
    Updating,
}

/// What happened to chat (API-7).
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatStatus {
    /// It waits. It is reported again when it is sent or refused.
    Queued,
    /// All its lines are sent. That does not mean that the peer has got them.
    Sent,
    /// It was not sent and will not be.
    Refused,
}

/// Neither the line nor serde's description of the problem is repeated, because
/// both can contain chat.
fn bad_command(reason: &str) -> Failure {
    Failure::new(Code::BadCommand, format!("the script sent {reason}"))
}

/// Reads one line as a command.
pub fn parse(line: &Line) -> Result<Command, Failure> {
    match line {
        Line::TooLong => Err(bad_command("a line that is too long")),
        Line::Complete(line) => serde_json::from_slice(line)
            .map_err(|_| bad_command("something that is not a known command")),
    }
}

/// Reads the first line, which must be `hello` in a version that we speak.
pub fn parse_hello(line: &Line) -> Result<(), Failure> {
    #[derive(Deserialize)]
    struct AnyHello {
        r#type: String,
        v: u64,
    }
    // Another version may have other fields, so only these two are looked at.
    if let Line::Complete(line) = line
        && let Ok(hello) = serde_json::from_slice::<AnyHello>(line)
        && hello.r#type == "hello"
        && hello.v != VERSION
    {
        let message = format!(
            "the script speaks version {}, and this helper version {VERSION}. \
             Install the script and the helper from the same release",
            hello.v
        );
        return Err(Failure::new(Code::VersionMismatch, message));
    }
    match parse(line)? {
        Command::Hello { .. } => Ok(()),
        _ => Err(bad_command("another command before hello")),
    }
}

/// One line of input.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// Its content without the newline.
    Complete(Vec<u8>),
    /// It has more than `MAX_LINE` bytes, which were thrown away.
    TooLong,
}

/// Splits input into lines without ever keeping more than `MAX_LINE` bytes.
pub struct Lines<R> {
    input: R,
    /// The rest of a line that was too long still has to be skipped.
    skipping: bool,
}

impl<R: BufRead> Lines<R> {
    /// Reads lines from `input`.
    pub fn new(input: R) -> Self {
        Self {
            input,
            skipping: false,
        }
    }

    /// The next line, or none at the end of the input. A last line without a newline
    /// may have been cut short, so it is dropped.
    pub fn next_line(&mut self) -> io::Result<Option<Line>> {
        let mut line = Vec::new();
        loop {
            let available = match self.input.fill_buf() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if available.is_empty() {
                return Ok(None);
            }
            let mut parts = available.splitn(2, |byte| *byte == b'\n');
            let part = parts.next().unwrap_or_default();
            let ends = parts.next().is_some();
            let used = part.len() + usize::from(ends);
            let too_long = !self.skipping && line.len() + part.len() > MAX_LINE;
            if !self.skipping && !too_long {
                line.extend_from_slice(part);
            }
            self.input.consume(used);
            if too_long {
                self.skipping = !ends;
                return Ok(Some(Line::TooLong));
            }
            if ends {
                if self.skipping {
                    self.skipping = false;
                } else {
                    return Ok(Some(Line::Complete(line)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};

    const PEER: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn command(text: &str) -> Option<Command> {
        parse(&Line::Complete(text.into())).ok()
    }

    #[test]
    fn every_command_is_understood() {
        let peer = format!(r#"{{"type":"pin","fingerprint":"{PEER}"}}"#);
        let text = || "a".to_owned();
        for (json, expected) in [
            (r#"{"type":"hello","v":1}"#, Command::Hello { v: 1 }),
            (
                r#"{"type":"irc_state","connected":true,"target":"a","prefix_len":60}"#,
                Command::IrcState {
                    connected: true,
                    target: text(),
                    prefix_len: Some(60),
                },
            ),
            (
                r#"{"type":"irc_state","connected":false,"target":"a","prefix_len":null}"#,
                Command::IrcState {
                    connected: false,
                    target: text(),
                    prefix_len: None,
                },
            ),
            (
                r#"{"type":"irc_line","text":"a"}"#,
                Command::IrcLine { text: text() },
            ),
            (
                &peer,
                Command::Pin {
                    fingerprint: PEER.parse().unwrap(),
                },
            ),
            (r#"{"type":"start"}"#, Command::Start {}),
            (r#"{"type":"rekey"}"#, Command::Rekey {}),
            (
                r#" { "text" : "a", "id":2, "type":"send_chat" } "#,
                Command::SendChat {
                    id: 2,
                    text: text(),
                },
            ),
            (r#"{"type":"status"}"#, Command::Status {}),
            (r#"{"type":"shutdown"}"#, Command::Shutdown {}),
        ] {
            assert_eq!(command(json), Some(expected), "{json}");
        }
    }

    #[test]
    fn update_events_have_the_form_that_the_script_expects() {
        let json = |event: &Event| serde_json::to_string(event).unwrap();
        assert_eq!(
            json(&Event::Updated { epoch: 2 }),
            r#"{"type":"updated","epoch":2}"#
        );
        let updating = Event::Session {
            state: SessionState::Updating,
            epoch: Some(1),
            chat_paused: true,
        };
        assert_eq!(
            json(&updating),
            r#"{"type":"session","state":"updating","epoch":1,"chat_paused":true}"#
        );
    }

    #[test]
    fn chat_events_have_the_form_that_the_script_expects() {
        let json = |event: &Event| serde_json::to_string(event).unwrap();
        let chat = Event::Chat {
            seq: 7,
            text: Text::new("a \"word\"\n".to_owned()).unwrap(),
            late: true,
        };
        assert_eq!(
            json(&chat),
            r#"{"type":"chat","seq":7,"text":"a \"word\"\n","late":true}"#
        );
        assert_eq!(
            json(&Event::Gap { count: 2 }),
            r#"{"type":"gap","count":2}"#
        );
        let sent = Event::ChatStatus {
            id: 1,
            status: ChatStatus::Sent,
            reason: None,
        };
        assert_eq!(
            json(&sent),
            r#"{"type":"chat_status","id":1,"status":"sent","reason":null}"#
        );
        let queued = Event::chat_status(1, ChatStatus::Queued, "why");
        assert_eq!(
            json(&queued),
            r#"{"type":"chat_status","id":1,"status":"queued","reason":"why"}"#
        );
        // The debug form can end up in a panic message.
        assert!(!format!("{chat:?}").contains("word"), "{chat:?}");
    }

    /// For every command: each field left out, given another type, or repeated, and
    /// one field too many.
    #[test]
    fn any_other_field_is_refused() {
        let fields = |json: &[(&str, &str)]| {
            let fields: Vec<String> = json.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
            format!("{{{}}}", fields.join(","))
        };
        let peer = format!("\"{PEER}\"");
        let commands: [&[(&str, &str)]; 9] = [
            &[("type", "\"hello\""), ("v", "1")],
            &[
                ("type", "\"irc_state\""),
                ("connected", "true"),
                ("target", "\"a\""),
                ("prefix_len", "1"),
            ],
            &[("type", "\"irc_line\""), ("text", "\"a\"")],
            &[("type", "\"pin\""), ("fingerprint", &peer)],
            &[("type", "\"start\"")],
            &[("type", "\"rekey\"")],
            &[("type", "\"send_chat\""), ("id", "1"), ("text", "\"a\"")],
            &[("type", "\"status\"")],
            &[("type", "\"shutdown\"")],
        ];
        for good in commands {
            assert!(command(&fields(good)).is_some(), "{good:?}");
            let mut wrong = vec![[good, &[("other", "1")]].concat()];
            for i in 0..good.len() {
                let mut missing = good.to_vec();
                missing.remove(i);
                wrong.push(missing);
                wrong.push([good, &[good[i]]].concat());
                for other in ["null", "[]", "{}", "-1", "1.5", "\"x\""] {
                    let is_text = ["text", "target"].contains(&good[i].0);
                    let may_be_null = good[i].0 == "prefix_len";
                    if is_text && other.starts_with('"') || may_be_null && other == "null" {
                        continue;
                    }
                    let mut mistyped = good.to_vec();
                    mistyped[i].1 = other;
                    wrong.push(mistyped);
                }
            }
            for wrong in wrong {
                assert_eq!(command(&fields(&wrong)), None, "{wrong:?}");
            }
        }
        for wrong in ["", "null", "[]", "{}", "1", "{\"type\":\"start\"} x", "{"] {
            assert_eq!(command(wrong), None, "{wrong}");
        }
    }

    fn lines(input: impl Read, buffer: usize) -> Vec<Line> {
        let mut lines = Lines::new(BufReader::with_capacity(buffer, input));
        std::iter::from_fn(|| lines.next_line().unwrap()).collect()
    }

    #[test]
    fn lines_are_split_and_a_last_one_cut_short_is_dropped() {
        let complete = |text: &str| Line::Complete(text.into());
        for buffer in [1, 2, 3, 100] {
            assert_eq!(
                lines("one\n\ntwo\r\ncut".as_bytes(), buffer),
                [complete("one"), complete(""), complete("two\r")]
            );
        }
    }

    #[test]
    fn the_limit_is_exact_and_the_next_line_is_read() {
        for buffer in [7, 8192, 200_000] {
            let longest = "x".repeat(MAX_LINE);
            let input = format!("{longest}\n{longest}y\nnext\n{longest}{longest}\nlast\n");
            assert_eq!(
                lines(input.as_bytes(), buffer),
                [
                    Line::Complete(longest.into()),
                    Line::TooLong,
                    Line::Complete("next".into()),
                    Line::TooLong,
                    Line::Complete("last".into()),
                ]
            );
        }
    }

    #[test]
    fn a_line_without_end_is_refused_at_the_limit() {
        // This input never ends, so waiting for the newline would never return.
        let mut lines = Lines::new(BufReader::with_capacity(512, io::repeat(b'x')));
        assert_eq!(lines.next_line().unwrap(), Some(Line::TooLong));
    }
}
