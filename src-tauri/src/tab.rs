//! One task per terminal tab: connect, authenticate, then pump terminal I/O.
//! Each tab is independent, so a hung server only stalls its own tab.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine;
use secrecy::SecretString;
use sshx_core::cwd::{OscCwdParser, TAB_ENV};
use sshx_core::fs::posix;
use sshx_core::known_hosts::{KnownHosts, KnownHostsVerifier};
use sshx_core::logger::{SessionLogger, expand_tokens};
use sshx_core::secrets::{SecretKind, secret_key};
use sshx_core::sessions::SessionConfig;
use sshx_core::{AgentSource, AuthMethod, ConnectOptions, Connection, PtyOptions, ShellEvent};
use tauri::ipc::Channel;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Duration, Instant};

use crate::events::{ConnInfo, ConnectRequest, TabEvent, TabKind, TabState};
use crate::prompts::TabPrompter;
use crate::state::{AppState, Lease};

pub enum TabCmd {
    Input(Vec<u8>),
    Resize(u32, u32),
    ToggleLog(oneshot::Sender<Option<String>>),
    /// Probe the shell's working directory now (falls back to the last known).
    Cwd(oneshot::Sender<Option<String>>),
    /// Probe the cwd after each command so linked SFTP tabs can follow it.
    Follow(bool),
    Close,
}

struct Target {
    cfg: SessionConfig,
    /// false for quick connect
    saved: bool,
}

fn resolve(state: &AppState, req: &ConnectRequest) -> Result<Target, String> {
    if let Some(id) = req.session_id {
        let tree = state.sessions.load().map_err(|e| e.to_string())?;
        let cfg = tree
            .find_session(id)
            .cloned()
            .ok_or_else(|| "This session no longer exists".to_string())?;
        Ok(Target { cfg, saved: true })
    } else if let Some(q) = &req.quick {
        Ok(Target {
            cfg: SessionConfig {
                name: q.host.clone(),
                host: q.host.clone(),
                port: q.port,
                username: q.username.clone(),
                ..Default::default()
            },
            saved: false,
        })
    } else {
        Err("Nothing to connect to".into())
    }
}

fn auth_methods(state: &AppState, t: &Target) -> Vec<AuthMethod> {
    let a = &t.cfg.auth;
    let secret = |kind| -> Option<SecretString> {
        if !t.saved {
            return None;
        }
        state
            .secrets
            .get(&secret_key(t.cfg.id, kind))
            .ok()
            .flatten()
    };
    let mut m = Vec::new();
    if a.agent {
        m.push(AuthMethod::Agent(AgentSource::Default));
    }
    if let Some(path) = a.key_path.as_ref().filter(|p| !p.trim().is_empty()) {
        m.push(AuthMethod::PrivateKey {
            path: PathBuf::from(path),
            passphrase: secret(SecretKind::KeyPassphrase),
        });
    }
    let saved_pw = secret(SecretKind::Password);
    if a.keyboard_interactive {
        // first, so PAM servers get the saved password through kbd-interactive
        m.push(AuthMethod::KeyboardInteractive);
    }
    if a.password {
        m.push(match saved_pw {
            Some(p) => AuthMethod::Password(p),
            None => AuthMethod::AskPassword,
        });
    }
    if m.is_empty() {
        m.push(AuthMethod::AskPassword);
    }
    m
}

fn send(ch: &Channel<TabEvent>, ev: TabEvent) -> bool {
    ch.send(ev).is_ok()
}

fn error_event(e: &sshx_core::Error) -> TabEvent {
    let mut detail = format!("{e:?}");
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        detail.push_str(&format!("\ncaused by: {s}"));
        src = s.source();
    }
    TabEvent::Error {
        message: e.to_string(),
        detail,
    }
}

fn fail(ch: &Channel<TabEvent>, message: String, detail: String) {
    send(ch, TabEvent::Error { message, detail });
    send(
        ch,
        TabEvent::State {
            state: TabState::Failed,
        },
    );
}

