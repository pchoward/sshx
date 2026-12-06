//! Literal Host aliases in an OpenSSH client configuration.

use std::collections::{HashMap, HashSet};

use crate::sessions::{MAX_JUMPS, Node, SessionConfig, SessionTree};

/// The connection settings representable by a saved sshx session.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Host {
    pub alias: String,
    pub hostname: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
}

struct Block {
    names: Vec<String>,
    options: Host,
}

/// Parse literal aliases and preamble defaults. Pattern-only blocks, Match
/// blocks and Includes do not produce sessions or supply their settings.
pub fn parse(input: &str) -> Vec<Host> {
    let mut blocks = Vec::new();
    let mut block = None;
    let mut defaults = Host::default();
    let mut in_preamble = true;

    for line in input.lines() {
        let words = fields(line);
        let Some((key, args)) = words.split_first() else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                in_preamble = false;
                blocks.push(Block {
                    names: args.to_vec(),
                    options: Host::default(),
                });
                block = Some(blocks.len() - 1);
            }
            "match" => {
                in_preamble = false;
                block = None;
            }
            key => {
                let [value] = args else { continue };
                if let Some(index) = block {
                    set(&mut blocks[index].options, key, value);
                } else if in_preamble {
                    set(&mut defaults, key, value);
                }
            }
        }
    }

    let mut seen = HashSet::new();
    blocks
        .iter()
        .flat_map(|block| &block.names)
        .filter(|name| literal(name) && seen.insert(name.to_ascii_lowercase()))
        .map(|alias| {
            let mut host = Host {
                alias: alias.clone(),
                ..Host::default()
            };
            inherit(&mut host, &defaults);
            for block in &blocks {
                if block
                    .names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(alias))
                    && !block.names.iter().any(|name| {
                        name.strip_prefix('!')
                            .is_some_and(|name| name.eq_ignore_ascii_case(alias))
                    })
                {
                    inherit(&mut host, &block.options);
                }
            }
            host
        })
        .collect()
}

/// Resolve OpenSSH aliases and jumps into a self-contained set of sessions.
/// The caller supplies the local username and home directory, keeping file
/// parsing independent of the machine running it.
pub fn sessions(input: &str, username: &str, home: &std::path::Path) -> Result<Vec<Node>, String> {
    let hosts = parse(input);
    let mut sessions: Vec<_> = hosts
        .iter()
        .map(|host| session(host, username, home))
        .collect();
    let aliases: HashMap<_, _> = hosts
        .iter()
        .enumerate()
        .map(|(index, host)| (host.alias.to_ascii_lowercase(), index))
        .collect();
    let mut extra = Vec::new();

    for (index, host) in hosts.iter().enumerate() {
        let Some(jump) = host
            .proxy_jump
            .as_deref()
            .filter(|j| !j.eq_ignore_ascii_case("none"))
        else {
            continue;
        };
        let mut previous = None;
        for (hop_index, spec) in jump.split(',').enumerate() {
            if hop_index >= MAX_JUMPS {
                return Err(format!("More than {MAX_JUMPS} jump hosts"));
            }
            let (user, name, port) = jump_endpoint(spec)
                .ok_or_else(|| format!("Invalid ProxyJump for {}", host.alias))?;
            let alias = aliases.get(&name.to_ascii_lowercase()).copied();
            if alias == Some(index) {
                return Err(format!("The jump hosts of {} form a loop", host.alias));
            }
            // A plain first hop can reuse the saved alias and its own route.
            // Hops with overrides or an explicit preceding hop are separate
            // sessions so the original alias keeps its connection settings.
            if let Some(alias) =
                alias.filter(|_| previous.is_none() && user.is_none() && port.is_none())
            {
                previous = Some(sessions[alias].id);
                continue;
            }
            let mut hop = if let Some(alias) = alias {
                session(&hosts[alias], username, home)
            } else {
                SessionConfig {
                    host: name.into(),
                    username: username.into(),
                    ..SessionConfig::default()
                }
            };
            hop.name = format!("{} (jump for {})", name, host.alias);
            if let Some(user) = user {
                hop.username = user.into();
            }
            if let Some(port) = port {
                hop.port = port;
            }
            hop.jump_session = previous;
            previous = Some(hop.id);
            extra.push(Node::Session(hop));
        }
        sessions[index].jump_session = previous;
    }

    let tree = SessionTree {
        nodes: sessions
            .into_iter()
            .map(Node::Session)
            .chain(extra)
            .collect(),
        ..SessionTree::default()
    };
    for node in &tree.nodes {
        if let Node::Session(session) = node {
            tree.route(session)?;
        }
    }
    Ok(tree.nodes)
}

