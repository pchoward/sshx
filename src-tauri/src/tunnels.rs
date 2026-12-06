//! Port forwards on live connections: started from the Tunnels panel or,
//! for a session's saved forwards marked "start on connect", when the
//! session connects. A tunnel lives as long as its connection.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use sshx_core::Connection;
use sshx_core::sessions::SessionConfig;
use sshx_core::tunnel::{ForwardSpec, Tunnel};
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

use crate::files::CmdError;
use crate::state::{AppState, Lease};

struct Entry {
    id: String,
    conn_id: String,
    server: String,
    session_id: Option<Uuid>,
    saved_id: Option<Uuid>,
    name: String,
    spec: ForwardSpec,
    tunnel: Option<Tunnel>,
    /// Why it could not start.
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelView {
    pub id: String,
    pub conn_id: String,
    /// user@host:port of the connection.
    pub server: String,
    pub session_id: Option<Uuid>,
    pub saved_id: Option<Uuid>,
    pub name: String,
    pub spec: ForwardSpec,
    pub description: String,
    pub bound_port: u16,
    pub running: bool,
    pub error: Option<String>,
    pub active: u32,
    pub total: u64,
    pub failed: u64,
    pub sent: u64,
    pub received: u64,
    pub last_error: Option<String>,
}

#[derive(Default)]
pub struct Tunnels {
    app: OnceLock<AppHandle>,
    entries: Mutex<Vec<Entry>>,
    next: AtomicU64,
}

impl Tunnels {
    pub fn set_app(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    fn changed(&self) {
        if let Some(a) = self.app.get() {
            let _ = a.emit("tunnels-changed", ());
        }
    }

    fn view(e: &Entry) -> TunnelView {
        let (running, bound, st) = match &e.tunnel {
            Some(t) => (t.is_running(), t.bound_port(), Some(t.stats().clone())),
            None => (false, e.spec.bind_port, None),
        };
        let n =
            |f: fn(&sshx_core::tunnel::TunnelStats) -> u64| st.as_ref().map(|s| f(s)).unwrap_or(0);
        TunnelView {
            id: e.id.clone(),
            conn_id: e.conn_id.clone(),
            server: e.server.clone(),
            session_id: e.session_id,
            saved_id: e.saved_id,
            name: e.name.clone(),
            description: e.spec.describe(),
            spec: e.spec.clone(),
            bound_port: bound,
            running,
            error: e.error.clone(),
            active: n(|s| s.active.load(Ordering::Relaxed) as u64) as u32,
            total: n(|s| s.total.load(Ordering::Relaxed)),
            failed: n(|s| s.failed.load(Ordering::Relaxed)),
            sent: n(|s| s.sent.load(Ordering::Relaxed)),
            received: n(|s| s.received.load(Ordering::Relaxed)),
            last_error: st.and_then(|s| s.last_error.lock().unwrap().clone()),
        }
    }

    pub fn list(&self) -> Vec<TunnelView> {
        let mut es = self.entries.lock().unwrap();
        // Forget tunnels whose connection closed.
        let before = es.len();
        es.retain(|e| e.tunnel.as_ref().is_none_or(|t| t.is_running()));
        let views = es.iter().map(Self::view).collect();
        if es.len() != before {
            drop(es);
            self.changed();
        }
        views
    }

    /// Start a forward on `conn`. A failure is kept as an entry with its
    /// error (so the panel shows why) and also returned.
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &self,
        conn_id: &str,
        conn: &Arc<Connection>,
        server: String,
        session_id: Option<Uuid>,
        saved_id: Option<Uuid>,
        name: String,
        spec: ForwardSpec,
    ) -> Result<TunnelView, CmdError> {
        let r = conn.start_forward(spec.clone()).await;
        let id = format!("t{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tunnel, error) = match r {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let e = Entry {
            id,
            conn_id: conn_id.to_owned(),
            server,
            session_id,
            saved_id,
            name,
            spec,
            tunnel,
            error: error.clone(),
        };
        let v = Self::view(&e);
        {
            let mut es = self.entries.lock().unwrap();
            // A failed copy of the same saved forward is replaced.
            es.retain(|x| {
                !(x.tunnel.is_none()
                    && x.conn_id == e.conn_id
                    && x.saved_id.is_some()
                    && x.saved_id == e.saved_id)
            });
            es.push(e);
        }
        self.changed();
        match error {
            Some(m) => Err(m.into()),
            None => Ok(v),
        }
    }

    pub async fn stop(&self, id: &str) {
        let e = {
            let mut es = self.entries.lock().unwrap();
            es.iter().position(|e| e.id == id).map(|i| es.remove(i))
        };
        if let Some(t) = e.and_then(|e| e.tunnel) {
            t.stop().await;
        }
        self.changed();
    }

    /// The connection is closing: drop its tunnels.
    pub fn connection_closed(&self, conn_id: &str) {
        let n = {
            let mut es = self.entries.lock().unwrap();
            let before = es.len();
            es.retain(|e| e.conn_id != conn_id);
            before - es.len()
        };
        if n > 0 {
            self.changed();
        }
    }

    /// Start a session's "start on connect" forwards (in the background).
    pub fn autostart(state: &Arc<AppState>, lease: &Lease, cfg: &SessionConfig) {
        let wanted: Vec<_> = cfg
            .forwards
            .iter()
            .filter(|f| f.auto_start)
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        let state = state.clone();
        let conn = lease.conn.clone();
        let conn_id = lease.id.clone();
        let server = server_label(&lease.info);
        let session_id = Some(cfg.id);
        tauri::async_runtime::spawn(async move {
            for f in wanted {
                let _ = state
                    .tunnels
                    .start(
                        &conn_id,
                        &conn,
                        server.clone(),
                        session_id,
                        Some(f.id),
                        f.name,
                        f.spec,
                    )
                    .await;
            }
        });
    }
}

pub fn server_label(i: &crate::events::ConnInfo) -> String {
    if i.port == 22 {
        format!("{}@{}", i.username, i.host)
    } else {
        format!("{}@{}:{}", i.username, i.host, i.port)
    }
}

// ---------------------------------------------------------------- commands

type St<'a> = tauri::State<'a, Arc<AppState>>;

#[tauri::command]
pub fn tunnel_list(state: St<'_>) -> Vec<TunnelView> {
    state.tunnels.list()
}

#[tauri::command]
pub async fn tunnel_start(
    state: St<'_>,
    conn_id: String,
    name: String,
    spec: ForwardSpec,
    saved_id: Option<Uuid>,
) -> Result<TunnelView, CmdError> {
    let (conn, info) = {
        let conns = state.conns.lock().unwrap();
        let e = conns
            .get(&conn_id)
            .ok_or_else(|| "The connection is closed".to_string())?;
        (e.conn.clone(), e.info.clone())
    };
    state
        .tunnels
        .start(
            &conn_id,
            &conn,
            server_label(&info),
            info.session_id,
            saved_id,
            name,
            spec,
        )
        .await
}

#[tauri::command]
pub async fn tunnel_stop(state: St<'_>, id: String) -> Result<(), CmdError> {
    state.tunnels.stop(&id).await;
    Ok(())
}
