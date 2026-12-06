//! Agent authentication against an in-process russh server, so it also runs
//! on CI runners that can't start the Docker test server (Windows).
//!
//! - Unix: starts a private `ssh-agent` (skipped if not installed).
//! - Windows: `SSHX_TEST_WINDOWS_AGENT=1` tests the OpenSSH agent pipe and
//!   `SSHX_TEST_PAGEANT=1` tests Pageant; CI loads `tests/docker/keys/id_ed25519`
//!   (or its .ppk) into each first.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use russh::keys::PublicKey;
use russh::server::{self, Auth, VerifiedPublicKey};
use sshx_core::*;

fn key(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/docker/keys")
        .join(name)
}

struct AcceptAll;
#[async_trait]
impl HostKeyVerifier for AcceptAll {
    async fn verify(&self, _: &HostKeyInfo) -> HostKeyDecision {
        HostKeyDecision::AcceptOnce
    }
}

#[derive(Clone)]
struct TestServer {
    allowed: PublicKey,
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if user == "tester" && key.public_key.key_data() == self.allowed.key_data() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }
}

/// Start a one-connection server on 127.0.0.1; returns its port.
async fn start_server() -> u16 {
    let host_key =
        russh::keys::decode_secret_key(&std::fs::read_to_string(key("id_ecdsa")).unwrap(), None)
            .unwrap();
    let allowed = russh::keys::load_public_key(key("id_ed25519.pub")).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let session = server::run_stream(config, sock, TestServer { allowed })
            .await
            .unwrap();
        let _ = session.await;
    });
    port
}

async fn login_with(src: AgentSource) {
    let port = start_server().await;
    let mut opts = ConnectOptions::new("127.0.0.1", port, "tester");
    opts.auth = vec![AuthMethod::Agent(src)];
    let conn = Connection::connect(opts, Arc::new(AcceptAll), Arc::new(NoPrompter))
        .await
        .expect("agent login");
    assert!(!conn.is_closed());
}

#[cfg(unix)]
#[tokio::test]
async fn unix_ssh_agent() {
    use std::time::Duration;
    if std::process::Command::new("ssh-agent")
        .arg("-h")
        .output()
        .is_err()
    {
        eprintln!("SKIP: ssh-agent not installed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("sshx-agent-inproc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("agent.sock");
    let mut agent = std::process::Command::new("ssh-agent")
        .args(["-D", "-a"])
        .arg(&sock)
        .spawn()
        .unwrap();
    for _ in 0..50 {
        if sock.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let k = dir.join("id_ed25519");
    std::fs::copy(key("id_ed25519"), &k).unwrap();
    std::fs::set_permissions(&k, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let ok = std::process::Command::new("ssh-add")
        .arg(&k)
        .env("SSH_AUTH_SOCK", &sock)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    login_with(AgentSource::UnixSocket(sock)).await;
    let _ = agent.kill();
    let _ = agent.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_openssh_agent() {
    if std::env::var("SSHX_TEST_WINDOWS_AGENT").as_deref() != Ok("1") {
        eprintln!("SKIP: set SSHX_TEST_WINDOWS_AGENT=1 with the test key loaded");
        return;
    }
    login_with(AgentSource::WindowsOpenSsh).await;
}

#[cfg(windows)]
#[tokio::test]
async fn pageant() {
    if std::env::var("SSHX_TEST_PAGEANT").as_deref() != Ok("1") {
        eprintln!("SKIP: set SSHX_TEST_PAGEANT=1 with Pageant running and the test key loaded");
        return;
    }
    login_with(AgentSource::Pageant).await;
}
