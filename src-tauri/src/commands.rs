//! The whole frontend ↔ backend API. The frontend never touches sockets.

use std::collections::HashSet;
use std::sync::Arc;

use secrecy::SecretString;
use sshx_core::secrets::{KeyringStore, SecretKind, secret_key};
use sshx_core::sessions::{SessionProtection, SessionTree};
use tauri::State;
use tauri::ipc::Channel;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::events::{AppInfo, ConnectRequest, PromptAnswer, SecretStatus, TabEvent};
use crate::state::{AppState, TabEntry};
use crate::tab::{self, TabCmd};

type Res<T> = Result<T, String>;
type St<'a> = State<'a, Arc<AppState>>;

#[tauri::command]
pub fn app_info(state: St<'_>) -> AppInfo {
    let kc = KeyringStore::available();
    AppInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        data_dir: state.data_dir.display().to_string(),
        log_dir: state.log_dir.display().to_string(),
        keychain_available: kc.is_ok(),
        keychain_error: kc.err().map(|e| e.to_string()),
    }
}

#[tauri::command]
pub fn sessions_load(state: St<'_>) -> Res<SessionTree> {
    state
        .sessions
        .load()
        .map_err(|e| format!("Could not read saved sessions: {e}"))
}

#[tauri::command]
pub fn sessions_protection(state: St<'_>) -> Res<SessionProtection> {
    state
        .sessions
        .protection()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn sessions_unlock(state: St<'_>, password: String) -> Res<SessionTree> {
    let state = state.inner().clone();
    let password = SecretString::from(password);
    tauri::async_runtime::spawn_blocking(move || {
        state
            .sessions
            .unlock(&password)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Could not unlock saved sessions".to_string())?
}

#[tauri::command]
pub async fn sessions_set_protection(
    state: St<'_>,
    current: Option<String>,
    password: Option<String>,
) -> Res<SessionProtection> {
    let state = state.inner().clone();
    let current = current.map(SecretString::from);
    let password = password.map(SecretString::from);
    tauri::async_runtime::spawn_blocking(move || {
        let _write = state.session_write.lock().unwrap();
        state
            .sessions
            .set_protection(current.as_ref(), password.as_ref())
            .map_err(|error| error.to_string())?;
        state
            .sessions
            .protection()
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Could not change session protection".to_string())?
}

/// Save the tree; secrets of sessions that disappeared are removed from the keychain.
#[tauri::command]
pub fn sessions_save(state: St<'_>, tree: SessionTree) -> Res<()> {
    let _write = state.session_write.lock().unwrap();
    let before: HashSet<Uuid> = state
        .sessions
        .load()
        .map(|t| t.session_ids().into_iter().collect())
        .unwrap_or_default();
    state
        .sessions
        .save(&tree)
        .map_err(|e| format!("Could not save sessions: {e}"))?;
    let after: HashSet<Uuid> = tree.session_ids().into_iter().collect();
    for gone in before.difference(&after) {
        for kind in SecretKind::ALL {
            let _ = state.secrets.delete(&secret_key(*gone, kind));
        }
    }
    Ok(())
}

fn kind(s: &str) -> Res<SecretKind> {
    match s {
        "password" => Ok(SecretKind::Password),
        "passphrase" => Ok(SecretKind::KeyPassphrase),
        "proxyPassword" => Ok(SecretKind::ProxyPassword),
        _ => Err(format!("unknown secret kind {s}")),
    }
}

#[tauri::command]
pub fn secret_status(state: St<'_>, session_id: Uuid) -> SecretStatus {
    let has = |k| {
        state
            .secrets
            .get(&secret_key(session_id, k))
            .ok()
            .flatten()
            .is_some()
    };
    SecretStatus {
        password: has(SecretKind::Password),
        passphrase: has(SecretKind::KeyPassphrase),
        proxy_password: has(SecretKind::ProxyPassword),
    }
}

/// `value: None` forgets the secret.
#[tauri::command]
pub fn secret_set(
    state: St<'_>,
    session_id: Uuid,
    kind_name: String,
    value: Option<String>,
) -> Res<()> {
    let key = secret_key(session_id, kind(&kind_name)?);
    match value {
        Some(v) => state.secrets.set(&key, &SecretString::from(v)),
        None => state.secrets.delete(&key),
    }
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn connect(state: St<'_>, req: ConnectRequest, on_event: Channel<TabEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let generation = state.next_generation();
    let tab_id = req.tab_id.clone();
    // A reconnect replaces the old task for this tab.
    if let Some(old) = state
        .tabs
        .lock()
        .unwrap()
        .insert(tab_id.clone(), TabEntry { generation, tx })
    {
        let _ = old.tx.send(TabCmd::Close);
    }
    let st: Arc<AppState> = state.inner().clone();
    tauri::async_runtime::spawn(async move {
        tab::run(st.clone(), req, on_event, rx).await;
        let mut tabs = st.tabs.lock().unwrap();
        if tabs
            .get(&tab_id)
            .is_some_and(|t| t.generation == generation)
        {
            tabs.remove(&tab_id);
        }
    });
}

/// `binary`: xterm's onBinary data, one char per byte.
#[tauri::command]
pub fn term_input(state: St<'_>, tab_id: String, data: String, binary: Option<bool>) {
    let bytes = if binary.unwrap_or(false) {
        data.chars().map(|c| c as u32 as u8).collect()
    } else {
        data.into_bytes()
    };
    state.send(&tab_id, TabCmd::Input(bytes));
}

#[tauri::command]
pub fn term_resize(state: St<'_>, tab_id: String, cols: u32, rows: u32) {
    state.send(&tab_id, TabCmd::Resize(cols, rows));
}

#[tauri::command]
pub fn term_close(state: St<'_>, tab_id: String) {
    state.broker.cancel_tab(&tab_id);
    state.send(&tab_id, TabCmd::Close);
}

#[tauri::command]
pub async fn log_toggle(state: St<'_>, tab_id: String) -> Res<Option<String>> {
    let (tx, rx) = oneshot::channel();
    if !state.send(&tab_id, TabCmd::ToggleLog(tx)) {
        return Err("This tab is not connected".into());
    }
    rx.await
        .map_err(|_| "This tab is not connected".to_string())
}

#[tauri::command]
pub fn prompt_answer(state: St<'_>, id: u64, answer: PromptAnswer) {
    state.broker.answer(id, answer);
}
