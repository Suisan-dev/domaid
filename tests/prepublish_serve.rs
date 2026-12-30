//! 公開前チェックの画面のサーバー（No.606、docs/prepublish-check.md）を、ビルドした domaid で確かめる。
//! 対象は、この試験の中で作る架空のリポジトリ。PostgreSQL と AI エージェントの設定は外して起動する。
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server {
    child: Child,
    base: String,
    token: String,
    agent: ureq::Agent,
    /// 起動の表示の残りを書けるよう、標準出力の読み口を持ち続ける。
    _stdout: BufReader<std::process::ChildStdout>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn repository(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("domaid-serve-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("docker-compose.yml"),
        "services:\n  db:\n    ports:\n      - \"5432:5432\"\n",
    )
    .unwrap();
    dir
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_domaid"));
    command
        .arg("prepublish")
        .arg(dir)
        .args(args)
        .env_remove("DOMAID_DATABASE_URL")
        .env_remove("EEL_AGENT_URL")
        .env_remove("EEL_AGENT_TOKEN_FILE")
        .env_remove("LANG")
        .current_dir(std::env::temp_dir());
    command
}

fn serve(name: &str) -> Server {
    let dir = repository(name);
    let mut child = command(&dir, &["--serve", "--port", "0", "--lang", "ja"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdout.read_line(&mut first).unwrap();
    let base = first
        .split_whitespace()
        .find(|word| word.starts_with("http://127.0.0.1:"))
        .unwrap_or_else(|| panic!("起動の表示に URL がありません: {first}"))
        .to_owned();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let page = agent
        .get(&format!("{base}/"))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    let token = page
        .split("name=\"review-token\" content=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("画面に操作トークンがありません")
        .to_owned();
    assert_eq!(token.len(), 48);
    Server {
        child,
        base,
        token,
        agent,
        _stdout: stdout,
    }
}

impl Server {
    fn get(&self, path: &str, token: Option<&str>) -> (u16, Value) {
        let mut request = self.agent.get(&format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.header("X-Review-Token", token);
        }
        answer(request.call())
    }

    fn post(&self, body: &str, headers: &[(&str, &str)]) -> (u16, Value) {
        let mut request = self.agent.post(&format!("{}/api/v1/prepublish", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        answer(request.send(body))
    }

    fn json(&self) -> [(&str, &str); 2] {
        [
            ("X-Review-Token", &self.token),
            ("Content-Type", "application/json"),
        ]
    }
}

fn answer(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> (u16, Value) {
    let mut response = response.unwrap();
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

// spec: 606-N04
// spec: 606-S01
#[test]
fn the_screen_api_answers_without_database_or_agent() {
    let server = serve("n04");
    let (status, info) = server.get("/api/v1/prepublish", Some(&server.token));
    assert_eq!(status, 200, "{info}");
    assert_eq!(info["lang"], "ja");
    assert!(info["root"].as_str().unwrap().contains("domaid-serve-"));
    assert_eq!(info["text"]["ui_run"], "チェックを実行する");
    let (_, english) = server.get("/api/v1/prepublish?lang=en", Some(&server.token));
    assert_eq!(english["text"]["ui_run"], "Run the check");

    let (status, result) = server.post("{}", &server.json());
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["found"], true);
    assert_eq!(result["report"]["items"].as_array().unwrap().len(), 5);
    let items = result["display"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[2]["state"], "found");
    assert_eq!(items[2]["state_label"], "見つけた");
    assert_eq!(items[1]["state"], "not_checked");
    // 空の URL は、無いものとして扱う。言語は本文でも選べる。
    let (status, english) = server.post(r#"{"url":"  ","lang":"en"}"#, &server.json());
    assert_eq!(status, 200);
    assert_eq!(english["display"]["items"][2]["state_label"], "FOUND");
    assert_eq!(english["report"]["url"], Value::Null);
}

// spec: 606-N05
#[test]
fn a_check_can_be_accepted_and_awaited_as_a_job() {
    let server = serve("n05");
    let mut headers = server.json().to_vec();
    headers.push(("Prefer", "respond-async"));
    let (status, job) = server.post("{}", &headers);
    assert_eq!(status, 202, "{job}");
    let path = format!("/api/v1/jobs/{}", job["id"].as_str().unwrap());
    for _ in 0..100 {
        let (status, job) = server.get(&path, Some(&server.token));
        assert_eq!(status, 200, "{job}");
        if job["status"] == "completed" {
            assert_eq!(job["response_status"], 200);
            assert_eq!(job["result"]["found"], true);
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("処理が完了しませんでした");
}

// spec: 606-V01
// spec: 606-V02
#[test]
fn malformed_bodies_and_queries_are_refused() {
    let server = serve("v01");
    for body in [
        r#"{"root":"/"}"#,
        r#"{"lang":"fr"}"#,
        r#"{"url":"http://example.invalid"}"#,
        r#"{"url":"http://admin:admin@localhost:1"}"#,
        "not json",
    ] {
        let (status, answer) = server.post(body, &server.json());
        assert_eq!(status, 400, "{body} {answer}");
        assert!(answer["error"].is_string());
    }
    for query in ["?lang=fr", "?x=1", "?lang=ja&x=1"] {
        let (status, _) = server.get(&format!("/api/v1/prepublish{query}"), Some(&server.token));
        assert_eq!(status, 400, "{query}");
    }
}

// spec: 606-A01
// spec: 606-A02
#[test]
fn requests_without_the_token_origin_or_local_host_are_refused() {
    let server = serve("a01");
    assert_eq!(server.get("/api/v1/prepublish", None).0, 403);
    assert_eq!(server.get("/api/v1/prepublish", Some("0")).0, 403);
    let json = ("Content-Type", "application/json");
    assert_eq!(server.post("{}", &[json]).0, 403);
    assert_eq!(server.post("{}", &[json, ("X-Review-Token", "0")]).0, 403);
    let token = ("X-Review-Token", server.token.as_str());
    // 別の Origin、JSON でない本文、localhost でない Host。
    assert_eq!(
        server
            .post("{}", &[json, token, ("Origin", "http://example.invalid")])
            .0,
        403
    );
    assert_eq!(
        server
            .post("{}", &[token, ("Content-Type", "text/plain")])
            .0,
        403
    );
    let request = server
        .agent
        .get(&format!("{}/api/v1/prepublish", server.base))
        .header("X-Review-Token", &server.token)
        .header("Host", "example.invalid");
    assert_eq!(answer(request.call()).0, 403);
    // 画面の Origin からの POST は通る。
    assert_eq!(
        server
            .post("{}", &[json, token, ("Origin", server.base.as_str())])
            .0,
        200
    );
}

// spec: 606-S02
#[test]
fn case_routes_and_other_screens_do_not_exist_on_this_server() {
    let server = serve("s02");
    for path in [
        "/api/v1/cases",
        "/api/v1/capabilities",
        "/api/v1/me",
        "/api/v1/requirement-map?document_id=x",
        "/workbench",
        "/cases/00000000-0000-0000-0000-000000000000/",
        "/ui/app.js",
    ] {
        let (status, _) = server.get(path, Some(&server.token));
        assert_eq!(status, 404, "{path}");
    }
    let request = server
        .agent
        .post(&format!("{}/api/v1/cases", server.base))
        .header("X-Review-Token", &server.token)
        .header("Content-Type", "application/json");
    assert_eq!(answer(request.send(json!({}).to_string())).0, 404);
}

// spec: 606-V04
// spec: 606-E01
#[test]
fn serve_refuses_conflicting_options_and_a_missing_directory() {
    let dir = repository("v04");
    for args in [
        vec!["--serve", "--json"],
        vec!["--serve", "--url", "http://localhost:1"],
        vec!["--serve", "--port", "x"],
        vec!["--serve", "--serve"],
    ] {
        let output = command(&dir, &args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?} {output:?}");
        assert!(output.stdout.is_empty());
    }
    let missing = std::env::temp_dir().join("domaid-serve-no-such-directory");
    let output = command(&missing, &["--serve", "--port", "0"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
}
