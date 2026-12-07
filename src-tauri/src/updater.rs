//! Updates: check GitHub Releases for a newer version, then download, verify
//! (minisign signature against the public key below) and install it.
//!
//! The check is a plain GET of `latest.json` from the latest release: no ID,
//! no data about the user. It runs at startup unless turned off in the menu.
//! The Release workflow writes `latest.json` from the signed CI builds.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::AppHandle;
use tauri::ipc::Channel;
use tauri_plugin_updater::{Update, UpdaterExt};

// The public half of the update signing key and the manifest address are in
// `tauri.conf.json` (`plugins.updater`). The private half is the
// `TAURI_SIGNING_PRIVATE_KEY` secret in the GitHub repository; only builds
// signed with it are installed.

pub const RELEASES_PAGE: &str = "https://github.com/pchoward/sshx/releases/latest";

#[derive(Default)]
pub struct UpdateState {
    pending: Mutex<Option<Update>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    /// RFC 3339.
    pub date: Option<String>,
    /// Why this copy can't update itself (then the UI links to the download page).
    pub manual_reason: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Progress {
    Started { total: Option<u64> },
    Chunk { downloaded: u64 },
    Installing,
}

type Res<T> = Result<T, String>;

fn configured_pubkey(app: &AppHandle) -> String {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn pubkey(app: &AppHandle) -> String {
    // Debug builds only: lets the manual update test use a throwaway key and server.
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var("SSHX_UPDATE_PUBKEY") {
        return k;
    }
    configured_pubkey(app)
}

/// The Windows portable .exe has no installer to update: replacing it with
/// the MSI would install a second copy. Same when updates aren't signed yet.
fn manual_reason(app: &AppHandle) -> Option<String> {
    if pubkey(app).is_empty() {
        return Some("This build can't install updates by itself.".into());
    }
    if cfg!(windows) {
        let exe = std::env::current_exe().ok()?;
        let name = exe.file_name()?.to_string_lossy().to_lowercase();
        if name.contains("portable") {
            return Some("The portable version can't update itself.".into());
        }
    }
    None
}

#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    state: tauri::State<'_, UpdateState>,
) -> Res<Option<UpdateInfo>> {
    // The key is only used to verify a download, so a build without one can
    // still tell the user about a new version (installing stays manual).
    #[allow(unused_mut)]
    let mut builder = app
        .updater_builder()
        .pubkey(pubkey(&app))
        .timeout(Duration::from_secs(30));
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("SSHX_UPDATE_URL") {
        let url = u.parse().map_err(|e| format!("Bad update address: {e}"))?;
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    let updater = builder.build().map_err(|e| e.to_string())?;
    let found = updater
        .check()
        .await
        .map_err(|e| format!("Could not check for updates: {e}"))?;
    let info = found.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current_version: u.current_version.clone(),
        notes: u.body.clone(),
        date: u.date.and_then(|d| {
            d.format(&time::format_description::well_known::Rfc3339)
                .ok()
        }),
        manual_reason: manual_reason(&app),
    });
    *state.pending.lock().unwrap() = found;
    Ok(info)
}

/// Download, verify and install the update found by the last check, then
/// restart. On Windows the MSI installer closes the app itself.
#[tauri::command]
pub async fn update_install(
    app: AppHandle,
    state: tauri::State<'_, UpdateState>,
    on_progress: Channel<Progress>,
) -> Res<()> {
    if let Some(reason) = manual_reason(&app) {
        return Err(reason);
    }
    let update = state
        .pending
        .lock()
        .unwrap()
        .clone()
        .ok_or("Check for updates first.")?;
    let mut downloaded = 0u64;
    let mut started = false;
    let progress = on_progress.clone();
    update
        .download_and_install(
            |chunk, total| {
                if !started {
                    started = true;
                    let _ = progress.send(Progress::Started { total });
                }
                downloaded += chunk as u64;
                let _ = progress.send(Progress::Chunk { downloaded });
            },
            || {
                let _ = on_progress.send(Progress::Installing);
            },
        )
        .await
        .map_err(|e| format!("The update could not be installed: {e}"))?;
    tracing::info!(version = %update.version, "update installed; restarting");
    app.restart();
}

/// Open the download page in the browser (for copies that can't self-update).
#[tauri::command]
pub fn update_open_page() -> Res<()> {
    let mut cmd = if cfg!(windows) {
        std::process::Command::new("explorer.exe")
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(RELEASES_PAGE)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not open the browser: {e}"))
}
