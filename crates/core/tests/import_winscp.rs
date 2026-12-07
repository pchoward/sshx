use sshx_core::import::winscp::{parse_ini, parse_registry_export};
use sshx_core::sessions::Node;

#[test]
fn reads_win_scp_folders_from_both_sources() {
    for (imported, count) in [
        (parse_ini(include_str!("fixtures/winscp.ini")), 2),
        (
            parse_registry_export(include_str!("fixtures/winscp.reg")),
            1,
        ),
    ] {
        let nodes = imported.nodes;
        let [Node::Folder(work)] = nodes.as_slice() else {
            panic!("expected one root folder");
        };
        let [Node::Folder(production)] = work.children.as_slice() else {
            panic!("expected one nested folder");
        };
        assert_eq!(work.name, "Work Sites");
        assert_eq!(production.name, "Production");
        assert_eq!(production.children.len(), count);
        let Node::Session(primary) = &production.children[0] else {
            panic!("expected a session");
        };
        assert_eq!(primary.name, "Primary");
        assert_eq!(primary.host, "primary.example");
        assert_eq!(primary.username, "deploy");
        assert_eq!(primary.port, 2200);
        assert_eq!(
            imported.passwords[&primary.id].expose_secret(),
            "fixture-value"
        );
        assert_eq!(
            primary.auth.key_path.as_deref(),
            Some(r"C:\keys\deploy.ppk")
        );
        assert!(
            !serde_json::to_string(&nodes)
                .unwrap()
                .contains("fixture-value")
        );
    }
}
use secrecy::ExposeSecret;

#[test]
fn reports_unavailable_win_scp_passwords() {
    let input = include_str!("fixtures/winscp.ini").replace("UserName=deploy", "UserName=other");
    let parsed = parse_ini(&input);
    assert!(parsed.passwords.is_empty());
    assert_eq!(parsed.unavailable_passwords, 1);
}
