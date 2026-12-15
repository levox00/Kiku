use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn rejects_invalid_login_without_printing_credentials() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiku-bot"))
        .arg("--studio-gateway-v1")
        .env_remove("DISCORD_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let login = r#"{"token":"private-fixture","shardId":0,"shardCount":0,"intents":129,"largeThreshold":50}"#;
    writeln!(pipe, "{login}").unwrap();
    drop(pipe);
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        r#"{"protocol":1}"#
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private-fixture"));
}
