//! Planning a recursive upload/download: expand folders, find conflicts.
//! Copying is [`crate::copy`]; the queue that runs plans is [`crate::queue`].

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::fs::{FileKind, posix};
use crate::local_fs;
use crate::remote_fs::{RemoteFs, StopToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub src: String,
    pub dst: String,
    pub size: u64,
    pub is_dir: bool,
    /// A file is already at `dst`.
    pub exists: bool,
    /// Source modification time (seconds) and permission bits, for preserving.
    pub mtime: Option<i64>,
    pub perms: Option<u32>,
}

/// Everything a transfer will do, worked out before it starts.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Folders first (parents before children), then files.
    pub items: Vec<PlanItem>,
    pub total_bytes: u64,
    pub files: u64,
    /// Files that already exist at the destination.
    pub conflicts: u64,
    /// Things that are not copied: links to folders (not followed, to
    /// avoid loops), sockets, devices.
    pub skipped: Vec<String>,
}

impl Plan {
    pub fn push(&mut self, item: PlanItem) {
        if !item.is_dir {
            self.files += 1;
            self.total_bytes += item.size;
            if item.exists {
                self.conflicts += 1;
            }
        }
        self.items.push(item);
    }
}

/// Upload local files/folders into the remote folder `dest_dir`.
pub async fn plan_upload(
    rfs: &RemoteFs,
    sources: &[PathBuf],
    dest_dir: &str,
    stop: &StopToken,
) -> Result<Plan> {
    let mut plan = Plan::default();
    for src in sources {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| Error::Other(format!("Can't upload {}", src.display())))?;
        let mut stack = vec![(src.clone(), posix::join(dest_dir, &name))];
        while let Some((s, d)) = stack.pop() {
            stop.check()?;
            // Follows links to files; links to folders are skipped.
            let e = local_fs::stat(s.clone()).await?;
            let kind = match e.kind {
                FileKind::Symlink if e.target_is_dir => {
                    plan.skipped.push(e.path);
                    continue;
                }
                FileKind::Symlink => match tokio::fs::metadata(&s).await {
                    Ok(m) if m.is_file() => FileKind::File,
                    _ => {
                        plan.skipped.push(e.path);
                        continue;
                    }
                },
                k => k,
            };
            match kind {
                FileKind::Dir => {
                    plan.push(PlanItem {
                        src: e.path.clone(),
                        dst: d.clone(),
                        size: 0,
                        is_dir: true,
                        exists: rfs.exists(&d).await?,
                        mtime: e.mtime,
                        perms: e.permissions,
                    });
                    let mut children = local_fs::list(s.clone()).await?;
                    children.sort_by(|a, b| b.name.cmp(&a.name)); // popped in name order
                    for c in children {
                        stack.push((PathBuf::from(&c.path), posix::join(&d, &c.name)));
                    }
                }
                FileKind::File => {
                    let size = tokio::fs::metadata(&s)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(e.size);
                    plan.push(PlanItem {
                        exists: rfs.exists(&d).await?,
                        dst: d,
                        size,
                        is_dir: false,
                        mtime: e.mtime,
                        perms: e.permissions,
                        src: e.path,
                    });
                }
                _ => plan.skipped.push(e.path),
            }
        }
    }
    order(&mut plan);
    Ok(plan)
}

/// Download remote files/folders into the local folder `dest_dir`.
pub async fn plan_download(
    rfs: &RemoteFs,
    sources: &[String],
    dest_dir: &Path,
    stop: &StopToken,
) -> Result<Plan> {
    let mut plan = Plan::default();
    for src in sources {
        let name = posix::file_name(src).to_owned();
        let mut stack = vec![(src.clone(), dest_dir.join(&name))];
        while let Some((s, d)) = stack.pop() {
            stop.check()?;
            let e = rfs.stat(&s).await?;
            let kind = match e.kind {
                FileKind::Symlink if e.target_is_dir => {
                    plan.skipped.push(s);
                    continue;
                }
                // A link to a file is downloaded as the file (unless it's dangling).
                FileKind::Symlink => match rfs.canonicalize(&s).await.ok() {
                    Some(t) if rfs.stat(&t).await.is_ok_and(|t| t.kind == FileKind::File) => {
                        FileKind::File
                    }
                    _ => {
                        plan.skipped.push(s);
                        continue;
                    }
                },
                k => k,
            };
            let exists = tokio::fs::symlink_metadata(&d).await.is_ok();
            match kind {
                FileKind::Dir => {
                    plan.push(PlanItem {
                        src: s.clone(),
                        dst: d.display().to_string(),
                        size: 0,
                        is_dir: true,
                        exists,
                        mtime: e.mtime,
                        perms: e.permissions,
                    });
                    let mut children = rfs.list(&s).await?;
                    children.sort_by(|a, b| b.name.cmp(&a.name));
                    for c in children {
                        stack.push((c.path, d.join(&c.name)));
                    }
                }
                FileKind::File => {
                    let size = if e.kind == FileKind::Symlink {
                        rfs.stat(&rfs.canonicalize(&s).await?).await?.size
                    } else {
                        e.size
                    };
                    plan.push(PlanItem {
                        src: s,
                        dst: d.display().to_string(),
                        size,
                        is_dir: false,
                        exists,
                        mtime: e.mtime,
                        perms: e.permissions,
                    });
                }
                _ => plan.skipped.push(s),
            }
        }
    }
    order(&mut plan);
    Ok(plan)
}

/// Folders first in discovery order (parents precede children), then files.
/// Folders first (parents before children), then files.
pub fn order(plan: &mut Plan) {
    plan.items.sort_by_key(|i| !i.is_dir);
}
