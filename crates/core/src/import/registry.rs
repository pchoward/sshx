//! Reader for the string and DWORD values in saved-session .reg exports.

use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Key {
    pub name: String,
    pub values: BTreeMap<String, Value>,
}

pub(crate) enum Value {
    Text(String),
    Dword(u32),
}

#[cfg(windows)]
pub(crate) fn read_sessions(root: &str, fields: &[&str]) -> std::io::Result<Vec<Key>> {
    use std::io::ErrorKind;
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let root = root.strip_prefix("HKEY_CURRENT_USER\\").unwrap_or(root);
    let sessions = match hkcu.open_subkey(root) {
        Ok(key) => key,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut keys = Vec::new();
    for name in sessions.enum_keys() {
        let name = name?;
        let key = match sessions.open_subkey(&name) {
            Ok(key) => key,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let values = fields
            .iter()
            .filter_map(|&field| {
                let value = key
                    .get_value::<String, _>(field)
                    .map(Value::Text)
                    .or_else(|_| key.get_value::<u32, _>(field).map(Value::Dword))
                    .ok()?;
                Some((field.into(), value))
            })
            .collect();
        keys.push(Key { name, values });
    }
    Ok(keys)
}

/// Return immediate children of the requested Sessions registry key.
pub(crate) fn session_keys(input: &str, root: &str, fields: &[&str]) -> Vec<Key> {
    let prefix = format!("{}\\", root.to_ascii_lowercase());
    let mut keys = Vec::new();
    let mut current = None;
    for line in input.lines().map(str::trim) {
        if let Some(path) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current = None;
            if path.to_ascii_lowercase().starts_with(&prefix) {
                let name = &path[prefix.len()..];
                if !name.is_empty() && !name.contains('\\') {
                    keys.push(Key {
                        name: name.into(),
                        ..Key::default()
                    });
                    current = keys.last_mut();
                }
            }
            continue;
        }
        let Some(key) = current.as_deref_mut() else {
            continue;
        };
        let Some((name, raw)) = line.split_once('=') else {
            continue;
        };
        let Some(name) = quoted(name.trim()) else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        if !fields.contains(&name.as_str()) {
            continue;
        }
        let raw = raw.trim();
        let value = if let Some(hex) = raw.strip_prefix("dword:") {
            u32::from_str_radix(hex, 16).ok().map(Value::Dword)
        } else {
            quoted(raw).map(Value::Text)
        };
        if let Some(value) = value {
            key.values.insert(name, value);
        }
    }
    keys
}

fn quoted(value: &str) -> Option<String> {
    let text = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut chars = text.chars();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next()? {
                escaped @ ('\\' | '"') => result.push(escaped),
                _ => return None,
            },
            '"' => return None,
            ch => result.push(ch),
        }
    }
    Some(result)
}
