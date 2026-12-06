use secrecy::ExposeSecret;
use sshx_core::import::filezilla;
use sshx_core::sessions::Node;

#[test]
fn reads_folders_and_keeps_passwords_out_of_the_session_tree() {
    let imported = filezilla::parse(include_str!("fixtures/filezilla.xml")).unwrap();
    let [Node::Folder(work)] = imported.nodes.as_slice() else {
        panic!("expected a folder");
    };
    assert_eq!(work.name, "Work & Lab");
    let [Node::Session(web), Node::Folder(nested)] = work.children.as_slice() else {
        panic!("expected a session and a nested folder");
    };
    assert_eq!(web.host, "web.example");
    assert_eq!(web.port, 2200);
    assert_eq!(web.username, "deploy");
    assert_eq!(nested.name, "Nested");
    assert_eq!(imported.passwords[&web.id].expose_secret(), "test-only");
    assert_eq!(imported.unavailable_passwords, 1);
    let json = serde_json::to_string(&imported.nodes).unwrap();
    assert!(!json.contains("test-only"));
    assert!(!json.contains("dGVzdC1vbmx5"));
    assert!(!json.contains("unreadable"));
}
