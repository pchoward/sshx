//! Round-trips questions to the UI: the backend emits a `prompt` event and
//! waits for `prompt_answer`. A closed tab cancels its open prompts.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::known_hosts::{HostKeyUi, KnownHostStatus};
use sshx_core::secrets::{SecretKind, SecretStore, secret_key};
use sshx_core::{HostKeyDecision, HostKeyInfo, KbdInteractiveRequest, Prompter};
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::events::{KbdPrompt, Prompt, PromptAnswer, PromptKind};

pub struct PromptBroker {
    app: AppHandle,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, (String, oneshot::Sender<PromptAnswer>)>>,
}

impl PromptBroker {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub async fn ask(&self, tab_id: &str, kind: PromptKind) -> PromptAnswer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(id, (tab_id.to_owned(), tx));
        let prompt = Prompt {
            id,
            tab_id: tab_id.to_owned(),
            kind,
        };
        if let Err(e) = self.app.emit("prompt", prompt) {
            tracing::error!(error = %e, "could not emit prompt");
            self.pending.lock().unwrap().remove(&id);
            return PromptAnswer::Cancel;
        }
        rx.await.unwrap_or(PromptAnswer::Cancel)
    }

    pub fn answer(&self, id: u64, answer: PromptAnswer) {
        if let Some((_, tx)) = self.pending.lock().unwrap().remove(&id) {
            let _ = tx.send(answer);
        }
    }

    /// Cancel every open prompt of a tab and tell the UI to close them.
    pub fn cancel_tab(&self, tab_id: &str) {
        let ids: Vec<u64> = {
            let mut p = self.pending.lock().unwrap();
            let ids: Vec<u64> = p
                .iter()
                .filter(|(_, (t, _))| t == tab_id)
                .map(|(id, _)| *id)
                .collect();
            for id in &ids {
                p.remove(id); // dropping the sender => Cancel
            }
            ids
        };
        for id in ids {
            let _ = self.app.emit("prompt-closed", id);
        }
    }
}

/// The per-connection prompter: answers come from dialogs; secrets the user
/// chose to save are written to the keychain only after a successful login.
pub struct TabPrompter {
    pub broker: std::sync::Arc<PromptBroker>,
    pub tab_id: String,
    /// `None` for quick connect (nothing can be saved).
    pub session_id: Option<Uuid>,
    pub keychain_available: bool,
    pub to_save: Mutex<Vec<(String, SecretString)>>,
}

impl TabPrompter {
    fn can_save(&self) -> bool {
        self.session_id.is_some() && self.keychain_available
    }

    fn remember(&self, kind: SecretKind, value: &SecretString) {
        if let Some(id) = self.session_id {
            self.to_save
                .lock()
                .unwrap()
                .push((secret_key(id, kind), value.clone()));
        }
    }

    pub fn save_pending(&self, store: &dyn SecretStore) {
        for (k, v) in self.to_save.lock().unwrap().drain(..) {
            if let Err(e) = store.set(&k, &v) {
                tracing::warn!(error = %e, "could not save secret to keychain");
            }
        }
    }

    async fn ask_secret(&self, kind: PromptKind, secret_kind: SecretKind) -> Option<SecretString> {
        match self.broker.ask(&self.tab_id, kind).await {
            PromptAnswer::Secret { value, save } => {
                let s = SecretString::from(value);
                if save && self.can_save() {
                    // replace an earlier (wrong) attempt
                    self.to_save.lock().unwrap().clear();
                    self.remember(secret_kind, &s);
                }
                Some(s)
            }
            _ => None,
        }
    }
}

#[async_trait]
impl Prompter for TabPrompter {
    async fn keyboard_interactive(&self, req: &KbdInteractiveRequest) -> Option<Vec<SecretString>> {
        let kind = PromptKind::KeyboardInteractive {
            name: req.name.clone(),
            instructions: req.instructions.clone(),
            prompts: req
                .prompts
                .iter()
                .map(|(text, echo)| KbdPrompt {
                    text: text.clone(),
                    echo: *echo,
                })
                .collect(),
        };
        match self.broker.ask(&self.tab_id, kind).await {
            PromptAnswer::Responses { values } => {
                Some(values.into_iter().map(SecretString::from).collect())
            }
            _ => None,
        }
    }

    async fn key_passphrase(&self, key_path: &str, attempt: u32) -> Option<SecretString> {
        let kind = PromptKind::Passphrase {
            key_path: key_path.to_owned(),
            attempt,
            can_save: self.can_save(),
        };
        self.ask_secret(kind, SecretKind::KeyPassphrase).await
    }

    async fn password(&self, user_at_host: &str, attempt: u32) -> Option<SecretString> {
        let kind = PromptKind::Password {
            user_at_host: user_at_host.to_owned(),
            attempt,
            can_save: self.can_save(),
        };
        self.ask_secret(kind, SecretKind::Password).await
    }
}

#[async_trait]
impl HostKeyUi for TabPrompter {
    async fn confirm_unknown(&self, info: &HostKeyInfo) -> HostKeyDecision {
        let kind = PromptKind::HostKeyUnknown {
            host: info.host.clone(),
            port: info.port,
            algorithm: info.algorithm.clone(),
            fingerprint: info.fingerprint_sha256.clone(),
        };
        match self.broker.ask(&self.tab_id, kind).await {
            PromptAnswer::HostKey { decision } if decision == "save" => {
                HostKeyDecision::AcceptAndSave
            }
            PromptAnswer::HostKey { decision } if decision == "once" => HostKeyDecision::AcceptOnce,
            _ => HostKeyDecision::Reject,
        }
    }

    async fn report_changed(&self, info: &HostKeyInfo, status: &KnownHostStatus) {
        if let KnownHostStatus::Changed {
            file,
            line,
            old_fingerprint,
        } = status
        {
            let kind = PromptKind::HostKeyChanged {
                host: info.host.clone(),
                port: info.port,
                algorithm: info.algorithm.clone(),
                fingerprint: info.fingerprint_sha256.clone(),
                old_fingerprint: old_fingerprint.clone(),
                known_hosts_file: file.display().to_string(),
                line: *line,
            };
            // Wait for the user to acknowledge; the connection is rejected either way.
            let _ = self.broker.ask(&self.tab_id, kind).await;
        }
    }
}
