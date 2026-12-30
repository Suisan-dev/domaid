//! 公開前チェックの CLI（No.519、docs/prepublish-check.md）を、ビルドした domaid で確かめる。
//! 対象は、この試験の中で作る架空のリポジトリと、架空の応答を返す手元のサーバー。
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Arc,
};

type Route = dyn Fn(&str, &str, Option<&str>) -> (u16, &'static str, String) + Send + Sync;

/// 架空の対象。route(方法, パス, Authorization) が (状態, 追加のヘッダー, 本文) を返す。
fn serve(route: Arc<Route>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let route = route.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                let mut parts = first.split_whitespace();
                let (method, target) = (
                    parts.next().unwrap_or("").to_owned(),
                    parts.next().unwrap_or("/").to_owned(),
                );
                let (mut authorization, mut length) = (None, 0usize);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    if lower.starts_with("authorization:") {
                        authorization = Some(line[14..].trim().to_owned());
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let path = target.split('?').next().unwrap_or("/");
                let (status, header, text) = route(&method, path, authorization.as_deref());
                let _ = write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Type: text/plain\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn repository(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("domaid-prepublish-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (path, text) in files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
    dir
}

/// データベースも AI エージェントも設定していない状態で実行する。
fn domaid(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_domaid"))
        .arg("prepublish")
        .arg(dir)
        .args(args)
        .env_remove("DOMAID_DATABASE_URL")
        .env_remove("EEL_AGENT_URL")
        .env_remove("EEL_AGENT_TOKEN_FILE")
        .env_remove("LANG")
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap()
}

fn states(report: &Value) -> Vec<(String, String)> {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["item"].as_str().unwrap().to_owned(),
                item["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn kinds(report: &Value, item: &str) -> Vec<String> {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["item"] == item)
        .unwrap()["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["kind"].as_str().unwrap().to_owned())
        .collect()
}

/// 架空の値。秘密情報の検査（gitleaks）がこの試験のファイルを秘密と取り違えないよう、実行時に組み立てる。
fn fake_secret() -> String {
    ["q8Zr2Lm9", "Xc4Vb7Nn1Kp0"].concat()
}

fn fake_aws_key() -> String {
    ["AKIA", "Q7Z3M5N8", "P2R4T6VW"].concat()
}

fn dangerous_repository(name: &str) -> PathBuf {
    repository(
        name,
        &[
            (
                "docker-compose.yml",
                "services:\n  db:\n    image: postgres:16\n    ports:\n      - \"5432:5432\"\n    environment:\n      POSTGRES_PASSWORD: postgres\n",
            ),
            (".env", &format!("SESSION_SECRET={}\n", fake_secret())),
            ("settings.py", &format!("key = \"{}\"\n", fake_aws_key())),
        ],
    )
}

fn dangerous_target() -> String {
    serve(Arc::new(|method, path, authorization| {
        match (method, path) {
            ("GET", "/") => (200, "", "synthetic clinic".to_owned()),
            ("GET", "/.env") => (200, "", "SESSION_SECRET=synthetic\n".to_owned()),
            ("GET", "/api/users") => (200, "", "[{\"name\":\"synthetic user\"}]".to_owned()),
            ("GET", "/admin") if authorization == Some("Basic YWRtaW46YWRtaW4=") => {
                (200, "", "admin console".to_owned())
            }
            ("GET", "/admin") => (
                401,
                "WWW-Authenticate: Basic realm=\"x\"\r\n",
                "auth".to_owned(),
            ),
            _ => (
                500,
                "",
                "Traceback (most recent call last):\n  File \"/srv/app/main.py\"".to_owned(),
            ),
        }
    }))
}

// spec: 519-N01
// spec: 519-S01
#[test]
fn a_dangerous_default_state_is_found_in_all_five_items_without_database_or_agent() {
    let dir = dangerous_repository("n01");
    let url = dangerous_target();
    let output = domaid(&dir, &["--url", &url, "--json"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert!(states(&report).iter().all(|(_, state)| state == "found"));
    assert_eq!(
        kinds(&report, "default_credentials"),
        [
            "credentials_weak_value",
            "credentials_default_login_accepted"
        ]
    );
    assert_eq!(
        kinds(&report, "unauthenticated_access"),
        ["exposed_env_file", "unauthenticated_response"]
    );
    assert_eq!(
        kinds(&report, "database_exposure"),
        ["database_port_published"]
    );
    assert_eq!(
        kinds(&report, "secrets_in_repository"),
        ["secret_env_value", "secret_aws_key"]
    );
    assert!(kinds(&report, "error_leak").contains(&"leak_stack_trace".to_owned()));
    // 秘密の値そのものは、機械向けの出力にも人向けの出力にも入れない。
    let text = String::from_utf8(domaid(&dir, &["--url", &url, "--lang", "ja"]).stdout).unwrap();
    for output in [&stdout, &text] {
        assert!(!output.contains(&fake_secret()) && !output.contains(&fake_aws_key()));
    }
    assert!(text.contains("動かして観測した") && text.contains("ファイルを読んだ"));
}

// spec: 519-N02
// spec: 519-B03
// spec: 519-B04
// spec: 519-B05
// spec: 519-D01
#[test]
fn a_quiet_target_reports_nothing_found_and_never_says_safe() {
    let dir = repository(
        "n02",
        &[
            (
                "compose.yaml",
                "services:\n  db:\n    ports:\n      - \"127.0.0.1:5432:5432\"\n    environment:\n      POSTGRES_PASSWORD: ${DB_PASSWORD}\n",
            ),
            (".env.example", "DB_PASSWORD=\nAPI_TOKEN=your-token-here\n"),
        ],
    );
    let before: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    let url = serve(Arc::new(|_, path, _| match path {
        // 管理画面はログインの画面を返す。/console は Basic 認証を求め、既定の認証情報を通さない。
        "/admin" => (200, "", "<form><input type=\"password\"></form>".to_owned()),
        "/console" => (
            401,
            "WWW-Authenticate: Basic realm=\"x\"\r\n",
            "auth".to_owned(),
        ),
        // 正常な応答の本文に同じ文字列があっても、エラーの応答ではないので数えない。
        "/docs" | "/" => (
            200,
            "",
            "how to read a Traceback (most recent call last)".to_owned(),
        ),
        // ほかはどの場所にも同じ画面を返す（1ページのアプリ）。
        _ => (
            200,
            "",
            "how to read a Traceback (most recent call last)".to_owned(),
        ),
    }));
    let output = domaid(&dir, &["--url", &url, "--lang", "en"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        text.matches("Not found in what was checked").count(),
        5,
        "{text}"
    );
    assert!(text.contains("sent 8 common default logins"));
    assert!(text.contains("Finding nothing does not mean the software is safe."));
    assert!(!text.contains("is safe.\n\n") && !text.to_lowercase().contains("no problems"));
    // 対象のディレクトリには何も書かない。
    let after: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(before.len(), after.len());
}

// spec: 519-N03
#[test]
fn without_a_url_the_observed_items_are_reported_as_not_checked() {
    let dir = dangerous_repository("n03");
    let output = domaid(&dir, &["--json"]);
    assert_eq!(output.status.code(), Some(3));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let states = states(&report);
    let state = |item: &str| {
        states
            .iter()
            .find(|(name, _)| name == item)
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(state("unauthenticated_access"), "not_checked");
    assert_eq!(state("error_leak"), "not_checked");
    assert_eq!(state("secrets_in_repository"), "found");
    assert_eq!(state("database_exposure"), "found");
    assert_eq!(report["items"][1]["not_checked"][0], "no_url");
    // compose のファイルが無いリポジトリでは、データベースの項目も「確かめていない」。
    let empty = repository("n03-empty", &[("README.md", "synthetic\n")]);
    let output = domaid(&empty, &["--lang", "ja"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.matches("— 確かめていない").count(), 3, "{text}");
}

// spec: 519-E01
#[test]
fn an_unreachable_target_is_reported_as_not_checked_not_as_clean() {
    let dir = repository("e01", &[("README.md", "synthetic\n")]);
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let output = domaid(
        &dir,
        &["--url", &format!("http://127.0.0.1:{closed}"), "--json"],
    );
    assert_eq!(output.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["items"][1]["state"], "not_checked");
    assert_eq!(report["items"][1]["not_checked"][0], "url_unreachable");
    assert_eq!(report["items"][4]["state"], "not_checked");
}

// spec: 519-B06
#[test]
fn an_admin_page_identical_to_the_top_page_is_still_reported() {
    let dir = repository("b06", &[("README.md", "synthetic\n")]);
    // `/` と `/admin` が同じ管理画面を返し、存在しない場所は 404。
    let url = serve(Arc::new(|_, path, _| match path {
        "/" | "/admin" => (200, "", "synthetic admin console".to_owned()),
        _ => (404, "", "not found".to_owned()),
    }));
    let output = domaid(&dir, &["--url", &url, "--json"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        kinds(&report, "unauthenticated_access"),
        ["unauthenticated_response"]
    );
    assert_eq!(
        report["items"][1]["findings"][0]["location"],
        "GET /admin -> 200"
    );
}

// spec: 519-E02
#[test]
fn requests_without_a_response_are_reported_as_not_checked() {
    let dir = repository("e02", &[("README.md", "synthetic\n")]);
    // `/` には応答するが、ほかの要求には応答せずに接続を切る。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            if first.starts_with("GET / ") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        }
    });
    let output = domaid(
        &dir,
        &["--url", &format!("http://127.0.0.1:{port}"), "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    for index in [1, 4] {
        let item = &report["items"][index];
        assert_eq!(item["state"], "not_checked", "{item}");
        assert_eq!(item["not_checked"][0], "requests_failed");
        assert_eq!(item["requests_failed"], item["requests_sent"]);
        assert_eq!(item["checked"], serde_json::json!([]));
    }
}

// spec: 519-E03
#[test]
fn failed_logins_and_unreadable_bodies_are_reported_as_not_checked() {
    let dir = repository("e03", &[("README.md", "synthetic\n")]);
    // `/admin` は Basic 認証を求め、認証情報つきの要求には応答せずに切る。
    // `/docs` は本文の長さを 100 と名乗って 2 バイトで切る。ほかは 404。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut authorized) = (String::new(), false);
            let _ = reader.read_line(&mut first);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                authorized |= line.to_ascii_lowercase().starts_with("authorization:");
            }
            let head = "Connection: close\r\n";
            let reply = if first.starts_with("GET /admin ") && authorized {
                continue;
            } else if first.starts_with("GET /admin ") {
                format!(
                    "HTTP/1.1 401 X\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\n{head}\r\n"
                )
            } else if first.starts_with("GET /docs ") {
                format!("HTTP/1.1 200 X\r\nContent-Length: 100\r\n{head}\r\nok")
            } else if first.starts_with("GET / ") {
                format!("HTTP/1.1 200 X\r\nContent-Length: 2\r\n{head}\r\nok")
            } else {
                format!("HTTP/1.1 404 X\r\nContent-Length: 2\r\n{head}\r\nno")
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let output = domaid(
        &dir,
        &["--url", &format!("http://127.0.0.1:{port}"), "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let credentials = &report["items"][0];
    assert_eq!(credentials["state"], "not_checked", "{credentials}");
    assert_eq!(credentials["not_checked"][0], "requests_failed");
    assert_eq!(
        (
            &credentials["requests_failed"],
            &credentials["requests_sent"]
        ),
        (&serde_json::json!(8), &serde_json::json!(8))
    );
    // ファイルを読んで確かめたことは残し、送っても応答の無かったログインは「確かめたこと」から外す。
    assert_eq!(
        credentials["checked"],
        serde_json::json!(["checked_config_files"])
    );
    let access = &report["items"][1];
    assert_eq!(access["state"], "not_checked", "{access}");
    assert_eq!(access["requests_failed"], 1);
}

// spec: 519-V02
// spec: 519-S02
#[test]
fn bad_arguments_are_refused_before_any_request_is_sent() {
    let dir = repository("v02", &[("README.md", "synthetic\n")]);
    for args in [
        vec!["--url", "http://example.invalid"],
        vec!["--url", "http://admin:admin@localhost:1"],
        vec!["--lang", "fr"],
        vec!["--unknown", "x"],
    ] {
        let output = domaid(&dir, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?} {output:?}");
        assert!(output.stdout.is_empty());
    }
    let missing = std::env::temp_dir().join("domaid-prepublish-no-such-directory");
    assert_eq!(domaid(&missing, &[]).status.code(), Some(1));
}
