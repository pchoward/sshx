//! One authenticated SSH connection. Shell, SFTP and exec channels are all
//! opened on the same `russh` handle, so a linked SFTP tab needs no second
//! login.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::client::{self, Handle, Msg};
use russh::keys::PublicKey;
use russh::{Channel, ChannelMsg, Disconnect};
use russh_sftp::client::{RawSftpSession, SftpSession};
use tokio::net::TcpStream;
use tokio::sync::OnceCell;

use crate::algorithms::AlgorithmProfile;
use crate::auth::{self, AuthMethod, Prompter};
use crate::error::{Error, Result};
use crate::hostkey::{HostKeyDecision, HostKeyInfo, HostKeyVerifier};
use crate::negotiated::{KexinitTap, Negotiated, negotiate};
use crate::remote_fs::RemoteFs;
use crate::shell::{PtyOptions, Shell};

#[derive(Debug, Clone)]
pub struct ConnectOptions {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Tried in order.
    pub auth: Vec<AuthMethod>,
    pub algorithms: AlgorithmProfile,
    pub connect_timeout: Duration,
    pub keepalive_interval: Option<Duration>,
}

impl ConnectOptions {
    pub fn new(host: impl Into<String>, port: u16, username: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            username: username.into(),
            auth: Vec::new(),
            algorithms: AlgorithmProfile::Modern,
            connect_timeout: Duration::from_secs(15),
            keepalive_interval: Some(Duration::from_secs(30)),
        }
    }
}

pub struct ClientHandler {
    host: String,
    port: u16,
    verifier: Arc<dyn HostKeyVerifier>,
    rejected: Arc<AtomicBool>,
    host_key: Arc<std::sync::Mutex<Option<HostKeyInfo>>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // We don't advertise host-certificate algorithms, so this is a bare key.
        let key: PublicKey = server_public_key.public_key();
        let info = HostKeyInfo::new(&self.host, self.port, &key);
        let decision = self.verifier.verify(&info).await;
        *self.host_key.lock().unwrap() = Some(info);
        let ok = matches!(
            decision,
            HostKeyDecision::AcceptOnce | HostKeyDecision::AcceptAndSave
        );
        if !ok {
            self.rejected.store(true, Ordering::SeqCst);
        }
        Ok(ok)
    }
}

pub struct Connection {
    handle: Handle<ClientHandler>,
    sftp: OnceCell<Arc<SftpSession>>,
    browse: OnceCell<Arc<RemoteFs>>,
    host_key: HostKeyInfo,
    negotiated: Option<Negotiated>,
    options: ConnectOptions,
}

#[derive(Debug, Clone)]
pub struct ExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_status: Option<u32>,
}

