//! Saved sessions: a tree of folders and sessions stored as JSON in the app
//! data dir. **Never contains secrets**: passwords and key passphrases live in
//! the OS keychain (see [`crate::secrets`]) under the session's id.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::algorithms::AlgorithmProfile;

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
}

impl SessionStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("sessions.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> std::io::Result<SessionTree> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SessionTree {
                version: 1,
                nodes: Vec::new(),
                ..Default::default()
            }),
            Err(e) => Err(e),
        }
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self, tree: &SessionTree) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(tree).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &self.path)
    }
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
