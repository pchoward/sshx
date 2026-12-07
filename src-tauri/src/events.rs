//! Types crossing the Tauri boundary. Field names are camelCase for the
//! frontend; mirror changes in `src/api/types.ts`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Streamed to the tab that opened the connection (one `Channel` per tab).
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TabEvent {
    State {
        state: TabState,
    },
    /// Connection is up; what to show in the status bar.
    Connected(ConnInfo),
    /// The shell's working directory changed (OSC 7/633/1337 or a probe).
    Cwd {
        path: String,
    },
    /// Terminal output, base64.
    Data {
        data: String,
    },
    /// Login or connection failure, in plain language plus technical detail.
    Error {
        message: String,
        detail: String,
    },
    Log {
        path: Option<String>,
    },
    Exit {
        code: Option<u32>,
    },
}

/// What a connection tells the status bar. Shared by every tab on it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnInfo {
    /// Registry id: file commands and linked tabs use it.
    pub conn_id: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub host_key_algorithm: String,
    pub host_key_fingerprint: String,
    pub legacy_algorithms: bool,
    /// Negotiated algorithms; `None` if they couldn't be determined.
    pub kex: Option<String>,
    pub cipher: Option<String>,
    /// `None` for AEAD ciphers, which need no separate MAC.
    pub mac: Option<String>,
    pub keepalive_secs: u32,
    /// The session's settings, for tabs opened on this connection later.
    pub session_id: Option<Uuid>,
    /// How it is reached when not directly: "via bastion", "via SOCKS5 proxy …".
    pub route: Option<String>,
    /// Reconnect by itself if the connection drops.
    pub auto_reconnect: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TabState {
    Connecting,
    Authenticating,
    Connected,
    Disconnected,
    /// The connection dropped (network, server restart, keepalive timeout):
    /// not ended by the user or by `exit`.
    Lost,
    Failed,
}

/// Emitted on the global `prompt` event; answered with `prompt_answer`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub id: u64,
    pub tab_id: String,
    #[serde(flatten)]
    pub kind: PromptKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PromptKind {
    HostKeyUnknown {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
    },
    /// Informational. The connection is already being blocked.
    HostKeyChanged {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        old_fingerprint: String,
        known_hosts_file: String,
        line: usize,
    },
    Password {
        user_at_host: String,
        attempt: u32,
        can_save: bool,
    },
    Passphrase {
        key_path: String,
        attempt: u32,
        can_save: bool,
    },
    KeyboardInteractive {
        name: String,
        instructions: String,
        prompts: Vec<KbdPrompt>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KbdPrompt {
    pub text: String,
    pub echo: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PromptAnswer {
    Cancel,
    /// Host key: "once" | "save"
    HostKey {
        decision: String,
    },
    Secret {
        value: String,
        save: bool,
    },
    Responses {
        values: Vec<String>,
    },
    /// For informational prompts.
    Ack,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectRequest {
    pub tab_id: String,
    #[serde(default)]
    pub kind: TabKind,
    pub session_id: Option<Uuid>,
    pub quick: Option<QuickTarget>,
    /// Open on this live connection instead of logging in again.
    pub conn_id: Option<String>,
    /// Terminal: `cd` here after the shell starts ("Open terminal here").
    pub start_dir: Option<String>,
    /// An explicitly confirmed file to execute in a new terminal.
    pub run_path: Option<String>,
    #[serde(default = "default_cols")]
    pub cols: u32,
    #[serde(default = "default_rows")]
    pub rows: u32,
}

fn default_cols() -> u32 {
    80
}
fn default_rows() -> u32 {
    24
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TabKind {
    #[default]
    Terminal,
    Sftp,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickTarget {
    pub host: String,
    pub port: u16,
    pub username: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretStatus {
    pub password: bool,
    pub passphrase: bool,
    pub proxy_password: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub log_dir: String,
    pub keychain_available: bool,
    pub keychain_error: Option<String>,
}

/// A directory listing with the path it resolved to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<sshx_core::FileEntry>,
    pub scp_fallback: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPlaces {
    pub home: String,
    pub roots: Vec<String>,
    pub temp: String,
    /// "/" or "\\"
    pub separator: String,
}

/// What a planned transfer will do, for the confirmation/conflict dialog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSummary {
    pub plan_id: String,
    pub files: u64,
    pub total_bytes: u64,
    pub conflicts: u64,
    /// First few conflicting destination paths.
    pub conflict_examples: Vec<String>,
    pub skipped: Vec<String>,
}
