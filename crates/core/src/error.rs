use std::fmt;

/// Errors from the SSH engine. `Display` is a short plain-language message;
/// the technical detail stays available through `source()` / `Debug`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Port forwarding; the message is plain language.
    #[error("{0}")]
    Tunnel(String),
    #[error("Could not connect through the proxy: {0}")]
    Proxy(String),
    #[error("Could not reach {host}:{port} through the jump host {jump}")]
    Jump {
        jump: String,
        host: String,
        port: u16,
        #[source]
        source: Box<russh::Error>,
    },
    #[error("Could not reach {host}:{port}")]
    Connect {
        host: String,
        port: u16,
        #[source]
        source: std::io::Error,
    },
    #[error("The connection timed out")]
    Timeout,
    #[error("The server's host key was not accepted")]
    HostKeyRejected,
    #[error("Authentication failed{}", RemainingHint(.remaining))]
    AuthFailed { remaining: Vec<String> },
    #[error("Authentication was cancelled")]
    Cancelled,
    #[error("Could not load the private key {path}")]
    KeyLoad {
        path: String,
        #[source]
        source: russh::keys::Error,
    },
    #[error("The SSH agent is not available")]
    Agent(String),
    #[error("SSH protocol error")]
    Ssh(#[from] russh::Error),
    #[error("SFTP error")]
    Sftp(#[from] russh_sftp::client::error::Error),
    #[error("The server does not provide the SFTP subsystem")]
    NoSftp,
    /// A file operation failed: `reason` is plain language
    /// ("Permission denied"), `detail` is the protocol/OS error.
    #[error("{reason}: {path}")]
    Fs {
        op: &'static str,
        path: String,
        reason: String,
        detail: String,
    },
    /// The user cancelled a long operation (transfer, folder size).
    #[error("Stopped")]
    Stopped,
    #[error("{0}")]
    Other(String),
}

struct RemainingHint<'a>(&'a Vec<String>);

impl fmt::Display for RemainingHint<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            Ok(())
        } else {
            write!(f, " (the server accepts: {})", self.0.join(", "))
        }
    }
}

impl Error {
    pub(crate) fn fs_sftp(
        op: &'static str,
        path: &str,
        e: russh_sftp::client::error::Error,
    ) -> Self {
        use russh_sftp::client::error::Error as E;
        use russh_sftp::protocol::StatusCode as C;
        let reason = match &e {
            E::Status(s) => match s.status_code {
                C::NoSuchFile => "No such file or directory".to_owned(),
                C::PermissionDenied => "Permission denied".to_owned(),
                C::OpUnsupported => "The server doesn't support this".to_owned(),
                C::NoConnection | C::ConnectionLost => "The connection was lost".to_owned(),
                _ if !s.error_message.is_empty() && s.error_message != "Failure" => {
                    s.error_message.clone()
                }
                _ => format!("The server refused to {op}"),
            },
            E::Timeout => "The server did not answer in time".to_owned(),
            _ => format!("Could not {op}"),
        };
        Error::Fs {
            op,
            path: path.to_owned(),
            reason,
            detail: format!("{e:?}"),
        }
    }

    pub(crate) fn too_large(path: &str, max: u64) -> Self {
        Error::Fs {
            op: "open",
            path: path.to_owned(),
            reason: format!("The file is larger than {} MB", max / 1_000_000),
            detail: String::new(),
        }
    }

    /// The server or OS said "permission denied" (so saving with sudo may help).
    pub fn is_permission_denied(&self) -> bool {
        matches!(self, Error::Fs { reason, .. } if reason == "Permission denied")
    }

    /// For callers outside the crate (the app's own local path handling).
    pub fn fs_io_pub(op: &'static str, path: &std::path::Path, e: std::io::Error) -> Self {
        Self::fs_io(op, path, e)
    }

    pub(crate) fn fs_io(op: &'static str, path: &std::path::Path, e: std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        let reason = match e.kind() {
            K::NotFound => "No such file or directory".to_owned(),
            K::PermissionDenied => "Permission denied".to_owned(),
            K::AlreadyExists => "It already exists".to_owned(),
            K::DirectoryNotEmpty => "The folder is not empty".to_owned(),
            _ => e.to_string(),
        };
        Error::Fs {
            op,
            path: path.display().to_string(),
            reason,
            detail: format!("{e:?}"),
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
