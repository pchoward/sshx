//! Recursive upload/download between the local disk and the server.
//!
//! Phase 3 scope: plan (expand folders, find conflicts) → copy with
//! progress and stop. The queue, concurrency, resume and retry come in
//! Phase 4 on top of these pieces.

use std::path::{Path, PathBuf};

use russh_sftp::client::SftpSession;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
    fn push(&mut self, item: PlanItem) {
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

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: u64,
    pub files: u64,
    /// Source path of the file being copied.
    pub current: String,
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
                        src: e.path,
                        exists: rfs.exists(&d).await?,
                        dst: d,
                        size,
                        is_dir: false,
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
fn order(plan: &mut Plan) {
    plan.items.sort_by_key(|i| !i.is_dir);
}

const CHUNK: usize = 256 * 1024;

/// Copy everything in `plan`. Existing files are replaced when `overwrite`,
/// otherwise skipped. Stops at the first error; a partly written file is
/// removed. `progress` is called after every chunk.
pub async fn run(
    sftp: &SftpSession,
    dir: Direction,
    plan: &Plan,
    overwrite: bool,
    stop: &StopToken,
    mut progress: impl FnMut(&Progress),
) -> Result<Progress> {
    let mut p = Progress {
        total_bytes: plan.total_bytes,
        files: plan.files,
        ..Default::default()
    };
    let mut buf = vec![0u8; CHUNK];
    for item in &plan.items {
        stop.check()?;
        if item.is_dir {
            if !item.exists {
                match dir {
                    Direction::Upload => sftp
                        .create_dir(item.dst.as_str())
                        .await
                        .map_err(|e| Error::fs_sftp("create the folder", &item.dst, e))?,
                    Direction::Download => tokio::fs::create_dir(&item.dst)
                        .await
                        .map_err(|e| Error::fs_io("create the folder", Path::new(&item.dst), e))?,
                }
            }
            continue;
        }
        p.current = item.src.clone();
        if item.exists && !overwrite {
            p.done_files += 1;
            p.done_bytes += item.size;
            progress(&p);
            continue;
        }
        let res = match dir {
            Direction::Upload => {
                upload_file(sftp, item, &mut buf, &mut p, stop, &mut progress).await
            }
            Direction::Download => {
                download_file(sftp, item, &mut buf, &mut p, stop, &mut progress).await
            }
        };
        if let Err(e) = res {
            // Don't leave a truncated file behind.
            match dir {
                Direction::Upload => {
                    let _ = sftp.remove_file(item.dst.as_str()).await;
                }
                Direction::Download => {
                    let _ = tokio::fs::remove_file(&item.dst).await;
                }
            }
            return Err(e);
        }
        p.done_files += 1;
        progress(&p);
    }
    Ok(p)
}

async fn upload_file(
    sftp: &SftpSession,
    item: &PlanItem,
    buf: &mut [u8],
    p: &mut Progress,
    stop: &StopToken,
    progress: &mut impl FnMut(&Progress),
) -> Result<()> {
    let src = Path::new(&item.src);
    let mut local = tokio::fs::File::open(src)
        .await
        .map_err(|e| Error::fs_io("read", src, e))?;
    let mut remote = sftp
        .create(item.dst.as_str())
        .await
        .map_err(|e| Error::fs_sftp("write", &item.dst, e))?;
    loop {
        stop.check()?;
        let n = local
            .read(buf)
            .await
            .map_err(|e| Error::fs_io("read", src, e))?;
        if n == 0 {
            break;
        }
        remote
            .write_all(&buf[..n])
            .await
            .map_err(|e| Error::fs_io("write", Path::new(&item.dst), e))?;
        p.done_bytes += n as u64;
        progress(p);
    }
    remote
        .shutdown()
        .await
        .map_err(|e| Error::fs_io("write", Path::new(&item.dst), e))?;
    Ok(())
}

async fn download_file(
    sftp: &SftpSession,
    item: &PlanItem,
    buf: &mut [u8],
    p: &mut Progress,
    stop: &StopToken,
    progress: &mut impl FnMut(&Progress),
) -> Result<()> {
    let dst = Path::new(&item.dst);
    let mut remote = sftp
        .open(item.src.as_str())
        .await
        .map_err(|e| Error::fs_sftp("read", &item.src, e))?;
    let mut local = tokio::fs::File::create(dst)
        .await
        .map_err(|e| Error::fs_io("write", dst, e))?;
    loop {
        stop.check()?;
        let n = remote
            .read(buf)
            .await
            .map_err(|e| Error::fs_io("read", Path::new(&item.src), e))?;
        if n == 0 {
            break;
        }
        local
            .write_all(&buf[..n])
            .await
            .map_err(|e| Error::fs_io("write", dst, e))?;
        p.done_bytes += n as u64;
        progress(p);
    }
    local
        .flush()
        .await
        .map_err(|e| Error::fs_io("write", dst, e))?;
    Ok(())
}
