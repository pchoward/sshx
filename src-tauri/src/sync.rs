//! Compare a local and a remote folder, preview, then sync: deletes run
//! here, copies go through the transfer queue like any other transfer.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use sshx_core::fs::posix;
use sshx_core::sync::{self, ActionKind, SyncAction, SyncOptions, Tree};
use sshx_core::transfer::{self, Direction, Plan, PlanItem};
use sshx_core::{StopToken, local_fs};
use tauri::State;

use crate::events::PlanSummary;
use crate::files::CmdError;
use crate::state::{AppState, PlannedTransfer};

pub struct PendingSync {
    conn_id: String,
    direction: Direction,
    local_root: PathBuf,
    remote_root: String,
    actions: Vec<SyncAction>,
    dst: Tree,
}

impl PendingSync {
    /// A relative path on the server (`remote`) or on this computer.
    fn side(&self, rel: &str, remote: bool) -> String {
        if remote {
            posix::join(&self.remote_root, rel)
        } else {
            sync::local_join(&self.local_root, rel)
                .display()
                .to_string()
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
    pub sync_id: String,
    pub actions: Vec<SyncAction>,
    pub same: u64,
    /// Links and special files, not compared.
    pub skipped: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncApplied {
    pub deleted: u64,
    pub delete_errors: Vec<(String, String)>,
    /// Copies, queued by the caller with `queue_add`; none if nothing to copy.
    pub plan: Option<PlanSummary>,
}

type St<'a> = State<'a, Arc<AppState>>;

/// Compare `local_dir` and `remote_dir`. `direction` says which is the
/// source: upload = this computer → server.
#[tauri::command]
pub async fn sync_plan(
    state: St<'_>,
    conn_id: String,
    local_dir: String,
    remote_dir: String,
    direction: Direction,
    options: SyncOptions,
    sync_id: String,
) -> Result<SyncPreview, CmdError> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let op = state.inner().start_op(&sync_id);
    let local_root = PathBuf::from(&local_dir);
    let (ltree, mut skipped) = sync::walk_local(&local_root, &op.token).await?;
    let (rtree, rskipped) = sync::walk_remote(&fs, &remote_dir, &op.token).await?;
    skipped.extend(rskipped);
    let (src, dst) = match direction {
        Direction::Upload => (ltree, rtree),
        Direction::Download => (rtree, ltree),
    };
    let r = sync::diff(&src, &dst, &options);
    state.syncs.lock().unwrap().insert(
        sync_id.clone(),
        PendingSync {
            conn_id,
            direction,
            local_root,
            remote_root: remote_dir,
            actions: r.actions.clone(),
            dst,
        },
    );
    Ok(SyncPreview {
        sync_id,
        actions: r.actions,
        same: r.same,
        skipped,
    })
}

/// Run the chosen actions (indices into the preview): deletes now, copies
/// as a queue plan registered under `plan_id`.
#[tauri::command]
pub async fn sync_apply(
    state: St<'_>,
    sync_id: String,
    chosen: Vec<usize>,
    plan_id: String,
) -> Result<SyncApplied, CmdError> {
    let p = state
        .syncs
        .lock()
        .unwrap()
        .remove(&sync_id)
        .ok_or_else(|| "This comparison is no longer available; compare again".to_string())?;
    let fs = state.conn(&p.conn_id)?.browse().await?;
    let chosen: BTreeSet<usize> = chosen.into_iter().collect();
    let picked: Vec<&SyncAction> = p
        .actions
        .iter()
        .enumerate()
        .filter(|(i, _)| chosen.contains(i))
        .map(|(_, a)| a)
        .collect();

    let src_of = |rel: &str| p.side(rel, p.direction == Direction::Download);
    let dst_of = |rel: &str| p.side(rel, p.direction == Direction::Upload);

    // 1. Deletes at the destination.
    let stop = StopToken::new();
    let mut deleted = 0;
    let mut delete_errors = Vec::new();
    let mut gone: BTreeSet<&str> = BTreeSet::new();
    for a in picked.iter().filter(|a| a.kind == ActionKind::Delete) {
        let path = dst_of(&a.path);
        let r = match p.direction {
            Direction::Upload => fs.remove(&path, &stop).await,
            Direction::Download => local_fs::remove(PathBuf::from(&path), stop.clone()).await,
        };
        match r {
            Ok(()) => {
                deleted += 1;
                gone.insert(&a.path);
            }
            Err(e) => delete_errors.push((path, e.to_string())),
        }
    }

    // 2. Copies, with any missing parent folders.
    let exists_at_dst = |rel: &str| p.dst.get(rel).is_some_and(|m| m.is_dir) && !gone.contains(rel);
    let mut plan = Plan::default();
    let mut dirs_added: BTreeSet<String> = BTreeSet::new();
    for a in picked
        .iter()
        .filter(|a| matches!(a.kind, ActionKind::Create | ActionKind::Update))
    {
        let parts: Vec<&str> = a.path.split('/').collect();
        for i in 1..parts.len() {
            let anc = parts[..i].join("/");
            if !exists_at_dst(&anc) && dirs_added.insert(anc.clone()) {
                plan.push(dir_item(&src_of(&anc), &dst_of(&anc), a));
            }
        }
        let s = a.src.expect("copies have a source");
        if a.is_dir {
            if !exists_at_dst(&a.path) && dirs_added.insert(a.path.clone()) {
                plan.push(dir_item(&src_of(&a.path), &dst_of(&a.path), a));
            }
        } else {
            plan.push(PlanItem {
                src: src_of(&a.path),
                dst: dst_of(&a.path),
                size: s.size,
                is_dir: false,
                exists: a.dst.is_some_and(|d| !d.is_dir) && !gone.contains(a.path.as_str()),
                mtime: s.mtime,
                perms: s.perms,
            });
        }
    }
    let plan = if plan.items.is_empty() {
        None
    } else {
        transfer::order(&mut plan);
        let summary = PlanSummary {
            plan_id: plan_id.clone(),
            files: plan.files,
            total_bytes: plan.total_bytes,
            conflicts: plan.conflicts,
            conflict_examples: Vec::new(),
            skipped: Vec::new(),
        };
        state.plans.lock().unwrap().insert(
            plan_id,
            PlannedTransfer {
                conn_id: p.conn_id.clone(),
                direction: p.direction,
                plan,
            },
        );
        Some(summary)
    };
    Ok(SyncApplied {
        deleted,
        delete_errors,
        plan,
    })
}

#[tauri::command]
pub fn sync_discard(state: St<'_>, sync_id: String) {
    state.syncs.lock().unwrap().remove(&sync_id);
}

fn dir_item(src: &str, dst: &str, a: &SyncAction) -> PlanItem {
    PlanItem {
        src: src.to_owned(),
        dst: dst.to_owned(),
        size: 0,
        is_dir: true,
        exists: false,
        mtime: if a.is_dir {
            a.src.and_then(|s| s.mtime)
        } else {
            None
        },
        perms: if a.is_dir {
            a.src.and_then(|s| s.perms)
        } else {
            None
        },
    }
}
