//! The chut helper: identity, pinning and saved state for an end-to-end encrypted
//! chat over IRC. Unaudited.

mod crash;
pub mod error;
pub mod files;
pub mod frame;
pub mod helper;
pub mod identity;
pub mod init;
pub mod network;
pub mod outbox;
pub mod panics;
pub mod pin;
pub mod protocol;
pub mod reassembly;
pub mod reports;
pub mod state_dir;
pub mod store;
