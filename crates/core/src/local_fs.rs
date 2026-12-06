//! The local file system, with the same model as the remote one. All calls
//! run on tokio's blocking pool so a slow disk or network share can't stall
//! the async runtime.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::fs::{DirSize, FileEntry, FileKind};
use crate::remote_fs::StopToken;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Other(format!("internal error: {e}")))?
}

/// The user's home folder (falls back to the first root).
pub fn home() -> String {
    std::env::home_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| roots().into_iter().next().unwrap_or_else(|| "/".into()))
}

/// `/` on Unix; the existing drive letters on Windows.
pub fn roots() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .map(|c| format!("{}:\\", c as char))
            .filter(|d| Path::new(d).exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".into()]
    }
}

pub async fn list(dir: impl Into<PathBuf>) -> Result<Vec<FileEntry>> {
    let dir = dir.into();
    blocking(move || {
        let rd = std::fs::read_dir(&dir).map_err(|e| Error::fs_io("open the folder", &dir, e))?;
        let mut out = Vec::new();
        for de in rd {
            let Ok(de) = de else { continue };
            if let Ok(e) = entry_for(&de.path()) {
                out.push(e);
            }
        }
        Ok(out)
    })
    .await
}

pub async fn stat(path: impl Into<PathBuf>) -> Result<FileEntry> {
    let path = path.into();
    blocking(move || entry_for(&path)).await
}

fn entry_for(path: &Path) -> Result<FileEntry> {
    let md = std::fs::symlink_metadata(path).map_err(|e| Error::fs_io("read", path, e))?;
    let ft = md.file_type();
    let kind = if ft.is_symlink() {
        FileKind::Symlink
    } else if ft.is_dir() {
        FileKind::Dir
    } else if ft.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    };
    let (link_target, target_is_dir) = if kind == FileKind::Symlink {
        (
            std::fs::read_link(path)
                .ok()
                .map(|t| t.display().to_string()),
            std::fs::metadata(path).is_ok_and(|m| m.is_dir()),
        )
    } else {
        (None, false)
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    #[cfg(unix)]
    let (permissions, hidden) = {
        use std::os::unix::fs::PermissionsExt;
        (
            Some(md.permissions().mode() & 0o7777),
            name.starts_with('.'),
        )
    };
    #[cfg(windows)]
    let (permissions, hidden) = {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        (
            None,
            name.starts_with('.') || md.file_attributes() & HIDDEN != 0,
        )
    };
    Ok(FileEntry {
        path: path.display().to_string(),
        kind,
        size: if kind == FileKind::File { md.len() } else { 0 },
        mtime,
        permissions,
        owner: None,
        group: None,
        link_target,
        target_is_dir,
        hidden,
        name,
    })
}

pub async fn mkdir(path: impl Into<PathBuf>) -> Result<()> {
    let path = path.into();
    blocking(move || {
        std::fs::create_dir(&path).map_err(|e| Error::fs_io("create the folder", &path, e))
    })
    .await
}

/// Rename/move; refuses to replace an existing target.
pub async fn rename(from: impl Into<PathBuf>, to: impl Into<PathBuf>) -> Result<()> {
    let (from, to) = (from.into(), to.into());
    blocking(move || {
        if std::fs::symlink_metadata(&to).is_ok() {
            return Err(Error::fs_io(
                "rename",
                &to,
                std::io::ErrorKind::AlreadyExists.into(),
            ));
        }
        std::fs::rename(&from, &to).map_err(|e| Error::fs_io("rename", &from, e))
    })
    .await
}

/// Delete a file, a link (never what it points to) or a whole folder.
pub async fn remove(path: impl Into<PathBuf>, stop: StopToken) -> Result<()> {
    let path = path.into();
    blocking(move || {
        let md = std::fs::symlink_metadata(&path).map_err(|e| Error::fs_io("delete", &path, e))?;
        if !md.is_dir() {
            let r = std::fs::remove_file(&path);
            // A directory symlink on Windows is removed with remove_dir.
            #[cfg(windows)]
            let r = r.or_else(|_| std::fs::remove_dir(&path));
            return r.map_err(|e| Error::fs_io("delete", &path, e));
        }
        remove_tree(&path, &stop)
    })
    .await
}

