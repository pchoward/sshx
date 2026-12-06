use std::fmt;

/// Errors from the SSH engine. `Display` is a short plain-language message;
/// the technical detail stays available through `source()` / `Debug`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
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

pub type Result<T, E = Error> = std::result::Result<T, E>;
