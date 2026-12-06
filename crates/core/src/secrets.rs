//! Secrets (session passwords, key passphrases) live only in the OS keychain:
//! Windows Credential Manager, macOS Keychain, Secret Service on Linux.
//! If no keychain is available, saving fails: there is no weak fallback.

use std::collections::HashMap;
use std::sync::Mutex;

use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

pub const SERVICE: &str = "sshx";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    Password,
    KeyPassphrase,
    /// Password for the session's SOCKS/HTTP proxy.
    ProxyPassword,
}

impl SecretKind {
    pub const ALL: [SecretKind; 3] = [Self::Password, Self::KeyPassphrase, Self::ProxyPassword];
}

pub fn secret_key(session: Uuid, kind: SecretKind) -> String {
    let k = match kind {
        SecretKind::Password => "password",
        SecretKind::KeyPassphrase => "key-passphrase",
        SecretKind::ProxyPassword => "proxy-password",
    };
    format!("session:{session}:{k}")
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("The system keychain is not available: {0}")]
    Unavailable(String),
    #[error("Keychain error: {0}")]
    Other(String),
}

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError>;
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError>;
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// The OS keychain via the `keyring` crate.
pub struct KeyringStore;

impl KeyringStore {
    fn entry(key: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(SERVICE, key).map_err(map_err)
    }

    /// `Ok` if a platform keychain could be reached.
    pub fn available() -> Result<(), SecretError> {
        keyring::Entry::store_status()
            .as_ref()
            .map(|_| ())
            .map_err(|e| SecretError::Unavailable(e.to_string()))
    }
}

fn map_err(e: keyring::Error) -> SecretError {
    match e {
        keyring::Error::NoDefaultStore
        | keyring::Error::NoStorageAccess(_)
        | keyring::Error::PlatformFailure(_) => SecretError::Unavailable(e.to_string()),
        other => SecretError::Other(other.to_string()),
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        match Self::entry(key)?.get_password() {
            Ok(p) => Ok(Some(SecretString::from(p))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        Self::entry(key)?
            .set_password(value.expose_secret())
            .map_err(map_err)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match Self::entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

/// In-memory store for tests and for "don't save" sessions.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, SecretString>>);

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &SecretString) -> Result<(), SecretError> {
        self.0.lock().unwrap().insert(key.to_owned(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{Node, SessionConfig, SessionStore, SessionTree};

    /// Spec requirement: after saving a session with a password, no file in
    /// the config dir contains the password.
    #[test]
    fn saved_config_never_contains_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = MemoryStore::default();
        let s = SessionConfig {
            name: "fw-core".into(),
            host: "192.0.2.1".into(),
            username: "admin".into(),
            proxy: Some(crate::sessions::ProxySettings {
                host: "proxy.example".into(),
                port: 1080,
                username: "puser".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let proxy_password = "Pr0xy-Secret-9931";
        secrets
            .set(
                &secret_key(s.id, SecretKind::ProxyPassword),
                &SecretString::from(proxy_password),
            )
            .unwrap();
        let password = "Sup3r-Secret-P@ss-4711";
        let passphrase = "my key phrase 0815";
        secrets
            .set(
                &secret_key(s.id, SecretKind::Password),
                &SecretString::from(password),
            )
            .unwrap();
        secrets
            .set(
                &secret_key(s.id, SecretKind::KeyPassphrase),
                &SecretString::from(passphrase),
            )
            .unwrap();
        let store = SessionStore::new(dir.path());
        store
            .save(&SessionTree {
                version: 1,
                nodes: vec![Node::Session(s)],
                ..Default::default()
            })
            .unwrap();

        for entry in walk(dir.path()) {
            let bytes = std::fs::read(&entry).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(password), "password leaked into {entry:?}");
            assert!(
                !text.contains(proxy_password),
                "proxy password leaked into {entry:?}"
            );
            assert!(
                !text.contains(passphrase),
                "passphrase leaked into {entry:?}"
            );
        }
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn memory_store_roundtrip() {
        let m = MemoryStore::default();
        let k = secret_key(Uuid::nil(), SecretKind::Password);
        assert!(m.get(&k).unwrap().is_none());
        m.set(&k, &SecretString::from("x")).unwrap();
        assert_eq!(m.get(&k).unwrap().unwrap().expose_secret(), "x");
        m.delete(&k).unwrap();
        assert!(m.get(&k).unwrap().is_none());
    }
}