fn remove_tree(dir: &Path, stop: &StopToken) -> Result<()> {
    stop.check()?;
    for de in std::fs::read_dir(dir).map_err(|e| Error::fs_io("delete", dir, e))? {
        let p = de.map_err(|e| Error::fs_io("delete", dir, e))?.path();
        let md = std::fs::symlink_metadata(&p).map_err(|e| Error::fs_io("delete", &p, e))?;
        if md.is_dir() {
            remove_tree(&p, stop)?;
        } else {
            stop.check()?;
            let r = std::fs::remove_file(&p);
            #[cfg(windows)]
            let r = r.or_else(|_| std::fs::remove_dir(&p));
            r.map_err(|e| Error::fs_io("delete", &p, e))?;
        }
    }
    std::fs::remove_dir(dir).map_err(|e| Error::fs_io("delete", dir, e))
}

pub async fn dir_size(path: impl Into<PathBuf>, stop: StopToken) -> Result<DirSize> {
    let path = path.into();
    blocking(move || {
        let mut total = DirSize::default();
        let mut stack = vec![path.clone()];
        while let Some(dir) = stack.pop() {
            stop.check()?;
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) if dir == path => return Err(Error::fs_io("open the folder", &dir, e)),
                Err(_) => {
                    total.errors += 1;
                    continue;
                }
            };
            for de in rd.flatten() {
                match de.path().symlink_metadata() {
                    Ok(m) if m.is_dir() => {
                        total.dirs += 1;
                        stack.push(de.path());
                    }
                    Ok(m) => {
                        total.files += 1;
                        total.bytes += m.len();
                    }
                    Err(_) => total.errors += 1,
                }
            }
        }
        Ok(total)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_ops() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::write(root.join("a.txt"), b"12345").unwrap();
        std::fs::write(root.join(".dot"), b"").unwrap();
        mkdir(root.join("sub")).await.unwrap();
        std::fs::write(root.join("sub/b.bin"), vec![0u8; 100]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("sub", root.join("link")).unwrap();

        let mut l = list(root).await.unwrap();
        l.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = l.iter().map(|e| e.name.as_str()).collect();
        let expected: &[&str] = if cfg!(unix) {
            &[".dot", "a.txt", "link", "sub"]
        } else {
            &[".dot", "a.txt", "sub"]
        };
        assert_eq!(names, expected);
        let a = l.iter().find(|e| e.name == "a.txt").unwrap();
        assert_eq!((a.kind, a.size), (FileKind::File, 5));
        assert!(l.iter().find(|e| e.name == ".dot").unwrap().hidden);
        #[cfg(unix)]
        {
            let link = l.iter().find(|e| e.name == "link").unwrap();
            assert_eq!(link.kind, FileKind::Symlink);
            assert!(link.target_is_dir);
            assert_eq!(link.link_target.as_deref(), Some("sub"));
        }

        let s = dir_size(root, StopToken::new()).await.unwrap();
        // Links are counted (their own size: 3 bytes for "sub"), not followed.
        let link_len = if cfg!(unix) { 3 } else { 0 };
        assert_eq!((s.bytes, s.dirs), (105 + link_len, 1));

        let err = rename(root.join("a.txt"), root.join("sub"))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("It already exists: {}", root.join("sub").display())
        );
        rename(root.join("a.txt"), root.join("c.txt"))
            .await
            .unwrap();

        // Removing the link must not touch its target.
        #[cfg(unix)]
        {
            remove(root.join("link"), StopToken::new()).await.unwrap();
            assert!(root.join("sub/b.bin").exists());
        }
        remove(root.join("sub"), StopToken::new()).await.unwrap();
        assert!(!root.join("sub").exists());
        let err = list(root.join("missing")).await.unwrap_err();
        assert!(
            err.to_string().starts_with("No such file or directory"),
            "{err}"
        );
    }
}
