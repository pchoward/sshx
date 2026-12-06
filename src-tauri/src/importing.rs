//! Read session sources and commit selections without passing passwords over IPC.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sshx_core::import::{ParsedImport, filezilla, json, openssh, putty, securecrt, winscp};
use sshx_core::secrets::{SecretKind, secret_key};
use sshx_core::sessions::{Folder, Node, SessionTree};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use crate::state::AppState;

type St<'a> = State<'a, Arc<AppState>>;
const IMPORT_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    OpenSsh,
    Putty,
    WinScp,
    FileZilla,
    SecureCrt,
    Sshx,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    id: Uuid,
    nodes: Vec<Node>,
    password_ids: Vec<Uuid>,
    unavailable_passwords: usize,
}

#[tauri::command]
pub async fn import_preview(
    app: AppHandle,
    state: St<'_>,
    source: Source,
    path: Option<PathBuf>,
) -> Result<Preview, String> {
    let home = app.path().home_dir().ok();
    let imported = tauri::async_runtime::spawn_blocking(move || read_source(source, path, home))
        .await
        .map_err(|_| "Could not read import source".to_string())??;
    let preview = Preview {
        id: Uuid::new_v4(),
        nodes: imported.nodes.clone(),
        password_ids: imported.passwords.keys().copied().collect(),
        unavailable_passwords: imported.unavailable_passwords,
    };
    *state.import.lock().unwrap() = Some((preview.id, imported));
    Ok(preview)
}

fn read_source(
    source: Source,
    path: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<ParsedImport, String> {
    let nodes = match (source, path) {
        (Source::Putty, None) => return live_registry(true),
        (Source::WinScp, None) => return live_registry(false),
        (Source::OpenSsh, path) => {
            let home = home.ok_or_else(|| "Could not find your home directory".to_string())?;
            let path = path.unwrap_or_else(|| home.join(".ssh/config"));
            let username =
                std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default();
            openssh::sessions(&read_text(&path)?, &username, &home)?
        }
        (Source::Putty, Some(path)) => putty::parse_registry_export(&read_text(&path)?),
        (Source::WinScp, Some(path)) if extension(&path, "reg") => {
            return Ok(winscp::parse_registry_export(&read_text(&path)?));
        }
        (Source::WinScp, Some(path)) => return Ok(winscp::parse_ini(&read_text(&path)?)),
        (Source::FileZilla, Some(path)) => return filezilla::parse(&read_text(&path)?),
        (Source::SecureCrt, Some(path)) if path.is_dir() => {
            let mut result = ParsedImport::default();
            let mut files = 0;
            result.nodes =
                securecrt_directory(&path, &mut files, &mut result.unavailable_passwords, 0)?;
            return Ok(result);
        }
        (Source::SecureCrt, Some(path)) if extension(&path, "ini") => {
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("Session");
            return Ok(securecrt::parse_ini(&read_text(&path)?, name));
        }
        (Source::SecureCrt, Some(path)) => return securecrt::parse_xml(&read_text(&path)?),
        (Source::Sshx, Some(path)) => json::parse(&read_text(&path)?)?,
        _ => return Err("Choose a file to import".into()),
    };
    Ok(ParsedImport {
        nodes,
        ..ParsedImport::default()
    })
}

#[cfg(windows)]
fn live_registry(is_putty: bool) -> Result<ParsedImport, String> {
    (if is_putty {
        putty::read_registry().map(|nodes| ParsedImport {
            nodes,
            ..ParsedImport::default()
        })
    } else {
        winscp::read_registry()
    })
    .map_err(|_| "Could not read saved sessions from the Windows registry".into())
}

#[cfg(not(windows))]
fn live_registry(_: bool) -> Result<ParsedImport, String> {
    Err("Live registry import is available on Windows. Choose an exported file instead.".into())
}

fn extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn securecrt_directory(
    path: &Path,
    count: &mut usize,
    unavailable_passwords: &mut usize,
    depth: usize,
) -> Result<Vec<Node>, String> {
    if depth > 32 {
        return Err("SecureCRT session folders are nested too deeply".into());
    }
    let entries =
        std::fs::read_dir(path).map_err(|e| format!("Could not read session folder: {e}"))?;
    let mut nodes = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read session folder: {e}"))?;
        *count += 1;
        if *count > 5000 {
            return Err("SecureCRT session folder has more than 5,000 entries".into());
        }
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("Could not inspect session folder: {e}"))?;
        if kind.is_dir() {
            let children = securecrt_directory(&path, count, unavailable_passwords, depth + 1)?;
            if !children.is_empty() {
                nodes.push(Node::Folder(Folder {
                    id: Uuid::new_v4(),
                    name: entry.file_name().to_string_lossy().into_owned(),
                    expanded: false,
                    children,
                }));
            }
        } else if kind.is_file() && extension(&path, "ini") {
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("Session");
            let parsed = securecrt::parse_ini(&read_text(&path)?, name);
            *unavailable_passwords += parsed.unavailable_passwords;
            nodes.extend(parsed.nodes);
        }
    }
    nodes.sort_by(|a, b| node_name(a).cmp(node_name(b)));
    Ok(nodes)
}

