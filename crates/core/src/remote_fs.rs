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
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};

use crate::error::{Error, Result};
use crate::fs::{DirSize, FileEntry, FileKind, parse_longname_owner, posix};

/// Read/write request size for whole-file access (every server accepts 32 KiB).
const IO_CHUNK: u32 = 32 * 1024;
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

use crate::scp::Scp;

enum Backend {
    Sftp(SftpFs),
    Scp { client: Scp, home: String },
}

pub struct RemoteFs(Backend);

impl RemoteFs {
    pub(crate) async fn new(raw: RawSftpSession) -> Result<Self> {
        Ok(Self(Backend::Sftp(SftpFs::new(raw).await?)))
    }

    pub(crate) async fn new_scp(client: Scp) -> Result<Self> {
        let home = client.canonicalize(".").await?;
        Ok(Self(Backend::Scp { client, home }))
    }

    pub fn is_scp(&self) -> bool {
        matches!(self.0, Backend::Scp { .. })
    }

    pub fn home(&self) -> &str {
        match &self.0 {
            Backend::Sftp(fs) => &fs.home,
            Backend::Scp { home, .. } => home,
        }
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        match &self.0 {
            Backend::Sftp(fs) => fs.canonicalize(path).await,
            Backend::Scp { client, .. } => client.canonicalize(path).await,
        }
    }

