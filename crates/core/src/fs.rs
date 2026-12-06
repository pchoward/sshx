//! File model shared by the remote (SFTP) and local file systems.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

/// One row of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    /// Absolute path (POSIX on the remote side, native on the local side).
    pub path: String,
    pub kind: FileKind,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: Option<i64>,
    /// Permission bits (`mode & 0o7777`).
    pub permissions: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    /// For symlinks: what the link points to, as stored in the link.
    pub link_target: Option<String>,
    /// For symlinks: the target exists and is a directory (navigable).
    pub target_is_dir: bool,
    /// Dotfile, or (Windows) the hidden attribute is set.
    pub hidden: bool,
}

impl FileEntry {
    /// A directory, or a symlink to one.
    pub fn is_navigable(&self) -> bool {
        self.kind == FileKind::Dir || (self.kind == FileKind::Symlink && self.target_is_dir)
    }
}

/// Totals for "folder size".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirSize {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    /// Entries that couldn't be read (permission denied etc.).
    pub errors: u64,
}

/// `rwxr-xr-x` style string for permission bits (incl. setuid/setgid/sticky).
pub fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (i, (bit, c)) in bits.iter().enumerate() {
        let set = mode & bit != 0;
        let special = match i {
            2 if mode & 0o4000 != 0 => Some(if set { 's' } else { 'S' }),
            5 if mode & 0o2000 != 0 => Some(if set { 's' } else { 'S' }),
            8 if mode & 0o1000 != 0 => Some(if set { 't' } else { 'T' }),
            _ => None,
        };
        s.push(special.unwrap_or(if set { *c } else { '-' }));
    }
    s
}

/// Owner and group from an SFTP v3 `longname` (`ls -l` style line):
/// `-rw-r--r--    1 tester   tester   1234 Dec  6 12:00 name`.
pub fn parse_longname_owner(longname: &str) -> Option<(String, String)> {
    let mut it = longname.split_whitespace();
    let perms = it.next()?;
    if perms.len() < 10 {
        return None;
    }
    let _links = it.next()?;
    let owner = it.next()?;
    let group = it.next()?;
    Some((owner.to_owned(), group.to_owned()))
}

/// POSIX path helpers for remote paths.
pub mod posix {
    /// Join `name` onto `dir` (`name` absolute → `name`).
    pub fn join(dir: &str, name: &str) -> String {
        if name.starts_with('/') {
            name.to_owned()
        } else if dir.ends_with('/') {
            format!("{dir}{name}")
        } else {
            format!("{dir}/{name}")
        }
    }

    /// Parent directory; `/` stays `/`.
    pub fn parent(path: &str) -> String {
        let t = path.trim_end_matches('/');
        match t.rfind('/') {
            Some(0) | None => "/".into(),
            Some(i) => t[..i].to_owned(),
        }
    }

    /// Last path component.
    pub fn file_name(path: &str) -> &str {
        let t = path.trim_end_matches('/');
        t.rsplit('/').next().unwrap_or(t)
    }

    /// Quote for a POSIX shell (`cd -- '<path>'`).
    pub fn shell_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
        assert_eq!(mode_string(0o4755), "rwsr-xr-x");
        assert_eq!(mode_string(0o2750), "rwxr-s---");
        assert_eq!(mode_string(0o1777), "rwxrwxrwt");
        assert_eq!(mode_string(0o1666), "rw-rw-rwT");
    }

    #[test]
    fn longname() {
        assert_eq!(
            parse_longname_owner("-rw-r--r--    1 tester   staff        6 Jan  2  2024 hello.txt"),
            Some(("tester".into(), "staff".into()))
        );
        assert_eq!(parse_longname_owner("hello.txt"), None);
        assert_eq!(parse_longname_owner(""), None);
    }

    #[test]
    fn posix_paths() {
        use posix::*;
        assert_eq!(join("/home/a", "b"), "/home/a/b");
        assert_eq!(join("/", "b"), "/b");
        assert_eq!(join("/x", "/abs"), "/abs");
        assert_eq!(parent("/home/a/"), "/home");
        assert_eq!(parent("/home"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(file_name("/home/a/"), "a");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}
