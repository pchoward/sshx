//! Browsing the remote file system over its own SFTP channel.
//!
//! Uses the raw SFTP session because only it returns SFTP v3's `longname`,
//! the one place owner/group *names* come from (attributes carry numeric
//! ids only). Bulk transfers use separate `SftpSession` channels
//! (see `transfer.rs`) so browsing stays responsive.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::future::join_all;
use russh_sftp::client::RawSftpSession;
use russh_sftp::protocol::{FileAttributes, StatusCode};

use crate::error::{Error, Result};
use crate::fs::{DirSize, FileEntry, FileKind, parse_longname_owner, posix};

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;

/// Set to stop a long recursive operation (folder size, delete).
#[derive(Debug, Clone, Default)]
pub struct StopToken(Arc<AtomicBool>);

impl StopToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub(crate) fn check(&self) -> Result<()> {
        if self.is_stopped() {
            Err(Error::Stopped)
        } else {
            Ok(())
        }
    }
}

pub(crate) fn kind_of(attrs: &FileAttributes) -> FileKind {
    match attrs.permissions.map(|p| p & S_IFMT) {
        Some(S_IFDIR) => FileKind::Dir,
        Some(S_IFREG) => FileKind::File,
        Some(S_IFLNK) => FileKind::Symlink,
        Some(_) => FileKind::Other,
        None => FileKind::File,
    }
}

pub struct RemoteFs {
    raw: Arc<RawSftpSession>,
    home: String,
}

impl RemoteFs {
    pub(crate) async fn new(raw: RawSftpSession) -> Result<Self> {
        raw.init().await.map_err(|_| Error::NoSftp)?;
        let raw = Arc::new(raw);
        let home = realpath(&raw, ".").await?;
        Ok(Self { raw, home })
    }

    /// The login directory.
    pub fn home(&self) -> &str {
        &self.home
    }

