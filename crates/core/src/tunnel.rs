//! Port forwarding over an SSH connection.
//!
//! - **Local** (`-L`): listen on this computer, connect from the server to a target.
//! - **Remote** (`-R`): the server listens, we connect from this computer to a target.
//! - **Dynamic** (`-D`): a SOCKS5 proxy on this computer; each request is
//!   connected from the server.
//!
//! A [`Tunnel`] runs until [`Tunnel::stop`], until it is dropped, or until
//! its connection closes. Each forwarded connection is counted in
//! [`TunnelStats`] for the UI.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::connection::Connection;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

/// What to forward. `bind_*` is where we (local, dynamic) or the server
/// (remote) listen; `target_*` is where connections go (unused for dynamic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ForwardSpec {
    pub kind: ForwardKind,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

impl Default for ForwardSpec {
    fn default() -> Self {
        Self {
            kind: ForwardKind::Local,
            bind_host: "127.0.0.1".into(),
            bind_port: 0,
            target_host: "localhost".into(),
            target_port: 0,
        }
    }
}

impl ForwardSpec {
    /// Short OpenSSH-like description: `L 127.0.0.1:8080 → db:5432`.
    pub fn describe(&self) -> String {
        let bind = format!("{}:{}", self.bind_host, self.bind_port);
        match self.kind {
            ForwardKind::Local => format!("L {bind} → {}:{}", self.target_host, self.target_port),
            ForwardKind::Remote => format!(
                "R {bind} (server) → {}:{}",
                self.target_host, self.target_port
            ),
            ForwardKind::Dynamic => format!("D {bind} (SOCKS5)"),
        }
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(Error::Tunnel(m.to_owned()));
        if self.kind == ForwardKind::Remote && self.bind_port == 0 {
            // Allowed by the protocol, but the user couldn't know the port.
            return bad("Choose a port for the server to listen on");
        }
        if self.kind != ForwardKind::Dynamic {
            if self.target_host.trim().is_empty() {
                return bad("Enter the host to forward to");
            }
            if self.target_port == 0 {
                return bad("Enter the port to forward to");
            }
        }
        Ok(())
    }
}

/// Live counters, shared with the forwarding tasks.
#[derive(Debug, Default)]
pub struct TunnelStats {
    /// Connections open right now.
    pub active: AtomicU32,
    /// Connections since the start.
    pub total: AtomicU64,
    /// Connections that could not be made (target refused, etc.).
    pub failed: AtomicU64,
    /// Bytes from this computer to the far side.
    pub sent: AtomicU64,
    /// Bytes from the far side to this computer.
    pub received: AtomicU64,
    pub last_error: Mutex<Option<String>>,
}

impl TunnelStats {
    fn fail(&self, msg: String) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(%msg, "forwarded connection failed");
        *self.last_error.lock().unwrap() = Some(msg);
    }
}

/// Remote forwards registered on a connection, by the port the server bound.
/// The connection's handler looks them up when the server opens a channel.
pub(crate) type RemoteForwards = Arc<Mutex<HashMap<u32, RemoteTarget>>>;

#[derive(Clone)]
pub(crate) struct RemoteTarget {
    host: String,
    port: u16,
    stats: Arc<TunnelStats>,
    stop: watch::Receiver<bool>,
}

/// A running forward. Dropping it stops it and closes its connections.
pub struct Tunnel {
    spec: ForwardSpec,
    bound_port: u16,
    stats: Arc<TunnelStats>,
    stop: watch::Sender<bool>,
    conn: Weak<Connection>,
    remote: Option<(RemoteForwards, String, u32)>,
}

impl Tunnel {
    pub fn spec(&self) -> &ForwardSpec {
        &self.spec
    }

    /// The port actually listened on (differs from the spec when it asked for 0).
    pub fn bound_port(&self) -> u16 {
        self.bound_port
    }

    pub fn stats(&self) -> &Arc<TunnelStats> {
        &self.stats
    }

    /// Still forwarding: not stopped and the connection is open.
    pub fn is_running(&self) -> bool {
        !*self.stop.borrow() && self.conn.upgrade().is_some_and(|c| !c.is_closed())
    }

