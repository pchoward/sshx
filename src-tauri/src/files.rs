//! File browser commands: remote (by connection id), local, and transfers.
//! Errors reach the UI as `{ message, detail }`: plain language first.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use sshx_core::fs::posix;
use sshx_core::transfer::{self, Direction};
use sshx_core::{DirSize, Error, local_fs};
use tauri::State;

use crate::events::{Listing, LocalPlaces, PlanSummary};
use crate::state::{AppState, PlannedTransfer};

#[derive(Debug, Serialize)]
pub struct CmdError {
    message: String,
    detail: String,
    /// For errors the UI acts on: `denied` (permission), `changed` (conflict).
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
}

impl CmdError {
    pub fn coded(code: &'static str, message: &str) -> Self {
        Self {
            message: message.to_owned(),
            detail: String::new(),
            code: Some(code),
        }
    }
}

impl From<Error> for CmdError {
    fn from(e: Error) -> Self {
        let detail = match &e {
            Error::Fs { op, detail, .. } => format!("{op}: {detail}"),
            other => format!("{other:?}"),
        };
        Self {
            code: e.is_permission_denied().then_some("denied"),
            message: e.to_string(),
            detail,
        }
    }
}

impl From<String> for CmdError {
    fn from(message: String) -> Self {
        Self {
            message,
            detail: String::new(),
            code: None,
        }
    }
}

pub type Res<T> = Result<T, CmdError>;
pub type St<'a> = State<'a, Arc<AppState>>;

// ---------------------------------------------------------------- remote

/// `~` and `~/x` are relative to the login folder; empty = login folder.
fn expand_home(path: &str, home: &str) -> String {
    match path {
        "" | "~" => home.to_owned(),
        p if p.starts_with("~/") => posix::join(home, &p[2..]),
        p if !p.starts_with('/') => posix::join(home, p),
        p => p.to_owned(),
    }
}

#[tauri::command]
pub async fn fs_list(state: St<'_>, conn_id: String, path: String) -> Res<Listing> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let path = fs.canonicalize(&expand_home(&path, fs.home())).await?;
    let entries = fs.list(&path).await?;
    Ok(Listing {
        parent: (path != "/").then(|| posix::parent(&path)),
        path,
        entries,
        scp_fallback: fs.is_scp(),
    })
}

#[tauri::command]
pub async fn fs_mkdir(state: St<'_>, conn_id: String, path: String) -> Res<()> {
    let fs = state.conn(&conn_id)?.browse().await?;
    Ok(fs.mkdir(&path).await?)
}

#[tauri::command]
pub async fn fs_rename(state: St<'_>, conn_id: String, from: String, to: String) -> Res<()> {
    let fs = state.conn(&conn_id)?.browse().await?;
    Ok(fs.rename(&from, &to).await?)
}

#[tauri::command]
pub async fn fs_remove(
    state: St<'_>,
    conn_id: String,
    paths: Vec<String>,
    op_id: String,
) -> Res<()> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let op = state.inner().start_op(&op_id);
    for p in paths {
        fs.remove(&p, &op.token).await?;
    }
    Ok(())
}

/// chmod / chown (owner and group by name or number), optionally recursive.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn fs_change_attrs(
    state: St<'_>,
    conn_id: String,
    paths: Vec<String>,
    mode: Option<sshx_core::ModeChange>,
    owner: Option<String>,
    group: Option<String>,
    recurse: sshx_core::Recurse,
    op_id: String,
) -> Res<sshx_core::ChangeReport> {
    let conn = state.conn(&conn_id)?;
    let (uid, gid) = conn.resolve_ids(owner.as_deref(), group.as_deref()).await?;
    let fs = conn.browse().await?;
    let op = state.inner().start_op(&op_id);
    let change = sshx_core::AttrChange { mode, uid, gid };
    Ok(fs
        .change_attrs(&paths, &change, recurse, &op.token, |_| {})
        .await?)
}

#[tauri::command]
pub async fn fs_dir_size(
    state: St<'_>,
    conn_id: String,
    path: String,
    op_id: String,
) -> Res<DirSize> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let op = state.inner().start_op(&op_id);
    Ok(fs.dir_size(&path, &op.token).await?)
}

/// Working directory of a terminal tab's shell (probe, else the last
/// reported one). `None` if unknown.
#[tauri::command]
pub async fn term_cwd(state: St<'_>, tab_id: String) -> Res<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if !state.send(&tab_id, crate::tab::TabCmd::Cwd(tx)) {
        return Ok(None);
    }
    Ok(rx.await.ok().flatten())
}