pub async fn run(
    state: Arc<AppState>,
    req: ConnectRequest,
    ch: Channel<TabEvent>,
    mut cmds: mpsc::UnboundedReceiver<TabCmd>,
) {
    send(
        &ch,
        TabEvent::State {
            state: TabState::Connecting,
        },
    );
    let Some((lease, cfg)) = establish(&state, &req, &ch, &mut cmds).await else {
        return;
    };
    let ok = match req.kind {
        TabKind::Terminal => run_terminal(&state, &req, &ch, &mut cmds, &lease, &cfg).await,
        TabKind::Sftp => run_sftp(&ch, &mut cmds, &lease).await,
    };
    drop(lease);
    if ok {
        send(
            &ch,
            TabEvent::State {
                state: TabState::Disconnected,
            },
        );
    }
}

/// Log in (or take a lease on a live connection) and report `Connected`.
async fn establish(
    state: &Arc<AppState>,
    req: &ConnectRequest,
    ch: &Channel<TabEvent>,
    cmds: &mut mpsc::UnboundedReceiver<TabCmd>,
) -> Option<(Lease, SessionConfig)> {
    if let Some(conn_id) = &req.conn_id {
        let Some(lease) = Lease::reuse(state, conn_id) else {
            fail(ch, "The connection is closed".into(), String::new());
            return None;
        };
        // Settings of the session the connection was opened for.
        let cfg = lease
            .info
            .session_id
            .and_then(|id| state.sessions.load().ok()?.find_session(id).cloned())
            .unwrap_or_else(|| SessionConfig {
                host: lease.info.host.clone(),
                port: lease.info.port,
                username: lease.info.username.clone(),
                ..Default::default()
            });
        send(ch, TabEvent::Connected(lease.info.clone()));
        return Some((lease, cfg));
    }

    let target = match resolve(state, req) {
        Ok(t) => t,
        Err(message) => {
            fail(ch, message, String::new());
            return None;
        }
    };
    let cfg = target.cfg.clone();
    let prompter = Arc::new(TabPrompter {
        broker: state.broker.clone(),
        tab_id: req.tab_id.clone(),
        session_id: target.saved.then_some(cfg.id),
        keychain_available: state.keychain_available(),
        to_save: Mutex::new(Vec::new()),
    });
    let verifier = Arc::new(KnownHostsVerifier {
        store: KnownHosts::with_openssh(state.data_dir.join("known_hosts")),
        ui: prompter.clone(),
    });
    let mut opts = ConnectOptions::new(cfg.host.clone(), cfg.port, cfg.username.clone());
    opts.auth = auth_methods(state, &target);
    opts.algorithms = cfg.algorithm_profile();
    opts.keepalive_interval =
        (cfg.keepalive_secs > 0).then(|| std::time::Duration::from_secs(cfg.keepalive_secs.into()));

    send(
        ch,
        TabEvent::State {
            state: TabState::Authenticating,
        },
    );
    // Closing the tab while connecting cancels the attempt.
    let connect = Connection::connect(opts, verifier, prompter.clone());
    let conn = tokio::select! {
        r = connect => r,
        _ = wait_close(cmds) => {
            state.broker.cancel_tab(&req.tab_id);
            send(ch, TabEvent::State { state: TabState::Disconnected });
            return None;
        }
    };
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            state.broker.cancel_tab(&req.tab_id);
            send(ch, error_event(&e));
            send(
                ch,
                TabEvent::State {
                    state: TabState::Failed,
                },
            );
            return None;
        }
    };
    prompter.save_pending(state.secrets.as_ref());

    let hk = conn.host_key();
    let neg = conn.negotiated();
    let info = ConnInfo {
        conn_id: uuid::Uuid::new_v4().to_string(),
        host: cfg.host.clone(),
        port: cfg.port,
        username: cfg.username.clone(),
        host_key_algorithm: hk.algorithm.clone(),
        host_key_fingerprint: hk.fingerprint_sha256.clone(),
        legacy_algorithms: cfg.legacy_algorithms,
        kex: neg.map(|n| n.kex.clone()),
        cipher: neg.map(|n| n.cipher.clone()),
        mac: neg.filter(|n| !n.is_aead()).map(|n| n.mac.clone()),
        keepalive_secs: cfg.keepalive_secs,
        session_id: target.saved.then_some(cfg.id),
    };
    send(ch, TabEvent::Connected(info.clone()));
    Some((Lease::register(state, conn, info), cfg))
}

