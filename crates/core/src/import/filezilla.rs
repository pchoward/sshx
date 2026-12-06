//! FileZilla Site Manager XML, restricted to SFTP sites.

use base64::{Engine, engine::general_purpose::STANDARD};
use secrecy::SecretString;
use serde::Deserialize;
use uuid::Uuid;

use super::{ParsedImport, validate_xml};
use crate::sessions::{Folder, Node, SessionConfig};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    servers: Container,
}

#[derive(Default, Deserialize)]
struct Container {
    #[serde(rename = "@name", default)]
    name: String,
    #[serde(rename = "$value", default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
enum Entry {
    Folder(Container),
    Server(Box<Server>),
    #[serde(rename = "$text")]
    Text(String),
    #[serde(other)]
    Other,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Server {
    host: String,
    port: Option<u16>,
    protocol: Option<u8>,
    user: String,
    name: String,
    keyfile: String,
    pass: Option<Password>,
}

#[derive(Deserialize)]
struct Password {
    #[serde(rename = "@encoding", default)]
    encoding: String,
    #[serde(rename = "$text", default)]
    value: String,
}

pub fn parse(input: &str) -> Result<ParsedImport, String> {
    validate_xml(input, "FileZilla Site Manager")?;
    let document: Document = quick_xml::de::from_str(input)
        .map_err(|_| "Invalid FileZilla Site Manager XML".to_string())?;
    let mut result = ParsedImport::default();
    result.nodes = parse_container(document.servers, &mut result)?.1;
    Ok(result)
}

fn parse_container(
    container: Container,
    result: &mut ParsedImport,
) -> Result<(String, Vec<Node>), String> {
    let mut name = container.name;
    let mut nodes = Vec::new();
    for entry in container.entries {
        match entry {
            Entry::Text(text) if name.is_empty() => name = text.trim().into(),
            Entry::Folder(folder) => {
                let (name, children) = parse_container(folder, result)?;
                if !children.is_empty() {
                    nodes.push(Node::Folder(Folder {
                        id: Uuid::new_v4(),
                        name,
                        expanded: false,
                        children,
                    }));
                }
            }
            Entry::Server(server) if server.protocol == Some(1) && !server.host.is_empty() => {
                let port = server.port.unwrap_or(22);
                if port == 0 {
                    return Err("FileZilla site has an invalid port".into());
                }
                let mut session = SessionConfig {
                    name: if server.name.is_empty() {
                        server.host.clone()
                    } else {
                        server.name
                    },
                    host: server.host,
                    port,
                    username: server.user,
                    ..SessionConfig::default()
                };
                session.auth.key_path = (!server.keyfile.is_empty()).then_some(server.keyfile);
                if let Some(pass) = server.pass.filter(|pass| !pass.value.is_empty()) {
                    let password = match pass.encoding.as_str() {
                        "" => Some(pass.value),
                        "base64" => STANDARD
                            .decode(pass.value.trim())
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok()),
                        _ => None,
                    };
                    if let Some(password) = password {
                        result
                            .passwords
                            .insert(session.id, SecretString::from(password));
                    } else {
                        result.unavailable_passwords += 1;
                    }
                }
                nodes.push(Node::Session(session));
            }
            _ => {}
        }
    }
    Ok((name, nodes))
}
