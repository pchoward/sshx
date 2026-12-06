//! sshx-core: the SSH/SFTP engine behind the sshx desktop app.
//! No UI types here; the Tauri layer wraps this crate.

pub mod algorithms;
pub mod auth;
pub mod connection;
pub mod error;
pub mod hostkey;
pub mod shell;

pub use algorithms::AlgorithmProfile;
pub use auth::{AgentSource, AuthMethod, KbdInteractiveRequest, NoPrompter, Prompter};
pub use connection::{ConnectOptions, Connection, ExecOutput};
pub use error::{Error, Result};
pub use hostkey::{HostKeyDecision, HostKeyInfo, HostKeyVerifier, PinnedFingerprints};
pub use shell::{PtyOptions, Shell, ShellEvent};
