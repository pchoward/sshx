use sshx_core::import::securecrt;
use sshx_core::sessions::Node;

#[test]
fn preserves_folders_and_filters_non_ssh_sessions() {
    let parsed = securecrt::parse_xml(include_str!("fixtures/securecrt.xml")).unwrap();
    let [Node::Folder(folder)] = parsed.nodes.as_slice() else {
        panic!("expected a folder");
    };
    assert_eq!(folder.name, "Operations");
    let [Node::Session(staging)] = folder.children.as_slice() else {
        panic!("expected an SSH session");
    };
    assert_eq!(staging.name, "Staging");
    assert_eq!(staging.host, "staging.example");
    assert_eq!(staging.port, 2200);
    assert_eq!(parsed.unavailable_passwords, 1);
    assert!(parsed.passwords.is_empty());
}

#[test]
fn reads_individual_session_ini() {
    let parsed = securecrt::parse_ini(include_str!("fixtures/securecrt.ini"), "Staging");
    let [Node::Session(staging)] = parsed.nodes.as_slice() else {
        panic!("expected an SSH session");
    };
    assert_eq!(staging.name, "Staging");
    assert_eq!(staging.username, "deploy");
    assert_eq!(staging.port, 2200);
    assert_eq!(
        staging.auth.key_path.as_deref(),
        Some(r"C:\keys\deploy.pem")
    );
    assert_eq!(parsed.unavailable_passwords, 1);
}
