//! Port forwarding against the Docker test server (sshd inside the
//! container listens on 22, so "127.0.0.1:22" seen from the server answers
//! with an SSH banner).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::proxy::{ProxyKind, ProxyOptions};
use sshx_core::tunnel::{ForwardKind, ForwardSpec};
use sshx_core::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

fn host() -> String {
    std::env::var("SSHX_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

async fn connect() -> Option<Arc<Connection>> {
    let up = tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect((host().as_str(), 2221)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    if !up {
        if std::env::var("SSHX_REQUIRE_IT").as_deref() == Ok("1") {
            panic!("test server not reachable");
        }
        eprintln!("SKIP: test server not reachable");
        return None;
    }
    let mut o = ConnectOptions::new(host(), 2221, "tester");
    o.auth = vec![AuthMethod::Password(SecretString::from(
        "testpass".to_owned(),
    ))];
    Some(Arc::new(
        Connection::connect(o, Arc::new(Accept), Arc::new(NoPrompter))
            .await
            .unwrap(),
    ))
}

struct Accept;
#[async_trait]
impl HostKeyVerifier for Accept {
    async fn verify(&self, _: &HostKeyInfo) -> HostKeyDecision {
        HostKeyDecision::AcceptOnce
    }
}

async fn banner(mut s: TcpStream) -> String {
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        BufReader::new(&mut s).read_line(&mut line),
    )
    .await
    .expect("banner timeout")
    .unwrap();
    line
}

#[tokio::test]
async fn local_forward_reaches_server_side_port() {
    let Some(c) = connect().await else { return };
    let t = c
        .start_forward(ForwardSpec {
            kind: ForwardKind::Local,
            bind_host: "127.0.0.1".into(),
            bind_port: 0,
            target_host: "127.0.0.1".into(),
            target_port: 22,
        })
        .await
        .unwrap();
    assert!(t.bound_port() > 0 && t.is_running());
    for _ in 0..3 {
        let s = TcpStream::connect(("127.0.0.1", t.bound_port()))
            .await
            .unwrap();
        assert!(banner(s).await.starts_with("SSH-2.0-"));
    }
    assert_eq!(t.stats().total.load(Ordering::Relaxed), 3);
    assert!(t.stats().received.load(Ordering::Relaxed) > 0);

    // Same port again: plain-language error.
    let e = c
        .start_forward(ForwardSpec {
            bind_port: t.bound_port(),
            target_host: "127.0.0.1".into(),
            target_port: 22,
            ..Default::default()
        })
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("already in use"), "{e}");

    // Unreachable target: counted as failed, the tunnel keeps running.
    let bad = c
        .start_forward(ForwardSpec {
            target_host: "127.0.0.1".into(),
            target_port: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", bad.bound_port()))
        .await
        .unwrap();
    let mut b = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut b))
        .await
        .unwrap()
        .unwrap_or(0);
    assert_eq!(n, 0);
    assert_eq!(bad.stats().failed.load(Ordering::Relaxed), 1);
    let msg = bad.stats().last_error.lock().unwrap().clone().unwrap();
    assert!(msg.contains("127.0.0.1:1"), "{msg}");

    let port = t.bound_port();
    t.stop().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn dynamic_forward_is_a_socks5_proxy() {
    let Some(c) = connect().await else { return };
    let t = c
        .start_forward(ForwardSpec {
            kind: ForwardKind::Dynamic,
            ..Default::default()
        })
        .await
        .unwrap();
    // Our own SOCKS5 client, through the tunnel, to the server's sshd.
    let mut s = TcpStream::connect(("127.0.0.1", t.bound_port()))
        .await
        .unwrap();
    let p = ProxyOptions {
        kind: ProxyKind::Socks5,
        host: "127.0.0.1".into(),
        port: t.bound_port(),
        username: None,
        password: None,
    };
    sshx_core::proxy::handshake(&mut s, &p, "localhost", 22)
        .await
        .unwrap();
    assert!(banner(s).await.starts_with("SSH-2.0-"));

    // A refused target gets a SOCKS failure reply.
    let mut s = TcpStream::connect(("127.0.0.1", t.bound_port()))
        .await
        .unwrap();
    let e = sshx_core::proxy::handshake(&mut s, &p, "127.0.0.1", 1)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("refused"), "{e}");
}

#[tokio::test]
async fn remote_forward_connects_back_to_this_computer() {
    let Some(c) = connect().await else { return };
    // An echo server on this computer: "ping" -> "PING".
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 4];
                if s.read_exact(&mut b).await.is_ok() {
                    let _ = s.write_all(&b.to_ascii_uppercase()).await;
                }
            });
        }
    });
    // Pick a server port from the test's pid so parallel runs don't clash.
    let server_port = 20000 + (std::process::id() % 20000) as u16;
    let t = c
        .start_forward(ForwardSpec {
            kind: ForwardKind::Remote,
            bind_host: "127.0.0.1".into(),
            bind_port: server_port,
            target_host: "127.0.0.1".into(),
            target_port: echo_port,
        })
        .await
        .unwrap();
    assert_eq!(t.bound_port(), server_port);
    let cmd = format!("exec 3<>/dev/tcp/127.0.0.1/{server_port}; printf ping >&3; head -c 4 <&3");
    let out = c.exec(&format!("bash -c '{cmd}'")).await.unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "PING");
    assert_eq!(t.stats().total.load(Ordering::Relaxed), 1);

    // The same port twice is refused by the server, in plain language.
    let e = c
        .start_forward(t.spec().clone())
        .await
        .err()
        .expect("second bind should fail");
    assert!(e.to_string().contains("refused to listen"), "{e}");

    t.stop().await;
    let out = c
        .exec(&format!(
            "bash -c 'exec 3<>/dev/tcp/127.0.0.1/{server_port}' 2>&1; echo rc=$?"
        ))
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("rc=1"));
}