#[tauri::command]
pub fn term_follow(state: St<'_>, tab_id: String, on: bool) {
    state.send(&tab_id, crate::tab::TabCmd::Follow(on));
}

// ---------------------------------------------------------------- local

#[tauri::command]
pub fn local_places() -> LocalPlaces {
    LocalPlaces {
        home: local_fs::home(),
        roots: local_fs::roots(),
        temp: std::env::temp_dir().display().to_string(),
        separator: std::path::MAIN_SEPARATOR.to_string(),
    }
}

/// Normalize without resolving symlinks on Windows (canonicalize there
/// returns `\\?\` paths users don't recognize).
fn local_resolve(path: &str) -> Result<PathBuf, Error> {
    let p = if path.is_empty() || path == "~" {
        PathBuf::from(local_fs::home())
    } else if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(local_fs::home()).join(rest)
    } else {
        PathBuf::from(path)
    };
    #[cfg(windows)]
    let r = std::path::absolute(&p);
    #[cfg(not(windows))]
    let r = std::fs::canonicalize(&p);
    r.map_err(|e| Error::fs_io_pub("open the folder", &p, e))
}

#[tauri::command]
pub async fn local_list(path: String) -> Res<Listing> {
    let dir = local_resolve(&path)?;
    let entries = local_fs::list(dir.clone()).await?;
    Ok(Listing {
        scp_fallback: false,
        parent: dir.parent().map(|p| p.display().to_string()),
        path: dir.display().to_string(),
        entries,
    })
}

#[tauri::command]
pub async fn local_mkdir(path: String) -> Res<()> {
    Ok(local_fs::mkdir(path).await?)
}

#[tauri::command]
pub async fn local_rename(from: String, to: String) -> Res<()> {
    Ok(local_fs::rename(from, to).await?)
}

#[tauri::command]
pub async fn local_remove(state: St<'_>, paths: Vec<String>, op_id: String) -> Res<()> {
    let op = state.inner().start_op(&op_id);
    for p in paths {
        local_fs::remove(p, op.token.clone()).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn local_dir_size(state: St<'_>, path: String, op_id: String) -> Res<DirSize> {
    let op = state.inner().start_op(&op_id);
    Ok(local_fs::dir_size(path, op.token.clone()).await?)
}

// ---------------------------------------------------------------- transfers

/// Expand folders and look for conflicts. The plan stays here under
/// `plan_id` until `queue_add` or `transfer_discard`.
#[tauri::command]
pub async fn transfer_plan(
    state: St<'_>,
    conn_id: String,
    direction: Direction,
    sources: Vec<String>,
    dest_dir: String,
    plan_id: String,
) -> Res<PlanSummary> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let op = state.inner().start_op(&plan_id);
    let plan = match direction {
        Direction::Upload => {
            let src: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
            transfer::plan_upload(&fs, &src, &dest_dir, &op.token).await?
        }
        Direction::Download => {
            transfer::plan_download(&fs, &sources, &PathBuf::from(&dest_dir), &op.token).await?
        }
    };
    drop(op);
    let summary = PlanSummary {
        plan_id: plan_id.clone(),
        files: plan.files,
        total_bytes: plan.total_bytes,
        conflicts: plan.conflicts,
        conflict_examples: plan
            .items
            .iter()
            .filter(|i| i.exists && !i.is_dir)
            .take(5)
            .map(|i| i.dst.clone())
            .collect(),
        skipped: plan.skipped.clone(),
    };
    state.plans.lock().unwrap().insert(
        plan_id,
        PlannedTransfer {
            conn_id,
            direction,
            plan,
        },
    );
    Ok(summary)
}

#[tauri::command]
pub fn transfer_discard(state: St<'_>, plan_id: String) {
    state.plans.lock().unwrap().remove(&plan_id);
}

/// Stop a long operation (delete, folder size, plan, transfer).
#[tauri::command]
pub fn op_cancel(state: St<'_>, op_id: String) {
    if let Some(t) = state.ops.lock().unwrap().get(&op_id) {
        t.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::expand_home;

    #[test]
    fn home_expansion() {
        assert_eq!(expand_home("", "/home/t"), "/home/t");
        assert_eq!(expand_home("~", "/home/t"), "/home/t");
        assert_eq!(expand_home("~/src", "/home/t"), "/home/t/src");
        assert_eq!(expand_home("src", "/home/t"), "/home/t/src");
        assert_eq!(expand_home("/etc", "/home/t"), "/etc");
    }
}
