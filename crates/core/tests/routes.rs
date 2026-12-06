//! Jump hosts (ProxyJump chains) and SOCKS5 / HTTP CONNECT proxies against
//! the Docker test server. Inside the container sshd listens on 22 (modern)
//! and 2222 (legacy-only); the proxies on 1080 / 8888 reach those.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::proxy::{ProxyKind, ProxyOptions};
use sshx_core::*;
use tokio::net::TcpStream;

fn host() -> String {
    std::env::var("SSHX_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

async fn missing(port: u16) -> bool {
    let up = tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect((host().as_str(), port)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    if !up {
        if std::env::var("SSHX_REQUIRE_IT").as_deref() == Ok("1") {
            panic!("test server port {port} not reachable");
        }
        eprintln!("SKIP: test server port {port} not reachable");
    }
    !up
}

/// Records which host:port each verified key belonged to.
struct Recorder(std::sync::Mutex<Vec<String>>);

#[async_trait]
impl HostKeyVerifier for Recorder {
    async fn verify(&self, k: &HostKeyInfo) -> HostKeyDecision {
        self.0
            .lock()
            .unwrap()
            .push(format!("{}:{}", k.host, k.port));
        HostKeyDecision::AcceptOnce
    }
}

fn opts(h: &str, port: u16) -> ConnectOptions {
    let mut o = ConnectOptions::new(h, port, "tester");
    o.auth = vec![AuthMethod::Password(SecretString::from(
        "testpass".to_owned(),
    ))];
    o.connect_timeout = Duration::from_secs(10);
    o
}

async fn echo(c: &Connection) -> String {
    let out = c.exec("echo via-$SSH_CONNECTION").await.unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn jump_chain_two_hops_with_own_host_key_checks() {
    if missing(2221).await {
        return;
    }
    let seen = Arc::new(Recorder(Default::default()));
    let hop1 = Arc::new(
        Connection::connect(opts(&host(), 2221), seen.clone(), Arc::new(NoPrompter))
            .await
            .unwrap(),
    );
    // Second hop: the container's own sshd, reached from hop 1.
    let hop2 = Arc::new(
        Connection::connect_via(
            opts("127.0.0.1", 22),
            Some(hop1.clone()),
            seen.clone(),
            Arc::new(NoPrompter),
        )
        .await
        .unwrap(),
    );
    // Target: the legacy-only server, from hop 2.
    let mut t = opts("127.0.0.1", 2222);
    t.algorithms = AlgorithmProfile::Legacy;
    let target = Connection::connect_via(t, Some(hop2.clone()), seen.clone(), Arc::new(NoPrompter))
        .await
        .unwrap();
    assert!(
        echo(&target).await.starts_with("via-127.0.0.1"),
        "the target sees a loopback client"
    );
    assert_eq!(
        target.route(),
        format!("{}:2221 → 127.0.0.1:22 → 127.0.0.1:2222", host())
    );
    assert_eq!(
        *seen.0.lock().unwrap(),
        vec![
            format!("{}:2221", host()),
            "127.0.0.1:22".to_owned(),
            "127.0.0.1:2222".to_owned()
        ],
        "every hop's host key is checked under its own name"
    );
    // SFTP works through the chain too.
    let fs = target.browse().await.unwrap();
    assert!(
        fs.list("/srv/fixtures")
            .await
            .unwrap()
            .iter()
            .any(|e| e.name == "hello.txt")
    );

    // Closing the target closes the hops nothing else uses.
    drop(hop2);
    drop(hop1);
    let first = Arc::downgrade(target.via().unwrap().via().unwrap());
    target.disconnect().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !first.upgrade().unwrap().is_closed() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("jump hosts were not closed");
}

#[tokio::test]
async fn jump_to_unreachable_port_is_explained() {
    if missing(2221).await {
        return;
    }
    let hop = Arc::new(
        Connection::connect(
            opts(&host(), 2221),
            Arc::new(Recorder(Default::default())),
            Arc::new(NoPrompter),
        )
        .await
        .unwrap(),
    );
    let e = Connection::connect_via(
        opts("127.0.0.1", 9),
        Some(hop),
        Arc::new(Recorder(Default::default())),
        Arc::new(NoPrompter),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        e.to_string(),
        format!(
            "Could not reach 127.0.0.1:9 through the jump host {}",
            host()
        )
    );
}

fn proxied(kind: ProxyKind, port: u16, password: &str) -> ConnectOptions {
    let mut o = opts("127.0.0.1", 22); // as seen from the proxy, inside the container
    o.proxy = Some(ProxyOptions {
        kind,
        host: host(),
        port,
        username: Some("proxyuser".into()),
        password: Some(SecretString::from(password.to_owned())),
    });
    o
}

async fn through_proxy(kind: ProxyKind, port: u16) {
    let c = Connection::connect(
        proxied(kind, port, "proxypass"),
        Arc::new(Recorder(Default::default())),
        Arc::new(NoPrompter),
    )
    .await
    .unwrap();
    assert!(echo(&c).await.starts_with("via-127.0.0.1"));
    let e = Connection::connect(
        proxied(kind, port, "wrong"),
        Arc::new(Recorder(Default::default())),
        Arc::new(NoPrompter),
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(e, Error::Proxy(_)), "{e:?}");
    assert!(
        e.to_string().contains("rejected the user name or password"),
        "{e}"
    );
}

#[tokio::test]
async fn socks5_proxy_with_password() {
    if missing(1080).await {
        return;
    }
    through_proxy(ProxyKind::Socks5, 1080).await;
}

#[tokio::test]
async fn http_connect_proxy_with_password() {
    if missing(8888).await {
        return;
    }
    through_proxy(ProxyKind::Http, 8888).await;
}
