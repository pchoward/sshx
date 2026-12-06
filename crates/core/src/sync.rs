//! Folder compare and sync between a local and a remote folder.
//!
//! [`walk_local`] / [`walk_remote`] list both trees (relative `/` paths;
//! symlinks are not followed), [`diff`] works out what to do, and the app
//! turns the chosen actions into deletes plus a transfer-queue plan.
//!
//! - **Mirror**: make the destination the same as the source (copy new and
//!   changed files, delete what isn't in the source).
//! - **Update**: copy files that are new or newer in the source; nothing is
//!   deleted and newer destination files are kept.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::fs::{FileKind, posix};
use crate::local_fs;
use crate::remote_fs::{RemoteFs, StopToken};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<i64>,
    pub perms: Option<u32>,
}

/// Relative path (`a/b.txt`) → metadata. Sorted, so parents come first.
pub type Tree = BTreeMap<String, Meta>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    #[default]
    Update,
    Mirror,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Compare {
    /// Size and modification time (within `tolerance_secs`).
    #[default]
    SizeAndTime,
    SizeOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncOptions {
    pub mode: SyncMode,
    pub compare: Compare,
    /// Times this close count as equal (FAT has 2 s steps; clocks drift).
    pub tolerance_secs: i64,
    /// Include dotfiles and dot-folders.
    pub include_hidden: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            mode: SyncMode::Update,
            compare: Compare::SizeAndTime,
            tolerance_secs: 2,
            include_hidden: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    /// Not at the destination: create the folder / copy the file.
    Create,
    /// Both have it but it differs: copy over the destination's.
    Update,
    /// Only at the destination (mirror): delete it.
    Delete,
    /// Differs, but this mode leaves it (e.g. newer at the destination in
    /// Update mode, or a file where the other side has a folder).
    Keep,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncAction {
    pub path: String,
    pub kind: ActionKind,
    pub is_dir: bool,
    pub src: Option<Meta>,
    pub dst: Option<Meta>,
    /// Plain language, for the preview.
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub actions: Vec<SyncAction>,
    /// Files that are the same on both sides.
    pub same: u64,
}

fn hidden(rel: &str) -> bool {
    rel.split('/').any(|p| p.starts_with('.'))
}

fn under(path: &str, dir: &str) -> bool {
    path.len() > dir.len() && path.starts_with(dir) && path.as_bytes()[dir.len()] == b'/'
}

/// What it takes to bring `dst` in line with `src`.
pub fn diff(src: &Tree, dst: &Tree, o: &SyncOptions) -> DiffResult {
    let mut out = DiffResult::default();
    let keep = |(p, _): &(&String, &Meta)| o.include_hidden || !hidden(p);
    // Destination folders that will be deleted whole (their contents are covered).
    let mut deleted_dirs: Vec<String> = Vec::new();
    // Source folders created whole (their contents are all Create).
    let mut created_dirs: Vec<&str> = Vec::new();

    for (p, s) in src.iter().filter(keep) {
        let d = dst.get(p);
        let act = |kind, reason: &str| SyncAction {
            path: p.clone(),
            kind,
            is_dir: s.is_dir,
            src: Some(*s),
            dst: d.copied(),
            reason: reason.to_owned(),
        };
        match d {
            None => {
                let inside_new = created_dirs.iter().any(|c| under(p, c));
                if s.is_dir {
                    created_dirs.push(p);
                }
                out.actions.push(act(
                    ActionKind::Create,
                    if inside_new {
                        "In a new folder"
                    } else {
                        "Not at the destination"
                    },
                ));
            }
            Some(d) if d.is_dir != s.is_dir => {
                let reason = if s.is_dir {
                    "A file at the destination has this folder's name"
                } else {
                    "A folder at the destination has this file's name"
                };
                if o.mode == SyncMode::Mirror {
                    // Replace: delete the destination's, then create.
                    out.actions.push(SyncAction {
                        path: p.clone(),
                        kind: ActionKind::Delete,
                        is_dir: d.is_dir,
                        src: None,
                        dst: Some(*d),
                        reason: reason.into(),
                    });
                    if d.is_dir {
                        deleted_dirs.push(p.clone());
                    }
                    if s.is_dir {
                        created_dirs.push(p);
                    }
                    out.actions.push(act(ActionKind::Create, reason));
                } else {
                    out.actions.push(act(ActionKind::Keep, reason));
                }
            }
            Some(_) if s.is_dir => {} // both folders: compare the contents
            Some(d) => {
                let size_differs = s.size != d.size;
                let (newer_src, newer_dst) = match (s.mtime, d.mtime) {
                    (Some(a), Some(b)) => (a > b + o.tolerance_secs, b > a + o.tolerance_secs),
                    _ => (false, false),
                };
                let differs = match o.compare {
                    Compare::SizeOnly => size_differs,
                    Compare::SizeAndTime => size_differs || newer_src || newer_dst,
                };
                if !differs {
                    out.same += 1;
                    continue;
                }
                let reason = if newer_src {
                    "Newer in the source"
                } else if newer_dst {
                    "Newer at the destination"
                } else {
                    "Different size"
                };
                let copy = match o.mode {
                    SyncMode::Mirror => true,
                    // Same time but a different size counts as changed;
                    // with no times, size decides.
                    SyncMode::Update => !newer_dst && (newer_src || size_differs),
                };
                out.actions.push(act(
                    if copy {
                        ActionKind::Update
                    } else {
                        ActionKind::Keep
                    },
                    reason,
                ));
            }
        }
    }

    if o.mode == SyncMode::Mirror {
        for (p, d) in dst.iter().filter(keep) {
            if src.contains_key(p) || deleted_dirs.iter().any(|x| under(p, x)) {
                continue;
            }
            if d.is_dir {
                deleted_dirs.push(p.clone());
            }
            out.actions.push(SyncAction {
                path: p.clone(),
                kind: ActionKind::Delete,
                is_dir: d.is_dir,
                src: None,
                dst: Some(*d),
                reason: "Not in the source".into(),
            });
        }
    }
    out.actions.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then((a.kind as u8).cmp(&(b.kind as u8)))
    });
    out
}