    pub async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        match &self.0 {
            Backend::Sftp(fs) => fs.list(path).await,
            Backend::Scp { client, .. } => client.list(path).await,
        }
    }

    pub async fn stat(&self, path: &str) -> Result<FileEntry> {
        match &self.0 {
            Backend::Sftp(fs) => fs.stat(path).await,
            Backend::Scp { client, .. } => client
                .stat(path, false)
                .await?
                .map(|metadata| metadata.entry)
                .ok_or_else(|| {
                    Error::fs_io(
                        "read",
                        std::path::Path::new(path),
                        std::io::ErrorKind::NotFound.into(),
                    )
                }),
        }
    }

    pub async fn exists(&self, path: &str) -> Result<bool> {
        match &self.0 {
            Backend::Sftp(fs) => fs.exists(path).await,
            Backend::Scp { client, .. } => Ok(client.stat(path, false).await?.is_some()),
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.mkdir(path).await,
            Backend::Scp { client, .. } => client.mkdir(path).await,
        }
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.rename(from, to).await,
            Backend::Scp { client, .. } => client.rename(from, to, false).await,
        }
    }

    pub async fn read_file(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        match &self.0 {
            Backend::Sftp(fs) => fs.read_file(path, max).await,
            Backend::Scp { client, .. } => client.read_file(path, max).await,
        }
    }

    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.write_file(path, data).await,
            Backend::Scp { client, .. } => client.write_file(path, data, false).await,
        }
    }

    pub async fn create_private(&self, path: &str, data: &[u8]) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.create_private(path, data).await,
            Backend::Scp { client, .. } => client.write_file(path, data, true).await,
        }
    }

    pub async fn set_permissions(&self, path: &str, mode: u32) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.set_permissions(path, mode).await,
            Backend::Scp { client, .. } => client.chmod(path, mode).await,
        }
    }

    pub async fn change_attrs(
        &self,
        paths: &[String],
        change: &AttrChange,
        recurse: Recurse,
        stop: &StopToken,
        progress: impl FnMut(u64),
    ) -> Result<ChangeReport> {
        match &self.0 {
            Backend::Sftp(fs) => {
                fs.change_attrs(paths, change, recurse, stop, progress)
                    .await
            }
            Backend::Scp { client, .. } => {
                client
                    .change_attrs(paths, change, recurse, stop, progress)
                    .await
            }
        }
    }

    pub async fn symlink(&self, link: &str, target: &str) -> Result<()> {
        match &self.0 {
            Backend::Sftp(fs) => fs.symlink(link, target).await,
            Backend::Scp { client, .. } => client.symlink(link, target).await,
        }
    }

    pub async fn remove(&self, path: &str, stop: &StopToken) -> Result<()> {
        let client = match &self.0 {
            Backend::Scp { client, .. } => client,
            Backend::Sftp(fs) => return fs.remove(path, stop).await,
        };
        if self.stat(path).await?.kind != FileKind::Dir {
            stop.check()?;
            return client.remove(path).await;
        }
        let mut stack = vec![(path.to_owned(), false)];
        while let Some((dir, visited)) = stack.pop() {
            stop.check()?;
            if visited {
                client.rmdir(&dir).await?;
            } else {
                stack.push((dir.clone(), true));
                for entry in client.list(&dir).await? {
                    stop.check()?;
                    if entry.kind == FileKind::Dir {
                        stack.push((entry.path, false));
                    } else {
                        client.remove(&entry.path).await?;
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn dir_size(&self, path: &str, stop: &StopToken) -> Result<DirSize> {
        let mut total = DirSize::default();
        let mut stack = vec![path.to_owned()];
        let mut first = true;
        while let Some(dir) = stack.pop() {
            stop.check()?;
            let entries = match self.list(&dir).await {
                Ok(entries) => entries,
                Err(error) if first => return Err(error),
                Err(_) => {
                    total.errors += 1;
                    continue;
                }
            };
            first = false;
            for entry in entries {
                if entry.kind == FileKind::Dir {
                    total.dirs += 1;
                    stack.push(entry.path);
                } else {
                    total.files += 1;
                    total.bytes += entry.size;
                }
            }
        }
        Ok(total)
    }
}

struct SftpFs {
    raw: Arc<RawSftpSession>,
    home: String,
}

impl SftpFs {
    pub(crate) async fn new(raw: RawSftpSession) -> Result<Self> {
        raw.init().await?;
        let raw = Arc::new(raw);
        let home = realpath(&raw, ".").await?;
        Ok(Self { raw, home })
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

    /// Whole file into memory, for the editor. Refuses files over `max`
    /// bytes (checked before and while reading).
    pub async fn read_file(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        let err = |e| Error::fs_sftp("open", path, e);
        let handle = self
            .raw
            .open(path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(err)?
            .handle;
        let result = async {
            let size = self
                .raw
                .fstat(handle.clone())
                .await
                .map_err(err)?
                .attrs
                .size;
            if size.is_some_and(|s| s > max) {
                return Err(Error::too_large(path, max));
            }
            let mut out = Vec::with_capacity(size.unwrap_or(0) as usize);
            loop {
                match self
                    .raw
                    .read(handle.clone(), out.len() as u64, IO_CHUNK)
                    .await
                {
                    Ok(d) if d.data.is_empty() => break,
                    Ok(d) => out.extend_from_slice(&d.data),
                    Err(russh_sftp::client::error::Error::Status(s))
                        if s.status_code == StatusCode::Eof =>
                    {
                        break;
                    }
                    Err(e) => return Err(Error::fs_sftp("read", path, e)),
                }
                if out.len() as u64 > max {
                    return Err(Error::too_large(path, max));
                }
            }
            Ok(out)
        }
        .await;
        let _ = self.raw.close(handle.clone()).await;
        result
    }

    /// Replaces a file's contents in place (open with truncate), so its
    /// owner, group and permissions stay as they were. Creates it if missing.
    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<()> {
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
        self.write_with(path, data, flags, FileAttributes::empty())
            .await
    }

    /// Creates a new file readable only by the user (mode 600); fails if
    /// the name exists, so a planted file or link in `/tmp` is never used.
    pub async fn create_private(&self, path: &str, data: &[u8]) -> Result<()> {
        let attrs = FileAttributes {
            permissions: Some(0o600),
            ..FileAttributes::empty()
        };
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        self.write_with(path, data, flags, attrs).await
    }

    async fn write_with(
        &self,
        path: &str,
        data: &[u8],
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<()> {
        let handle = self
            .raw
            .open(path, flags, attrs)
            .await
            .map_err(|e| Error::fs_sftp("save", path, e))?
            .handle;
        let mut result = Ok(());
        for (i, chunk) in data.chunks(IO_CHUNK as usize).enumerate() {
            let at = (i * IO_CHUNK as usize) as u64;
            if let Err(e) = self.raw.write(handle.clone(), at, chunk.to_vec()).await {
                result = Err(Error::fs_sftp("save", path, e));
                break;
            }
        }
        let closed = self.raw.close(handle.clone()).await;
        result?;
        closed.map_err(|e| Error::fs_sftp("save", path, e))?;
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

    /// chmod / chown, optionally into folders. Symlinks are skipped (SFTP
    /// `setstat` would change their target) and never followed. Keeps going
    /// after a failure; the report lists what failed.
    pub async fn change_attrs(
        &self,
        paths: &[String],
        change: &AttrChange,
        recurse: Recurse,
        stop: &StopToken,
        mut progress: impl FnMut(u64),
    ) -> Result<ChangeReport> {
        let mut report = ChangeReport::default();
        // (path, attrs, is a selected item)
        let mut todo: Vec<(String, FileAttributes, bool)> = Vec::new();
        for p in paths {
            match self.raw.lstat(p.as_str()).await {
                Ok(a) => todo.push((p.clone(), a.attrs, true)),
                Err(e) => report.fail(p, Error::fs_sftp("change", p, e)),
            }
        }
        while !todo.is_empty() {
            stop.check()?;
            // Apply to this batch in parallel (requests are pipelined).
            let batch: Vec<_> = todo.drain(..todo.len().min(64)).collect();
            let mut dirs = Vec::new();
            let results = join_all(batch.iter().map(|(path, attrs, selected)| async move {
                let kind = kind_of(attrs);
                if kind == FileKind::Symlink {
                    return Ok(false);
                }
                let wanted = match recurse {
                    Recurse::FilesOnly => kind != FileKind::Dir,
                    Recurse::DirsOnly => kind == FileKind::Dir,
                    Recurse::None | Recurse::All => true,
                };
                if !(wanted || (*selected && recurse == Recurse::None)) {
                    return Ok(false);
                }
                let new = change.attrs_for(attrs);
                self.raw
                    .setstat(path.as_str(), new)
                    .await
                    .map(|_| true)
                    .map_err(|e| Error::fs_sftp("change", path, e))
            }))
            .await;
            for ((path, attrs, _), r) in batch.into_iter().zip(results) {
                match r {
                    Ok(true) => report.changed += 1,
                    Ok(false) => report.skipped += 1,
                    Err(e) => report.fail(&path, e),
                }
                progress(report.changed + report.skipped + report.failed);
                if recurse != Recurse::None && kind_of(&attrs) == FileKind::Dir {
                    dirs.push(path);
                }
            }
            for d in dirs {
                stop.check()?;
                match self.raw.opendir(d.as_str()).await {
                    Ok(h) => {
                        let h = h.handle;
                        loop {
                            match self.raw.readdir(h.clone()).await {
                                Ok(n) => {
                                    for f in n.files {
                                        let name = f.filename.to_string();
                                        if name != "." && name != ".." {
                                            todo.push((posix::join(&d, &name), f.attrs, false));
                                        }
                                    }
                                }
                                Err(russh_sftp::client::error::Error::Status(s))
                                    if s.status_code == StatusCode::Eof =>
                                {
                                    break;
                                }
                                Err(e) => {
                                    report.fail(&d, Error::fs_sftp("open the folder", &d, e));
                                    break;
                                }
                            }
                        }
                        let _ = self.raw.close(h).await;
                    }
                    Err(e) => report.fail(&d, Error::fs_sftp("open the folder", &d, e)),
                }
            }
        }
        Ok(report)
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

/// Permission bits to set and to clear: `new = (old & !clear) | set`.
/// Bits in neither stay as they are (a "mixed" checkbox in the dialog).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeChange {
    pub set: u32,
    pub clear: u32,
}

impl ModeChange {
    pub fn apply(&self, old: u32) -> u32 {
        ((old & !self.clear) | self.set) & 0o7777
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttrChange {
    pub mode: Option<ModeChange>,
    /// Numeric ids (SFTP v3 has no names).
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl AttrChange {
    fn attrs_for(&self, old: &FileAttributes) -> FileAttributes {
        let mut a = FileAttributes::empty();
        if let Some(m) = &self.mode {
            a.permissions = Some(m.apply(old.permissions.unwrap_or(0)));
        }
        if self.uid.is_some() || self.gid.is_some() {
            // SFTP sets both ids together.
            a.uid = self.uid.or(old.uid);
            a.gid = self.gid.or(old.gid);
        }
        a
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Recurse {
    /// Only the selected items.
    #[default]
    None,
    /// Selected items and everything in folders.
    All,
    FilesOnly,
    DirsOnly,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeReport {
    pub changed: u64,
    /// Symlinks, and items the file/folder filter left out.
    pub skipped: u64,
    pub failed: u64,
    /// The first failures: (path, reason).
    pub errors: Vec<(String, String)>,
}

impl ChangeReport {
    pub(crate) fn fail(&mut self, path: &str, e: Error) {
        self.failed += 1;
        if self.errors.len() < 20 {
            let reason = match &e {
                Error::Fs { reason, .. } => reason.clone(),
                other => other.to_string(),
            };
            self.errors.push((path.to_owned(), reason));
        }
    }
}

#[cfg(test)]
mod attr_tests {
    use super::*;

    #[test]
    fn mode_change_keeps_mixed_bits() {
        let m = ModeChange {
            set: 0o040,
            clear: 0o002,
        };
        assert_eq!(m.apply(0o606), 0o644);
        assert_eq!(m.apply(0o4755), 0o4755);
        let all = ModeChange {
            set: 0o640,
            clear: 0o7777,
        };
        assert_eq!(all.apply(0o4777), 0o640);
    }

    #[test]
    fn owner_change_keeps_the_other_id() {
        let c = AttrChange {
            mode: None,
            uid: None,
            gid: Some(50),
        };
        let old = FileAttributes {
            uid: Some(1000),
            gid: Some(1000),
            permissions: Some(0o644),
            ..FileAttributes::empty()
        };
        let a = c.attrs_for(&old);
        assert_eq!((a.uid, a.gid, a.permissions), (Some(1000), Some(50), None));
    }
}
