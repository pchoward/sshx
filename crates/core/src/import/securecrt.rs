//! SecureCRT session INI files and the session portion of XML settings exports.

use std::collections::BTreeMap;

use serde::Deserialize;
use uuid::Uuid;

use super::{ParsedImport, validate_xml};
use crate::sessions::{Folder, Node, SessionConfig};

#[derive(Default, Deserialize)]
struct Xml {
    #[serde(rename = "key", default)]
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    #[serde(rename = "@name")]
    name: String,
    #[serde(rename = "$value", default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
enum Entry {
    #[serde(rename = "key")]
    Key(Key),
    #[serde(rename = "value")]
    Value(Setting),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Setting {
    #[serde(rename = "@name")]
    name: String,
    #[serde(rename = "@type", default)]
    kind: String,
    #[serde(rename = "$text", default)]
    text: String,
}

pub fn parse_xml(input: &str) -> Result<ParsedImport, String> {
    validate_xml(input, "SecureCRT export")?;
    let document: Xml =
        quick_xml::de::from_str(input).map_err(|_| "Invalid SecureCRT export XML".to_string())?;
    let mut parsed = ParsedImport::default();
    parsed.nodes = find_sessions(document.keys, &mut parsed.unavailable_passwords);
    Ok(parsed)
}

fn find_sessions(keys: Vec<Key>, unavailable: &mut usize) -> Vec<Node> {
    let mut nodes = Vec::new();
    for key in keys {
        if key.name.eq_ignore_ascii_case("sessions") {
            for entry in key.entries {
                if let Entry::Key(child) = entry
                    && let Some(node) = parse_key(child, unavailable)
                {
                    nodes.push(node);
                }
            }
        } else {
            let children = key.entries.into_iter().filter_map(|entry| match entry {
                Entry::Key(child) => Some(child),
                _ => None,
            });
            nodes.extend(find_sessions(children.collect(), unavailable));
        }
    }
    nodes
}

fn parse_key(key: Key, unavailable: &mut usize) -> Option<Node> {
    let mut settings = BTreeMap::new();
    let mut children = Vec::new();
    for entry in key.entries {
        match entry {
            Entry::Value(setting) => add_setting(&mut settings, setting),
            Entry::Key(child) => children.extend(parse_key(child, unavailable)),
            Entry::Other => {}
        }
    }
    if let Some(node) = session(&key.name, &settings, unavailable) {
        return Some(node);
    }
    (!children.is_empty()).then(|| {
        Node::Folder(Folder {
            id: Uuid::new_v4(),
            name: key.name,
            expanded: false,
            children,
        })
    })
}

pub fn parse_ini(input: &str, name: &str) -> ParsedImport {
    let mut settings = BTreeMap::new();
    for line in input.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let Some((header, text)) = line.split_once('=') else {
            continue;
        };
        let Some((kind, key)) = header.split_once(':') else {
            continue;
        };
        let Some(name) = key
            .trim()
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
        else {
            continue;
        };
        add_setting(
            &mut settings,
            Setting {
                name: name.into(),
                kind: kind.trim().into(),
                text: text.into(),
            },
        );
    }
    let mut result = ParsedImport::default();
    result
        .nodes
        .extend(session(name, &settings, &mut result.unavailable_passwords));
    result
}

fn add_setting(settings: &mut BTreeMap<String, String>, setting: Setting) {
    let name = setting.name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "hostname"
            | "username"
            | "protocol name"
            | "protocol"
            | "ssh2 port"
            | "[ssh2] port"
            | "port"
            | "identity filename v2"
            | "public key file"
    ) {
        let mut value = setting.text;
        if matches!(setting.kind.to_ascii_lowercase().as_str(), "d" | "dword")
            && let Ok(number) = u32::from_str_radix(value.trim_start_matches("0x"), 16)
        {
            value = number.to_string();
        }
        settings.insert(name, value);
    } else if matches!(name.as_str(), "password" | "password v2") && !setting.text.is_empty() {
        settings.insert("has_password".into(), String::new());
    }
}

fn session(
    name: &str,
    settings: &BTreeMap<String, String>,
    unavailable: &mut usize,
) -> Option<Node> {
    let get = |name| {
        settings
            .get(name)
            .filter(|value| !value.is_empty())
            .map(String::as_str)
    };
    let host = get("hostname")?;
    let protocol = get("protocol name")
        .or_else(|| get("protocol"))
        .unwrap_or("ssh2");
    if !protocol.eq_ignore_ascii_case("ssh2") && !protocol.eq_ignore_ascii_case("ssh") {
        return None;
    }
    let port = get("ssh2 port")
        .or_else(|| get("[ssh2] port"))
        .or_else(|| get("port"))
        .unwrap_or("22")
        .parse()
        .ok()
        .filter(|port| *port != 0)?;
    let mut config = SessionConfig {
        name: name.into(),
        host: host.into(),
        port,
        username: get("username").unwrap_or_default().into(),
        ..SessionConfig::default()
    };
    config.auth.key_path = get("identity filename v2")
        .or_else(|| get("public key file"))
        .map(str::to_owned);
    *unavailable += usize::from(settings.contains_key("has_password"));
    Some(Node::Session(config))
}
