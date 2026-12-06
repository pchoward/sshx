//! Host key verification. The engine never decides on its own: every key goes
//! through a [`HostKeyVerifier`], which the app implements with the
//! first-connect / changed-key dialogs. Phase 2 adds the persistent store.

use async_trait::async_trait;
use russh::keys::{HashAlg, PublicKey};

#[derive(Debug, Clone)]
pub struct HostKeyInfo {
    pub host: String,
    pub port: u16,
    /// e.g. `ssh-ed25519`
    pub algorithm: String,
    /// `SHA256:...` as printed by OpenSSH
    pub fingerprint_sha256: String,
    pub key: PublicKey,
}

impl HostKeyInfo {
    pub fn new(host: &str, port: u16, key: &PublicKey) -> Self {
        Self {
            host: host.to_owned(),
            port,
            algorithm: key.algorithm().to_string(),
            fingerprint_sha256: key.fingerprint(HashAlg::Sha256).to_string(),
            key: key.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyDecision {
    /// Trust for this connection only.
    AcceptOnce,
    /// Trust and remember.
    AcceptAndSave,
    Reject,
}

#[async_trait]
pub trait HostKeyVerifier: Send + Sync {
    async fn verify(&self, info: &HostKeyInfo) -> HostKeyDecision;
}

/// Accepts only keys whose SHA256 fingerprint is in the list. Useful for tests
/// and for scripted connections where the fingerprint is known in advance.
pub struct PinnedFingerprints(pub Vec<String>);

#[async_trait]
impl HostKeyVerifier for PinnedFingerprints {
    async fn verify(&self, info: &HostKeyInfo) -> HostKeyDecision {
        if self.0.iter().any(|f| f == &info.fingerprint_sha256) {
            HostKeyDecision::AcceptOnce
        } else {
            HostKeyDecision::Reject
        }
    }
}