fn session(host: &Host, username: &str, home: &std::path::Path) -> SessionConfig {
    let mut session = SessionConfig {
        name: host.alias.clone(),
        host: host.hostname.as_deref().unwrap_or(&host.alias).into(),
        username: host.user.as_deref().unwrap_or(username).into(),
        port: host.port.unwrap_or(22),
        ..SessionConfig::default()
    };
    session.auth.key_path = host
        .identity_file
        .as_deref()
        .filter(|path| !path.eq_ignore_ascii_case("none"))
        .map(|path| {
            path.strip_prefix("~/")
                .map(|relative| home.join(relative).to_string_lossy().into_owned())
                .unwrap_or_else(|| path.into())
        });
    session
}

fn jump_endpoint(input: &str) -> Option<(Option<&str>, &str, Option<u16>)> {
    let input = input.trim().strip_prefix("ssh://").unwrap_or(input.trim());
    let (user, host_port) = match input.split_once('@') {
        Some(("", _)) => return None,
        Some((user, host)) => (Some(user), host),
        None => (None, input),
    };
    let (host, suffix) = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split_once(']')?
    } else if let Some(index) = host_port.find(':') {
        host_port.split_at(index)
    } else {
        (host_port, "")
    };
    if host.is_empty() || host.contains(['/', '@']) || host.chars().any(char::is_whitespace) {
        return None;
    }
    let port = if suffix.is_empty() {
        None
    } else {
        Some(
            suffix
                .strip_prefix(':')?
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)?,
        )
    };
    Some((user, host, port))
}

fn literal(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('!') && !name.contains(['*', '?'])
}

fn set(host: &mut Host, key: &str, value: &str) {
    let field = match key {
        "hostname" => &mut host.hostname,
        "user" => &mut host.user,
        "identityfile" => &mut host.identity_file,
        "proxyjump" => &mut host.proxy_jump,
        "port" => {
            host.port = host.port.or_else(|| value.parse().ok().filter(|p| *p != 0));
            return;
        }
        _ => return,
    };
    field.get_or_insert_with(|| value.to_owned());
}

fn inherit(host: &mut Host, options: &Host) {
    host.hostname = host.hostname.take().or_else(|| options.hostname.clone());
    host.port = host.port.or(options.port);
    host.user = host.user.take().or_else(|| options.user.clone());
    host.identity_file = host
        .identity_file
        .take()
        .or_else(|| options.identity_file.clone());
    host.proxy_jump = host
        .proxy_jump
        .take()
        .or_else(|| options.proxy_jump.clone());
}

fn fields(line: &str) -> Vec<String> {
    let line = line.trim_start();
    let key_end = line
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '=')
        .unwrap_or(line.len());
    let (key, rest) = line.split_at(key_end);
    if key.is_empty() || key.starts_with('#') {
        return Vec::new();
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = vec![key.to_owned()];
    let mut word = String::new();
    let mut quoted = false;
    for ch in rest.chars() {
        match ch {
            '"' => quoted = !quoted,
            '#' if !quoted => break,
            ch if !quoted && ch.is_ascii_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            ch => word.push(ch),
        }
    }
    if quoted {
        return Vec::new();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}
