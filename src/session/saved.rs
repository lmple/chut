//! The row of the table `session`.

use crate::mls::SessionId;
use crate::pin::Role;
use rusqlite::types::Type;
use rusqlite::{Connection, Error, Row, named_params};

/// An offer or a Welcome that is sent until the peer answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Control {
    /// Exactly as sent.
    pub message: Vec<u8>,
    /// When it was made, in seconds since 1970.
    pub date: u64,
}

/// What is saved beside the keys. The columns are explained in `store.rs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Saved {
    pub peer: Option<[u8; 32]>,
    pub starting: bool,
    pub current: Option<SessionId>,
    pub next: Option<SessionId>,
    pub newest_offer: Option<u64>,
    pub answered_offer: Option<Vec<u8>>,
    pub psk_used: Option<[u8; 32]>,
    pub control: Option<Control>,
    pub accepted: Option<[u8; 32]>,
    pub ack: Option<Vec<u8>>,
    pub chat_sent: u64,
    pub chat_received: u64,
    pub rekeying: Option<Vec<u8>>,
    pub rekeyed: Option<u64>,
}

/// SQLite has only signed numbers.
fn date(row: &Row<'_>, column: &str) -> Result<Option<u64>, Error> {
    let value: Option<i64> = row.get(column)?;
    value
        .map(u64::try_from)
        .transpose()
        .map_err(|error| Error::FromSqlConversionFailure(0, Type::Integer, error.into()))
}

fn signed(date: Option<u64>) -> Result<Option<i64>, Error> {
    date.map(i64::try_from)
        .transpose()
        .map_err(|error| Error::ToSqlConversionFailure(error.into()))
}

/// Reads a number that was saved bit for bit as a signed one. The peer chooses the number
/// of its chat, so every value has to fit.
fn number(row: &Row<'_>, column: &str) -> Result<u64, Error> {
    row.get(column).map(i64::cast_unsigned)
}

impl Saved {
    pub fn load(connection: &Connection) -> Result<Self, Error> {
        connection.query_row("SELECT * FROM session", [], |row| {
            let message: Option<Vec<u8>> = row.get("control")?;
            Ok(Self {
                peer: row.get("peer")?,
                starting: row.get("starting")?,
                current: row.get("current")?,
                next: row.get("next")?,
                newest_offer: date(row, "newest_offer")?,
                answered_offer: row.get("answered_offer")?,
                psk_used: row.get("psk_used")?,
                control: message
                    .zip(date(row, "control_date")?)
                    .map(|(message, date)| Control { message, date }),
                accepted: row.get("accepted")?,
                ack: row.get("ack")?,
                chat_sent: number(row, "chat_sent")?,
                chat_received: number(row, "chat_received")?,
                rekeying: row.get("rekeying")?,
                rekeyed: date(row, "rekeyed")?,
            })
        })
    }

    pub fn save(&self, connection: &Connection) -> Result<(), Error> {
        let control = self.control.as_ref();
        connection
            .execute(
                "UPDATE session SET peer = :peer, starting = :starting, current = :current,
                    next = :next, newest_offer = :newest_offer,
                    answered_offer = :answered_offer, psk_used = :psk_used, control = :control,
                    control_date = :control_date, accepted = :accepted, ack = :ack,
                    chat_sent = :chat_sent, chat_received = :chat_received,
                    rekeying = :rekeying, rekeyed = :rekeyed",
                named_params! {
                    ":peer": self.peer,
                    ":starting": self.starting,
                    ":current": self.current,
                    ":next": self.next,
                    ":newest_offer": signed(self.newest_offer)?,
                    ":answered_offer": self.answered_offer,
                    ":psk_used": self.psk_used,
                    ":control": control.map(|control| &control.message),
                    ":control_date": signed(control.map(|control| control.date))?,
                    ":accepted": self.accepted,
                    ":ack": self.ack,
                    ":chat_sent": self.chat_sent.cast_signed(),
                    ":chat_received": self.chat_received.cast_signed(),
                    ":rekeying": self.rekeying,
                    ":rekeyed": signed(self.rekeyed)?,
                },
            )
            .map(|_| ())
    }

    /// Installs a session, in which all chat is counted from 1 again and no update waits.
    /// Returns the old one, whose keys have to be deleted.
    pub fn install(&mut self, session: SessionId) -> Option<SessionId> {
        (self.chat_sent, self.chat_received) = (0, 0);
        self.rekeying = None;
        self.current.replace(session)
    }

    /// Whether chat has to wait for a start command or an update.
    pub fn holds_chat_back(&self) -> bool {
        self.starting || self.rekeying.is_some()
    }

    /// A: whether this is the newest offer that was answered.
    pub fn answers(&self, offer: &[u8]) -> bool {
        self.answered_offer.as_deref() == Some(offer)
    }

    /// Whether this can be the row of a side with this role.
    pub fn fits(&self, role: Role) -> bool {
        let sessions_differ = self.next.is_none() || self.next != self.current;
        sessions_differ
            && self.current.is_some() == self.accepted.is_some()
            && match role {
                Role::A => {
                    self.ack.is_none()
                        && self.rekeyed.is_none()
                        && self.next.is_some() == self.control.is_some()
                        && (self.next.is_some() || self.psk_used.is_none())
                        && (self.next.is_none() || self.starting && self.answered_offer.is_some())
                        && (self.answered_offer.is_none() || self.newest_offer.is_some())
                }
                Role::B => {
                    self.next.is_none()
                        && self.answered_offer.is_none()
                        && self.psk_used.is_none()
                        && self.starting == self.control.is_some()
                        && (self.control.is_none()
                            || self.newest_offer == self.control.as_ref().map(|offer| offer.date))
                        && self.ack.is_some() == self.current.is_some()
                        && self.rekeyed.is_some() == self.current.is_some()
                }
            }
    }
}