/// File browser tab: opens the browse channel, then just holds the lease
/// (file commands go through `files.rs` by connection id).
async fn run_sftp(
    ch: &Channel<TabEvent>,
    cmds: &mut mpsc::UnboundedReceiver<TabCmd>,
    lease: &Lease,
) -> bool {
    if let Err(e) = lease.conn.browse().await {
        send(ch, error_event(&e));
        send(
            ch,
            TabEvent::State {
                state: TabState::Failed,
            },
        );
        return false;
    }
    send(
        ch,
        TabEvent::State {
            state: TabState::Connected,
        },
    );
    tokio::select! {
        _ = wait_close(cmds) => {}
        _ = closed(&lease.conn) => {}
    }
    true
}

/// Resolves when the SSH connection has dropped.
async fn closed(conn: &Connection) {
    while !conn.is_closed() {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// How long the terminal must be quiet after Enter before probing the cwd,
/// and the longest we wait for that.
const PROBE_IDLE: Duration = Duration::from_millis(300);
const PROBE_MAX: Duration = Duration::from_secs(3);

async fn run_terminal(
    state: &Arc<AppState>,
    req: &ConnectRequest,
    ch: &Channel<TabEvent>,
    cmds: &mut mpsc::UnboundedReceiver<TabCmd>,
    lease: &Lease,
    cfg: &SessionConfig,
) -> bool {
    let conn = &lease.conn;
    // Tag the shell so the cwd probe can find it (servers accepting LC_*).
    let tag = req.tab_id.clone();
    let mut shell = match conn
        .open_shell(PtyOptions {
            term: "xterm-256color".into(),
            cols: req.cols.max(1),
            rows: req.rows.max(1),
            env: vec![(TAB_ENV.into(), tag.clone())],
        })
        .await
    {
        Ok(s) => s,
        Err(e) => {
            send(ch, error_event(&e));
            send(
                ch,
                TabEvent::State {
                    state: TabState::Failed,
                },
            );
            return false;
        }
    };
    send(
        ch,
        TabEvent::State {
            state: TabState::Connected,
        },
    );
    if let Some(dir) = req.start_dir.as_deref().filter(|d| !d.is_empty()) {
        // Leading space: kept out of bash history (HISTCONTROL=ignorespace).
        let cmd = format!(" cd -- {} && clear\n", posix::shell_quote(dir));
        let _ = shell.write(cmd.as_bytes()).await;
    }

    let mut logger: Option<SessionLogger> = None;
    if cfg.logging.enabled {
        logger = start_log(state, cfg);
        send(
            ch,
            TabEvent::Log {
                path: logger.as_ref().map(|l| l.path().display().to_string()),
            },
        );
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let answerback = cfg.terminal.answerback.clone().into_bytes();

    let mut osc = OscCwdParser::new();
    let mut last_cwd: Option<String> = None;
    let mut follow = false;
    // Pending "probe after this command": (fire at, give up waiting for quiet at)
    let mut probe_at: Option<(Instant, Instant)> = None;
    let (probe_tx, mut probe_rx) = mpsc::unbounded_channel::<Option<String>>();
    let spawn_probe = |reply: Option<oneshot::Sender<Option<String>>>, fallback: Option<String>| {
        let conn = conn.clone();
        let tag = tag.clone();
        let tx = probe_tx.clone();
        tauri::async_runtime::spawn(async move {
            let found = conn.probe_cwd(&tag).await.ok().flatten();
            if let Some(r) = reply {
                let _ = r.send(found.clone().or(fallback));
            }
            let _ = tx.send(found);
        });
    };

    loop {
        let probe_sleep = async {
            match probe_at {
                Some((at, _)) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            ev = shell.next_event() => match ev {
                ShellEvent::Output(data) => {
                    if let Some(l) = logger.as_mut()
                        && let Err(e) = l.write(&data) {
                        tracing::warn!(error = %e, "log write failed; logging stopped");
                        logger = None;
                        send(ch, TabEvent::Log { path: None });
                    }
                    if !answerback.is_empty() && data.contains(&0x05) {
                        let _ = shell.write(&answerback).await;
                    }
                    if let Some(p) = osc.feed(&data)
                        && last_cwd.as_deref() != Some(p.as_str()) {
                        last_cwd = Some(p.clone());
                        send(ch, TabEvent::Cwd { path: p });
                    }
                    if let Some((at, max)) = probe_at.as_mut() {
                        *at = (Instant::now() + PROBE_IDLE).min(*max);
                    }
                    if !send(ch, TabEvent::Data { data: b64.encode(&data) }) {
                        break; // window gone
                    }
                }
                ShellEvent::ExitStatus(code) => {
                    send(ch, TabEvent::Exit { code: Some(code) });
                }
                ShellEvent::Closed => break,
            },
            _ = probe_sleep => {
                probe_at = None;
                spawn_probe(None, None);
            }
            found = probe_rx.recv() => {
                if let Some(Some(p)) = found
                    && last_cwd.as_deref() != Some(p.as_str()) {
                    last_cwd = Some(p.clone());
                    send(ch, TabEvent::Cwd { path: p });
                }
            }
            cmd = cmds.recv() => match cmd {
                Some(TabCmd::Input(d)) => {
                    if follow && d.contains(&b'\r') {
                        let now = Instant::now();
                        probe_at = Some((now + PROBE_IDLE, now + PROBE_MAX));
                    }
                    if let Err(e) = shell.write(&d).await {
                        send(ch, error_event(&e));
                        break;
                    }
                }
                Some(TabCmd::Resize(c, r)) => { let _ = shell.resize(c.max(1), r.max(1)).await; }
                Some(TabCmd::ToggleLog(reply)) => {
                    if logger.take().is_none() {
                        logger = start_log(state, cfg);
                    }
                    let path = logger.as_ref().map(|l| l.path().display().to_string());
                    send(ch, TabEvent::Log { path: path.clone() });
                    let _ = reply.send(path);
                }
                Some(TabCmd::Cwd(reply)) => spawn_probe(Some(reply), last_cwd.clone()),
                Some(TabCmd::Follow(on)) => {
                    follow = on;
                    if !on {
                        probe_at = None;
                    }
                }
                Some(TabCmd::Close) | None => {
                    let _ = shell.close().await;
                    break;
                }
            }
        }
    }
    drop(logger);
    true
}

async fn wait_close(cmds: &mut mpsc::UnboundedReceiver<TabCmd>) {
    loop {
        match cmds.recv().await {
            Some(TabCmd::Close) | None => return,
            // input before the shell exists is dropped; queries answer "nothing"
            Some(TabCmd::ToggleLog(r)) | Some(TabCmd::Cwd(r)) => {
                let _ = r.send(None);
            }
            Some(_) => {}
        }
    }
}

fn start_log(state: &AppState, cfg: &SessionConfig) -> Option<SessionLogger> {
    let name = expand_tokens(
        &cfg.logging.path_template,
        &cfg.host,
        &cfg.name,
        &cfg.username,
        cfg.port,
        chrono::Local::now(),
    );
    let path = PathBuf::from(&name);
    let path = if path.is_absolute() {
        path
    } else {
        state.log_dir.join(path)
    };
    match SessionLogger::open(&path, cfg.logging.timestamps) {
        Ok(l) => Some(l),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "could not open log file");
            None
        }
    }
}