fn node_name(node: &Node) -> &str {
    match node {
        Node::Folder(folder) => &folder.name,
        Node::Session(session) => &session.name,
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open import file: {e}"))?;
    let mut bytes = Vec::new();
    file.take(IMPORT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read import file: {e}"))?;
    if bytes.len() as u64 > IMPORT_LIMIT {
        return Err("Import files must be 16 MiB or smaller".into());
    }
    if let [0xff, 0xfe, units @ ..] | [0xfe, 0xff, units @ ..] = bytes.as_slice() {
        let decode = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let (pairs, remainder) = units.as_chunks::<2>();
        if remainder.is_empty() {
            let utf16: Vec<_> = pairs.iter().copied().map(decode).collect();
            return String::from_utf16(&utf16).map_err(|_| "Invalid UTF-16 import file".into());
        }
        return Err("Invalid UTF-16 import file".into());
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| "Import file must use UTF-8 or UTF-16 with a byte-order mark".into())
}

#[tauri::command]
pub async fn import_apply(
    state: St<'_>,
    id: Uuid,
    selected: HashSet<Uuid>,
    folder: String,
    include_passwords: bool,
) -> Result<SessionTree, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        apply(&state, id, selected, folder, include_passwords)
    })
    .await
    .map_err(|_| "Could not import sessions".to_string())?
}

fn apply(
    state: &AppState,
    id: Uuid,
    mut selected: HashSet<Uuid>,
    folder: String,
    include_passwords: bool,
) -> Result<SessionTree, String> {
    if folder.trim().is_empty() {
        return Err("Enter a name for the import folder".into());
    }
    let mut pending = state.import.lock().unwrap();
    let (_, parsed) = pending
        .as_ref()
        .filter(|(preview_id, _)| *preview_id == id)
        .ok_or_else(|| "Load the import preview again".to_string())?;
    let source = SessionTree {
        nodes: parsed.nodes.clone(),
        ..SessionTree::default()
    };
    if selected.is_empty() {
        return Err("Select at least one session".into());
    }
    // Jump hosts are dependencies of the selected session, even when their
    // checkboxes are clear. This keeps the imported connection usable.
    for id in selected.clone() {
        let session = source
            .find_session(id)
            .ok_or_else(|| "The session selection changed".to_string())?;
        selected.extend(source.route(session)?.into_iter().map(|hop| hop.id));
    }
    let children = selected_nodes(source.nodes, &selected);
    let _write = state.session_write.lock().unwrap();
    let mut tree = state
        .sessions
        .load()
        .map_err(|e| format!("Could not read saved sessions: {e}"))?;
    tree.nodes.push(Node::Folder(Folder {
        id: Uuid::new_v4(),
        name: folder.trim().into(),
        expanded: true,
        children,
    }));
    let mut written = Vec::new();
    let result = (|| {
        if include_passwords {
            for (id, secret) in parsed
                .passwords
                .iter()
                .filter(|(id, _)| selected.contains(id))
            {
                let key = secret_key(*id, SecretKind::Password);
                state
                    .secrets
                    .set(&key, secret)
                    .map_err(|_| "Could not save passwords in the OS keychain".to_string())?;
                written.push(key);
            }
        }
        state
            .sessions
            .save(&tree)
            .map_err(|e| format!("Could not save imported sessions: {e}"))
    })();
    if let Err(error) = result {
        for key in written {
            let _ = state.secrets.delete(&key);
        }
        return Err(error);
    }
    *pending = None;
    Ok(tree)
}

fn selected_nodes(nodes: Vec<Node>, selected: &HashSet<Uuid>) -> Vec<Node> {
    nodes
        .into_iter()
        .filter_map(|node| match node {
            Node::Folder(mut folder) => {
                folder.children = selected_nodes(folder.children, selected);
                (!folder.children.is_empty()).then_some(Node::Folder(folder))
            }
            Node::Session(session) => selected
                .contains(&session.id)
                .then_some(Node::Session(session)),
        })
        .collect()
}

#[tauri::command]
pub fn import_discard(state: St<'_>, id: Uuid) {
    let mut pending = state.import.lock().unwrap();
    if pending
        .as_ref()
        .is_some_and(|(pending_id, _)| *pending_id == id)
    {
        *pending = None;
    }
}

#[tauri::command]
pub async fn export_sessions(state: St<'_>, path: PathBuf) -> Result<(), String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let tree = state
            .sessions
            .load()
            .map_err(|e| format!("Could not read saved sessions: {e}"))?;
        let data =
            json::export(&tree.nodes).map_err(|_| "Could not encode session export".to_string())?;
        std::fs::write(path, data).map_err(|e| format!("Could not write session export: {e}"))
    })
    .await
    .map_err(|_| "Could not export sessions".to_string())?
}
