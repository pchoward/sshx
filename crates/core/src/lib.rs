//! sshx-core: the SSH/SFTP engine behind the sshx desktop app.
//! No UI types here; the Tauri layer wraps this crate.

pub mod algorithms;
pub mod auth;
pub mod connection;
pub mod copy;
pub mod cwd;
pub mod error;
pub mod fs;
pub mod hostkey;
pub mod import;
pub mod known_hosts;
pub mod local_fs;
pub mod logger;
pub mod negotiated;
pub mod proxy;
pub mod queue;
pub mod remote_fs;
mod scp;
pub mod secrets;
mod session_cipher;
pub mod sessions;
pub mod shell;
pub mod sync;
pub mod text;
pub mod transfer;
pub mod tunnel;

pub use algorithms::AlgorithmProfile;
pub use auth::{AgentSource, AuthMethod, KbdInteractiveRequest, NoPrompter, Prompter};
pub use connection::{ConnectOptions, Connection, ExecOutput};
pub use copy::{CopyOptions, FileCopy, RateLimiter, WriteMode, XferChannel};
pub use error::{Error, Result};
pub use fs::{DirSize, FileEntry, FileKind};
pub use hostkey::{HostKeyDecision, HostKeyInfo, HostKeyVerifier, PinnedFingerprints};
pub use known_hosts::{HostKeyUi, KnownHostStatus, KnownHosts, KnownHostsVerifier};
pub use negotiated::Negotiated;
pub use remote_fs::{AttrChange, ChangeReport, ModeChange, Recurse, RemoteFs, StopToken};
pub use shell::{PtyOptions, Shell, ShellEvent};
