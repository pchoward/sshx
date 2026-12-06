//! Saved sessions: a tree of folders and sessions stored as JSON in the app
//! data dir. **Never contains secrets**: passwords and key passphrases live in
//! the OS keychain (see [`crate::secrets`]) under the session's id.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::algorithms::AlgorithmProfile;
use crate::session_cipher::{SessionCipher, is_encrypted, locked};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
// A config tree: a few hundred nodes at most, boxing buys nothing.
#[allow(clippy::large_enum_variant)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Node {
    Folder(Folder),
    Session(SessionConfig),
}

impl Node {
    pub fn id(&self) -> Uuid {
        match self {
            Node::Folder(f) => f.id,
            Node::Session(s) => s.id,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub expanded: bool,
    #[serde(default)]
    pub children: Vec<Node>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionConfig {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthConfig,
    pub legacy_algorithms: bool,
    pub keepalive_secs: u32,
    pub terminal: TerminalSettings,
    pub logging: LogSettings,
    /// Reach this server through another saved session (which may have its
    /// own jump host: a ProxyJump chain).
    pub jump_session: Option<Uuid>,
    /// SOCKS5 / HTTP proxy for reaching this server, or its first jump host.
    /// The password is in the keychain.
    pub proxy: Option<ProxySettings>,
    /// Reconnect by itself when the connection drops (not after `exit`).
    pub auto_reconnect: bool,
    /// Port forwards saved with the session.
    pub forwards: Vec<SavedForward>,
    /// Button bar entries shown only for this session.
    pub snippets: Vec<Snippet>,
}

/// A button-bar entry: text typed into the terminal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: Uuid,
    pub name: String,
    /// Sent as typed; line breaks are sent as Enter.
    pub text: String,
    /// Press Enter after the text.
    pub enter: bool,
}

/// Colour terminal text matching a regular expression (display only).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HighlightRule {
    pub id: Uuid,
    pub pattern: String,
    /// CSS colour, e.g. `#e5534b`.
    pub color: String,
    pub case_sensitive: bool,
    pub enabled: bool,
}

/// A port forward saved in a session; `auto_start` ones start on connect.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedForward {
    pub id: Uuid,
    pub name: String,
    pub auto_start: bool,
    #[serde(flatten)]
    pub spec: crate::tunnel::ForwardSpec,
}

impl Default for SavedForward {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            auto_start: true,
            spec: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxySettings {
    pub kind: crate::proxy::ProxyKind,
    pub host: String,
    pub port: u16,
    /// Empty = no login.
    pub username: String,
}

/// Longest jump chain followed (a loop in the settings stops here too).
pub const MAX_JUMPS: usize = 8;

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            host: String::new(),
            port: 22,
            username: String::new(),
            auth: AuthConfig::default(),
            legacy_algorithms: false,
            keepalive_secs: 30,
            terminal: TerminalSettings::default(),
            logging: LogSettings::default(),
            jump_session: None,
            proxy: None,
            auto_reconnect: true,
            forwards: Vec::new(),
            snippets: Vec::new(),
        }
    }
}

impl SessionConfig {
    pub fn algorithm_profile(&self) -> AlgorithmProfile {
        if self.legacy_algorithms {
            AlgorithmProfile::Legacy
        } else {
            AlgorithmProfile::Modern
        }
    }
}

/// Which methods to try, in this order: agent, key, password, keyboard-interactive.
/// Whether a password/passphrase is *saved* is a keychain question, not stored here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AuthConfig {
    pub agent: bool,
    pub key_path: Option<String>,
    pub password: bool,
    pub keyboard_interactive: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            agent: true,
            key_path: None,
            password: true,
            keyboard_interactive: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TerminalSettings {
    pub font_family: String,
    pub font_size: u16,
    pub scrollback: u32,
    /// "block" | "underline" | "bar"
    pub cursor_style: String,
    pub cursor_blink: bool,
    /// What the Backspace key sends: "del" (^?, default) or "bs" (^H, some network gear)
    pub backspace: String,
    /// "none" | "sound" | "visual"
    pub bell: String,
    /// Sent when the server asks with ENQ (^E). Empty = no answer.
    pub answerback: String,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: "Cascadia Mono, Consolas, Menlo, DejaVu Sans Mono, monospace".into(),
            font_size: 14,
            scrollback: 10_000,
            cursor_style: "block".into(),
            cursor_blink: true,
            backspace: "del".into(),
            bell: "visual".into(),
            answerback: String::new(),
            copy_on_select: false,
            right_click_paste: false,
        }
    }
}

pub const MAX_SCROLLBACK: u32 = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LogSettings {
    pub enabled: bool,
    /// Directory + filename with tokens, see [`crate::logger::expand_tokens`].
    pub path_template: String,
    pub timestamps: bool,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            path_template: "%S_%Y%M%D_%h%m%s.log".into(),
            timestamps: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionTree {
    pub version: u32,
    pub nodes: Vec<Node>,
    /// Button bar entries shown for every session.
    #[serde(default)]
    pub snippets: Vec<Snippet>,
    /// Highlighting rules for all terminals; `None` = the built-in defaults.
    #[serde(default)]
    pub highlights: Option<Vec<HighlightRule>>,
    /// Folder bookmarks of the file browser.
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
}

/// A bookmarked folder: on this computer (`target` = None) or on a server
/// (`user@host:port`, shared by every session to that server).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Bookmark {
    pub id: Uuid,
    pub name: String,
    pub path: String,
    pub target: Option<String>,
}

