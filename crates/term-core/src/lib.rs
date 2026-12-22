//! Session management, Explorer connection tree, and multi-threaded `alacritty_terminal` + PTY runtime.
//!
//! Architecture:
//! - `TerminalEmulator` is constructed on the caller and moved into each session's dedicated engine thread.
//! - Real Unix/Windows PTY I/O (`portable-pty`) streams into `TerminalEmulator::feed_bytes`,
//!   which publishes immutable `Arc<TerminalSnapshot>` frames to GPUI over `async_channel` + `RwLock`.
//!
//! Module layout:
//! - [`domain`] — data models and the Explorer tree (no threads, no I/O)
//! - [`runtime`] — session commands/events, `TerminalSessionHandle`, worker state
//! - [`transport`] — PTY/TCP/serial/SSH open, reader threads, worker loop

mod credential_store;
pub mod domain;
pub mod draft;
pub mod known_hosts;
pub mod proxy;
mod pty_io;
pub mod runtime;
pub mod serial;
mod shell_integration;
pub mod ssh;
pub mod ssh_jump;
mod ssh_pool;
pub use ssh_pool::SharedSshLease;
pub mod monitor;
pub mod sftp;
mod ssh_transport;
mod tcp;
mod telnet;
mod transport;
pub mod tunnel;

pub use domain::*;
pub use runtime::*;

#[cfg(test)]
mod tests;
