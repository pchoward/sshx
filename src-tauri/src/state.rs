use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sshx_core::secrets::{KeyringStore, SecretStore};
use sshx_core::sessions::SessionStore;
use sshx_core::transfer::{Direction, Plan};
use sshx_core::{Connection, StopToken};
use tokio::sync::mpsc;

use crate::events::ConnInfo;
use crate::prompts::PromptBroker;
use crate::tab::TabCmd;

pub struct TabEntry {
    pub generation: u64,
    pub tx: mpsc::UnboundedSender<TabCmd>,
}

/// A live SSH connection that tabs share (terminal + linked SFTP tabs).
pub struct ConnEntry {
    pub conn: Arc<Connection>,
    pub info: ConnInfo,
    /// Tabs holding a [`Lease`]; at 0 the connection is closed.
    leases: usize,
}

/// A transfer that has been planned but not started.
pub struct PlannedTransfer {
    pub conn_id: String,
    pub direction: Direction,
    pub plan: Plan,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub sessions: SessionStore,
    pub session_write: Mutex<()>,
    pub import: Mutex<Option<(uuid::Uuid, sshx_core::import::ParsedImport)>>,
    pub secrets: Arc<dyn SecretStore>,
    pub broker: Arc<PromptBroker>,
    pub tabs: Mutex<HashMap<String, TabEntry>>,
    pub conns: Mutex<HashMap<String, ConnEntry>>,
    /// Cancellable long operations (delete, folder size, transfers) by id.
    pub ops: Mutex<HashMap<String, StopToken>>,
    pub plans: Mutex<HashMap<String, PlannedTransfer>>,
    pub tunnels: crate::tunnels::Tunnels,
    /// Folder comparisons waiting for "Sync".
    pub syncs: Mutex<HashMap<String, crate::sync::PendingSync>>,
    /// Remote files open in an external editor.
    pub watches: crate::edit::Watches,
    generation: AtomicU64,
}

impl AppState {
    pub fn new(data_dir: PathBuf, broker: Arc<PromptBroker>) -> Self {
        let log_dir = data_dir.join("logs");
        Self {
            sessions: SessionStore::new(&data_dir),
            session_write: Mutex::new(()),
            import: Mutex::new(None),
            secrets: Arc::new(KeyringStore),
            broker,
            tabs: Mutex::new(HashMap::new()),
            conns: Mutex::new(HashMap::new()),
            ops: Mutex::new(HashMap::new()),
            plans: Mutex::new(HashMap::new()),
            tunnels: Default::default(),
            syncs: Mutex::new(HashMap::new()),
            watches: Default::default(),
            generation: AtomicU64::new(1),
            log_dir,
            data_dir,
        }
    }

    pub fn keychain_available(&self) -> bool {
        KeyringStore::available().is_ok()
    }

    pub fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::Relaxed)
    }

    pub fn send(&self, tab_id: &str, cmd: TabCmd) -> bool {
        match self.tabs.lock().unwrap().get(tab_id) {
            Some(t) => t.tx.send(cmd).is_ok(),
            None => false,
        }
    }

    /// The connection for file commands.
    pub fn conn(&self, conn_id: &str) -> Result<Arc<Connection>, String> {
        self.conns
            .lock()
            .unwrap()
            .get(conn_id)
            .map(|c| c.conn.clone())
            .ok_or_else(|| "The connection is closed".to_string())
    }

    /// A live connection to this server and user, if any.
    pub fn conn_for_target(&self, t: &sshx_core::queue::Target) -> Option<String> {
        self.conns
            .lock()
            .unwrap()
            .iter()
            .find(|(_, e)| {
                !e.conn.is_closed()
                    && e.info.host == t.host
                    && e.info.port == t.port
                    && e.info.username == t.username
            })
            .map(|(id, _)| id.clone())
    }

    /// Register a cancellable operation; dropped from the map by [`OpGuard`].
    pub fn start_op(self: &Arc<Self>, op_id: &str) -> OpGuard {
        let token = StopToken::new();
        self.ops
            .lock()
            .unwrap()
            .insert(op_id.to_owned(), token.clone());
        OpGuard {
            state: self.clone(),
            id: op_id.to_owned(),
            token,
        }
    }
}

pub struct OpGuard {
    state: Arc<AppState>,
    id: String,
    pub token: StopToken,
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.state.ops.lock().unwrap().remove(&self.id);
    }
}

/// A tab's hold on a shared connection. When the last lease is dropped the
/// connection is closed and removed from the registry.
pub struct Lease {
    state: Arc<AppState>,
    pub id: String,
    pub conn: Arc<Connection>,
    pub info: ConnInfo,
}

impl Lease {
    /// Register a new connection and take the first lease on it.
    pub fn register(state: &Arc<AppState>, conn: Connection, info: ConnInfo) -> Self {
        let conn = Arc::new(conn);
        state.conns.lock().unwrap().insert(
            info.conn_id.clone(),
            ConnEntry {
                conn: conn.clone(),
                info: info.clone(),
                leases: 1,
            },
        );
        Self {
            state: state.clone(),
            id: info.conn_id.clone(),
            conn,
            info,
        }
    }

    /// Another lease on a live connection.
    pub fn reuse(state: &Arc<AppState>, conn_id: &str) -> Option<Self> {
        let mut conns = state.conns.lock().unwrap();
        let e = conns.get_mut(conn_id)?;
        if e.conn.is_closed() {
            return None;
        }
        e.leases += 1;
        Some(Self {
            state: state.clone(),
            id: conn_id.to_owned(),
            conn: e.conn.clone(),
            info: e.info.clone(),
        })
    }
}

impl Lease {
    /// A lease on any live connection to this server and user (for the
    /// transfer queue, which outlives tabs and restarts).
    pub fn for_target(state: &Arc<AppState>, t: &sshx_core::queue::Target) -> Option<Self> {
        let id = state.conn_for_target(t)?;
        Self::reuse(state, &id)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut conns = self.state.conns.lock().unwrap();
        let last = match conns.get_mut(&self.id) {
            Some(e) if Arc::ptr_eq(&e.conn, &self.conn) => {
                e.leases -= 1;
                e.leases == 0
            }
            _ => false,
        };
        if last {
            conns.remove(&self.id);
            drop(conns);
            self.state.tunnels.connection_closed(&self.id);
            let conn = self.conn.clone();
            tauri::async_runtime::spawn(async move {
                let _ = conn.disconnect().await;
            });
        }
    }
}
