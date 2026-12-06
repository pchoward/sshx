//! `known_hosts`-compatible host key store and the verifier built on it.
//!
//! sshx keeps its own file (OpenSSH format) and also *reads* the user's
//! `~/.ssh/known_hosts`, so hosts already trusted by OpenSSH are recognised
//! and a key change there blocks the connection too. sshx never writes to the
//! OpenSSH file.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use russh::keys::{HashAlg, PublicKey};

use crate::hostkey::{HostKeyDecision, HostKeyInfo, HostKeyVerifier};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownHostStatus {
    Known,
    Unknown,
    /// A key of the same type is recorded and it is different.
    Changed {
        file: PathBuf,
        line: usize,
        old_fingerprint: String,
    },
}

#[derive(Debug, Clone)]
pub struct KnownHosts {
    /// Our own file; new keys are written here.
    pub path: PathBuf,
    /// Extra files read but never written (e.g. ~/.ssh/known_hosts).
    pub read_only: Vec<PathBuf>,
}

impl KnownHosts {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            read_only: Vec::new(),
        }
    }

    /// Our file plus the user's OpenSSH file (read-only), if a home dir exists.
    pub fn with_openssh(path: impl Into<PathBuf>) -> Self {
        let mut kh = Self::new(path);
        if let Some(home) = std::env::home_dir() {
            kh.read_only.push(home.join(".ssh").join("known_hosts"));
        }
        kh
    }

    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> KnownHostStatus {
        let mut known = false;
        for file in std::iter::once(&self.path).chain(self.read_only.iter()) {
            let Ok(entries) = russh::keys::known_hosts::known_host_keys_path(host, port, file)
            else {
                continue; // unreadable/garbled file: treat as no entries
            };
            for (line, recorded) in entries {
                if recorded.algorithm() != key.algorithm() {
                    continue;
                }
                if recorded.key_data() == key.key_data() {
                    known = true;
                } else {
                    // A mismatch anywhere wins over a match elsewhere: block.
                    return KnownHostStatus::Changed {
                        file: file.clone(),
                        line,
                        old_fingerprint: recorded.fingerprint(HashAlg::Sha256).to_string(),
                    };
                }
            }
        }
        if known {
            KnownHostStatus::Known
        } else {
            KnownHostStatus::Unknown
        }
    }

    pub fn add(&self, host: &str, port: u16, key: &PublicKey) -> std::io::Result<()> {
        russh::keys::known_hosts::learn_known_hosts_path(host, port, key, &self.path)
            .map_err(std::io::Error::other)
    }
}

/// What the user is asked. The UI implements this with dialogs.
#[async_trait]
pub trait HostKeyUi: Send + Sync {
    /// First connection: Accept once / Accept and save / Cancel.
    async fn confirm_unknown(&self, info: &HostKeyInfo) -> HostKeyDecision;
    /// The key changed. Informational: the connection is always blocked.
    async fn report_changed(&self, info: &HostKeyInfo, status: &KnownHostStatus);
}

/// Store-backed verifier: known keys pass silently, unknown keys ask the
/// user, changed keys are reported and rejected. Never auto-accepts.
pub struct KnownHostsVerifier {
    pub store: KnownHosts,
    pub ui: Arc<dyn HostKeyUi>,
}

#[async_trait]
impl HostKeyVerifier for KnownHostsVerifier {
    async fn verify(&self, info: &HostKeyInfo) -> HostKeyDecision {
        match self.store.check(&info.host, info.port, &info.key) {
            KnownHostStatus::Known => HostKeyDecision::AcceptOnce,
            KnownHostStatus::Unknown => {
                let d = self.ui.confirm_unknown(info).await;
                if d == HostKeyDecision::AcceptAndSave
                    && let Err(e) = self.store.add(&info.host, info.port, &info.key)
                {
                    tracing::warn!(error = %e, "could not save host key");
                }
                d
            }
            changed @ KnownHostStatus::Changed { .. } => {
                self.ui.report_changed(info, &changed).await;
                HostKeyDecision::Reject
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pubkey(name: &str) -> PublicKey {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/docker/keys")
            .join(name);
        russh::keys::load_public_key(p).unwrap()
    }

    #[test]
    fn unknown_then_known_then_changed() {
        let dir = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(dir.path().join("known_hosts"));
        let a = pubkey("id_ed25519.pub");
        let b = pubkey("id_ed25519_enc.pub"); // same type, different key
        let rsa = pubkey("id_rsa.pub");

        assert_eq!(kh.check("h", 2222, &a), KnownHostStatus::Unknown);
        kh.add("h", 2222, &a).unwrap();
        assert_eq!(kh.check("h", 2222, &a), KnownHostStatus::Known);
        // other port is a different host
        assert_eq!(kh.check("h", 22, &a), KnownHostStatus::Unknown);
        // different key type for the same host is not a "change"
        assert_eq!(kh.check("h", 2222, &rsa), KnownHostStatus::Unknown);
        match kh.check("h", 2222, &b) {
            KnownHostStatus::Changed {
                old_fingerprint, ..
            } => {
                assert_eq!(old_fingerprint, a.fingerprint(HashAlg::Sha256).to_string())
            }
            s => panic!("expected Changed, got {s:?}"),
        }
        let text = std::fs::read_to_string(&kh.path).unwrap();
        assert!(
            text.trim_start().starts_with("[h]:2222 ssh-ed25519 "),
            "{text}"
        );
    }

    #[test]
    fn read_only_file_counts_but_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let openssh = dir.path().join("openssh_known_hosts");
        let a = pubkey("id_ed25519.pub");
        KnownHosts::new(&openssh).add("srv", 22, &a).unwrap();
        let before = std::fs::read_to_string(&openssh).unwrap();

        let mut kh = KnownHosts::new(dir.path().join("ours"));
        kh.read_only.push(openssh.clone());
        assert_eq!(kh.check("srv", 22, &a), KnownHostStatus::Known);
        let b = pubkey("id_ed25519_enc.pub");
        assert!(matches!(
            kh.check("srv", 22, &b),
            KnownHostStatus::Changed { .. }
        ));
        kh.add("other", 22, &a).unwrap();
        assert_eq!(std::fs::read_to_string(&openssh).unwrap(), before);
    }

    struct Ui(HostKeyDecision, std::sync::Mutex<Vec<&'static str>>);
    #[async_trait]
    impl HostKeyUi for Ui {
        async fn confirm_unknown(&self, _: &HostKeyInfo) -> HostKeyDecision {
            self.1.lock().unwrap().push("unknown");
            self.0
        }
        async fn report_changed(&self, _: &HostKeyInfo, _: &KnownHostStatus) {
            self.1.lock().unwrap().push("changed");
        }
    }

    #[tokio::test]
    async fn verifier_flow() {
        let dir = tempfile::tempdir().unwrap();
        let ui = Arc::new(Ui(HostKeyDecision::AcceptAndSave, Default::default()));
        let v = KnownHostsVerifier {
            store: KnownHosts::new(dir.path().join("kh")),
            ui: ui.clone(),
        };
        let a = HostKeyInfo::new("h", 22, &pubkey("id_ed25519.pub"));
        assert_eq!(v.verify(&a).await, HostKeyDecision::AcceptAndSave);
        // saved: second time no prompt
        assert_eq!(v.verify(&a).await, HostKeyDecision::AcceptOnce);
        let b = HostKeyInfo::new("h", 22, &pubkey("id_ed25519_enc.pub"));
        assert_eq!(v.verify(&b).await, HostKeyDecision::Reject);
        assert_eq!(*ui.1.lock().unwrap(), vec!["unknown", "changed"]);
    }
}