    /// Stop listening and close the forwarded connections.
    pub async fn stop(mut self) {
        let _ = self.stop.send(true);
        if let Some((map, host, port)) = self.remote.take() {
            map.lock().unwrap().remove(&port);
            if let Some(c) = self.conn.upgrade() {
                let _ = c.handle().cancel_tcpip_forward(host, port).await;
            }
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some((map, _, port)) = self.remote.take() {
            map.lock().unwrap().remove(&port);
        }
    }
}

impl Connection {
    /// Start forwarding. Fails if the local port is taken or the server
    /// refuses a remote forward.
    pub async fn start_forward(self: &Arc<Self>, spec: ForwardSpec) -> Result<Tunnel> {
        spec.validate()?;
        let stats = Arc::new(TunnelStats::default());
        let (stop_tx, stop_rx) = watch::channel(false);
        let mut tunnel = Tunnel {
            spec: spec.clone(),
            bound_port: spec.bind_port,
            stats: stats.clone(),
            stop: stop_tx,
            conn: Arc::downgrade(self),
            remote: None,
        };
        match spec.kind {
            ForwardKind::Local | ForwardKind::Dynamic => {
                let listener = TcpListener::bind((spec.bind_host.as_str(), spec.bind_port))
                    .await
                    .map_err(|e| bind_error(&spec, e))?;
                tunnel.bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
                tokio::spawn(accept_loop(
                    listener,
                    Arc::downgrade(self),
                    spec,
                    stats,
                    stop_rx,
                ));
            }
            ForwardKind::Remote => {
                let bound = self
                    .handle()
                    .tcpip_forward(spec.bind_host.clone(), spec.bind_port as u32)
                    .await
                    .map_err(|e| match e {
                        russh::Error::RequestDenied => Error::Tunnel(format!(
                            "The server refused to listen on {}:{} (port in use, a port below 1024, or forwarding is disabled on the server)",
                            spec.bind_host, spec.bind_port
                        )),
                        e => Error::Ssh(e),
                    })?;
                // OpenSSH answers 0 when we asked for a specific port.
                let port = if bound == 0 {
                    spec.bind_port as u32
                } else {
                    bound
                };
                tunnel.bound_port = port as u16;
                let map = self.remote_forwards();
                map.lock().unwrap().insert(
                    port,
                    RemoteTarget {
                        host: spec.target_host.clone(),
                        port: spec.target_port,
                        stats,
                        stop: stop_rx,
                    },
                );
                tunnel.remote = Some((map, spec.bind_host.clone(), port));
            }
        }
        Ok(tunnel)
    }
}

fn bind_error(spec: &ForwardSpec, e: std::io::Error) -> Error {
    let at = format!("{}:{}", spec.bind_host, spec.bind_port);
    Error::Tunnel(match e.kind() {
        std::io::ErrorKind::AddrInUse => format!("Port {at} is already in use on this computer"),
        std::io::ErrorKind::PermissionDenied => {
            format!("Not allowed to listen on {at} (ports below 1024 need admin rights)")
        }
        std::io::ErrorKind::AddrNotAvailable => {
            format!("{} is not an address of this computer", spec.bind_host)
        }
        _ => format!("Could not listen on {at}: {e}"),
    })
}

async fn accept_loop(
    listener: TcpListener,
    conn: Weak<Connection>,
    spec: ForwardSpec,
    stats: Arc<TunnelStats>,
    mut stop: watch::Receiver<bool>,
) {
    let mut closed_check = tokio::time::interval(Duration::from_secs(1));
    let for_conns = stop.clone();
    loop {
        tokio::select! {
            r = listener.accept() => {
                let Ok((sock, peer)) = r else { continue };
                let Some(c) = conn.upgrade().filter(|c| !c.is_closed()) else { break };
                let _ = sock.set_nodelay(true);
                let spec = spec.clone();
                let stats = stats.clone();
                let stop = for_conns.clone();
                tokio::spawn(async move {
                    match spec.kind {
                        ForwardKind::Dynamic => socks_client(c, sock, peer, stats, stop).await,
                        _ => {
                            let target = (spec.target_host.clone(), spec.target_port);
                            forward_via_server(c, sock, peer, target, stats, stop).await
                        }
                    }
                });
            }
            _ = stop.wait_for(|s| *s) => break,
            _ = closed_check.tick() => {
                if conn.upgrade().is_none_or(|c| c.is_closed()) { break; }
            }
        }
    }
}

/// Open `direct-tcpip` to `target` and pipe `sock` through it.
async fn forward_via_server(
    conn: Arc<Connection>,
    sock: TcpStream,
    peer: SocketAddr,
    (host, port): (String, u16),
    stats: Arc<TunnelStats>,
    stop: watch::Receiver<bool>,
) {
    match open_direct(&conn, &host, port, peer).await {
        Ok(ch) => pipe(sock, ch.into_stream(), &stats, stop).await,
        Err(e) => stats.fail(e),
    }
}

async fn open_direct(
    conn: &Connection,
    host: &str,
    port: u16,
    peer: SocketAddr,
) -> std::result::Result<russh::Channel<russh::client::Msg>, String> {
    let open = conn.handle().channel_open_direct_tcpip(
        host,
        port as u32,
        peer.ip().to_string(),
        peer.port() as u32,
    );
    match tokio::time::timeout(Duration::from_secs(15), open).await {
        Ok(Ok(ch)) => Ok(ch),
        Ok(Err(russh::Error::ChannelOpenFailure(r))) => Err(format!(
            "The server could not connect to {host}:{port} ({})",
            open_failure(r)
        )),
        Ok(Err(e)) => Err(format!("Could not open a channel to {host}:{port}: {e}")),
        Err(_) => Err(format!(
            "Timed out connecting to {host}:{port} from the server"
        )),
    }
}

fn open_failure(r: russh::ChannelOpenFailure) -> &'static str {
    match r {
        russh::ChannelOpenFailure::AdministrativelyProhibited => "forwarding is not allowed",
        russh::ChannelOpenFailure::ConnectFailed => "connection refused or host unreachable",
        russh::ChannelOpenFailure::UnknownChannelType => "not supported",
        russh::ChannelOpenFailure::ResourceShortage => "the server is out of resources",
        _ => "refused",
    }
}

