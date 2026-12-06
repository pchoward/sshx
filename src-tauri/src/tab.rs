//! One task per terminal tab: connect, authenticate, then pump terminal I/O.
//! Each tab is independent, so a hung server only stalls its own tab.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine;
use secrecy::SecretString;
use sshx_core::known_hosts::{KnownHosts, KnownHostsVerifier};
use sshx_core::logger::{SessionLogger, expand_tokens};
use sshx_core::secrets::{SecretKind, secret_key};
use sshx_core::sessions::SessionConfig;
use sshx_core::{AgentSource, AuthMethod, ConnectOptions, Connection, PtyOptions, ShellEvent};
use tauri::ipc::Channel;
use tokio::sync::{mpsc, oneshot};

use crate::events::{ConnectRequest, TabEvent, TabState};
use crate::prompts::TabPrompter;
use crate::state::AppState;

pub enum TabCmd {
    Input(Vec<u8>),
    Resize(u32, u32),
    ToggleLog(oneshot::Sender<Option<String>>),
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
    let target = match resolve(&state, &req) {
        Ok(t) => t,
        Err(message) => {
            send(
                &ch,
                TabEvent::Error {
                    message,
                    detail: String::new(),
                },
            );
            send(
                &ch,
                TabEvent::State {
                    state: TabState::Failed,
                },
            );
            return;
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
    opts.auth = auth_methods(&state, &target);
    opts.algorithms = cfg.algorithm_profile();
    opts.keepalive_interval =
        (cfg.keepalive_secs > 0).then(|| std::time::Duration::from_secs(cfg.keepalive_secs.into()));

    send(
        &ch,
        TabEvent::State {
            state: TabState::Authenticating,
        },
    );
    // Closing the tab while connecting cancels the attempt.
    let connect = Connection::connect(opts, verifier, prompter.clone());
    let conn = tokio::select! {
        r = connect => r,
        _ = wait_close(&mut cmds) => {
            state.broker.cancel_tab(&req.tab_id);
            send(&ch, TabEvent::State { state: TabState::Disconnected });
            return;
        }
    };
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            state.broker.cancel_tab(&req.tab_id);
            send(&ch, error_event(&e));
            send(
                &ch,
                TabEvent::State {
                    state: TabState::Failed,
                },
            );
            return;
        }
    };
    prompter.save_pending(state.secrets.as_ref());

    let hk = conn.host_key();
    let neg = conn.negotiated();
    send(
        &ch,
        TabEvent::Connected {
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
        },
    );

    let mut shell = match conn
        .open_shell(PtyOptions {
            term: "xterm-256color".into(),
            cols: req.cols.max(1),
            rows: req.rows.max(1),
            env: Vec::new(),
        })
        .await
    {
        Ok(s) => s,
        Err(e) => {
            send(&ch, error_event(&e));
            send(
                &ch,
                TabEvent::State {
                    state: TabState::Failed,
                },
            );
            let _ = conn.disconnect().await;
            return;
        }
    };
    send(
        &ch,
        TabEvent::State {
            state: TabState::Connected,
        },
    );

    let mut logger: Option<SessionLogger> = None;
    if cfg.logging.enabled {
        logger = start_log(&state, &cfg);
        send(
            &ch,
            TabEvent::Log {
                path: logger.as_ref().map(|l| l.path().display().to_string()),
            },
        );
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let answerback = cfg.terminal.answerback.clone().into_bytes();

    loop {
        tokio::select! {
            ev = shell.next_event() => match ev {
                ShellEvent::Output(data) => {
                    if let Some(l) = logger.as_mut()
                        && let Err(e) = l.write(&data) {
                        tracing::warn!(error = %e, "log write failed; logging stopped");
                        logger = None;
                        send(&ch, TabEvent::Log { path: None });
                    }
                    if !answerback.is_empty() && data.contains(&0x05) {
                        let _ = shell.write(&answerback).await;
                    }
                    if !send(&ch, TabEvent::Data { data: b64.encode(&data) }) {
                        break; // window gone
                    }
                }
                ShellEvent::ExitStatus(code) => {
                    send(&ch, TabEvent::Exit { code: Some(code) });
                }
                ShellEvent::Closed => break,
            },
            cmd = cmds.recv() => match cmd {
                Some(TabCmd::Input(d)) => {
                    if let Err(e) = shell.write(&d).await {
                        send(&ch, error_event(&e));
                        break;
                    }
                }
                Some(TabCmd::Resize(c, r)) => { let _ = shell.resize(c.max(1), r.max(1)).await; }
                Some(TabCmd::ToggleLog(reply)) => {
                    if logger.take().is_none() {
                        logger = start_log(&state, &cfg);
                    }
                    let path = logger.as_ref().map(|l| l.path().display().to_string());
                    send(&ch, TabEvent::Log { path: path.clone() });
                    let _ = reply.send(path);
                }
                Some(TabCmd::Close) | None => {
                    let _ = shell.close().await;
                    break;
                }
            }
        }
    }
    drop(logger);
    let _ = conn.disconnect().await;
    send(
        &ch,
        TabEvent::State {
            state: TabState::Disconnected,
        },
    );
}

async fn wait_close(cmds: &mut mpsc::UnboundedReceiver<TabCmd>) {
    loop {
        match cmds.recv().await {
            Some(TabCmd::Close) | None => return,
            // input before the shell exists is dropped; ToggleLog replies "not logging"
            Some(TabCmd::ToggleLog(r)) => {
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
