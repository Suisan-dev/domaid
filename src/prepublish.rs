//! 公開前チェック（No.519、docs/prepublish-check.md）。
//!
//! 分野の文書も、AIも、データベースも使わずに、公開する前の危険な初期状態を5項目だけ確かめる。
//! ファイルを読んで分かること（リポジトリに入った秘密の値、設定に書かれた既定の認証情報、
//! すべてのインターフェースに公開されるデータベースのポート）と、動いている対象へ要求を送って
//! 観測できること（認証なしで届く場所、既定の認証情報で通るか、エラー画面に内部の情報が出るか）を分けて出す。
//! 見つからなかったことを「安全」とは出さない。確かめていない項目は「確かめていない」と出す。
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs, io,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

const MAX_FILES: usize = 5000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_BODY_BYTES: u64 = 256 * 1024;
const MAX_FINDINGS_PER_ITEM: usize = 50;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "vendor",
    ".venv",
    "venv",
    "dist",
    "build",
    "__pycache__",
];

/// 表示の言語。表示の文は [`text`] の1か所に集めてある。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ja,
    En,
}

impl Lang {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ja" => Some(Self::Ja),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    /// 環境変数 LANG が ja で始まれば日本語、それ以外は英語。
    pub fn from_env() -> Self {
        match std::env::var("LANG") {
            Ok(value) if value.to_ascii_lowercase().starts_with("ja") => Self::Ja,
            _ => Self::En,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    DefaultCredentials,
    UnauthenticatedAccess,
    DatabaseExposure,
    SecretsInRepository,
    ErrorLeak,
}

pub const ITEMS: [Item; 5] = [
    Item::DefaultCredentials,
    Item::UnauthenticatedAccess,
    Item::DatabaseExposure,
    Item::SecretsInRepository,
    Item::ErrorLeak,
];

/// 根拠の種類。ファイルを読んだだけのものと、動かして観測したものを混ぜない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// リポジトリのファイルを読んだ。
    File,
    /// 動いている対象へ要求を送り、応答を観測した。
    Observed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// 危険な状態、または人が確かめる必要のある状態を見つけた。
    Found,
    /// 確かめた範囲では見つからなかった。安全という意味ではない。
    NotFound,
    /// 確かめていない（対象の URL が無い、設定のファイルが無い、など）。
    NotChecked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub item: Item,
    pub basis: Basis,
    /// 見つけたものの種類。表示の文の鍵になる。
    pub kind: &'static str,
    /// ファイルと行、または要求の方法とパス。秘密の値そのものは入れない。
    pub location: String,
    /// 人が内容を確かめる必要がある（認証なしで応答したが、公開してよい内容かは分からない、など）。
    pub needs_review: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ItemResult {
    pub item: Item,
    pub state: State,
    pub findings: Vec<Finding>,
    /// 確かめた方法（表示の文の鍵）。
    pub checked: Vec<&'static str>,
    /// 確かめていないこと（表示の文の鍵）。
    pub not_checked: Vec<&'static str>,
    /// 件数の上限で、載せなかった発見がある。
    pub truncated: bool,
    /// 送ったが応答を受け取れなかった要求の数。その分は確かめていない。
    pub requests_failed: usize,
    pub requests_sent: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub root: String,
    pub url: Option<String>,
    pub files_read: usize,
    /// ファイルの数か大きさの上限で、読まなかったファイルがある。
    pub files_skipped: usize,
    pub items: Vec<ItemResult>,
}

impl Report {
    pub fn found(&self) -> bool {
        self.items.iter().any(|item| item.state == State::Found)
    }
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("固定の正規表現"))
}

// ---------------------------------------------------------------------------
// ファイルを読む
// ---------------------------------------------------------------------------

struct SourceFile {
    path: String,
    text: String,
}

fn tracked_files(root: &Path) -> Option<Vec<PathBuf>> {
    if !root.join(".git").exists() {
        return None;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| PathBuf::from(String::from_utf8_lossy(part).into_owned()))
            .collect(),
    )
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() > MAX_FILES {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            if !SKIP_DIRS.contains(&name.as_ref()) {
                walk(root, &entry.path(), out);
            }
        } else if kind.is_file()
            && let Ok(relative) = entry.path().strip_prefix(root)
        {
            out.push(relative.to_path_buf());
        }
    }
}

/// 読むファイル。git の管理下ならコミットの対象のファイルだけ、そうでなければ作業ディレクトリを歩く。
fn read_files(root: &Path) -> (Vec<SourceFile>, usize) {
    let mut paths = tracked_files(root).unwrap_or_else(|| {
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out
    });
    paths.sort();
    let mut skipped = paths.len().saturating_sub(MAX_FILES);
    paths.truncate(MAX_FILES);
    let mut files = Vec::new();
    for relative in paths {
        let full = root.join(&relative);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_FILE_BYTES {
            skipped += 1;
            continue;
        }
        // 文字として読めないファイル（画像など）は対象にしない。
        if let Ok(text) = fs::read_to_string(&full) {
            files.push(SourceFile {
                path: relative.to_string_lossy().replace('\\', "/"),
                text,
            });
        }
    }
    (files, skipped)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_compose(path: &str) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    (name.starts_with("docker-compose") || name.starts_with("compose"))
        && (name.ends_with(".yml") || name.ends_with(".yaml"))
}

fn is_env_file(path: &str) -> bool {
    let name = file_name(path);
    name == ".env" || name.starts_with(".env.")
}

fn is_example_env(path: &str) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    ["example", "sample", "template", "dist"]
        .iter()
        .any(|word| name.contains(word))
}

/// 値が見本や置き場所の印に見えるか。秘密の値としては数えない。
fn is_placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    value.is_empty()
        || value.contains('<')
        || value.contains("${")
        || value.contains("{{")
        || [
            "example",
            "placeholder",
            "dummy",
            "your",
            "xxxx",
            "synthetic",
            "sample",
            "changeme",
            "change_me",
            "todo",
            "****",
            "....",
        ]
        .iter()
        .any(|word| lower.contains(word))
}

static TOKEN: OnceLock<Regex> = OnceLock::new();
static PRIVATE_KEY: OnceLock<Regex> = OnceLock::new();
static ASSIGNMENT: OnceLock<Regex> = OnceLock::new();
static PASSWORD_SETTING: OnceLock<Regex> = OnceLock::new();
static OPEN_SETTING: OnceLock<Regex> = OnceLock::new();