/// Serve one SOCKS5 client (no authentication, CONNECT only; the listener
/// is on this computer, normally loopback).
async fn socks_client(
    conn: Arc<Connection>,
    mut sock: TcpStream,
    peer: SocketAddr,
    stats: Arc<TunnelStats>,
    stop: watch::Receiver<bool>,
) {
    let (host, port) = match socks_request(&mut sock).await {
        Ok(t) => t,
        Err(e) => return stats.fail(format!("Bad SOCKS request: {e}")),
    };
    match open_direct(&conn, &host, port, peer).await {
        Ok(ch) => {
            if sock
                .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .is_ok()
            {
                pipe(sock, ch.into_stream(), &stats, stop).await;
            }
        }
        Err(e) => {
            let _ = sock.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            stats.fail(e);
        }
    }
}

/// Read a SOCKS5 greeting and CONNECT request; answers the greeting.
pub(crate) async fn socks_request<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
) -> std::io::Result<(String, u16)> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_owned());
    let mut h = [0u8; 2];
    s.read_exact(&mut h).await?;
    if h[0] != 5 {
        return Err(bad("only SOCKS5 is supported"));
    }
    let mut methods = vec![0u8; h[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(bad("the client wants authentication"));
    }
    s.write_all(&[5, 0]).await?;
    let mut r = [0u8; 4];
    s.read_exact(&mut r).await?;
    if r[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(bad("only CONNECT is supported"));
    }
    let host = match r[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            let mut n = vec![0u8; l[0] as usize];
            s.read_exact(&mut n).await?;
            String::from_utf8(n).map_err(|_| bad("bad host name"))?
        }
        _ => return Err(bad("bad address type")),
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p).await?;
    Ok((host, u16::from_be_bytes(p)))
}

