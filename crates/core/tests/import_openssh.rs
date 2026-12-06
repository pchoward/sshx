use std::path::Path;

use sshx_core::import::openssh::{Host, parse, sessions};
use sshx_core::sessions::{Node, SessionTree};

#[test]
fn imports_literal_aliases_and_supported_settings() {
    let hosts = parse(include_str!("fixtures/openssh-config"));
    assert_eq!(
        hosts,
        [
            Host {
                alias: "bastion".into(),
                hostname: Some("bastion.example.com".into()),
                port: Some(2200),
                user: Some("deploy".into()),
                ..Host::default()
            },
            Host {
                alias: "web".into(),
                hostname: Some("web.internal".into()),
                user: Some("deploy".into()),
                identity_file: Some("~/.ssh/web key".into()),
                proxy_jump: Some("bastion,ops@relay.example.com:2222".into()),
                ..Host::default()
            },
            Host {
                alias: "web-alt".into(),
                hostname: Some("web.internal".into()),
                user: Some("deploy".into()),
                identity_file: Some("~/.ssh/web key".into()),
                proxy_jump: Some("bastion,ops@relay.example.com:2222".into()),
                ..Host::default()
            },
        ]
    );
}

#[test]
fn resolves_jump_chain_and_expands_identity_path() {
    let home = Path::new("home");
    let tree = SessionTree {
        nodes: sessions(include_str!("fixtures/openssh-config"), "local", home).unwrap(),
        ..SessionTree::default()
    };
    let Node::Session(web) = &tree.nodes[1] else {
        panic!("expected web session");
    };
    let route = tree.route(web).unwrap();
    assert_eq!(route.len(), 3);
    assert_eq!(route[0].id, tree.nodes[0].id());
    assert_eq!(route[0].port, 2200);
    assert_eq!(route[1].host, "relay.example.com");
    assert_eq!(route[1].username, "ops");
    assert_eq!(route[1].port, 2222);
    assert_eq!(route[2].id, web.id);
    assert_eq!(
        web.auth.key_path.as_deref(),
        home.join(".ssh/web key").to_str()
    );
}

#[test]
fn rejects_cyclic_or_malformed_jump_routes() {
    for config in [
        "Host one\nProxyJump two\nHost two\nProxyJump one",
        "Host one\nProxyJump server:0",
        "Host one\nProxyJump server,",
    ] {
        assert!(sessions(config, "local", Path::new("home")).is_err());
    }
}
