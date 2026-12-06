//! PuTTY saved sessions from a Windows registry export.

use super::decode_name;
use super::registry::{Key, Value, session_keys};
use crate::sessions::{Node, SessionConfig};

const ROOT: &str = r"HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions";
const FIELDS: &[&str] = &[
    "hostname",
    "portnumber",
    "username",
    "publickeyfile",
    "protocol",
];

pub fn parse_registry_export(input: &str) -> Vec<Node> {
    build_sessions(session_keys(input, ROOT, FIELDS))
}

#[cfg(windows)]
pub fn read_registry() -> std::io::Result<Vec<Node>> {
    super::registry::read_sessions(ROOT, FIELDS).map(build_sessions)
}

fn build_sessions(keys: Vec<Key>) -> Vec<Node> {
    keys.into_iter()
        .filter_map(|key| {
            let get = |name| match key.values.get(name) {
                Some(Value::Text(text)) if !text.is_empty() => Some(text.as_str()),
                _ => None,
            };
            if get("protocol").is_some_and(|protocol| !protocol.eq_ignore_ascii_case("ssh")) {
                return None;
            }
            let host = get("hostname")?;
            let port = match key.values.get("portnumber") {
                Some(Value::Dword(port)) => u16::try_from(*port).ok().filter(|port| *port != 0)?,
                _ => 22,
            };
            let mut session = SessionConfig {
                name: decode_name(&key.name),
                host: host.into(),
                port,
                username: get("username").unwrap_or_default().into(),
                ..SessionConfig::default()
            };
            session.auth.key_path = get("publickeyfile").map(str::to_owned);
            Some(Node::Session(session))
        })
        .collect()
}
