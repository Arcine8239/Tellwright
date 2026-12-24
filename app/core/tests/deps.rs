//! Dependency rules the interface pack sets (docs/room/plans/t6.md, "Interface pack 2").

/// HTTP goes through rustls: nothing in the workspace pulls native-tls (reqwest's default-tls,
/// hf-hub's default features, ureq's native-tls).
#[test]
fn no_native_tls() {
    let lock = include_str!("../../../Cargo.lock");
    assert!(
        !lock.contains("name = \"native-tls\""),
        "Cargo.lock has native-tls; turn off the default features that pull it"
    );
}