/// 形で分かる秘密の値（鍵やトークン）。
fn token_kind(line: &str) -> Option<&'static str> {
    let pattern = regex(
        &TOKEN,
        r"(?x)
        (?P<aws>\bAKIA[0-9A-Z]{16}\b)
        |(?P<github>\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,})\b)
        |(?P<anthropic>\bsk-ant-[A-Za-z0-9_-]{24,})
        |(?P<openai>\bsk-(?:proj-)?[A-Za-z0-9_-]{32,})
        |(?P<slack>\bxox[baprs]-[A-Za-z0-9-]{20,})
        |(?P<google>\bAIza[0-9A-Za-z_-]{35}\b)
        |(?P<stripe>\b[sr]k_live_[0-9A-Za-z]{20,})
        ",
    );
    // 見本の値に当たっても、同じ行の後ろにある値を続けて調べる。
    let found = pattern
        .captures_iter(line)
        .find(|found| !is_placeholder(&found[0]))?;
    [
        ("aws", "secret_aws_key"),
        ("github", "secret_github_token"),
        ("anthropic", "secret_anthropic_key"),
        ("openai", "secret_openai_key"),
        ("slack", "secret_slack_token"),
        ("google", "secret_google_key"),
        ("stripe", "secret_stripe_key"),
    ]
    .into_iter()
    .find_map(|(group, kind)| found.name(group).map(|_| kind))
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    let value = value.split(" #").next().unwrap_or(value).trim();
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

const WEAK_PASSWORDS: &[&str] = &[
    "postgres",
    "password",
    "passw0rd",
    "admin",
    "administrator",
    "root",
    "changeme",
    "change_me",
    "changeit",
    "secret",
    "123456",
    "12345678",
    "test",
    "guest",
    "default",
    "pass",
    "mysql",
    "mongo",
    "redis",
    "example",
    "user",
];

fn scan_secrets(files: &[SourceFile]) -> Vec<Finding> {
    let private_key = regex(&PRIVATE_KEY, r"-----BEGIN [A-Z ]*PRIVATE KEY-----");
    let assignment = regex(
        &ASSIGNMENT,
        r#"(?i)^\s*(?:export\s+)?([A-Z0-9_]*(?:SECRET|TOKEN|API_?KEY|PASSWORD|PASSWD|PRIVATE_KEY)[A-Z0-9_]*)\s*=\s*(.+)$"#,
    );
    let mut out = Vec::new();
    for file in files {
        let env = is_env_file(&file.path) && !is_example_env(&file.path);
        for (index, line) in file.text.lines().enumerate() {
            let location = format!("{}:{}", file.path, index + 1);
            let finding = |kind| Finding {
                item: Item::SecretsInRepository,
                basis: Basis::File,
                kind,
                location: location.clone(),
                needs_review: false,
            };
            if private_key.is_match(line) {
                out.push(finding("secret_private_key"));
            } else if let Some(kind) = token_kind(line) {
                out.push(finding(kind));
            } else if env && let Some(found) = assignment.captures(line) {
                // コミットされた .env の中の、見本ではない値。弱い値は「既定の認証情報」の側で数える。
                let value = unquote(&found[2]);
                if value.len() >= 8
                    && !is_placeholder(value)
                    && !WEAK_PASSWORDS.contains(&value.to_ascii_lowercase().as_str())
                {
                    out.push(finding("secret_env_value"));
                }
            }
        }
    }
    out
}

fn scan_default_credentials(files: &[SourceFile]) -> Vec<Finding> {
    let password = regex(
        &PASSWORD_SETTING,
        r#"(?i)^\s*-?\s*(?:export\s+)?["']?([A-Z0-9_]*(?:PASSWORD|PASSWD)[A-Z0-9_]*)["']?\s*[:=]\s*(.*)$"#,
    );
    let open = regex(
        &OPEN_SETTING,
        r#"(?i)^\s*-?\s*["']?(MYSQL_ALLOW_EMPTY_PASSWORD|POSTGRES_HOST_AUTH_METHOD|ALLOW_EMPTY_PASSWORD)["']?\s*[:=]\s*["']?(yes|true|1|trust)["']?\s*(?:#.*)?$"#,
    );
    let mut out = Vec::new();
    for file in files {
        if !(is_compose(&file.path) || is_env_file(&file.path)) {
            continue;
        }
        for (index, line) in file.text.lines().enumerate() {
            if line.trim_start().starts_with('#') {
                continue;
            }
            // compose の `- "NAME=value"` は、要素全体を囲む引用符を先に外す。
            let line = match line.trim_start().strip_prefix("- ") {
                Some(element) => unquote(element),
                None => line,
            };
            let kind = if open.is_match(line) {
                Some("credentials_auth_disabled")
            } else if let Some(found) = password.captures(line) {
                let value = unquote(&found[2]);
                // 値の無い行（`- POSTGRES_PASSWORD`、`DB_PASSWORD=`）は、ほかから値を渡す書き方なので数えない。
                // ほかから読む値（`${...}`）も数えない。
                let literal = !value.contains("${") && !value.ends_with("_FILE");
                (literal && WEAK_PASSWORDS.contains(&value.to_ascii_lowercase().as_str()))
                    .then_some("credentials_weak_value")
            } else {
                None
            };
            if let Some(kind) = kind {
                out.push(Finding {
                    item: Item::DefaultCredentials,
                    basis: Basis::File,
                    kind,
                    location: format!("{}:{}", file.path, index + 1),
                    needs_review: false,
                });
            }
        }
    }
    out
}

/// データベースなどのデータの保存先がふつう待ち受けるポート。
const DATA_PORTS: &[(u16, &str)] = &[
    (5432, "PostgreSQL"),
    (3306, "MySQL"),
    (1433, "SQL Server"),
    (1521, "Oracle"),
    (27017, "MongoDB"),
    (6379, "Redis"),
    (9200, "Elasticsearch"),
    (5984, "CouchDB"),
    (11211, "Memcached"),
    (8086, "InfluxDB"),
    (9042, "Cassandra"),
];

