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
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// Any byte stream an SSH session can run over: TCP, a proxy tunnel, or a
/// channel on a jump host.
pub trait Transport: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Transport for T {}
use tokio::sync::OnceCell;

use crate::algorithms::AlgorithmProfile;
use crate::auth::{self, AuthMethod, Prompter};
use crate::error::{Error, Result};
use crate::hostkey::{HostKeyDecision, HostKeyInfo, HostKeyVerifier};
use crate::negotiated::{KexinitTap, Negotiated, negotiate};
use crate::proxy::{self, ProxyOptions};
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
    /// Reach the server (or, with a jump host, the first hop) through this proxy.
    pub proxy: Option<ProxyOptions>,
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
            proxy: None,
        }
    }
}

pub struct ClientHandler {
    host: String,
    port: u16,
    verifier: Arc<dyn HostKeyVerifier>,
    rejected: Arc<AtomicBool>,
    host_key: Arc<std::sync::Mutex<Option<HostKeyInfo>>>,
    remote_forwards: crate::tunnel::RemoteForwards,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // Only ports we asked for; anything else is refused (reply dropped).
        if crate::tunnel::serve_remote(&self.remote_forwards, connected_port, channel) {
            reply.accept().await;
        }
        Ok(())
    }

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
    handle: Arc<Handle<ClientHandler>>,
    sftp: OnceCell<Arc<SftpSession>>,
    browse: OnceCell<Arc<RemoteFs>>,
    host_key: HostKeyInfo,
    negotiated: Option<Negotiated>,
    options: ConnectOptions,
    /// The jump host this connection runs through (kept open while we are).
    via: Option<Arc<Connection>>,
    remote_forwards: crate::tunnel::RemoteForwards,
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
        Self::connect_via(options, None, verifier, prompter).await
    }

    /// Connect directly, through `options.proxy`, or (with `via`) through a
    /// `direct-tcpip` channel on an already authenticated jump host. Chains
    /// are built hop by hop: each hop is a `Connection` with its own host
    /// key check and login.
    pub async fn connect_via(
        options: ConnectOptions,
        via: Option<Arc<Connection>>,
        verifier: Arc<dyn HostKeyVerifier>,
        prompter: Arc<dyn Prompter>,
    ) -> Result<Self> {
        let stream: Box<dyn Transport> = tokio::time::timeout(options.connect_timeout, async {
            Self::open_transport(&options, via.as_deref()).await
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let mut c = Self::handshake(stream, options, verifier, prompter).await?;
        c.via = via;
        Ok(c)
    }

    async fn open_transport(
        options: &ConnectOptions,
        via: Option<&Connection>,
    ) -> Result<Box<dyn Transport>> {
        if let Some(jump) = via {
            let ch = jump
                .handle
                .channel_open_direct_tcpip(
                    options.host.as_str(),
                    options.port as u32,
                    "127.0.0.1",
                    0,
                )
                .await
                .map_err(|source| Error::Jump {
                    jump: jump.options.host.clone(),
                    host: options.host.clone(),
                    port: options.port,
                    source: Box::new(source),
                })?;
            return Ok(Box::new(ch.into_stream()));
        }
        if let Some(p) = &options.proxy {
            let mut s = TcpStream::connect((p.host.as_str(), p.port))
                .await
                .map_err(|source| Error::Connect {
                    host: p.host.clone(),
                    port: p.port,
                    source,
                })?;
            let _ = s.set_nodelay(true);
            proxy::handshake(&mut s, p, &options.host, options.port).await?;
            return Ok(Box::new(s));
        }
        let s = TcpStream::connect((options.host.as_str(), options.port))
            .await
            .map_err(|source| Error::Connect {
                host: options.host.clone(),
                port: options.port,
                source,
            })?;
        let _ = s.set_nodelay(true);
        Ok(Box::new(s))
    }

    async fn handshake(
        stream: Box<dyn Transport>,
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

        let (stream, server_kexinit) = KexinitTap::new(stream);
        let rejected = Arc::new(AtomicBool::new(false));
        let host_key = Arc::new(std::sync::Mutex::new(None));
        let remote_forwards = crate::tunnel::RemoteForwards::default();
        let handler = ClientHandler {
            host: options.host.clone(),
            port: options.port,
            verifier,
            rejected: rejected.clone(),
            host_key: host_key.clone(),
            remote_forwards: remote_forwards.clone(),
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
            handle: Arc::new(handle),
            sftp: OnceCell::new(),
            browse: OnceCell::new(),
            host_key,
            negotiated,
            options,
            via: None,
            remote_forwards,
        })
    }

    pub(crate) fn handle(&self) -> &Handle<ClientHandler> {
        &self.handle
    }

    pub(crate) fn remote_forwards(&self) -> crate::tunnel::RemoteForwards {
        self.remote_forwards.clone()
    }

    /// The jump host this connection goes through, if any.
    pub fn via(&self) -> Option<&Arc<Connection>> {
        self.via.as_ref()
    }

    /// `host:port`, prefixed by the jump hosts it goes through.
    pub fn route(&self) -> String {
        let me = format!("{}:{}", self.options.host, self.options.port);
        match &self.via {
            Some(v) => format!("{} → {me}", v.route()),
            None => me,
        }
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
                let fs = match self.request_sftp().await {
                    Ok(ch) => RemoteFs::new(RawSftpSession::new(ch.into_stream())).await?,
                    Err(Error::NoSftp) => {
                        RemoteFs::new_scp(crate::scp::Scp::new(self.handle.clone())).await?
                    }
                    Err(error) => return Err(error),
                };
                Ok(Arc::new(fs))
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
        let ch = self.request_sftp().await?;
        Ok(SftpSession::new(ch.into_stream()).await?)
    }

    /// A new SFTP channel for bulk copies (one per running transfer).
    pub async fn open_xfer_channel(&self) -> Result<crate::copy::XferChannel> {
        if self.browse.get().is_some_and(|fs| fs.is_scp()) {
            return Ok(crate::copy::XferChannel::new_scp(crate::scp::Scp::new(
                self.handle.clone(),
            )));
        }
        match self.request_sftp().await {
            Ok(ch) => crate::copy::XferChannel::new(RawSftpSession::new(ch.into_stream())).await,
            Err(Error::NoSftp) => Ok(crate::copy::XferChannel::new_scp(crate::scp::Scp::new(
                self.handle.clone(),
            ))),
            Err(error) => Err(error),
        }
    }

    async fn request_sftp(&self) -> Result<Channel<Msg>> {
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut channel = self.open_session_channel().await?;
            channel.request_subsystem(true, "sftp").await?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(channel),
                    Some(ChannelMsg::Failure) => {
                        let _ = channel.close().await;
                        return Err(Error::NoSftp);
                    }
                    Some(ChannelMsg::Close | ChannelMsg::Eof | ChannelMsg::ExitStatus { .. })
                    | None => {
                        return Err(Error::Other("The SFTP channel closed during setup".into()));
                    }
                    _ => {}
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout)?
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

    /// Numeric ids for a user and a group name, looked up on the server
    /// (`id -u`, `getent group`); numbers are taken as they are. SFTP v3
    /// changes owners by id only.
    pub async fn resolve_ids(
        &self,
        user: Option<&str>,
        group: Option<&str>,
    ) -> Result<(Option<u32>, Option<u32>)> {
        async fn one(
            c: &Connection,
            name: Option<&str>,
            cmd: &str,
            what: &str,
        ) -> Result<Option<u32>> {
            let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) else {
                return Ok(None);
            };
            if let Ok(id) = n.parse::<u32>() {
                return Ok(Some(id));
            }
            let out = c
                .exec(&cmd.replace("{}", &crate::fs::posix::shell_quote(n)))
                .await?;
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<u32>()
                .map(Some)
                .map_err(|_| {
                    Error::Other(format!("There is no {what} named \"{n}\" on the server"))
                })
        }
        Ok((
            one(self, user, "id -u -- {} 2>/dev/null", "user").await?,
            one(
                self,
                group,
                "getent group -- {} 2>/dev/null | cut -d: -f3",
                "group",
            )
            .await?,
        ))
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

    /// Close this connection, and the jump hosts it went through unless
    /// something else still uses them.
    pub async fn disconnect(&self) -> Result<()> {
        let r = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await;
        if let Some(v) = &self.via
            && Arc::strong_count(v) == 1
        {
            let _ = Box::pin(v.disconnect()).await;
        }
        r?;
        Ok(())
    }
}
