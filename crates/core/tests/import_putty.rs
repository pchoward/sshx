use sshx_core::import::putty::parse_registry_export;
use sshx_core::sessions::Node;

#[test]
fn imports_ssh_profiles_from_registry_export() {
    let nodes = parse_registry_export(include_str!("fixtures/putty.reg"));
    let [Node::Session(session)] = nodes.as_slice() else {
        panic!("expected one SSH session");
    };
    assert_eq!(session.name, "Work Host");
    assert_eq!(session.host, "work.example");
    assert_eq!(session.port, 2222);
    assert_eq!(session.username, "deploy");
    assert_eq!(session.auth.key_path.as_deref(), Some(r"C:\keys\work.ppk"));
}
