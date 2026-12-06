//! File browser commands: remote (by connection id), local, and transfers.
//! Errors reach the UI as `{ message, detail }`: plain language first.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use sshx_core::fs::posix;
use sshx_core::transfer::{self, Direction};
use sshx_core::{DirSize, Error, local_fs};
use tauri::State;
use tauri::ipc::Channel;

use crate::events::{Listing, LocalPlaces, PlanSummary, TransferEvent};
use crate::state::{AppState, PlannedTransfer};

#[derive(Debug, Serialize)]
pub struct CmdError {
    message: String,
    detail: String,
}

impl From<Error> for CmdError {
    fn from(e: Error) -> Self {
        let detail = match &e {
            Error::Fs { op, detail, .. } => format!("{op}: {detail}"),
            other => format!("{other:?}"),
        };
        Self {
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
        }
    }
}

type Res<T> = Result<T, CmdError>;
type St<'a> = State<'a, Arc<AppState>>;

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
/// `plan_id` until `transfer_start` or `transfer_discard`.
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

/// Run a planned transfer on its own SFTP channel. Progress and the result
/// arrive on `on_event`; `op_cancel(plan_id)` stops it.
#[tauri::command]
pub fn transfer_start(
    state: St<'_>,
    plan_id: String,
    overwrite: bool,
    on_event: Channel<TransferEvent>,
) -> Res<()> {
    let planned = state
        .plans
        .lock()
        .unwrap()
        .remove(&plan_id)
        .ok_or_else(|| "This transfer is no longer available".to_string())?;
    let conn = state.conn(&planned.conn_id)?;
    let st = state.inner().clone();
    tauri::async_runtime::spawn(async move {
        let op = st.start_op(&plan_id);
        let res = async {
            let sftp = conn.open_sftp_session().await?;
            let mut last = Instant::now() - Duration::from_secs(1);
            let r = transfer::run(
                &sftp,
                planned.direction,
                &planned.plan,
                overwrite,
                &op.token,
                |p| {
                    // ~10 updates a second is plenty for a progress bar.
                    if last.elapsed() >= Duration::from_millis(100) || p.done_bytes == p.total_bytes
                    {
                        last = Instant::now();
                        let _ = on_event.send(TransferEvent::Progress(p.clone()));
                    }
                },
            )
            .await;
            let _ = sftp.close().await;
            r
        }
        .await;
        let done = match res {
            Ok(p) => {
                let _ = on_event.send(TransferEvent::Progress(p));
                TransferEvent::Done {
                    error: None,
                    detail: None,
                    stopped: false,
                }
            }
            Err(Error::Stopped) => TransferEvent::Done {
                error: None,
                detail: None,
                stopped: true,
            },
            Err(e) => {
                let c = CmdError::from(e);
                TransferEvent::Done {
                    error: Some(c.message),
                    detail: Some(c.detail),
                    stopped: false,
                }
            }
        };
        let _ = on_event.send(done);
    });
    Ok(())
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
