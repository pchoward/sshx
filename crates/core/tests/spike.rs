//! Phase 1 gate: integration tests against the Docker test server
//! (`docker compose -f tests/docker/compose.yml up -d --build`).
//!
//! If the server is not reachable the tests are skipped, unless
//! `SSHX_REQUIRE_IT=1` (set in CI), which turns a missing server into a failure.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MODERN: u16 = 2221;
const LEGACY: u16 = 2222;
const SCP_ONLY: u16 = 2223;

fn host() -> String {
    std::env::var("SSHX_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

fn key(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/docker/keys")
        .join(name)
}

fn secret(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

/// Skip (return true) when the test server is down, unless CI requires it.
async fn server_missing(port: u16) -> bool {
    let up = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect((host().as_str(), port)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    if !up {
        if std::env::var("SSHX_REQUIRE_IT").as_deref() == Ok("1") {
            panic!("test SSH server not reachable on port {port}");
        }
        eprintln!("SKIP: test SSH server not reachable on port {port}");
    }
    !up
}

/// Accepts any host key, remembering what it saw (trust-on-first-use for tests).
#[derive(Default)]
struct RecordingVerifier(Mutex<Vec<HostKeyInfo>>);

#[async_trait]
impl HostKeyVerifier for RecordingVerifier {
    async fn verify(&self, info: &HostKeyInfo) -> HostKeyDecision {
        self.0.lock().unwrap().push(info.clone());
        HostKeyDecision::AcceptOnce
    }
}

/// Scripted answers, recording every prompt it was shown.
#[derive(Default)]
struct ScriptedPrompter {
    password: Option<String>,
    totp_secret: Option<Vec<u8>>,
    passphrase: Option<String>,
    seen: Mutex<Vec<String>>,
}

#[async_trait]
impl Prompter for ScriptedPrompter {
    async fn keyboard_interactive(&self, req: &KbdInteractiveRequest) -> Option<Vec<SecretString>> {
        let mut out = Vec::new();
        for (prompt, _echo) in &req.prompts {
            self.seen.lock().unwrap().push(prompt.clone());
            let p = prompt.to_lowercase();
            if p.contains("verification code") {
                let secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                let code = totp_lite::totp_custom::<totp_lite::Sha1>(
                    30,
                    6,
                    self.totp_secret.as_ref()?,
                    secs,
                );
                out.push(secret(&code));
            } else if p.contains("password") {
                out.push(secret(self.password.as_ref()?));
            } else {
                return None;
            }
        }
        Some(out)
    }

    async fn key_passphrase(&self, key_path: &str, _attempt: u32) -> Option<SecretString> {
        self.seen
            .lock()
            .unwrap()
            .push(format!("passphrase:{key_path}"));
        self.passphrase.as_deref().map(secret)
    }
}

async fn connect(port: u16, user: &str, auth: Vec<AuthMethod>) -> Result<Connection> {
    connect_with(
        port,
        user,
        auth,
        AlgorithmProfile::Modern,
        Arc::new(NoPrompter),
    )
    .await
}

async fn connect_with(
    port: u16,
    user: &str,
    auth: Vec<AuthMethod>,
    algorithms: AlgorithmProfile,
    prompter: Arc<dyn Prompter>,
) -> Result<Connection> {
    let mut opts = ConnectOptions::new(host(), port, user);
    opts.auth = auth;
    opts.algorithms = algorithms;
    Connection::connect(opts, Arc::new(RecordingVerifier::default()), prompter).await
}

async fn whoami(conn: &Connection) -> String {
    let out = conn.exec("whoami").await.expect("exec");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Read shell output until `needle` appears (or time out).
async fn read_until(shell: &mut Shell, needle: &str) -> String {
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !buf.contains(needle) {
        let ev = tokio::time::timeout_at(deadline, shell.next_event())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}; got: {buf}"));
        match ev {
            ShellEvent::Output(d) => buf.push_str(&String::from_utf8_lossy(&d)),
            ShellEvent::ExitStatus(_) | ShellEvent::Closed => panic!("shell closed; got: {buf}"),
        }
    }
    buf
}

// ---------------------------------------------------------------------------
// (a) shell + SFTP on the same connection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shell_and_sftp_share_one_connection() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(
        MODERN,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .expect("connect");

    let mut shell = conn.open_shell(PtyOptions::default()).await.expect("shell");
    // Arithmetic so the echoed command line itself doesn't match.
    shell
        .write(b"cd /tmp && echo \"MARK_$((40+2)) $SSH_CONNECTION\"\n")
        .await
        .unwrap();
    let out = read_until(&mut shell, "MARK_42 ").await;
    let shell_conn = out
        .lines()
        .find_map(|l| l.split("MARK_42 ").nth(1))
        .unwrap()
        .trim()
        .to_owned();

    // While the shell is live: SFTP on the same handle.
    let sftp = conn.sftp().await.expect("sftp");
    let home = sftp.canonicalize(".").await.unwrap();
    assert_eq!(home, "/home/tester");
    let mut f = sftp.create("/tmp/sshx-spike.txt").await.unwrap();
    f.write_all(b"written over sftp").await.unwrap();
    f.shutdown().await.unwrap();

    // The shell (still open) sees the file SFTP wrote.
    shell
        .write(b"cat /tmp/sshx-spike.txt; echo; echo DONE_$((1+1))\n")
        .await
        .unwrap();
    let out = read_until(&mut shell, "DONE_2").await;
    assert!(out.contains("written over sftp"), "{out}");

    // Same SFTP session is reused, and reading back works.
    let sftp2 = conn.sftp().await.unwrap();
    assert!(Arc::ptr_eq(&sftp, &sftp2));
    let mut s = String::new();
    sftp2
        .open("/tmp/sshx-spike.txt")
        .await
        .unwrap()
        .read_to_string(&mut s)
        .await
        .unwrap();
    assert_eq!(s, "written over sftp");

    // An exec channel reports the same client address+port as the shell:
    // one TCP connection, one login.
    let exec = conn.exec("echo $SSH_CONNECTION").await.unwrap();
    assert_eq!(String::from_utf8_lossy(&exec.stdout).trim(), shell_conn);

    // Several SFTP channels can coexist (bulk transfer channel).
    let extra = conn.open_sftp_session().await.unwrap();
    assert_eq!(extra.canonicalize(".").await.unwrap(), "/home/tester");

    shell.close().await.unwrap();
    conn.disconnect().await.unwrap();
}

// ---------------------------------------------------------------------------
// (b) authentication methods
// ---------------------------------------------------------------------------

#[tokio::test]
async fn password_auth_and_wrong_password() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(
        MODERN,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .unwrap();
    assert_eq!(whoami(&conn).await, "tester");

    let err = connect(
        MODERN,
        "tester",
        vec![AuthMethod::Password(secret("wrong"))],
    )
    .await
    .err()
    .expect("must fail");
    assert!(matches!(err, Error::AuthFailed { .. }), "{err:?}");
    assert!(err.to_string().starts_with("Authentication failed"));
}

#[cfg(unix)]
#[tokio::test]
async fn missing_agent_falls_through_to_next_method() {
    if server_missing(MODERN).await {
        return;
    }
    let gone = AgentSource::UnixSocket("/nonexistent/sshx-agent.sock".into());
    let conn = connect(
        MODERN,
        "tester",
        vec![
            AuthMethod::Agent(gone.clone()),
            AuthMethod::Password(secret("testpass")),
        ],
    )
    .await
    .unwrap();
    assert_eq!(whoami(&conn).await, "tester");

    // On its own, the agent error is reported as such.
    let err = connect(MODERN, "tester", vec![AuthMethod::Agent(gone)])
        .await
        .err()
        .expect("must fail");
    assert!(matches!(err, Error::Agent(_)), "{err:?}");
}

#[tokio::test]
async fn private_key_formats() {
    if server_missing(MODERN).await {
        return;
    }
    // (file, passphrase given up front)
    let cases: &[(&str, Option<&str>)] = &[
        ("id_ed25519", None),
        ("id_rsa", None),
        ("id_rsa_pem", None), // PEM / PKCS#1
        ("id_ecdsa", None),
        ("id_ed25519_enc", Some("test-passphrase")),
        ("id_ed25519.v3.ppk", None),                      // PuTTY v3
        ("id_rsa.v2.ppk", None),                          // PuTTY v2
        ("id_rsa_enc.v3.ppk", Some("test-passphrase")),   // v3 + Argon2
        ("id_ecdsa_enc.v2.ppk", Some("test-passphrase")), // v2 + AES
    ];
    let mut failures = Vec::new();
    for (file, pass) in cases {
        let auth = vec![AuthMethod::PrivateKey {
            path: key(file),
            passphrase: pass.map(secret),
        }];
        match connect(MODERN, "tester", auth).await {
            Ok(c) => assert_eq!(whoami(&c).await, "tester"),
            Err(e) => failures.push(format!("{file}: {e} ({e:?})")),
        }
    }
    assert!(
        failures.is_empty(),
        "key formats failed:\n{}",
        failures.join("\n")
    );
}

#[tokio::test]
async fn encrypted_key_asks_prompter() {
    if server_missing(MODERN).await {
        return;
    }
    let prompter = Arc::new(ScriptedPrompter {
        passphrase: Some("test-passphrase".into()),
        ..Default::default()
    });
    let auth = vec![AuthMethod::PrivateKey {
        path: key("id_ed25519_enc"),
        passphrase: None,
    }];
    let conn = connect_with(
        MODERN,
        "tester",
        auth,
        AlgorithmProfile::Modern,
        prompter.clone(),
    )
    .await
    .unwrap();
    assert_eq!(whoami(&conn).await, "tester");
    assert!(prompter.seen.lock().unwrap()[0].starts_with("passphrase:"));
}

#[cfg(unix)]
#[tokio::test]
async fn agent_auth_unix_socket() {
    if server_missing(MODERN).await {
        return;
    }
    let Ok(_) = std::process::Command::new("ssh-agent").arg("-h").output() else {
        eprintln!("SKIP: ssh-agent not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("sshx-agent-{}", std::process::id()));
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
    // ssh-add refuses keys with open permissions
    let k = dir.join("id_ed25519");
    std::fs::copy(key("id_ed25519"), &k).unwrap();
    std::fs::set_permissions(&k, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let added = std::process::Command::new("ssh-add")
        .arg(&k)
        .env("SSH_AUTH_SOCK", &sock)
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );

    let src = AgentSource::UnixSocket(sock.clone());
    let ids = sshx_core::auth::agent_identities(&src).await.unwrap();
    assert_eq!(ids.len(), 1);

    let res = connect(MODERN, "tester", vec![AuthMethod::Agent(src)]).await;
    let _ = agent.kill();
    let _ = agent.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let conn = res.expect("agent auth");
    assert_eq!(whoami(&conn).await, "tester");
}

#[tokio::test]
async fn keyboard_interactive_prompts_user() {
    if server_missing(MODERN).await {
        return;
    }
    let prompter = Arc::new(ScriptedPrompter {
        password: Some("testpass".into()),
        ..Default::default()
    });
    let conn = connect_with(
        MODERN,
        "tester",
        vec![AuthMethod::KeyboardInteractive],
        AlgorithmProfile::Modern,
        prompter.clone(),
    )
    .await
    .unwrap();
    assert_eq!(whoami(&conn).await, "tester");
    let seen = prompter.seen.lock().unwrap().clone();
    assert!(
        seen.iter().any(|p| p.to_lowercase().contains("password")),
        "{seen:?}"
    );
}

#[tokio::test]
async fn keyboard_interactive_uses_saved_password() {
    if server_missing(MODERN).await {
        return;
    }
    // Kbd-interactive first: the PAM "Password:" prompt is answered from the
    // saved password without bothering the user.
    let prompter = Arc::new(ScriptedPrompter::default());
    let conn = connect_with(
        MODERN,
        "tester",
        vec![
            AuthMethod::KeyboardInteractive,
            AuthMethod::Password(secret("testpass")),
        ],
        AlgorithmProfile::Modern,
        prompter.clone(),
    )
    .await
    .unwrap();
    assert_eq!(whoami(&conn).await, "tester");
    assert!(prompter.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn mfa_two_prompts_password_and_totp() {
    if server_missing(MODERN).await {
        return;
    }
    let prompter = Arc::new(ScriptedPrompter {
        password: Some("mfapass".into()),
        // base32 JBSWY3DPEHPK3PXP
        totp_secret: Some(b"Hello!\xde\xad\xbe\xef".to_vec()),
        ..Default::default()
    });
    let conn = connect_with(
        MODERN,
        "mfauser",
        vec![AuthMethod::KeyboardInteractive],
        AlgorithmProfile::Modern,
        prompter.clone(),
    )
    .await
    .expect("MFA login");
    assert_eq!(whoami(&conn).await, "mfauser");
    let seen = prompter.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|p| p.to_lowercase().contains("verification code")),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|p| p.to_lowercase().contains("password")),
        "{seen:?}"
    );
}

// ---------------------------------------------------------------------------
// (c) legacy-only server
// ---------------------------------------------------------------------------

#[tokio::test]
async fn legacy_only_server() {
    if server_missing(LEGACY).await {
        return;
    }
    // Modern profile must NOT connect (no silent downgrade)...
    let err = connect(
        LEGACY,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .err()
    .expect("modern profile must refuse legacy-only server");
    assert!(matches!(err, Error::Ssh(_)), "{err:?}");

    // ...the opt-in legacy profile does, for password, RSA key (ssh-rsa/SHA-1), shell and SFTP.
    for auth in [
        AuthMethod::Password(secret("testpass")),
        AuthMethod::PrivateKey {
            path: key("id_rsa"),
            passphrase: None,
        },
    ] {
        let conn = connect_with(
            LEGACY,
            "tester",
            vec![auth],
            AlgorithmProfile::Legacy,
            Arc::new(NoPrompter),
        )
        .await
        .expect("legacy connect");
        assert_eq!(conn.host_key().algorithm, "ssh-rsa");
        assert_eq!(whoami(&conn).await, "tester");
        let mut shell = conn.open_shell(PtyOptions::default()).await.unwrap();
        shell.write(b"echo LEG_$((3*3))\n").await.unwrap();
        read_until(&mut shell, "LEG_9").await;
        assert_eq!(
            conn.sftp().await.unwrap().canonicalize(".").await.unwrap(),
            "/home/tester"
        );
    }
}

// ---------------------------------------------------------------------------
// host keys and SCP-only servers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn negotiated_algorithms_are_reported() {
    if server_missing(MODERN).await || server_missing(LEGACY).await {
        return;
    }
    let conn = connect(
        MODERN,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .unwrap();
    let n = conn.negotiated().expect("modern").clone();
    assert!(
        n.kex.contains("curve25519") || n.kex.contains("mlkem"),
        "{n:?}"
    );
    assert_eq!(n.host_key, "ssh-ed25519", "{n:?}");
    assert!(!n.cipher.contains("cbc"), "{n:?}");

    let conn = connect_with(
        LEGACY,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
        AlgorithmProfile::Legacy,
        Arc::new(NoPrompter),
    )
    .await
    .unwrap();
    let n = conn.negotiated().expect("legacy");
    assert_eq!(n.kex, "diffie-hellman-group14-sha1", "{n:?}");
    assert!(n.cipher.ends_with("-cbc"), "{n:?}");
    assert_eq!(n.mac, "hmac-sha1", "{n:?}");
}

#[tokio::test]
async fn host_key_rejection_blocks_connection() {
    if server_missing(MODERN).await {
        return;
    }
    let mut opts = ConnectOptions::new(host(), MODERN, "tester");
    opts.auth = vec![AuthMethod::Password(secret("testpass"))];
    let verifier = Arc::new(PinnedFingerprints(vec!["SHA256:not-the-real-key".into()]));
    let err = Connection::connect(opts, verifier, Arc::new(NoPrompter))
        .await
        .err()
        .expect("must be rejected");
    assert!(matches!(err, Error::HostKeyRejected), "{err:?}");
}

#[tokio::test]
async fn host_key_fingerprint_matches_openssh_format() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(
        MODERN,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .unwrap();
    let hk = conn.host_key();
    assert!(
        hk.fingerprint_sha256.starts_with("SHA256:"),
        "{}",
        hk.fingerprint_sha256
    );
    // pinning the observed fingerprint is accepted
    let mut opts = ConnectOptions::new(host(), MODERN, "tester");
    opts.auth = vec![AuthMethod::Password(secret("testpass"))];
    let pinned = Arc::new(PinnedFingerprints(vec![hk.fingerprint_sha256.clone()]));
    Connection::connect(opts, pinned, Arc::new(NoPrompter))
        .await
        .unwrap();
}

#[tokio::test]
async fn server_without_sftp_reports_no_sftp() {
    if server_missing(SCP_ONLY).await {
        return;
    }
    let conn = connect(
        SCP_ONLY,
        "tester",
        vec![AuthMethod::Password(secret("testpass"))],
    )
    .await
    .unwrap();
    let err = conn.sftp().await.err().expect("no sftp subsystem");
    assert!(matches!(err, Error::NoSftp), "{err:?}");
    // the connection survives the failed subsystem request
    assert_eq!(whoami(&conn).await, "tester");
}

#[tokio::test]
async fn ask_password_retries_then_succeeds() {
    if server_missing(MODERN).await {
        return;
    }
    struct P(Mutex<u32>);
    #[async_trait]
    impl Prompter for P {
        async fn keyboard_interactive(
            &self,
            _: &KbdInteractiveRequest,
        ) -> Option<Vec<SecretString>> {
            None
        }
        async fn key_passphrase(&self, _: &str, _: u32) -> Option<SecretString> {
            None
        }
        async fn password(&self, who: &str, attempt: u32) -> Option<SecretString> {
            assert!(who.starts_with("tester@"));
            *self.0.lock().unwrap() = attempt;
            Some(secret(if attempt == 1 { "typo" } else { "testpass" }))
        }
    }
    // Plain password auth, and PAM's keyboard-interactive "Password:" prompt,
    // which must be routed to the same password dialog (not the generic one).
    for methods in [
        vec![AuthMethod::AskPassword],
        vec![AuthMethod::KeyboardInteractive, AuthMethod::AskPassword],
    ] {
        let p = Arc::new(P(Mutex::new(0)));
        let conn = connect_with(
            MODERN,
            "tester",
            methods,
            AlgorithmProfile::Modern,
            p.clone(),
        )
        .await
        .unwrap();
        assert_eq!(whoami(&conn).await, "tester");
        assert_eq!(*p.0.lock().unwrap(), 2);
    }
}