impl Connection {
    pub async fn connect(
        options: ConnectOptions,
        verifier: Arc<dyn HostKeyVerifier>,
        prompter: Arc<dyn Prompter>,
    ) -> Result<Self> {
        let config = Arc::new(client::Config {
            preferred: options.algorithms.preferred(),
            keepalive_interval: options.keepalive_interval,
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });
        let stream = tokio::time::timeout(
            options.connect_timeout,
            TcpStream::connect((options.host.as_str(), options.port)),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|source| Error::Connect {
            host: options.host.clone(),
            port: options.port,
            source,
        })?;

        let (stream, server_kexinit) = KexinitTap::new(stream);
        let rejected = Arc::new(AtomicBool::new(false));
        let host_key = Arc::new(std::sync::Mutex::new(None));
        let handler = ClientHandler {
            host: options.host.clone(),
            port: options.port,
            verifier,
            rejected: rejected.clone(),
            host_key: host_key.clone(),
        };
        let mut handle = tokio::time::timeout(
            options.connect_timeout,
            client::connect_stream(config.clone(), stream, handler),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| {
            if rejected.load(Ordering::SeqCst) {
                Error::HostKeyRejected
            } else {
                Error::Ssh(e)
            }
        })?;

        auth::authenticate(
            &mut handle,
            &options.username,
            &options.host,
            &options.auth,
            &prompter,
        )
        .await?;

        let host_key = host_key
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::Other("no host key was verified".into()))?;
        let negotiated = server_kexinit
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|k| negotiate(&config.preferred, k));
        Ok(Self {
            handle,
            sftp: OnceCell::new(),
            browse: OnceCell::new(),
            host_key,
            negotiated,
            options,
        })
    }

    pub fn host_key(&self) -> &HostKeyInfo {
        &self.host_key
    }

    /// Algorithms of the initial key exchange (`None` if the server's
    /// KEXINIT couldn't be read). Rekeying reuses the same lists.
    pub fn negotiated(&self) -> Option<&Negotiated> {
        self.negotiated.as_ref()
    }

    pub fn options(&self) -> &ConnectOptions {
        &self.options
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub async fn open_session_channel(&self) -> Result<Channel<Msg>> {
        Ok(self.handle.channel_open_session().await?)
    }

    /// Interactive shell with a PTY.
    pub async fn open_shell(&self, pty: PtyOptions) -> Result<Shell> {
        let ch = self.open_session_channel().await?;
        Shell::start(ch, pty).await
    }

    /// The file browser's SFTP channel, opened on first use and shared by
    /// every file pane on this connection.
    pub async fn browse(&self) -> Result<Arc<RemoteFs>> {
        self.browse
            .get_or_try_init(|| async {
                let ch = self.open_session_channel().await?;
                ch.request_subsystem(true, "sftp").await?;
                Ok(Arc::new(
                    RemoteFs::new(RawSftpSession::new(ch.into_stream())).await?,
                ))
            })
            .await
            .cloned()
    }

    /// The SFTP session for this connection, opened on first use and shared.
    pub async fn sftp(&self) -> Result<Arc<SftpSession>> {
        self.sftp
            .get_or_try_init(|| async { Ok(Arc::new(self.open_sftp_session().await?)) })
            .await
            .cloned()
    }

    /// A separate SFTP channel (bulk transfers use their own so browsing and
    /// the shell stay responsive).
    pub async fn open_sftp_session(&self) -> Result<SftpSession> {
        let ch = self.open_session_channel().await?;
        ch.request_subsystem(true, "sftp").await?;
        // A server without the subsystem rejects the request; russh reports
        // that as a channel failure / closed channel when the session starts.
        SftpSession::new(ch.into_stream()).await.map_err(|e| {
            tracing::debug!(error = %e, "SFTP subsystem failed");
            Error::NoSftp
        })
    }

    /// A new SFTP channel for bulk copies (one per running transfer).
    pub async fn open_xfer_channel(&self) -> Result<crate::copy::XferChannel> {
        let ch = self.open_session_channel().await?;
        ch.request_subsystem(true, "sftp").await?;
        crate::copy::XferChannel::new(RawSftpSession::new(ch.into_stream())).await
    }

    /// Working directory of the shell tagged with `cwd::TAB_ENV=<tag>`
    /// (Linux servers that accept `LC_*`). `None` if it can't be found.
    pub async fn probe_cwd(&self, tag: &str) -> Result<Option<String>> {
        let out = tokio::time::timeout(
            Duration::from_secs(5),
            self.exec(&crate::cwd::probe_command(tag)),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        Ok(crate::cwd::pick_probe_result(&String::from_utf8_lossy(
            &out.stdout,
        )))
    }

    /// Run a command on its own channel and collect its output.
    pub async fn exec(&self, command: &str) -> Result<ExecOutput> {
        let mut ch = self.open_session_channel().await?;
        ch.exec(true, command).await?;
        let mut out = ExecOutput {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_status: None,
        };
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => out.stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => out.exit_status = Some(exit_status),
                _ => {}
            }
        }
        Ok(out)
    }

    pub async fn disconnect(&self) -> Result<()> {
        self.handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await?;
        Ok(())
    }
}