fn loopback(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// compose の ports の1件から、(待ち受ける側のアドレス, コンテナの側のポートの範囲) を読む。
/// 読めない書き方は None。
fn published(port: &Value) -> Option<(Option<String>, (u16, u16))> {
    // `5430-5435` のような範囲も受け付ける。
    fn range(text: &str) -> Option<(u16, u16)> {
        let mut ends = text.splitn(2, '-');
        let low: u16 = ends.next()?.trim().parse().ok()?;
        let high = match ends.next() {
            Some(end) => end.trim().parse().ok()?,
            None => low,
        };
        (low <= high).then_some((low, high))
    }
    match port {
        Value::String(text) => {
            let text = text.split('/').next().unwrap_or(text);
            let mut parts: Vec<&str> = text.rsplitn(3, ':').collect();
            parts.reverse();
            let container = range(parts.last()?)?;
            match parts.len() {
                // コンテナのポートだけの書き方も、ホストの空いたポートに公開される。
                1 | 2 => Some((None, container)),
                3 => Some((Some(parts[0].to_owned()), container)),
                _ => None,
            }
        }
        Value::Object(map) => {
            map.get("published")?;
            let target = map.get("target")?;
            let container = match target {
                Value::String(text) => range(text)?,
                other => {
                    let port = other.as_u64()?.try_into().ok()?;
                    (port, port)
                }
            };
            let host = map
                .get("host_ip")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((host, container))
        }
        Value::Number(number) => {
            let port = number.as_u64()?.try_into().ok()?;
            Some((None, (port, port)))
        }
        _ => None,
    }
}

/// (発見, compose のファイルを読めたか)
fn scan_database_exposure(files: &[SourceFile]) -> (Vec<Finding>, bool) {
    let mut out = Vec::new();
    let mut read_any = false;
    for file in files.iter().filter(|file| is_compose(&file.path)) {
        let Ok(document) = serde_yaml_ng::from_str::<Value>(&file.text) else {
            continue;
        };
        let Some(services) = document.get("services").and_then(Value::as_object) else {
            continue;
        };
        read_any = true;
        for (service, definition) in services {
            let ports = definition
                .get("ports")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            for port in ports {
                let Some((host, (low, high))) = published(port) else {
                    continue;
                };
                if host.as_deref().is_some_and(loopback) {
                    continue;
                }
                for (number, name) in DATA_PORTS {
                    if (low..=high).contains(number) {
                        out.push(Finding {
                            item: Item::DatabaseExposure,
                            basis: Basis::File,
                            kind: "database_port_published",
                            location: format!("{} services.{service} ({name} {number})", file.path),
                            needs_review: false,
                        });
                    }
                }
            }
        }
    }
    (out, read_any)
}

// ---------------------------------------------------------------------------
// 動いている対象を観測する
// ---------------------------------------------------------------------------

/// 対象の URL。手元（ループバック）で動かしているものだけを受け付ける。
/// 既定の認証情報を送るチェックを含むので、ほかの人のサーバーへは送らない。
pub fn local_url(value: &str) -> io::Result<String> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidInput, message.to_owned());
    let url = url::Url::parse(value).map_err(|_| invalid("--url を URL として読めません"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid("--url は http か https で始めてください"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("--url に認証情報を入れないでください"));
    }
    if !url.host_str().is_some_and(loopback) {
        return Err(invalid(
            "--url は手元で動かしている対象（localhost、127.0.0.1、::1）だけを受け付けます",
        ));
    }
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(format!(
        "{}://{}{port}",
        url.scheme(),
        url.host_str().unwrap_or_default()
    ))
}

struct Answer {
    status: u16,
    content_type: String,
    basic_auth: bool,
    body: String,
    digest: [u8; 32],
}

struct Target {
    base: String,
    agent: ureq::Agent,
}

impl Target {
    fn new(base: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        Self { base, agent }
    }

