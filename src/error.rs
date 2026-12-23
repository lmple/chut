//! What the user is told when something fails.

use serde::Serialize;
use std::fmt;

/// The error codes of the specification (ERR-2) that are used so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The script speaks another version of the protocol.
    VersionMismatch,
    /// There is no identity in the state directory.
    NoIdentity,
    /// Another process uses the state directory.
    StateLocked,
    /// Other users can access the state.
    StateExposed,
    /// The state cannot be read completely.
    StateDamaged,
    /// A change could not be saved.
    SaveFailed,
    /// The script sent something that is not a command.
    BadCommand,
    /// The request is not allowed now.
    Refused,
    /// Anything that should not happen.
    Internal,
    /// The helper was not stopped cleanly the last time.
    UncleanStop,
    /// The file with the session is missing.
    SessionLost,
    /// A line from IRC is damaged, or not exactly a frame.
    BadFrame,
    /// A line from IRC is of another version.
    UnsupportedVersion,
    /// A message belongs to no session.
    UnknownSession,
    /// A message was refused.
    RejectedMessage,
    /// A message is signed by a key that is not pinned.
    UnpinnedIdentity,
    /// A message is for another ciphersuite.
    UnsupportedSuite,
    /// The two sides do not have the same pre-shared key.
    PskMismatch,
    /// The peer has not confirmed a control message for a while.
    Unconfirmed,
    /// A start command was not answered in time.
    Expired,
}

/// An error with its code and a message for the user, which never holds secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The code from the specification.
    pub code: Code,
    /// What happened, and what the user can do.
    pub message: String,
}

impl Failure {
    /// Describes a failure.
    pub fn new(code: Code, message: impl fmt::Display) -> Self {
        Self {
            code,
            message: message.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}
