use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sshx_core::secrets::{KeyringStore, SecretStore};
use sshx_core::sessions::SessionStore;
use tokio::sync::mpsc;

use crate::prompts::PromptBroker;
use crate::tab::TabCmd;

pub struct TabEntry {
    pub generation: u64,
    pub tx: mpsc::UnboundedSender<TabCmd>,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub sessions: SessionStore,
    pub secrets: Arc<dyn SecretStore>,
    pub broker: Arc<PromptBroker>,
    pub tabs: Mutex<HashMap<String, TabEntry>>,
    generation: AtomicU64,
}

impl AppState {
    pub fn new(data_dir: PathBuf, broker: Arc<PromptBroker>) -> Self {
        let log_dir = data_dir.join("logs");
        Self {
            sessions: SessionStore::new(&data_dir),
            secrets: Arc::new(KeyringStore),
            broker,
            tabs: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(1),
            log_dir,
            data_dir,
        }
    }

    pub fn keychain_available(&self) -> bool {
        KeyringStore::available().is_ok()
    }

    pub fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::Relaxed)
    }

    pub fn send(&self, tab_id: &str, cmd: TabCmd) -> bool {
        match self.tabs.lock().unwrap().get(tab_id) {
            Some(t) => t.tx.send(cmd).is_ok(),
            None => false,
        }
    }
}
