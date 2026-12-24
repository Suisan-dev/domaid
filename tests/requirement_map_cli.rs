//! 要求の地図を読む CLI（No.517、docs/詳細設計/API設計/要求の地図.md）を、ビルドした domaid で確かめる。
//! AIエージェントは、この試験の中で立てる偽のサーバー（架空の一覧を1回だけ返す）。
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output},
};

fn token_file() -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("domaid-requirement-map-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("token");
    std::fs::write(&path, "synthetic-agent-token-0123").unwrap();
    path
}

fn domaid(args: &[&str], env: &[(&str, String)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_domaid"));
    command
        .args(args)
        .env_remove("EEL_AGENT_URL")
        .env_remove("EEL_AGENT_TOKEN_FILE");
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().unwrap()
}

fn fake_agent(body: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 8192];
        let _ = stream.read(&mut request).unwrap();
        let text = body.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
    });
    format!("http://127.0.0.1:{port}")
}

// spec: 517-N04
#[test]
fn json_output_is_the_map() {
    let url = fake_agent(json!({
        "document_id": "synthetic-doc",
        "source_id": "synthetic",
        "document": "架空の文書",
        "sha256": "a".repeat(64),
        "stale": false,
        "requirements": []
    }));
    let output = domaid(
        &["requirement-map", "synthetic-doc", "--json"],
        &[
            ("EEL_AGENT_URL", url),
            ("EEL_AGENT_TOKEN_FILE", token_file().display().to_string()),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let map: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(map["document_id"], "synthetic-doc");
    assert_eq!(map["totals"]["test"], 0);
}

// spec: 517-V01
#[test]
fn a_missing_document_id_or_unknown_option_is_refused() {
    for args in [
        vec!["requirement-map"],
        vec!["requirement-map", "synthetic-doc", "--format", "text"],
    ] {
        let output = domaid(&args, &[]);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
}

// spec: 517-E01
#[test]
fn without_an_agent_the_command_fails_with_a_reason() {
    let output = domaid(&["requirement-map", "synthetic-doc"], &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("AIエージェントは設定されていません"));
    let output = domaid(
        &["requirement-map", "synthetic-doc"],
        &[("EEL_AGENT_URL", "http://127.0.0.1:9".into())],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("両方指定してください"));
}
