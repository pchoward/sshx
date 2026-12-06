//! Parsers for saved sessions from other clients.

use std::collections::HashMap;

use secrecy::SecretString;
use uuid::Uuid;

use crate::sessions::Node;

pub mod filezilla;
pub mod json;
pub mod openssh;
pub mod putty;
mod registry;
pub mod securecrt;
pub mod winscp;

/// Import data held in memory. Preview and export serialize the session nodes
/// separately. Only an explicit user action may move passwords to the keychain.
#[derive(Default)]
pub struct ParsedImport {
    pub nodes: Vec<Node>,
    pub passwords: HashMap<Uuid, SecretString>,
    pub unavailable_passwords: usize,
}

fn validate_xml(input: &str, label: &str) -> Result<(), String> {
    use quick_xml::{Reader, events::Event};

    let mut reader = Reader::from_str(input);
    let mut depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(_)) => {
                depth += 1;
                if depth > 64 {
                    return Err(format!("{label} has too many nested folders"));
                }
            }
            Ok(Event::End(_)) if depth > 0 => depth -= 1,
            Ok(Event::Eof) if depth == 0 => return Ok(()),
            Ok(Event::DocType(_) | Event::End(_) | Event::Eof) | Err(_) => {
                return Err(format!("Invalid {label} XML"));
            }
            _ => {}
        }
    }
}

fn decode_name(name: &str) -> String {
    let mut input = name.as_bytes();
    let mut decoded = Vec::with_capacity(input.len());
    while let [first, rest @ ..] = input {
        if let [b'%', hi, lo, tail @ ..] = input
            && let (Some(hi), Some(lo)) =
                (char::from(*hi).to_digit(16), char::from(*lo).to_digit(16))
        {
            decoded.push((hi * 16 + lo) as u8);
            input = tail;
            continue;
        }
        decoded.push(*first);
        input = rest;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