    /// Absolute, normalized path (resolves `..`, `~`-less relative paths and symlinks).
    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        realpath(&self.raw, path).await
    }

    /// Entry for one path (follows nothing: a symlink is reported as a symlink).
    pub async fn stat(&self, path: &str) -> Result<FileEntry> {
        let attrs = self
            .raw
            .lstat(path)
            .await
            .map_err(|e| Error::fs_sftp("read", path, e))?
            .attrs;
        let name = posix::file_name(path).to_owned();
        let mut e = entry(path.to_owned(), name, &attrs, None);
        self.resolve_links(std::slice::from_mut(&mut e)).await;
        Ok(e)
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        match self.raw.lstat(path).await {
            Ok(_) => Ok(true),
            Err(russh_sftp::client::error::Error::Status(s))
                if s.status_code == StatusCode::NoSuchFile =>
            {
                Ok(false)
            }
            Err(e) => Err(Error::fs_sftp("read", path, e)),
        }
    }

    /// Directory listing without `.` and `..`. Symlinks get their target
    /// and whether it's a directory.
    pub async fn list(&self, dir: &str) -> Result<Vec<FileEntry>> {
        let err = |e| Error::fs_sftp("open the folder", dir, e);
        let handle = self.raw.opendir(dir).await.map_err(err)?.handle;
        let mut out = Vec::new();
        let res = loop {
            match self.raw.readdir(handle.clone()).await {
                Ok(name) => {
                    for f in name.files {
                        let n = f.filename.to_string();
                        if n == "." || n == ".." {
                            continue;
                        }
                        out.push(entry(posix::join(dir, &n), n, &f.attrs, Some(&f.longname)));
                    }
                }
                Err(russh_sftp::client::error::Error::Status(s))
                    if s.status_code == StatusCode::Eof =>
                {
                    break Ok(());
                }
                Err(e) => break Err(err(e)),
            }
        };
        let _ = self.raw.close(handle).await;
        res?;
        self.resolve_links(&mut out).await;
        Ok(out)
    }

    /// Fill in `link_target` / `target_is_dir` (requests are pipelined).
    async fn resolve_links(&self, entries: &mut [FileEntry]) {
        let links: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == FileKind::Symlink)
            .map(|(i, _)| i)
            .collect();
        let raw = &self.raw;
        let results = join_all(links.iter().map(|&i| {
            let path = entries[i].path.clone();
            async move {
                let target = raw
                    .readlink(path.as_str())
                    .await
                    .ok()
                    .and_then(|n| n.files.into_iter().next())
                    .map(|f| f.filename.to_string());
                let is_dir = raw
                    .stat(path.as_str())
                    .await
                    .is_ok_and(|a| kind_of(&a.attrs) == FileKind::Dir);
                (target, is_dir)
            }
        }))
        .await;
        for (i, (target, is_dir)) in links.into_iter().zip(results) {
            entries[i].link_target = target;
            entries[i].target_is_dir = is_dir;
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.raw
            .mkdir(path, FileAttributes::empty())
            .await
            .map_err(|e| Error::fs_sftp("create the folder", path, e))?;
        Ok(())
    }

    /// Rename/move. Fails if `to` exists (SFTP v3 semantics).
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        if self.exists(to).await? {
            return Err(Error::Fs {
                op: "rename",
                path: to.to_owned(),
                reason: "It already exists".into(),
                detail: String::new(),
            });
        }
        self.raw
            .rename(from, to)
            .await
            .map_err(|e| Error::fs_sftp("rename", from, e))?;
        Ok(())
    }

    pub async fn set_permissions(&self, path: &str, mode: u32) -> Result<()> {
        let attrs = FileAttributes {
            permissions: Some(mode & 0o7777),
            ..FileAttributes::empty()
        };
        self.raw
            .setstat(path, attrs)
            .await
            .map_err(|e| Error::fs_sftp("change permissions of", path, e))?;
        Ok(())
    }

    pub async fn symlink(&self, link: &str, target: &str) -> Result<()> {
        // OpenSSH's sftp-server swaps the arguments of SSH_FXP_SYMLINK (a
        // long-standing quirk every client works around): target first.
        self.raw
            .symlink(target, link)
            .await
            .map_err(|e| Error::fs_sftp("create the link", link, e))?;
        Ok(())
    }

    /// Delete a file, symlink (never its target) or a folder with everything in it.
    pub async fn remove(&self, path: &str, stop: &StopToken) -> Result<()> {
        let attrs = self
            .raw
            .lstat(path)
            .await
            .map_err(|e| Error::fs_sftp("delete", path, e))?
            .attrs;
        if kind_of(&attrs) != FileKind::Dir {
            return self.remove_file(path).await;
        }
        // Iterative post-order walk: (dir, children already removed?)
        let mut stack = vec![(path.to_owned(), false)];
        while let Some((dir, done)) = stack.pop() {
            stop.check()?;
            if done {
                self.raw
                    .rmdir(dir.as_str())
                    .await
                    .map_err(|e| Error::fs_sftp("delete", &dir, e))?;
                continue;
            }
            stack.push((dir.clone(), true));
            for e in self.list(&dir).await? {
                if e.kind == FileKind::Dir {
                    stack.push((e.path, false));
                } else {
                    stop.check()?;
                    self.remove_file(&e.path).await?;
                }
            }
        }
        Ok(())
    }

    async fn remove_file(&self, path: &str) -> Result<()> {
        self.raw
            .remove(path)
            .await
            .map_err(|e| Error::fs_sftp("delete", path, e))?;
        Ok(())
    }

    /// Total size of a folder (symlinks are counted, not followed).
    /// Unreadable subfolders are counted in `errors` instead of failing.
    pub async fn dir_size(&self, path: &str, stop: &StopToken) -> Result<DirSize> {
        let mut total = DirSize::default();
        let mut stack = vec![path.to_owned()];
        let mut first = true;
        while let Some(dir) = stack.pop() {
            stop.check()?;
            let entries = match self.list(&dir).await {
                Ok(e) => e,
                Err(e) if first => return Err(e),
                Err(_) => {
                    total.errors += 1;
                    continue;
                }
            };
            first = false;
            for e in entries {
                match e.kind {
                    FileKind::Dir => {
                        total.dirs += 1;
                        stack.push(e.path);
                    }
                    _ => {
                        total.files += 1;
                        total.bytes += e.size;
                    }
                }
            }
        }
        Ok(total)
    }
}

async fn realpath(raw: &RawSftpSession, path: &str) -> Result<String> {
    let name = raw
        .realpath(path)
        .await
        .map_err(|e| Error::fs_sftp("open", path, e))?;
    name.files
        .into_iter()
        .next()
        .map(|f| f.filename.to_string())
        .ok_or_else(|| {
            Error::fs_sftp(
                "open",
                path,
                russh_sftp::client::error::Error::UnexpectedPacket,
            )
        })
}

fn entry(path: String, name: String, a: &FileAttributes, longname: Option<&str>) -> FileEntry {
    let (owner, group) = match longname.and_then(parse_longname_owner) {
        Some((o, g)) => (Some(o), Some(g)),
        None => (
            a.user.clone().or(a.uid.map(|u| u.to_string())),
            a.group.clone().or(a.gid.map(|g| g.to_string())),
        ),
    };
    FileEntry {
        path,
        kind: kind_of(a),
        size: a.size.unwrap_or(0),
        mtime: a.mtime.map(i64::from),
        permissions: a.permissions.map(|p| p & 0o7777),
        owner,
        group,
        link_target: None,
        target_is_dir: false,
        hidden: name.starts_with('.'),
        name,
    }
}
