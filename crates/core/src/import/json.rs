//! Portable session-tree JSON. Credentials live outside this format.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::sessions::{Node, SessionTree};

const FORMAT_VERSION: u32 = 1;

#[derive(Serialize)]
struct Export<'a> {
    version: u32,
    nodes: &'a [Node],
}

#[derive(Deserialize)]
struct Import {
    version: u32,
    nodes: Vec<Node>,
}

pub fn export(nodes: &[Node]) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&Export {
        version: FORMAT_VERSION,
        nodes,
    })
}

/// Allocate new IDs so imports can coexist with the original tree and its
/// keychain entries. Resolve jump references only inside the imported tree.
pub fn parse(input: &str) -> Result<Vec<Node>, String> {
    let import: Import =
        serde_json::from_str(input).map_err(|_| "Invalid sshx session JSON".to_string())?;
    if import.version != FORMAT_VERSION {
        return Err("Unsupported sshx session JSON version".into());
    }
    let mut nodes = import.nodes;
    let mut sessions = HashMap::new();
    assign_ids(&mut nodes, &mut sessions)?;
    remap_jumps(&mut nodes, &sessions)?;
    let tree = SessionTree {
        nodes,
        ..SessionTree::default()
    };
    for id in tree.session_ids() {
        if let Some(session) = tree.find_session(id) {
            tree.route(session)?;
        }
    }
    Ok(tree.nodes)
}

fn assign_ids(nodes: &mut [Node], sessions: &mut HashMap<Uuid, Uuid>) -> Result<(), String> {
    for node in nodes {
        match node {
            Node::Folder(folder) => {
                folder.id = Uuid::new_v4();
                assign_ids(&mut folder.children, sessions)?;
            }
            Node::Session(session) => {
                let id = Uuid::new_v4();
                if sessions.insert(session.id, id).is_some() {
                    return Err("Duplicate session ID in sshx session JSON".into());
                }
                session.id = id;
                for forward in &mut session.forwards {
                    forward.id = Uuid::new_v4();
                }
                for snippet in &mut session.snippets {
                    snippet.id = Uuid::new_v4();
                }
            }
        }
    }
    Ok(())
}

fn remap_jumps(nodes: &mut [Node], sessions: &HashMap<Uuid, Uuid>) -> Result<(), String> {
    for node in nodes {
        match node {
            Node::Folder(folder) => remap_jumps(&mut folder.children, sessions)?,
            Node::Session(session) => {
                if let Some(id) = session.jump_session {
                    session.jump_session = Some(
                        *sessions
                            .get(&id)
                            .ok_or_else(|| "Missing jump host in sshx session JSON".to_string())?,
                    );
                }
            }
        }
    }
    Ok(())
}
