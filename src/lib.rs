//! The chut helper: identity, pinning and saved state for an end-to-end encrypted
//! chat over IRC. Unaudited.

mod crash;
pub mod error;
pub mod files;
pub mod identity;
pub mod init;
pub mod pin;
pub mod state_dir;
pub mod store;