impl SessionTree {
    pub fn find_session(&self, id: Uuid) -> Option<&SessionConfig> {
        fn walk(nodes: &[Node], id: Uuid) -> Option<&SessionConfig> {
            for n in nodes {
                match n {
                    Node::Session(s) if s.id == id => return Some(s),
                    Node::Folder(f) => {
                        if let Some(s) = walk(&f.children, id) {
                            return Some(s);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        walk(&self.nodes, id)
    }

    /// The hops to connect through for `target`, first hop first, ending
    /// with `target` itself. Errors name the problem in plain language.
    pub fn route(&self, target: &SessionConfig) -> Result<Vec<SessionConfig>, String> {
        let mut chain = vec![target.clone()];
        let mut cur = target.jump_session;
        while let Some(id) = cur {
            if chain.iter().any(|s| s.id == id) {
                return Err(format!("The jump hosts of \"{}\" form a loop", target.name));
            }
            if chain.len() > MAX_JUMPS {
                return Err(format!("More than {MAX_JUMPS} jump hosts"));
            }
            let hop = self.find_session(id).ok_or_else(|| {
                format!(
                    "The jump host of \"{}\" no longer exists",
                    chain.last().unwrap().name
                )
            })?;
            cur = hop.jump_session;
            chain.push(hop.clone());
        }
        chain.reverse();
        Ok(chain)
    }

    pub fn session_ids(&self) -> Vec<Uuid> {
        fn walk(nodes: &[Node], out: &mut Vec<Uuid>) {
            for n in nodes {
                match n {
                    Node::Session(s) => out.push(s.id),
                    Node::Folder(f) => walk(&f.children, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.nodes, &mut out);
        out
    }
}

pub struct SessionStore {
    path: PathBuf,
    cipher: Mutex<Option<SessionCipher>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionProtection {
    Off,
    Locked,
    Unlocked,
}

impl SessionStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("sessions.json"),
            cipher: Mutex::new(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn protection(&self) -> io::Result<SessionProtection> {
        let cipher = self.cipher.lock().unwrap();
        Ok(match self.read()? {
            Some(bytes) if is_encrypted(&bytes) => {
                if cipher.as_ref().is_some_and(|key| key.matches(&bytes)) {
                    SessionProtection::Unlocked
                } else {
                    SessionProtection::Locked
                }
            }
            _ => SessionProtection::Off,
        })
    }

    pub fn load(&self) -> io::Result<SessionTree> {
        let cipher = self.cipher.lock().unwrap();
        match self.read()? {
            Some(bytes) if is_encrypted(&bytes) => {
                let plaintext = cipher.as_ref().ok_or_else(locked)?.decrypt(&bytes)?;
                parse_tree(&plaintext)
            }
            Some(bytes) => parse_tree(&bytes),
            None => Ok(SessionTree {
                version: 1,
                ..SessionTree::default()
            }),
        }
    }

    pub fn unlock(&self, password: &SecretString) -> io::Result<SessionTree> {
        let bytes = self
            .read()?
            .filter(|bytes| is_encrypted(bytes))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Saved sessions are not encrypted",
                )
            })?;
        let key = SessionCipher::from_file(password, &bytes)?;
        let plaintext = key.decrypt(&bytes)?;
        let tree = parse_tree(&plaintext)?;
        let mut cipher = self.cipher.lock().unwrap();
        if self.read()?.as_deref() != Some(&bytes) {
            return Err(io::Error::other(
                "The session file changed. Try unlocking again.",
            ));
        }
        *cipher = Some(key);
        Ok(tree)
    }

    /// Enable, replace, or remove session encryption. Existing SSH keychain
    /// entries stay associated with their existing session IDs.
    pub fn set_protection(
        &self,
        current: Option<&SecretString>,
        new: Option<&SecretString>,
    ) -> io::Result<()> {
        let original = self.read()?;
        let plaintext = match original.as_deref() {
            Some(bytes) if is_encrypted(bytes) => {
                let current = current.ok_or_else(locked)?;
                SessionCipher::from_file(current, bytes)?.decrypt(bytes)?
            }
            Some(bytes) => Zeroizing::new(bytes.to_vec()),
            None => Zeroizing::new(
                serde_json::to_vec(&SessionTree {
                    version: 1,
                    ..SessionTree::default()
                })
                .map_err(io::Error::other)?,
            ),
        };
        parse_tree(&plaintext)?;
        let next = match new {
            Some(password) if password.expose_secret().is_empty() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Enter a master password",
                ));
            }
            Some(password) => Some(SessionCipher::random(password)?),
            None => None,
        };
        let mut cipher = self.cipher.lock().unwrap();
        if self.read()? != original {
            return Err(io::Error::other("The session file changed. Try again."));
        }
        self.write(&plaintext, next.as_ref())?;
        *cipher = next;
        Ok(())
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self, tree: &SessionTree) -> io::Result<()> {
        let cipher = self.cipher.lock().unwrap();
        if self.read()?.is_some_and(|bytes| {
            is_encrypted(&bytes) && !cipher.as_ref().is_some_and(|key| key.matches(&bytes))
        }) {
            return Err(locked());
        }
        let json = Zeroizing::new(serde_json::to_vec_pretty(tree).map_err(io::Error::other)?);
        self.write(&json, cipher.as_ref())
    }

    fn write(&self, plaintext: &[u8], cipher: Option<&SessionCipher>) -> io::Result<()> {
        use std::io::Write;

        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let sealed = cipher.map(|cipher| cipher.encrypt(plaintext)).transpose()?;
        let tmp = self
            .path
            .with_extension(format!("json.{}.tmp", Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let result = (|| {
            let mut file = options.open(&tmp)?;
            file.write_all(sealed.as_deref().unwrap_or(plaintext))?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn parse_tree(bytes: &[u8]) -> io::Result<SessionTree> {
    serde_json::from_slice(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid saved session data"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SessionTree {
        let s = SessionConfig {
            name: "web01".into(),
            host: "10.0.0.5".into(),
            username: "admin".into(),
            ..Default::default()
        };
        SessionTree {
            version: 1,
            nodes: vec![Node::Folder(Folder {
                id: Uuid::new_v4(),
                name: "Prod".into(),
                expanded: true,
                children: vec![Node::Session(s)],
            })],
            ..Default::default()
        }
    }

    #[test]
    fn roundtrip_and_find() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        assert!(store.load().unwrap().nodes.is_empty());
        let tree = sample();
        store.save(&tree).unwrap();
        let back = store.load().unwrap();
        assert_eq!(back, tree);
        let id = back.session_ids()[0];
        assert_eq!(back.find_session(id).unwrap().host, "10.0.0.5");
    }

    #[test]
    fn protected_sessions_require_the_password_and_use_fresh_nonces() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let tree = sample();
        let password = SecretString::from("test-only master password");
        store.save(&tree).unwrap();
        store.set_protection(None, Some(&password)).unwrap();
        let before = std::fs::read(store.path()).unwrap();
        assert!(is_encrypted(&before));
        assert!(!String::from_utf8_lossy(&before).contains("web01"));
        assert!(!String::from_utf8_lossy(&before).contains(password.expose_secret()));
        store.save(&tree).unwrap();
        assert_ne!(std::fs::read(store.path()).unwrap(), before);

        let reopened = SessionStore::new(dir.path());
        assert_eq!(reopened.protection().unwrap(), SessionProtection::Locked);
        assert!(reopened.load().is_err());
        assert!(reopened.save(&tree).is_err());
        assert!(
            reopened
                .unlock(&SecretString::from("wrong password"))
                .is_err()
        );
        assert_eq!(reopened.unlock(&password).unwrap(), tree);
        assert_eq!(reopened.load().unwrap(), tree);
        reopened.set_protection(Some(&password), None).unwrap();
        assert_eq!(reopened.protection().unwrap(), SessionProtection::Off);
        assert_eq!(reopened.load().unwrap(), tree);
    }

    #[test]
    fn jump_routes_and_loops() {
        let mut a = SessionConfig {
            name: "a".into(),
            ..Default::default()
        };
        let mut b = SessionConfig {
            name: "b".into(),
            ..Default::default()
        };
        let mut c = SessionConfig {
            name: "c".into(),
            ..Default::default()
        };
        c.jump_session = Some(b.id);
        b.jump_session = Some(a.id);
        let tree = |a: &SessionConfig, b: &SessionConfig, c: &SessionConfig| SessionTree {
            version: 1,
            nodes: vec![
                Node::Session(a.clone()),
                Node::Session(b.clone()),
                Node::Session(c.clone()),
            ],
            ..Default::default()
        };
        let t = tree(&a, &b, &c);
        let names: Vec<_> = t.route(&c).unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(t.route(&a).unwrap().len(), 1);

        a.jump_session = Some(c.id);
        let t = tree(&a, &b, &c);
        assert!(t.route(&c).unwrap_err().contains("loop"));

        a.jump_session = Some(Uuid::new_v4());
        let t = tree(&a, &b, &c);
        assert_eq!(
            t.route(&c).unwrap_err(),
            "The jump host of \"a\" no longer exists"
        );
    }

    #[test]
    fn missing_fields_take_defaults() {
        let json = r#"{"version":1,"nodes":[{"type":"session","id":"7d2c1c64-5b0a-4a51-9a8e-4a3d1c1e2f00","host":"h"}]}"#;
        let t: SessionTree = serde_json::from_str(json).unwrap();
        let s = t.find_session(t.session_ids()[0]).unwrap();
        assert_eq!(s.port, 22);
        assert_eq!(s.terminal.scrollback, 10_000);
        assert!(s.auth.agent);
        assert!(s.auto_reconnect);
        assert_eq!(s.jump_session, None);
    }
}
