use std::path::Path;

use sshx_core::import::{json, openssh};
use sshx_core::sessions::{Node, SessionTree};

#[test]
fn round_trip_remaps_session_and_jump_ids() {
    let original = openssh::sessions(
        "Host jump\nHost app\n  ProxyJump jump",
        "deploy",
        Path::new("home"),
    )
    .unwrap();
    let exported = json::export(&original).unwrap();
    let imported = SessionTree {
        nodes: json::parse(&exported).unwrap(),
        ..SessionTree::default()
    };
    assert_ne!(original[0].id(), imported.nodes[0].id());
    assert_ne!(original[1].id(), imported.nodes[1].id());
    let Node::Session(app) = &imported.nodes[1] else {
        panic!("expected app session");
    };
    assert_eq!(app.name, "app");
    assert_eq!(app.jump_session, Some(imported.nodes[0].id()));
    assert_eq!(imported.route(app).unwrap().len(), 2);
}

#[test]
fn ignores_unrecognized_credential_fields() {
    let nodes = json::parse(
        r#"{"version":1,"nodes":[{"type":"session","host":"example","password":"fixture-secret"}]}"#,
    )
    .unwrap();
    assert!(!json::export(&nodes).unwrap().contains("fixture-secret"));
}

#[test]
fn rejects_unsupported_version_and_unresolved_jump() {
    assert!(json::parse(r#"{"version":2,"nodes":[]}"#).is_err());
    assert!(
        json::parse(
            r#"{"version":1,"nodes":[{"type":"session","host":"example","jumpSession":"00000000-0000-0000-0000-000000000001"}]}"#
        )
        .is_err()
    );
}