/// The server opened a channel for a remote forward: connect to its target
/// from this computer. Called by the connection's handler.
pub(crate) fn serve_remote(
    forwards: &RemoteForwards,
    connected_port: u32,
    channel: russh::Channel<russh::client::Msg>,
) -> bool {
    let Some(t) = forwards.lock().unwrap().get(&connected_port).cloned() else {
        return false;
    };
    tokio::spawn(async move {
        let connect = TcpStream::connect((t.host.as_str(), t.port));
        match tokio::time::timeout(Duration::from_secs(15), connect).await {
            Ok(Ok(sock)) => {
                let _ = sock.set_nodelay(true);
                pipe(sock, channel.into_stream(), &t.stats, t.stop).await;
            }
            Ok(Err(e)) => t.stats.fail(format!(
                "Could not connect to {}:{} from this computer: {e}",
                t.host, t.port
            )),
            Err(_) => t
                .stats
                .fail(format!("Timed out connecting to {}:{}", t.host, t.port)),
        }
    });
    true
}

/// Copy both ways until both sides are done or the tunnel stops.
/// `local` is the socket on this computer.
async fn pipe<L, R>(local: L, remote: R, stats: &TunnelStats, mut stop: watch::Receiver<bool>)
where
    L: AsyncRead + AsyncWrite + Unpin,
    R: AsyncRead + AsyncWrite + Unpin,
{
    stats.active.fetch_add(1, Ordering::Relaxed);
    stats.total.fetch_add(1, Ordering::Relaxed);
    let (mut lr, mut lw) = tokio::io::split(local);
    let (mut rr, mut rw) = tokio::io::split(remote);
    let both = async {
        tokio::join!(
            copy_counted(&mut lr, &mut rw, &stats.sent),
            copy_counted(&mut rr, &mut lw, &stats.received),
        )
    };
    tokio::select! {
        _ = both => {}
        _ = stop.wait_for(|s| *s) => {}
    }
    stats.active.fetch_sub(1, Ordering::Relaxed);
}

async fn copy_counted<R, W>(r: &mut R, w: &mut W, n: &AtomicU64)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(k) => {
                if w.write_all(&buf[..k]).await.is_err() {
                    break;
                }
                n.fetch_add(k as u64, Ordering::Relaxed);
            }
        }
    }
    let _ = w.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn socks_request_domain() {
        let (mut c, mut s) = duplex(256);
        let srv = tokio::spawn(async move { socks_request(&mut s).await.unwrap() });
        c.write_all(&[5, 1, 0]).await.unwrap();
        let mut r = [0u8; 2];
        c.read_exact(&mut r).await.unwrap();
        assert_eq!(r, [5, 0]);
        let mut req = vec![5, 1, 0, 3, 7];
        req.extend_from_slice(b"db.host");
        req.extend_from_slice(&5432u16.to_be_bytes());
        c.write_all(&req).await.unwrap();
        assert_eq!(srv.await.unwrap(), ("db.host".into(), 5432));
    }

    #[tokio::test]
    async fn socks_refuses_auth_only_clients() {
        let (mut c, mut s) = duplex(256);
        let srv = tokio::spawn(async move { socks_request(&mut s).await });
        c.write_all(&[5, 1, 2]).await.unwrap();
        let mut r = [0u8; 2];
        c.read_exact(&mut r).await.unwrap();
        assert_eq!(r, [5, 0xff]);
        assert!(srv.await.unwrap().is_err());
    }

    #[test]
    fn validate_and_describe() {
        let mut s = ForwardSpec {
            bind_port: 8080,
            target_host: "db".into(),
            target_port: 5432,
            ..Default::default()
        };
        assert!(s.validate().is_ok());
        assert_eq!(s.describe(), "L 127.0.0.1:8080 → db:5432");
        s.target_port = 0;
        assert!(s.validate().is_err());
        s.kind = ForwardKind::Dynamic;
        assert!(s.validate().is_ok());
        s.kind = ForwardKind::Remote;
        s.target_port = 80;
        s.bind_port = 0;
        assert!(s.validate().is_err());
    }
}
