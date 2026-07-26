use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn macro_expansion_uses_the_dependency_alias() {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let fixture = std::env::temp_dir().join(format!(
        "rustdge-renamed-dependency-{}-{suffix}",
        std::process::id()
    ));
    let source_dir = fixture.join("src");
    fs::create_dir_all(&source_dir).unwrap();

    let macro_manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let rustdge_path = macro_manifest.parent().unwrap();
    fs::write(
        fixture.join("Cargo.toml"),
        format!(
            r#"[package]
name = "rustdge-renamed-dependency-test"
version = "0.0.0"
edition = "2024"

[workspace]

[dependencies]
rd = {{ package = "rustdge", path = "{}" }}
"#,
            rustdge_path.display()
        ),
    )
    .unwrap();
    fs::write(
        source_dir.join("lib.rs"),
        r#"
struct PingRequest;
struct PingResponse;
struct PingService;

#[rd::rpc_service]
impl PingService {
    #[rpc(method = "App.Ping")]
    fn ping(&self, _request: PingRequest) -> PingResponse {
        PingResponse
    }
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO"))
        .args(["check", "--quiet", "--offline", "--manifest-path"])
        .arg(fixture.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", fixture.join("target"))
        .output()
        .unwrap();

    let _ = fs::remove_dir_all(&fixture);

    assert!(
        output.status.success(),
        "renamed dependency fixture failed to compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