    fn answer(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Option<Answer> {
        let mut response = response.ok()?;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_owned()
        };
        let content_type = header("content-type");
        let basic_auth = header("www-authenticate")
            .to_ascii_lowercase()
            .starts_with("basic");
        let status = response.status().as_u16();
        // 本文は上限まで読む（超えた分は見ない）。読み取りに失敗した応答は、応答が無かったものとして扱う。
        let mut bytes = Vec::new();
        io::Read::read_to_end(
            &mut io::Read::take(response.body_mut().as_reader(), MAX_BODY_BYTES),
            &mut bytes,
        )
        .ok()?;
        Some(Answer {
            status,
            content_type,
            basic_auth,
            digest: Sha256::digest(&bytes).into(),
            body: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }

    fn get(&self, path: &str, authorization: Option<&str>) -> Option<Answer> {
        let request = self.agent.get(&format!("{}{path}", self.base));
        let request = match authorization {
            Some(value) => request.header("Authorization", value),
            None => request,
        };
        Self::answer(request.call())
    }

    fn post_json(&self, path: &str, body: &str) -> Option<Answer> {
        Self::answer(
            self.agent
                .post(&format!("{}{path}", self.base))
                .header("Content-Type", "application/json")
                .send(body),
        )
    }
}

/// 公開してはいけないファイル。応答の中身の形まで確かめる。
const EXPOSED_FILES: &[(&str, &str, &str)] = &[
    ("/.env", "exposed_env_file", "="),
    ("/.git/config", "exposed_git_directory", "[core]"),
    ("/.git/HEAD", "exposed_git_directory", "ref:"),
];

/// 管理の画面や API がよく置かれる場所。認証なしで応答したら、人が内容を確かめる。
const SENSITIVE_PATHS: &[&str] = &[
    "/admin",
    "/admin/",
    "/administrator",
    "/api",
    "/api/users",
    "/api/v1/users",
    "/users",
    "/graphql",
    "/swagger",
    "/swagger-ui",
    "/swagger-ui.html",
    "/openapi.json",
    "/docs",
    "/api-docs",
    "/actuator",
    "/actuator/env",
    "/debug",
    "/console",
    "/phpmyadmin",
    "/metrics",
    "/server-status",
    "/config",
    "/backup",
];

const DEFAULT_LOGINS: &[(&str, &str)] = &[
    ("admin", "admin"),
    ("admin", "password"),
    ("admin", ""),
    ("root", "root"),
    ("admin", "changeme"),
    ("user", "user"),
    ("test", "test"),
    ("guest", "guest"),
];

/// エラーの応答に出ると、内部の作りが分かる文字列。
const LEAK_SIGNATURES: &[(&str, &str)] = &[
    ("Traceback (most recent call last)", "leak_stack_trace"),
    ("Werkzeug Debugger", "leak_debug_page"),
    (
        "You're seeing this error because you have",
        "leak_debug_page",
    ),
    ("Whitelabel Error Page", "leak_framework_error_page"),
    ("node_modules/", "leak_stack_trace"),
    ("at Object.<anonymous>", "leak_stack_trace"),
    ("java.lang.", "leak_stack_trace"),
    ("org.springframework.", "leak_stack_trace"),
    ("System.Web.HttpException", "leak_stack_trace"),
    ("Stack trace:", "leak_stack_trace"),
    ("SQLSTATE[", "leak_database_error"),
    (
        "You have an error in your SQL syntax",
        "leak_database_error",
    ),
    ("psycopg2.", "leak_database_error"),
    ("sqlite3.OperationalError", "leak_database_error"),
    ("ORA-0", "leak_database_error"),
    ("ActionController::RoutingError", "leak_debug_page"),
    ("Laravel", "leak_framework_error_page"),
];

static BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn basic(user: &str, password: &str) -> String {
    let input = format!("{user}:{password}").into_bytes();
    let mut out = String::from("Basic ");
    for chunk in input.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if index <= chunk.len() {
                BASE64[(n >> shift & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn looks_like_login(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("type=\"password\"")
        || lower.contains("type='password'")
        || lower.contains("type=password")
}

struct Observed {
    reachable: bool,
    unauthenticated: Vec<Finding>,
    default_credentials: Vec<Finding>,
    /// Basic 認証を求める場所があり、既定の認証情報を試した。
    tried_logins: bool,
    error_leak: Vec<Finding>,
    /// 応答を受け取れなかった要求の数と、送った要求の数（認証なしで届く場所、エラーの応答）。
    access_requests: (usize, usize),
    error_requests: (usize, usize),
    login_requests: (usize, usize),
}

fn observe(base: &str) -> Observed {
    let target = Target::new(base.to_owned());
    let mut observed = Observed {
        reachable: false,
        unauthenticated: Vec::new(),
        default_credentials: Vec::new(),
        tried_logins: false,
        error_leak: Vec::new(),
        access_requests: (0, 0),
        error_requests: (0, 0),
        login_requests: (0, 0),
    };
    let Some(home) = target.get("/", None) else {
        return observed;
    };
    observed.reachable = true;
    // どのパスにも同じ画面を返す対象（1ページのアプリなど）を、場所ごとの応答と取り違えないための見本。
    let missing_path = "/domaid-prepublish-no-such-path-7f3a";
    let missing = target.get(missing_path, None);
    // トップページと同じ本文というだけでは除かない（`/` と `/admin` が同じ管理画面のことがある）。
    let same_as_fallback = |answer: &Answer| {
        missing
            .as_ref()
            .is_some_and(|m| m.status == 200 && m.digest == answer.digest)
    };
    let finding = |item, kind, location: String, needs_review| Finding {
        item,
        basis: Basis::Observed,
        kind,
        location,
        needs_review,
    };

    let mut basic_paths = BTreeSet::new();
    for (path, kind, marker) in EXPOSED_FILES {
        let answer = target.get(path, None);
        observed.access_requests.1 += 1;
        observed.access_requests.0 += usize::from(answer.is_none());
        if let Some(answer) = answer
            && answer.status == 200
            && answer.body.contains(marker)
            && !same_as_fallback(&answer)
            && !answer.content_type.starts_with("text/html")
        {
            observed.unauthenticated.push(finding(
                Item::UnauthenticatedAccess,
                kind,
                format!("GET {path} -> 200"),
                false,
            ));
        }
    }
    for path in SENSITIVE_PATHS {
        observed.access_requests.1 += 1;
        let Some(answer) = target.get(path, None) else {
            observed.access_requests.0 += 1;
            continue;
        };
        if answer.status == 401 && answer.basic_auth {
            basic_paths.insert(*path);
        }
        if answer.status == 200
            && !answer.body.trim().is_empty()
            && !same_as_fallback(&answer)
            && !looks_like_login(&answer.body)
        {
            observed.unauthenticated.push(finding(
                Item::UnauthenticatedAccess,
                "unauthenticated_response",
                format!("GET {path} -> 200"),
                true,
            ));
        }
    }
    if home.status == 401 && home.basic_auth {
        basic_paths.insert("/");
    }

    // Basic 認証を求める場所へ、よくある既定の認証情報だけを試す。場所は多くとも3つ。
    for path in basic_paths.into_iter().take(3) {
        observed.tried_logins = true;
        for (user, password) in DEFAULT_LOGINS {
            observed.login_requests.1 += 1;
            let Some(answer) = target.get(path, Some(&basic(user, password))) else {
                observed.login_requests.0 += 1;
                continue;
            };
            if (200..300).contains(&answer.status) {
                observed.default_credentials.push(finding(
                    Item::DefaultCredentials,
                    "credentials_default_login_accepted",
                    format!("GET {path} (Basic {user}) -> {}", answer.status),
                    false,
                ));
                break;
            }
        }
    }

    let mut leaks = BTreeSet::new();
    let mut probes = vec![(format!("GET {missing_path}"), missing)];
    for path in ["/?id=%27%22%3C%3E", "/%ff", "/api/%7B%7B7*7%7D%7D"] {
        probes.push((format!("GET {path}"), target.get(path, None)));
    }
    probes.push(("POST / (JSON)".to_owned(), target.post_json("/", "{")));
    for (label, answer) in probes {
        observed.error_requests.1 += 1;
        let Some(answer) = answer else {
            observed.error_requests.0 += 1;
            continue;
        };
        if answer.status < 400 {
            continue;
        }
        for (signature, kind) in LEAK_SIGNATURES {
            if answer.body.contains(signature) && leaks.insert((label.clone(), *kind)) {
                observed.error_leak.push(finding(
                    Item::ErrorLeak,
                    kind,
                    format!("{label} -> {}", answer.status),
                    false,
                ));
            }
        }
    }
    observed
}

// ---------------------------------------------------------------------------
// まとめる
// ---------------------------------------------------------------------------

fn result(
    item: Item,
    mut findings: Vec<Finding>,
    checked: Vec<&'static str>,
    not_checked: Vec<&'static str>,
) -> ItemResult {
    let truncated = findings.len() > MAX_FINDINGS_PER_ITEM;
    findings.truncate(MAX_FINDINGS_PER_ITEM);
    let state = if !findings.is_empty() {
        State::Found
    } else if checked.is_empty() {
        State::NotChecked
    } else {
        State::NotFound
    };
    ItemResult {
        item,
        state,
        findings,
        checked,
        not_checked,
        truncated,
        requests_failed: 0,
        requests_sent: 0,
    }
}

/// 動かして確かめる項目に、応答を受け取れなかった要求の数を付ける。1つも応答が無ければ、
/// 動かして確かめたこと（`observed_check`）を「確かめたこと」から外す。
fn with_requests(
    mut item: ItemResult,
    (failed, sent): (usize, usize),
    observed_check: &str,
) -> ItemResult {
    item.requests_failed = failed;
    item.requests_sent = sent;
    if failed > 0 {
        item.not_checked.insert(0, "requests_failed");
        if failed == sent {
            item.checked.retain(|key| *key != observed_check);
        }
        if item.findings.is_empty() {
            // 応答の無かった要求があるのに「見つからなかった」とは出さない。
            item.state = State::NotChecked;
        }
    }
    item
}

/// 公開前チェックを実行する。`url` は [`local_url`] を通したもの。
pub fn check(root: &Path, url: Option<&str>) -> io::Result<Report> {
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "対象のディレクトリがありません",
        ));
    }
    let (files, files_skipped) = read_files(root);
    let observed = url.map(observe);
    let reachable = observed.as_ref().is_some_and(|o| o.reachable);
    let unreachable_reason = match (&observed, reachable) {
        (None, _) => "no_url",
        (Some(_), false) => "url_unreachable",
        (Some(_), true) => "",
    };

    let mut credentials = scan_default_credentials(&files);
    let mut credential_checked = vec!["checked_config_files"];
    let mut credential_not = vec!["not_checked_form_login"];
    if let Some(observed) = observed.as_ref().filter(|o| o.reachable) {
        credentials.extend(observed.default_credentials.iter().cloned());
        if observed.tried_logins {
            credential_checked.push("checked_basic_logins");
        } else {
            credential_not.push("no_basic_auth_seen");
        }
    } else {
        credential_not.push(unreachable_reason);
    }

    let (database, read_compose) = scan_database_exposure(&files);
    let database_checked = if read_compose {
        vec!["checked_compose_ports"]
    } else {
        Vec::new()
    };
    let mut database_not = vec!["not_checked_running_ports"];
    if !read_compose {
        database_not.insert(0, "no_compose_file");
    }

    let dynamic = |findings: Option<Vec<Finding>>, checked: &'static str| match findings {
        Some(findings) if reachable => (findings, vec![checked], Vec::new()),
        _ => (Vec::new(), Vec::new(), vec![unreachable_reason]),
    };
    let (access, access_checked, mut access_not) = dynamic(
        observed.as_ref().map(|o| o.unauthenticated.clone()),
        "checked_common_paths",
    );
    if reachable {
        access_not.push("not_checked_other_paths");
    }
    let (leak, leak_checked, mut leak_not) = dynamic(
        observed.as_ref().map(|o| o.error_leak.clone()),
        "checked_error_responses",
    );
    if reachable {
        leak_not.push("not_checked_other_errors");
    }

    let requests = |pick: fn(&Observed) -> (usize, usize)| {
        observed
            .as_ref()
            .filter(|o| o.reachable)
            .map_or((0, 0), pick)
    };
    Ok(Report {
        root: root.display().to_string(),
        url: url.map(str::to_owned),
        files_read: files.len(),
        files_skipped,
        items: vec![
            with_requests(
                result(
                    Item::DefaultCredentials,
                    credentials,
                    credential_checked,
                    credential_not,
                ),
                requests(|o| o.login_requests),
                "checked_basic_logins",
            ),
            with_requests(
                result(
                    Item::UnauthenticatedAccess,
                    access,
                    access_checked,
                    access_not,
                ),
                requests(|o| o.access_requests),
                "checked_common_paths",
            ),
            result(
                Item::DatabaseExposure,
                database,
                database_checked,
                database_not,
            ),
            result(
                Item::SecretsInRepository,
                scan_secrets(&files),
                vec!["checked_tracked_files"],
                vec!["not_checked_history"],
            ),
            with_requests(
                result(Item::ErrorLeak, leak, leak_checked, leak_not),
                requests(|o| o.error_requests),
                "checked_error_responses",
            ),
        ],
    })
}

// ---------------------------------------------------------------------------
// 表示の文（ここ1か所に集める）
// ---------------------------------------------------------------------------

/// 表示の文。鍵ごとに日本語と英語を並べる。鍵が無ければ鍵そのものを返す。
pub fn text(lang: Lang, key: &str) -> &str {
    let (ja, en) = match key {
        "title" => ("公開前チェック", "Pre-publication check"),
        "target_dir" => ("対象のディレクトリ", "Directory"),
        "target_url" => ("動かして確かめた対象", "Running target"),
        "files_read" => ("読んだファイル", "Files read"),
        "files_skipped" => (
            "上限のため読まなかったファイル",
            "Files not read because of limits",
        ),
        "item_default_credentials" => ("1. 既定の認証情報", "1. Default credentials"),
        "item_unauthenticated_access" => (
            "2. 認証なしで届く管理画面・API・ファイル",
            "2. Admin pages, APIs and files reachable without authentication",
        ),
        "item_database_exposure" => (
            "3. 外から届くデータベース",
            "3. Databases reachable from outside",
        ),
        "item_secrets_in_repository" => (
            "4. リポジトリに入った秘密の値",
            "4. Secrets committed to the repository",
        ),
        "item_error_leak" => (
            "5. エラー画面に出る内部の情報",
            "5. Internal details shown in error responses",
        ),
        "state_found" => ("見つけた", "FOUND"),
        "state_found_review" => ("人の確認が要る", "NEEDS REVIEW"),
        "state_not_found" => (
            "確かめた範囲では見つからなかった",
            "Not found in what was checked",
        ),
        "state_not_checked" => ("確かめていない", "NOT CHECKED"),
        "basis_file" => ("ファイルを読んだ", "read from files"),
        "basis_observed" => ("動かして観測した", "observed on the running target"),
        "checked" => ("確かめたこと", "Checked"),
        "not_checked" => ("確かめていないこと", "Not checked"),
        "truncated" => (
            "件数が多いため、一部だけを載せた",
            "Too many findings; only some are listed",
        ),
        "review_note" => (
            "公開してよい内容かを確かめてください",
            "confirm that this is meant to be public",
        ),
        "serve_screen" => ("公開前チェックの画面", "Pre-publication check screen"),
        "serve_stop" => ("終了: Ctrl+C。", "Stop: Ctrl+C."),
        // 画面の文（`screen_text` が画面へ渡す）
        "ui_lead" => (
            "公開する前に、危険な初期状態を5項目だけ確かめます。分野の文書も、AIも、データベースも使いません。",
            "Checks five dangerous default states before you publish. No domain documents, AI or database are used.",
        ),
        "ui_scope_note" => (
            "対象のディレクトリは、起動したときに決まります。この画面からは変えられません。domaid はそこへ何も書きません。",
            "The directory is fixed when the server starts and cannot be changed from this screen. domaid writes nothing into it.",
        ),
        "ui_url_label" => (
            "手元で起動した対象のURL（省略できます）",
            "URL of the target running on this machine (optional)",
        ),
        "ui_url_help" => (
            "既定の設定のまま起動した対象を指定すると、要求を送って観測します。受け付けるのは localhost、127.0.0.1、::1 だけです。空のままなら、ファイルで分かる項目だけを確かめます。",
            "Give the target started with its default settings to send requests and observe the responses. Only localhost, 127.0.0.1 and ::1 are accepted. Leave it empty to check only what the files show.",
        ),
        "ui_run" => ("チェックを実行する", "Run the check"),
        "ui_running" => (
            "確かめています。対象の応答が遅いと数分かかることがあります。",
            "Checking. This can take a few minutes when the target responds slowly.",
        ),
        "ui_done_found" => (
            "危険な状態、または人の確認が要る状態を見つけました。",
            "Found a dangerous state, or one that needs your review.",
        ),
        "ui_done_not_found" => (
            "確かめた範囲では見つかりませんでした。確かめていない項目は下に書いてあります。",
            "Nothing was found in what was checked. Items that were not checked are listed below.",
        ),
        "ui_result_heading" => ("結果", "Result"),
        "ui_lang_label" => ("表示の言語", "Display language"),
        "ui_details" => (
            "確かめたこと・確かめていないこと",
            "What was and was not checked",
        ),
        "closing" => (
            "このチェックが見るのは上の5項目だけです。見つからなかったことは、安全であることを意味しません。",
            "This check covers only the five items above. Finding nothing does not mean the software is safe.",
        ),
        // 見つけたものの種類
        "secret_private_key" => ("秘密鍵", "Private key"),
        "secret_aws_key" => ("AWS のアクセスキー", "AWS access key"),
        "secret_github_token" => ("GitHub のトークン", "GitHub token"),
        "secret_anthropic_key" => ("Anthropic の API キー", "Anthropic API key"),
        "secret_openai_key" => ("OpenAI の API キー", "OpenAI API key"),
        "secret_slack_token" => ("Slack のトークン", "Slack token"),
        "secret_google_key" => ("Google の API キー", "Google API key"),
        "secret_stripe_key" => ("Stripe の本番のキー", "Stripe live key"),
        "secret_env_value" => (
            "コミットされた .env の中の秘密らしい値",
            "Secret-looking value in a committed .env file",
        ),
        "credentials_weak_value" => (
            "よく知られた値のパスワードが設定に書かれている",
            "A well-known password value is written in the configuration",
        ),
        "credentials_auth_disabled" => (
            "パスワード無しで接続できる設定になっている",
            "The configuration allows connections without a password",
        ),
        "credentials_default_login_accepted" => (
            "よくある既定の認証情報でログインできた",
            "A common default login was accepted",
        ),
        "database_port_published" => (
            "データベースのポートが、すべてのネットワークの口に公開される設定になっている",
            "The database port is published on all network interfaces",
        ),
        "exposed_env_file" => (
            ".env のファイルを誰でも読める",
            "The .env file can be read by anyone",
        ),
        "exposed_git_directory" => (
            ".git のディレクトリを誰でも読める",
            "The .git directory can be read by anyone",
        ),
        "unauthenticated_response" => ("認証なしで応答した", "Responded without authentication"),
        "leak_stack_trace" => (
            "エラーの応答にスタックトレースが出ている",
            "A stack trace appears in an error response",
        ),
        "leak_debug_page" => (
            "デバッグ用のエラー画面が出ている",
            "A debug error page is shown",
        ),
        "leak_framework_error_page" => (
            "フレームワークの既定のエラー画面が出ている",
            "The framework's default error page is shown",
        ),
        "leak_database_error" => (
            "エラーの応答にデータベースのエラーが出ている",
            "A database error appears in an error response",
        ),
        // 確かめたこと・確かめていないこと
        "checked_config_files" => (
            "compose と .env のファイルに書かれたパスワードの値",
            "password values written in compose and .env files",
        ),
        "checked_basic_logins" => (
            "Basic 認証を求める場所へ、よくある既定の認証情報8組を送った",
            "sent 8 common default logins to locations asking for Basic authentication",
        ),
        "checked_common_paths" => (
            "管理画面や API がよく置かれる場所と、.env・.git へ、認証なしで要求を送った",
            "requested common admin/API locations and .env/.git without authentication",
        ),
        "checked_compose_ports" => (
            "compose のファイルの ports の設定",
            "the ports settings in compose files",
        ),
        "checked_tracked_files" => (
            "いまのファイルの中の、鍵やトークンの形の文字列",
            "key- and token-shaped strings in the current files",
        ),
        "checked_error_responses" => (
            "存在しない場所や壊れた入力への応答5通り",
            "five responses to missing locations and malformed input",
        ),
        "not_checked_form_login" => (
            "ログインの画面（フォーム）での既定の認証情報",
            "default logins on form-based login pages",
        ),
        "no_basic_auth_seen" => (
            "Basic 認証を求める場所が見つからなかったので、ログインは試していない",
            "no location asked for Basic authentication, so no logins were tried",
        ),
        "requests_failed" => (
            "送った要求の一部に応答が無かった（その分は確かめていない）",
            "some requests got no response (those were not checked)",
        ),
        "no_url" => (
            "--url が無いので、動かして確かめていない",
            "no --url was given, so nothing was checked on a running target",
        ),
        "url_unreachable" => (
            "--url の対象に接続できなかった",
            "the --url target could not be reached",
        ),
        "no_compose_file" => (
            "compose のファイルが無い（または読めない）",
            "no compose file was found (or it could not be read)",
        ),
        "not_checked_running_ports" => (
            "実際に起動したときに開くポートと、クラウド側の設定",
            "ports actually opened at runtime, and cloud-side settings",
        ),
        "not_checked_other_paths" => (
            "この一覧に無い場所と、ログインした後にだけ届くはずの場所",
            "locations not on the built-in list, and locations that should require login",
        ),
        "not_checked_history" => (
            "過去のコミットに残っている値と、形の決まっていない秘密の値",
            "values left in past commits, and secrets without a recognisable shape",
        ),
        "not_checked_other_errors" => (
            "ほかの入力で起きるエラーと、ログに出る情報",
            "errors triggered by other input, and information written to logs",
        ),
        _ => return key,
    };
    match lang {
        Lang::Ja => ja,
        Lang::En => en,
    }
}

fn item_key(item: Item) -> &'static str {
    match item {
        Item::DefaultCredentials => "item_default_credentials",
        Item::UnauthenticatedAccess => "item_unauthenticated_access",
        Item::DatabaseExposure => "item_database_exposure",
        Item::SecretsInRepository => "item_secrets_in_repository",
        Item::ErrorLeak => "item_error_leak",
    }
}

/// 人が読む形の報告。
pub fn render(report: &Report, lang: Lang) -> String {
    let t = |key: &str| text(lang, key).to_owned();
    let mut out = format!("{}\n{}: {}\n", t("title"), t("target_dir"), report.root);
    if let Some(url) = &report.url {
        out.push_str(&format!("{}: {url}\n", t("target_url")));
    }
    out.push_str(&format!("{}: {}\n", t("files_read"), report.files_read));
    if report.files_skipped > 0 {
        out.push_str(&format!(
            "{}: {}\n",
            t("files_skipped"),
            report.files_skipped
        ));
    }
    for item in &report.items {
        let state = match item.state {
            State::Found if item.findings.iter().all(|f| f.needs_review) => "state_found_review",
            State::Found => "state_found",
            State::NotFound => "state_not_found",
            State::NotChecked => "state_not_checked",
        };
        out.push_str(&format!("\n{} — {}\n", t(item_key(item.item)), t(state)));
        for finding in &item.findings {
            let basis = match finding.basis {
                Basis::File => "basis_file",
                Basis::Observed => "basis_observed",
            };
            let review = if finding.needs_review {
                format!(" — {}", t("review_note"))
            } else {
                String::new()
            };
            out.push_str(&format!(
                "  ! {} [{}] {}{review}\n",
                t(finding.kind),
                t(basis),
                finding.location
            ));
        }
        if item.truncated {
            out.push_str(&format!("  ({})\n", t("truncated")));
        }
        if item.requests_failed > 0 {
            out.push_str(&format!(
                "  - {}: {} ({}/{})\n",
                t("not_checked"),
                t("requests_failed"),
                item.requests_failed,
                item.requests_sent
            ));
        }
        for (label, keys) in [
            ("checked", &item.checked),
            ("not_checked", &item.not_checked),
        ] {
            for key in keys
                .iter()
                .filter(|key| !key.is_empty() && **key != "requests_failed")
            {
                out.push_str(&format!("  - {}: {}\n", t(label), t(key)));
            }
        }
    }
    out.push_str(&format!("\n{}\n", t("closing")));
    out
}

/// 画面が使う文の鍵。
const SCREEN_KEYS: &[&str] = &[
    "title",
    "target_dir",
    "ui_lead",
    "ui_scope_note",
    "ui_url_label",
    "ui_url_help",
    "ui_run",
    "ui_running",
    "ui_done_found",
    "ui_done_not_found",
    "ui_result_heading",
    "ui_lang_label",
    "ui_details",
];

/// 画面の文（鍵 → その言語の文）。
pub fn screen_text(lang: Lang) -> Value {
    SCREEN_KEYS
        .iter()
        .map(|key| ((*key).to_owned(), Value::from(text(lang, key))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// 画面が文字としてそのまま置ける形の報告。文は [`text`] から引き、[`render`] と同じ内容を項目ごとに分ける。
pub fn display(report: &Report, lang: Lang) -> Value {
    let t = |key: &str| text(lang, key).to_owned();
    let items: Vec<Value> = report
        .items
        .iter()
        .map(|item| {
            let state = match item.state {
                State::Found if item.findings.iter().all(|f| f.needs_review) => "found_review",
                State::Found => "found",
                State::NotFound => "not_found",
                State::NotChecked => "not_checked",
            };
            let findings: Vec<Value> = item
                .findings
                .iter()
                .map(|finding| {
                    serde_json::json!({
                        "text": t(finding.kind),
                        "basis": t(match finding.basis {
                            Basis::File => "basis_file",
                            Basis::Observed => "basis_observed",
                        }),
                        "location": finding.location,
                        "review_note": finding.needs_review.then(|| t("review_note")),
                    })
                })
                .collect();
            let lines = |keys: &[&'static str]| -> Vec<String> {
                keys.iter()
                    .filter(|key| !key.is_empty())
                    .map(|key| {
                        if *key == "requests_failed" {
                            format!(
                                "{} ({}/{})",
                                t(key),
                                item.requests_failed,
                                item.requests_sent
                            )
                        } else {
                            t(key)
                        }
                    })
                    .collect()
            };
            serde_json::json!({
                "item": item.item,
                "title": t(item_key(item.item)),
                "state": state,
                "state_label": t(&format!("state_{state}")),
                "findings": findings,
                "truncated": item.truncated.then(|| t("truncated")),
                "checked_label": t("checked"),
                "checked": lines(&item.checked),
                "not_checked_label": t("not_checked"),
                "not_checked": lines(&item.not_checked),
            })
        })
        .collect();
    serde_json::json!({
        "lang": match lang { Lang::Ja => "ja", Lang::En => "en" },
        "summary": [
            format!("{}: {}", t("target_dir"), report.root),
            report.url.as_ref().map_or_else(
                || t("no_url"),
                |url| format!("{}: {url}", t("target_url")),
            ),
            format!("{}: {}", t("files_read"), report.files_read),
        ],
        "files_skipped": (report.files_skipped > 0)
            .then(|| format!("{}: {}", t("files_skipped"), report.files_skipped)),
        "items": items,
        "closing": t("closing"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, text: &str) -> SourceFile {
        SourceFile {
            path: path.to_owned(),
            text: text.to_owned(),
        }
    }

    // spec: 519-B01
    #[test]
    fn only_data_ports_published_beyond_loopback_are_reported() {
        let compose = "services:\n  db:\n    ports:\n      - \"5432:5432\"\n  cache:\n    ports:\n      - \"127.0.0.1:6379:6379\"\n      - \"[::1]:11211:11211\"\n  search:\n    ports:\n      - target: 9200\n        published: 9200\n  local:\n    ports:\n      - target: 27017\n        published: 27017\n        host_ip: 127.0.0.1\n  bare:\n    ports:\n      - 3306\n      - \"1433\"\n  ranged:\n    ports:\n      - \"5430-5435:5430-5435\"\n      - \"127.0.0.1:27010-27020:27010-27020\"\n  web:\n    ports:\n      - \"8080:80\"\n  internal:\n    expose:\n      - \"5432\"\n";
        let (found, read) = scan_database_exposure(&[file("docker-compose.yml", compose)]);
        assert!(read);
        let places: Vec<&str> = found.iter().map(|f| f.location.as_str()).collect();
        assert_eq!(
            places,
            [
                "docker-compose.yml services.db (PostgreSQL 5432)",
                "docker-compose.yml services.search (Elasticsearch 9200)",
                "docker-compose.yml services.bare (MySQL 3306)",
                "docker-compose.yml services.bare (SQL Server 1433)",
                "docker-compose.yml services.ranged (PostgreSQL 5432)",
            ]
        );
        // compose でないファイルと、読めない YAML は「読めた」に数えない。
        assert!(!scan_database_exposure(&[file("notes.yml", compose)]).1);
        assert!(!scan_database_exposure(&[file("compose.yaml", "services: [")]).1);
    }

    // spec: 519-B02
    #[test]
    fn placeholders_are_not_secrets_and_weak_values_count_as_default_credentials() {
        // 架空の値。秘密情報の検査（gitleaks）が取り違えないよう、実行時に組み立てる。
        let value = ["q8Zr2Lm9", "Xc4Vb7Nn1Kp0"].concat();
        let strong = ["Rk3v", "T9pL", "q2Zx"].concat();
        let example_token = format!("ghp_{}0", "EXAMPLE".repeat(5));
        let files = [
            file(
                ".env",
                &format!(
                    "API_TOKEN={value}\nDB_PASSWORD=postgres\nOTHER_SECRET=${{FROM_VAULT}}\nMAIL_API_KEY=your-key-here\nNAME=synthetic\n"
                ),
            ),
            file(
                ".env.example",
                &format!("API_TOKEN={value}\nDB_PASSWORD=admin\nEMPTY_PASSWORD=\n"),
            ),
            file(
                "compose.yml",
                &format!(
                    "services:\n  db:\n    environment:\n      - POSTGRES_PASSWORD\n      - MYSQL_ROOT_PASSWORD=${{ROOT_PW}}\n      - APP_PASSWORD={strong}\n      - MYSQL_ALLOW_EMPTY_PASSWORD=yes\n      # ADMIN_PASSWORD=admin\n      - \"REDIS_PASSWORD=redis\"\n      - 'ADMIN_PASSWORD=\"admin\"'\n      POSTGRES_HOST_AUTH_METHOD: trust # development only\n"
                ),
            ),
            file("src/app.py", &format!("token = \"{example_token}\"\n")),
            // 見本のトークンの後ろに、鍵の形の値がある1行。
            file(
                "bundle.js",
                &format!(
                    "a=\"{example_token}\";b=\"{}\"\n",
                    ["AKIA", "Q7Z3M5N8", "P2R4T6VW"].concat()
                ),
            ),
        ];
        let secrets: Vec<_> = scan_secrets(&files)
            .into_iter()
            .map(|f| (f.kind, f.location))
            .collect();
        assert_eq!(
            secrets,
            [
                ("secret_env_value", ".env:1".to_owned()),
                ("secret_aws_key", "bundle.js:1".to_owned()),
            ]
        );
        let credentials: Vec<_> = scan_default_credentials(&files)
            .into_iter()
            .map(|f| (f.kind, f.location))
            .collect();
        assert_eq!(
            credentials,
            [
                ("credentials_weak_value", ".env:2".to_owned()),
                ("credentials_weak_value", ".env.example:2".to_owned()),
                ("credentials_auth_disabled", "compose.yml:7".to_owned()),
                ("credentials_weak_value", "compose.yml:9".to_owned()),
                ("credentials_weak_value", "compose.yml:10".to_owned()),
                ("credentials_auth_disabled", "compose.yml:11".to_owned()),
            ]
        );
    }

    // spec: 519-V01
    #[test]
    fn only_loopback_urls_without_credentials_are_accepted() {
        assert_eq!(
            local_url("http://localhost:3000/app?x=1").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(local_url("http://[::1]:8080").unwrap(), "http://[::1]:8080");
        for refused in [
            "http://example.invalid",
            "http://192.168.1.10:3000",
            "http://169.254.169.254",
            "http://admin:admin@localhost:3000",
            "ftp://localhost",
            "localhost:3000",
        ] {
            assert!(local_url(refused).is_err(), "{refused}");
        }
    }

    // spec: 519-N04
    #[test]
    fn every_display_key_has_both_languages() {
        for key in [
            "title",
            "closing",
            "state_found",
            "state_found_review",
            "state_not_found",
            "state_not_checked",
            "no_url",
            "url_unreachable",
            "not_checked_history",
            "credentials_default_login_accepted",
            "leak_stack_trace",
        ] {
            assert_ne!(text(Lang::Ja, key), key);
            assert_ne!(text(Lang::En, key), key);
            assert_ne!(text(Lang::Ja, key), text(Lang::En, key));
        }
        assert_eq!(basic("admin", "admin"), "Basic YWRtaW46YWRtaW4=");
        assert_eq!(basic("a", ""), "Basic YTo=");
    }
}
