//! WinSCP sites stored in an INI backup or the Windows registry.

use uuid::Uuid;

use super::decode_name;
use super::registry::{Key, Value, session_keys};
use crate::sessions::{Folder, Node, SessionConfig};

const ROOT: &str = r"HKEY_CURRENT_USER\Software\Martin Prikryl\WinSCP 2\Sessions";
const FIELDS: &[&str] = &[
    "hostname",
    "portnumber",
    "username",
    "publickeyfile",
    "fsprotocol",
];

pub fn parse_registry_export(input: &str) -> Vec<Node> {
    build_tree(session_keys(input, ROOT, FIELDS))
}

#[cfg(windows)]
pub fn read_registry() -> std::io::Result<Vec<Node>> {
    super::registry::read_sessions(ROOT, FIELDS).map(build_tree)
}

pub fn parse_ini(input: &str) -> Vec<Node> {
    let mut keys = Vec::<Key>::new();
    let mut current = None;
    for line in input.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current = None;
            if section.to_ascii_lowercase().starts_with("sessions\\") {
                keys.push(Key {
                    name: section["sessions\\".len()..].into(),
                    ..Key::default()
                });
                current = keys.last_mut();
            }
            continue;
        }
        let (Some(key), Some((name, value))) = (current.as_deref_mut(), line.split_once('='))
        else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if FIELDS.contains(&name.as_str()) {
            key.values.insert(name, Value::Text(value.trim().into()));
        }
    }
    build_tree(keys)
}

fn build_tree(keys: Vec<Key>) -> Vec<Node> {
    let mut nodes = Vec::new();
    for key in keys {
        let text = |field| match key.values.get(field) {
            Some(Value::Text(value)) if !value.is_empty() => Some(value.as_str()),
            _ => None,
        };
        let number = |field| match key.values.get(field) {
            Some(Value::Dword(value)) => Some(*value),
            _ => text(field).and_then(|value| value.parse().ok()),
        };
        let Some(host) = text("hostname") else {
            continue;
        };
        // WinSCP's SSH-based modes are SCP, SFTP with fallback, and SFTP-only.
        if !matches!(number("fsprotocol"), None | Some(0..=2)) {
            continue;
        }
        let Ok(port @ 1..) = u16::try_from(number("portnumber").unwrap_or(22)) else {
            continue;
        };
        let path = decode_name(&key.name);
        let mut parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
        let Some(name) = parts.pop() else {
            continue;
        };
        let mut session = SessionConfig {
            name: name.into(),
            host: host.into(),
            port,
            username: text("username").unwrap_or_default().into(),
            ..SessionConfig::default()
        };
        session.auth.key_path = text("publickeyfile").map(str::to_owned);
        insert(&mut nodes, &parts, Node::Session(session));
    }
    nodes
}

fn insert(nodes: &mut Vec<Node>, folders: &[&str], session: Node) {
    let Some((name, rest)) = folders.split_first() else {
        nodes.push(session);
        return;
    };
    let index = nodes
        .iter()
        .position(|node| matches!(node, Node::Folder(folder) if folder.name == *name))
        .unwrap_or_else(|| {
            nodes.push(Node::Folder(Folder {
                id: Uuid::new_v4(),
                name: (*name).into(),
                expanded: false,
                children: Vec::new(),
            }));
            nodes.len() - 1
        });
    if let Node::Folder(folder) = &mut nodes[index] {
        insert(&mut folder.children, rest, session);
    }
}
