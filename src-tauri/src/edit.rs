//! Editing remote files.
//! - Built-in editor: `edit_open` / `edit_save`, with a check that nobody
//!   changed the file on the server in between (size + modification time).
//! - Save with sudo: the text goes to a private staging file in /tmp and the
//!   UI types `sudo cp` into a terminal on the same connection, where the
//!   user enters their own sudo password (sshx never sees it).
//! - External editor: a local copy in `<data>/edit/<id>/` is opened with the
//!   system's default app (or a configured command) and uploaded whenever it
//!   changes, until the user stops watching it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sshx_core::fs::posix;
use sshx_core::text::{self, MAX_EDIT_BYTES};
use sshx_core::{Error, RemoteFs, StopToken};
use tauri::{AppHandle, Emitter};

use crate::files::{CmdError, Res, St};
use crate::state::{AppState, Lease};

/// External editors may open larger (and binary) files than the built-in one.
const MAX_EXTERNAL_BYTES: u64 = 200_000_000;
const STAGE_PREFIX: &str = "/tmp/sshx-edit-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub size: u64,
    pub mtime: Option<i64>,
}

async fn stamp(fs: &RemoteFs, path: &str) -> Result<Option<Stamp>, Error> {
    if !fs.exists(path).await? {
        return Ok(None);
    }
    let e = fs.stat(path).await?;
    Ok(Some(Stamp {
        size: e.size,
        mtime: e.mtime,
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditFile {
    /// The real path (links resolved): what gets saved.
    pub path: String,
    pub text: String,
    pub bom: bool,
    pub stamp: Stamp,
}

#[tauri::command]
pub async fn edit_open(state: St<'_>, conn_id: String, path: String) -> Res<EditFile> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let real = fs.canonicalize(&path).await?;
    let bytes = fs.read_file(&real, MAX_EDIT_BYTES).await?;
    let t = text::decode(&bytes).map_err(|n| CmdError::from(n.message().to_owned()))?;
    let stamp = stamp(&fs, &real).await?.unwrap_or(Stamp {
        size: bytes.len() as u64,
        mtime: None,
    });
    Ok(EditFile {
        path: real,
        text: t.text,
        bom: t.bom,
        stamp,
    })
}

/// Save; with `expect`, refuse (code `changed`) if the file on the server
/// no longer matches it. Permission problems come back with code `denied`.
#[tauri::command]
pub async fn edit_save(
    state: St<'_>,
    conn_id: String,
    path: String,
    text: String,
    bom: bool,
    expect: Option<Stamp>,
) -> Res<Stamp> {
    let fs = state.conn(&conn_id)?.browse().await?;
    if let Some(exp) = expect
        && let Some(cur) = stamp(&fs, &path).await?
        && cur != exp
    {
        return Err(CmdError::coded(
            "changed",
            "The file was changed on the server after you opened it",
        ));
    }
    fs.write_file(&path, &text::encode(&text, bom)).await?;
    Ok(stamp(&fs, &path).await?.unwrap_or(Stamp {
        size: 0,
        mtime: None,
    }))
}

#[tauri::command]
pub async fn edit_stat(state: St<'_>, conn_id: String, path: String) -> Res<Option<Stamp>> {
    let fs = state.conn(&conn_id)?.browse().await?;
    Ok(stamp(&fs, &path).await?)
}

/// POSIX shell single-quoting.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The line typed into the terminal for a sudo save. The leading space keeps
/// it out of most shells' history; the staging file is removed either way.
pub fn sudo_command(tmp: &str, dest: &str) -> String {
    let (t, d) = (shell_quote(tmp), shell_quote(dest));
    format!(" sudo cp -- {t} {d}; rm -f -- {t}\n")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SudoStage {
    pub tmp: String,
    /// Text to type into the terminal (ends with Enter).
    pub command: String,
}

#[tauri::command]
pub async fn edit_stage_sudo(
    state: St<'_>,
    conn_id: String,
    path: String,
    text: String,
    bom: bool,
) -> Res<SudoStage> {
    let fs = state.conn(&conn_id)?.browse().await?;
    let tmp = format!("{STAGE_PREFIX}{}", uuid::Uuid::new_v4().simple());
    fs.create_private(&tmp, &text::encode(&text, bom)).await?;
    Ok(SudoStage {
        command: sudo_command(&tmp, &path),
        tmp,
    })
}

#[tauri::command]
pub async fn edit_stage_discard(state: St<'_>, conn_id: String, tmp: String) -> Res<()> {
    let name = tmp.strip_prefix(STAGE_PREFIX).unwrap_or("");
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(CmdError::from("Not a staging file".to_owned()));
    }
    let fs = state.conn(&conn_id)?.browse().await?;
    if fs.exists(&tmp).await? {
        fs.remove(&tmp, &StopToken::new()).await?;
    }
    Ok(())
}

// ------------------------------------------------------------ external editor

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WatchState {
    Watching,
    Uploading,
    /// The server copy changed while the local copy was edited too.
    Conflict,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchView {
    pub id: String,
    pub conn_id: String,
    pub server: String,
    pub remote: String,
    pub local: String,
    pub state: WatchState,
    pub message: Option<String>,
    pub uploads: u32,
    /// Seconds since the epoch.
    pub last_upload: Option<i64>,
}

struct Watch {
    view: WatchView,
    stop: StopToken,
    /// Server copy as of the last download/upload.
    remote_stamp: Option<Stamp>,
    /// Upload even though the server copy changed (user chose Overwrite).
    force: bool,
    /// Local file (size, mtime) as last uploaded or downloaded.
    synced: Option<(u64, SystemTime)>,
    /// After a failed upload: not before this.
    retry_at: Option<std::time::Instant>,
}

#[derive(Default)]
pub struct Watches {
    app: OnceLock<AppHandle>,
    list: Mutex<Vec<Watch>>,
    seq: AtomicU64,
    /// Connections kept open for editor tabs and watches, by holder id.
    holds: Mutex<std::collections::HashMap<String, Lease>>,
}

impl Watches {
    pub fn set_app(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    fn changed(&self) {
        if let Some(a) = self.app.get() {
            let _ = a.emit("edit-watches-changed", ());
        }
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Watch)) {
        if let Some(w) = self
            .list
            .lock()
            .unwrap()
            .iter_mut()
            .find(|w| w.view.id == id)
        {
            f(w);
        }
        self.changed();
    }

    fn get(&self, id: &str) -> Option<(WatchView, Option<Stamp>, bool)> {
        self.with(id, |w| (w.view.clone(), w.remote_stamp, w.force))
    }

    fn with<T>(&self, id: &str, f: impl FnOnce(&Watch) -> T) -> Option<T> {
        self.list
            .lock()
            .unwrap()
            .iter()
            .find(|w| w.view.id == id)
            .map(f)
    }

    pub fn views(&self) -> Vec<WatchView> {
        self.list
            .lock()
            .unwrap()
            .iter()
            .map(|w| w.view.clone())
            .collect()
    }
}

/// Folder of the local copies; emptied at start (copies of a previous run).
pub fn edit_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("edit")
}

pub fn clean_edit_dir(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(edit_dir(data_dir));
}

/// Splits a command line: whitespace separates words, "double" and
/// 'single' quotes group them. `{file}` is replaced by the path; without it
/// the path is added at the end.
pub fn command_line(template: &str, file: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in template.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    let mut used = false;
    for w in &mut words {
        if w.contains("{file}") {
            *w = w.replace("{file}", file);
            used = true;
        }
    }
    if !used {
        words.push(file.to_owned());
    }
    words
}

fn open_local(path: &Path, command: Option<&str>) -> Result<(), String> {
    let p = path.to_string_lossy().into_owned();
    let mut cmd = match command.map(str::trim).filter(|c| !c.is_empty()) {
        Some(template) => {
            let words = command_line(template, &p);
            let mut c = std::process::Command::new(&words[0]);
            c.args(&words[1..]);
            c
        }
        None if cfg!(windows) => {
            // Explorer opens a file with its default app, without a console window.
            let mut c = std::process::Command::new("explorer.exe");
            c.arg(&p);
            c
        }
        None if cfg!(target_os = "macos") => {
            let mut c = std::process::Command::new("open");
            c.arg(&p);
            c
        }
        None => {
            let mut c = std::process::Command::new("xdg-open");
            c.arg(&p);
            c
        }
    };
    cmd.stdin(std::process::Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start the editor: {e}"))?;
    // Reap it when it exits (no zombie processes); the watch doesn't wait for it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn local_sig(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

#[tauri::command]
pub async fn edit_external(
    state: St<'_>,
    conn_id: String,
    path: String,
    command: Option<String>,
) -> Res<WatchView> {
    let st = state.inner().clone();
    let conn = st.conn(&conn_id)?;
    let fs = conn.browse().await?;
    let real = fs.canonicalize(&path).await?;
    // Already watched: open the same local copy again.
    let existing = st
        .watches
        .list
        .lock()
        .unwrap()
        .iter()
        .find(|w| w.view.conn_id == conn_id && w.view.remote == real)
        .map(|w| w.view.clone());
    if let Some(v) = existing {
        open_local(Path::new(&v.local), command.as_deref())?;
        return Ok(v);
    }
    let bytes = fs.read_file(&real, MAX_EXTERNAL_BYTES).await?;
    let remote_stamp = stamp(&fs, &real).await?;
    let n = st.watches.seq.fetch_add(1, Ordering::Relaxed);
    let id = format!("w{n}-{}", uuid::Uuid::new_v4().simple());
    let dir = edit_dir(&st.data_dir).join(&id);
    let name = match posix::file_name(&real) {
        "" => "file",
        n => n,
    };
    let local = dir.join(name);
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&local, &bytes))
        .map_err(|e| Error::fs_io_pub("save", &local, e))?;
    let server = st
        .conns
        .lock()
        .unwrap()
        .get(&conn_id)
        .map(|c| format!("{}@{}", c.info.username, c.info.host))
        .unwrap_or_default();
    let view = WatchView {
        id: id.clone(),
        conn_id,
        server,
        remote: real,
        local: local.to_string_lossy().into_owned(),
        state: WatchState::Watching,
        message: None,
        uploads: 0,
        last_upload: None,
    };
    let stop = StopToken::new();
    st.watches.list.lock().unwrap().push(Watch {
        view: view.clone(),
        stop: stop.clone(),
        remote_stamp,
        force: false,
        synced: local_sig(&local),
        retry_at: None,
    });
    if let Some(l) = Lease::reuse(&st, &view.conn_id) {
        st.watches.holds.lock().unwrap().insert(id.clone(), l);
    }
    st.watches.changed();
    tokio::spawn(watch_loop(st.clone(), id.clone(), local.clone(), stop));
    if let Err(e) = open_local(&local, command.as_deref()) {
        st.watches.update(&id, |w| {
            w.view.state = WatchState::Error;
            w.view.message = Some(e.clone());
        });
    }
    Ok(view)
}

async fn watch_loop(st: Arc<AppState>, id: String, local: PathBuf, stop: StopToken) {
    let mut seen = local_sig(&local);
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if stop.is_stopped() {
            break;
        }
        let now = local_sig(&local);
        // Upload once the file stopped changing for a second (editors often
        // write in several steps), and only if it differs from what we synced.
        let stable = now == seen;
        seen = now;
        let Some((synced, force, retry_at)) =
            st.watches.with(&id, |w| (w.synced, w.force, w.retry_at))
        else {
            break;
        };
        if now.is_none() || !stable || (now == synced && !force) {
            continue;
        }
        if !force && retry_at.is_some_and(|t| std::time::Instant::now() < t) {
            continue;
        }
        match upload(&st, &id, &local).await {
            // Uploaded, or a conflict (then it waits for the user's choice).
            Ok(_) => st.watches.update(&id, |w| {
                w.synced = now;
                w.retry_at = None;
            }),
            Err(e) => st.watches.update(&id, |w| {
                w.view.state = WatchState::Error;
                w.view.message = Some(format!("Not uploaded, trying again: {e}"));
                w.force = false;
                w.retry_at = Some(std::time::Instant::now() + Duration::from_secs(10));
            }),
        }
    }
}

/// `Ok(false)`: the server copy changed; nothing was uploaded.
async fn upload(st: &Arc<AppState>, id: &str, local: &Path) -> Result<bool, String> {
    let Some((view, expected, force)) = st.watches.get(id) else {
        return Ok(true);
    };
    let fs = st
        .conn(&view.conn_id)?
        .browse()
        .await
        .map_err(|e| e.to_string())?;
    let cur = stamp(&fs, &view.remote).await.map_err(|e| e.to_string())?;
    if !force && cur.is_some() && cur != expected {
        st.watches.update(id, |w| {
            w.view.state = WatchState::Conflict;
            w.view.message = Some("The file was also changed on the server".to_owned());
        });
        return Ok(false);
    }
    st.watches
        .update(id, |w| w.view.state = WatchState::Uploading);
    let data = std::fs::read(local).map_err(|e| e.to_string())?;
    fs.write_file(&view.remote, &data)
        .await
        .map_err(|e| e.to_string())?;
    let after = stamp(&fs, &view.remote).await.map_err(|e| e.to_string())?;
    st.watches.update(id, |w| {
        w.view.state = WatchState::Watching;
        w.view.message = None;
        w.view.uploads += 1;
        w.view.last_upload = Some(chrono::Utc::now().timestamp());
        w.remote_stamp = after;
        w.force = false;
    });
    Ok(true)
}

#[tauri::command]
pub fn edit_watch_list(state: St<'_>) -> Vec<WatchView> {
    state.watches.views()
}

#[tauri::command]
pub fn edit_watch_stop(state: St<'_>, id: String) {
    let removed = {
        let mut list = state.watches.list.lock().unwrap();
        list.iter()
            .position(|w| w.view.id == id)
            .map(|i| list.remove(i))
    };
    let hold = state.watches.holds.lock().unwrap().remove(&id);
    drop(hold);
    if let Some(w) = removed {
        w.stop.stop();
        if let Some(dir) = Path::new(&w.view.local).parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    state.watches.changed();
}

/// After a conflict: `overwrite` uploads the local copy anyway; otherwise
/// the server copy replaces the local one.
#[tauri::command]
pub async fn edit_watch_resolve(state: St<'_>, id: String, overwrite: bool) -> Res<()> {
    let st = state.inner().clone();
    if overwrite {
        st.watches.update(&id, |w| w.force = true);
        return Ok(());
    }
    let Some((view, _, _)) = st.watches.get(&id) else {
        return Ok(());
    };
    let fs = st.conn(&view.conn_id)?.browse().await?;
    let bytes = fs.read_file(&view.remote, MAX_EXTERNAL_BYTES).await?;
    let s = stamp(&fs, &view.remote).await?;
    let local = PathBuf::from(&view.local);
    std::fs::write(&local, bytes).map_err(|e| Error::fs_io_pub("save", &local, e))?;
    let sig = local_sig(&local);
    st.watches.update(&id, |w| {
        w.remote_stamp = s;
        w.synced = sig;
        w.view.state = WatchState::Watching;
        w.view.message = Some("Replaced with the server's copy".to_owned());
    });
    Ok(())
}

/// Keep a connection open while an editor tab uses it (like a tab's lease).
#[tauri::command]
pub fn edit_hold(state: St<'_>, holder: String, conn_id: String) -> bool {
    match Lease::reuse(state.inner(), &conn_id) {
        Some(l) => {
            state.watches.holds.lock().unwrap().insert(holder, l);
            true
        }
        None => false,
    }
}

#[tauri::command]
pub fn edit_release(state: St<'_>, holder: String) {
    // Dropped outside the lock: the last lease closes the connection.
    let l = state.watches.holds.lock().unwrap().remove(&holder);
    drop(l);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_and_sudo_line() {
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(
            sudo_command("/tmp/sshx-edit-1", "/etc/my conf"),
            " sudo cp -- '/tmp/sshx-edit-1' '/etc/my conf'; rm -f -- '/tmp/sshx-edit-1'\n"
        );
    }

    #[test]
    fn editor_command_lines() {
        assert_eq!(
            command_line("code --wait", "/x/a b"),
            ["code", "--wait", "/x/a b"]
        );
        assert_eq!(
            command_line(r#""C:\Program Files\Ed\ed.exe" -n {file}"#, "f"),
            [r"C:\Program Files\Ed\ed.exe", "-n", "f"]
        );
        assert_eq!(
            command_line("vim '+set ft=sh' --", "f"),
            ["vim", "+set ft=sh", "--", "f"]
        );
        assert_eq!(command_line("ed --file={file}", "f"), ["ed", "--file=f"]);
    }
}