/// Everything under a local folder (links are not followed and are left
/// out, like special files). Also returns the paths left out.
pub async fn walk_local(root: &Path, stop: &StopToken) -> Result<(Tree, Vec<String>)> {
    let mut tree = Tree::new();
    let mut skipped = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        stop.check()?;
        for e in local_fs::list(dir.clone()).await? {
            let r = if rel.is_empty() {
                e.name.clone()
            } else {
                format!("{rel}/{}", e.name)
            };
            match e.kind {
                FileKind::Dir => {
                    tree.insert(r.clone(), meta(&e, true));
                    stack.push((PathBuf::from(&e.path), r));
                }
                FileKind::File => {
                    tree.insert(r, meta(&e, false));
                }
                _ => skipped.push(e.path),
            }
        }
    }
    Ok((tree, skipped))
}

/// Everything under a remote folder (links not followed, left out).
pub async fn walk_remote(
    rfs: &RemoteFs,
    root: &str,
    stop: &StopToken,
) -> Result<(Tree, Vec<String>)> {
    let mut tree = Tree::new();
    let mut skipped = Vec::new();
    let mut stack = vec![(root.to_owned(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        stop.check()?;
        for e in rfs.list(&dir).await? {
            let r = if rel.is_empty() {
                e.name.clone()
            } else {
                format!("{rel}/{}", e.name)
            };
            match e.kind {
                FileKind::Dir => {
                    tree.insert(r.clone(), meta(&e, true));
                    stack.push((posix::join(&dir, &e.name), r));
                }
                FileKind::File => {
                    tree.insert(r, meta(&e, false));
                }
                _ => skipped.push(e.path),
            }
        }
    }
    Ok((tree, skipped))
}

fn meta(e: &crate::fs::FileEntry, is_dir: bool) -> Meta {
    Meta {
        is_dir,
        size: if is_dir { 0 } else { e.size },
        mtime: e.mtime,
        perms: e.permissions,
    }
}

/// `root` joined with a relative `/` path, on this computer.
pub fn local_join(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(size: u64, mtime: i64) -> Meta {
        Meta {
            is_dir: false,
            size,
            mtime: Some(mtime),
            perms: None,
        }
    }
    fn d() -> Meta {
        Meta {
            is_dir: true,
            size: 0,
            mtime: None,
            perms: None,
        }
    }
    fn tree(items: &[(&str, Meta)]) -> Tree {
        items.iter().map(|(p, m)| (p.to_string(), *m)).collect()
    }
    fn kinds(r: &DiffResult) -> Vec<(String, ActionKind)> {
        r.actions.iter().map(|a| (a.path.clone(), a.kind)).collect()
    }
    fn opts(mode: SyncMode) -> SyncOptions {
        SyncOptions {
            mode,
            ..Default::default()
        }
    }
    use ActionKind::*;

    #[test]
    fn update_copies_new_and_newer_only() {
        let src = tree(&[
            ("same.txt", f(10, 1000)),
            ("newer.txt", f(10, 2000)),
            ("older.txt", f(10, 1000)),
            ("new.txt", f(5, 1000)),
            ("sz.txt", f(11, 1000)),
            ("jitter.txt", f(10, 1001)),
        ]);
        let dst = tree(&[
            ("same.txt", f(10, 1000)),
            ("newer.txt", f(10, 1000)),
            ("older.txt", f(10, 3000)),
            ("sz.txt", f(10, 1000)),
            ("jitter.txt", f(10, 1000)),
            ("extra.txt", f(1, 1)),
        ]);
        let r = diff(&src, &dst, &opts(SyncMode::Update));
        assert_eq!(
            kinds(&r),
            vec![
                ("new.txt".into(), Create),
                ("newer.txt".into(), Update),
                ("older.txt".into(), Keep),
                ("sz.txt".into(), Update),
            ]
        );
        assert_eq!(r.same, 2, "same + within tolerance");
        assert_eq!(r.actions[2].reason, "Newer at the destination");
    }

    #[test]
    fn mirror_replaces_and_deletes_whole_folders_once() {
        let src = tree(&[("a", d()), ("a/x.txt", f(1, 1)), ("older.txt", f(1, 100))]);
        let dst = tree(&[
            ("a", d()),
            ("a/x.txt", f(1, 1)),
            ("a/gone.txt", f(1, 1)),
            ("old", d()),
            ("old/deep", d()),
            ("old/deep/f", f(1, 1)),
            ("older.txt", f(1, 900)),
        ]);
        let r = diff(&src, &dst, &opts(SyncMode::Mirror));
        assert_eq!(
            kinds(&r),
            vec![
                ("a/gone.txt".into(), Delete),
                ("old".into(), Delete),
                ("older.txt".into(), Update),
            ]
        );
    }

    #[test]
    fn new_folders_and_type_clashes() {
        let src = tree(&[
            ("n", d()),
            ("n/1", f(1, 1)),
            ("clash", d()),
            ("clash/in", f(1, 1)),
        ]);
        let dst = tree(&[("clash", f(3, 3))]);
        let r = diff(&src, &dst, &opts(SyncMode::Update));
        assert_eq!(
            kinds(&r),
            vec![
                ("clash".into(), Keep),
                ("clash/in".into(), Create),
                ("n".into(), Create),
                ("n/1".into(), Create),
            ]
        );
        assert_eq!(r.actions[3].reason, "In a new folder");
        let m = diff(&src, &dst, &opts(SyncMode::Mirror));
        assert_eq!(
            kinds(&m)[..2],
            [("clash".into(), Create), ("clash".into(), Delete)]
        );
    }

    #[test]
    fn size_only_and_hidden_files() {
        let src = tree(&[
            ("a", f(1, 9999)),
            (".env", f(1, 1)),
            (".git", d()),
            (".git/x", f(1, 1)),
        ]);
        let dst = tree(&[("a", f(1, 1))]);
        let o = SyncOptions {
            compare: Compare::SizeOnly,
            include_hidden: false,
            ..Default::default()
        };
        let r = diff(&src, &dst, &o);
        assert!(r.actions.is_empty(), "{:?}", r.actions);
        assert_eq!(r.same, 1);
    }

    #[test]
    fn no_times_means_size_decides() {
        let src = tree(&[(
            "a",
            Meta {
                mtime: None,
                ..f(2, 0)
            },
        )]);
        let dst = tree(&[(
            "a",
            Meta {
                mtime: None,
                ..f(1, 0)
            },
        )]);
        assert_eq!(
            kinds(&diff(&src, &dst, &opts(SyncMode::Update))),
            vec![("a".into(), Update)]
        );
    }

    #[test]
    fn local_join_splits() {
        let p = local_join(Path::new("/tmp/x"), "a/b.txt");
        assert!(p.ends_with(Path::new("a").join("b.txt")));
    }
}
