//! ログイン（docs/詳細設計/API設計/ログイン.md）の結合の試験。GitHub には送らない。
//! テスト設計：docs/テスト設計/ログイン/。
use domaid::review::{self, login};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

const GITHUB: &str = "https://github.test";

fn env(values: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = values
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |name| map.get(name).cloned()
}

fn app_env() -> impl Fn(&str) -> Option<String> {
    env(&[
        ("DOMAID_GITHUB_CLIENT_ID", "client-1"),
        ("DOMAID_GITHUB_CLIENT_SECRET", "secret-xyz"),
        ("DOMAID_GITHUB_URL", GITHUB),
    ])
}

fn configure(public_url: Option<&str>, users: Option<&str>) -> io::Result<Option<login::Login>> {
    login::configure(public_url, users, &app_env())
}

fn enabled(public_url: &str) -> login::Login {
    configure(Some(public_url), Some("octocat"))
        .unwrap()
        .unwrap()
}

struct Data(PathBuf);
impl Data {
    fn new() -> Self {
        let mut bytes = [0u8; 8];
        fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut bytes)
            .unwrap();
        let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("domaid-login-{name}"));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Raw {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}
impl Raw {
    fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// ログインあり（`login` が Some）かなしで、要求を1回送る。GET には本文を付けない。
fn send(data: &Path, login: Option<login::Login>, method: &str, path: &str) -> Raw {
    let body = if method == "GET" { "" } else { "{}" };
    send_body(data, login, method, path, body)
}

fn send_body(
    data: &Path,
    login: Option<login::Login>,
    method: &str,
    path: &str,
    body: &str,
) -> Raw {
    send_full(data, login, method, path, body, "")
}

/// `headers` は足すヘッダー（`Name: value\r\n` を並べたもの）。
fn send_full(
    data: &Path,
    login: Option<login::Login>,
    method: &str,
    path: &str,
    body: &str,
    headers: &str,
) -> Raw {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let data = data.to_owned();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        match login {
            Some(login) => review::handle_connection_login(stream, &data, "test-token", &login),
            None => review::handle_connection(stream, &data, "test-token"),
        }
        .unwrap();
    });
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Review-Token: test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    server.join().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
    Raw {
        status: status.parse().unwrap(),
        headers: lines
            .filter_map(|line| line.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .collect(),
        body: body.to_owned(),
    }
}

/// `application/x-www-form-urlencoded` のクエリを読む（`%XX` と `+` を戻す）。
fn query(url: &str) -> HashMap<String, String> {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = vec![];
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'%' => {
                    out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
                    i += 3;
                }
                b'+' => {
                    out.push(b' ');
                    i += 1;
                }
                b => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        String::from_utf8(out).unwrap()
    };
    url.split_once('?')
        .unwrap()
        .1
        .split('&')
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap();
            (decode(k), decode(v))
        })
        .collect()
}

/// ディレクトリの下のすべてのパスと大きさ（名前の順）。
fn tree(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = vec![];
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            found.push((entry.path(), meta.len()));
        }
    }
    found.sort();
    found
}

fn base64url(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn is_base64url_43(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Cookie `domaid_login` の値と属性。
fn login_cookie(reply: &Raw) -> (String, String, Vec<String>) {
    let cookie = reply.header("set-cookie").expect("Set-Cookie");
    let mut parts = cookie.split(';').map(str::trim);
    let value = parts.next().unwrap().strip_prefix("domaid_login=").unwrap();
    let (state, verifier) = value.split_once('.').unwrap();
    (
        state.to_owned(),
        verifier.to_owned(),
        parts.map(str::to_owned).collect(),
    )
}

// ---- No.039 ログインの開始 ----

// spec: 039-N01
#[test]
fn login_redirects_to_github_with_state_and_pkce() {
    // 照合に使う base64url を、RFC 7636 の Appendix B の値で先に確かめる。
    assert_eq!(
        base64url(&Sha256::digest(
            b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
        )),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    let data = Data::new();
    let reply = send(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "GET",
        "/auth/github",
    );
    assert_eq!(reply.status, 303);
    let location = reply.header("location").unwrap();
    assert!(
        location.starts_with(&format!("{GITHUB}/login/oauth/authorize?")),
        "{location}"
    );
    let q = query(location);
    assert_eq!(q["client_id"], "client-1");
    assert_eq!(
        q["redirect_uri"],
        "https://domaid.example.com/auth/github/callback"
    );
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["allow_signup"], "false");
    assert!(!q.contains_key("scope"));
    let (state, verifier, attributes) = login_cookie(&reply);
    assert_eq!(q["state"], state);
    assert_eq!(
        q["code_challenge"],
        base64url(&Sha256::digest(verifier.as_bytes()))
    );
    for attribute in [
        "HttpOnly",
        "SameSite=Lax",
        "Path=/auth/github",
        "Max-Age=600",
        "Secure",
    ] {
        assert!(
            attributes.iter().any(|a| a == attribute),
            "{attribute}: {attributes:?}"
        );
    }
}

// spec: 039-N02
#[test]
fn every_login_gets_new_random_values() {
    let data = Data::new();
    let login = enabled("https://domaid.example.com");
    let first = login_cookie(&send(&data.0, Some(login.clone()), "GET", "/auth/github"));
    let second = login_cookie(&send(&data.0, Some(login), "GET", "/auth/github"));
    for value in [&first.0, &first.1, &second.0, &second.1] {
        assert!(is_base64url_43(value), "{value}");
    }
    assert_ne!(first.0, second.0);
    assert_ne!(first.1, second.1);
}

// spec: 039-N03
#[test]
fn a_local_http_url_gets_no_secure_cookie() {
    let data = Data::new();
    let reply = send(
        &data.0,
        Some(enabled("http://127.0.0.1:8765")),
        "GET",
        "/auth/github",
    );
    assert_eq!(reply.status, 303);
    let q = query(reply.header("location").unwrap());
    assert_eq!(
        q["redirect_uri"],
        "http://127.0.0.1:8765/auth/github/callback"
    );
    let (_, _, attributes) = login_cookie(&reply);
    assert!(!attributes.iter().any(|a| a == "Secure"), "{attributes:?}");
}

// spec: 039-V01
#[test]
fn a_login_with_a_query_is_rejected() {
    let data = Data::new();
    let reply = send(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "GET",
        "/auth/github?next=/x",
    );
    assert_eq!(reply.status, 400);
    assert!(reply.header("set-cookie").is_none());
}

// spec: 039-V02
#[test]
fn public_urls_with_only_a_scheme_and_host_are_accepted() {
    for url in [
        "https://domaid.example.com",
        "https://domaid.example.com:8443",
        "https://domaid.example.com/",
        "https://Domaid.Example.com",
        "http://127.0.0.1:8765",
        "http://localhost:8765",
    ] {
        assert!(configure(Some(url), Some("octocat")).is_ok(), "{url}");
    }
    let data = Data::new();
    for url in ["https://domaid.example.com/", "https://Domaid.Example.com"] {
        let reply = send(&data.0, Some(enabled(url)), "GET", "/auth/github");
        let q = query(reply.header("location").unwrap());
        assert_eq!(
            q["redirect_uri"], "https://domaid.example.com/auth/github/callback",
            "{url}"
        );
    }
}

// spec: 039-V03
#[test]
fn other_public_urls_are_rejected() {
    for url in [
        "",
        "domaid.example.com",
        "ftp://domaid.example.com",
        "http://domaid.example.com",
        "https://domaid.example.com/app",
        "https://domaid.example.com?x=1",
        "https://user@domaid.example.com",
        "https://",
        "https://-",
        "https://a..b",
        "https://a-.example.com",
        "https://domaid.example.com:0",
        "https://domaid.example.com:65536",
        "https://[::1]",
    ] {
        assert!(configure(Some(url), Some("octocat")).is_err(), "{url}");
    }
}

// spec: 039-V04
#[test]
fn github_user_names_are_accepted() {
    assert!(
        configure(
            Some("https://domaid.example.com"),
            Some("octocat,Mona-Lisa")
        )
        .unwrap()
        .is_some()
    );
}

// spec: 039-V04
#[test]
fn a_github_user_name_of_39_characters_is_accepted() {
    let longest = "a".repeat(39);
    assert!(configure(Some("https://domaid.example.com"), Some(&longest)).is_ok());
}

// spec: 039-V05
#[test]
fn malformed_github_user_names_are_rejected() {
    let long = "a".repeat(40);
    for users in ["", "a,,b", "a b", "-a", "a-", "a--b", long.as_str()] {
        assert!(
            configure(Some("https://domaid.example.com"), Some(users)).is_err(),
            "{users}"
        );
    }
}

// spec: 039-V06
#[test]
fn login_needs_both_the_public_url_and_the_users() {
    assert!(
        configure(Some("https://domaid.example.com"), Some("octocat"))
            .unwrap()
            .is_some()
    );
    assert!(configure(Some("https://domaid.example.com"), None).is_err());
    assert!(configure(None, Some("octocat")).is_err());
    assert!(configure(None, None).unwrap().is_none());
}

// spec: 039-V07
#[test]
fn login_needs_the_github_app_id_and_secret() {
    for values in [
        vec![("DOMAID_GITHUB_CLIENT_SECRET", "secret-xyz")],
        vec![("DOMAID_GITHUB_CLIENT_ID", "client-1")],
        vec![
            ("DOMAID_GITHUB_CLIENT_ID", ""),
            ("DOMAID_GITHUB_CLIENT_SECRET", "secret-xyz"),
        ],
        vec![
            ("DOMAID_GITHUB_CLIENT_ID", "client-1"),
            ("DOMAID_GITHUB_CLIENT_SECRET", ""),
        ],
    ] {
        let result = login::configure(
            Some("https://domaid.example.com"),
            Some("octocat"),
            &env(&values),
        );
        assert!(result.is_err(), "{values:?}");
    }
}

// spec: 039-V08
#[test]
fn the_github_url_must_be_https_or_local() {
    let with = |url: &str| {
        login::configure(
            Some("https://domaid.example.com"),
            Some("octocat"),
            &env(&[
                ("DOMAID_GITHUB_CLIENT_ID", "client-1"),
                ("DOMAID_GITHUB_CLIENT_SECRET", "secret-xyz"),
                ("DOMAID_GITHUB_URL", url),
            ]),
        )
    };
    for url in [
        "http://github.example.com",
        "https://github.example.com/path",
        "github.example.com",
    ] {
        assert!(with(url).is_err(), "{url}");
    }
    for url in ["http://127.0.0.1:9", "https://github.example.com/"] {
        assert!(with(url).is_ok(), "{url}");
    }
}

// spec: 039-V09
#[test]
fn an_app_with_login_does_not_start_yet() {
    let data = std::env::temp_dir().join("domaid-login-not-started");
    let _ = fs::remove_dir_all(&data);
    let error = review::serve_app(
        data.clone(),
        0,
        domaid::execution::ExecutionMode::Local,
        Some(enabled("https://domaid.example.com")),
    )
    .unwrap_err();
    assert!(error.to_string().contains("作業中"), "{error}");
    assert!(!data.exists());
}

// spec: 039-B01
#[test]
fn without_login_the_route_does_not_exist() {
    let data = Data::new();
    assert_eq!(send(&data.0, None, "GET", "/auth/github").status, 404);
}

// spec: 039-B02
#[test]
fn only_get_starts_a_login() {
    let data = Data::new();
    let reply = send(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "POST",
        "/auth/github",
    );
    assert_eq!(reply.status, 404);
}

// spec: 039-B03
#[test]
fn a_get_with_a_body_is_rejected() {
    let data = Data::new();
    let reply = send_body(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "GET",
        "/auth/github",
        "{}",
    );
    assert_eq!(reply.status, 400);
    assert!(reply.header("set-cookie").is_none());
}

// spec: 039-S01
#[test]
fn the_app_secret_is_not_sent_to_the_browser() {
    let data = Data::new();
    let reply = send(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "GET",
        "/auth/github",
    );
    assert_eq!(reply.status, 303);
    for (name, value) in &reply.headers {
        assert!(!value.contains("secret-xyz"), "{name}: {value}");
    }
}

// spec: 039-D01
#[test]
fn starting_a_login_stores_nothing() {
    let data = Data::new();
    // サーバーが起動のときに作るもの（読取記録の置き場所など）は、ログインの開始と関係ないので先に作らせる。
    send(&data.0, None, "GET", "/nothing");
    let before = tree(&data.0);
    let reply = send(
        &data.0,
        Some(enabled("https://domaid.example.com")),
        "GET",
        "/auth/github",
    );
    assert_eq!(reply.status, 303);
    let after = tree(&data.0);
    assert_eq!(before, after);
}

// ---- No.040 ログインの戻り先 ----

/// 偽の GitHub が受けた要求。
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: String,
    body: String,
}

/// 偽の GitHub の答え方。
#[derive(Clone)]
struct Answers {
    /// トークンの交換（`POST /login/oauth/access_token`）の本文。
    token: Value,
    /// `GET /user` のステータスと本文。
    user: (u16, Value),
}

/// `127.0.0.1` で待ち受ける偽の GitHub。受けた要求を `seen` に残す。試験の終わりまで待ち受ける。
struct FakeGithub {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}
impl FakeGithub {
    fn start(answers: Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let record = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let request = read_request(&mut stream);
                let (status, body) = match (request.method.as_str(), request.path.as_str()) {
                    ("POST", "/login/oauth/access_token") => (200, answers.token.clone()),
                    ("GET", "/user") => answers.user.clone(),
                    _ => (404, json!({"message": "Not Found"})),
                };
                record.lock().unwrap().push(request);
                let body = body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { url, seen }
    }
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Seen {
    let mut buffer = vec![];
    let mut byte = [0u8; 1];
    while !buffer.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            break;
        }
        buffer.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&buffer).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).unwrap();
    let first = head.lines().next().unwrap_or_default().to_owned();
    let mut parts = first.split_whitespace();
    Seen {
        method: parts.next().unwrap_or_default().to_owned(),
        path: parts.next().unwrap_or_default().to_owned(),
        headers: head,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

/// 試験ごとに重ならない GitHub のユーザーの番号。
fn github_id() -> i64 {
    let mut bytes = [0u8; 6];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    // 6バイト（48ビット）を数にし、実在の利用者と重なりにくい大きな番号の範囲に置く。
    let n = bytes.iter().fold(0_i64, |n, b| n * 256 + i64::from(*b));
    n % 900_000_000_000 + 100_000_000_000
}

fn answers(id: i64, name: &str) -> Answers {
    Answers {
        token: json!({"access_token": "token-1", "token_type": "bearer", "scope": ""}),
        user: (200, json!({"id": id, "login": name})),
    }
}

fn login_to(github: &str, users: &str) -> login::Login {
    login::configure(
        Some("https://domaid.example.com"),
        Some(users),
        &env(&[
            ("DOMAID_GITHUB_CLIENT_ID", "client-1"),
            ("DOMAID_GITHUB_CLIENT_SECRET", "secret-xyz"),
            ("DOMAID_GITHUB_URL", github),
            ("DOMAID_GITHUB_API_URL", github),
        ]),
    )
    .unwrap()
    .unwrap()
}

/// `/auth/github` で Cookie を受け取り、`state` と Cookie の値を返す。
fn begin(data: &Path, login: &login::Login) -> (String, String, String) {
    let reply = send(data, Some(login.clone()), "GET", "/auth/github");
    assert_eq!(reply.status, 303);
    let (state, verifier, _) = login_cookie(&reply);
    let cookie = format!("{state}.{verifier}");
    (state, verifier, cookie)
}

fn callback(data: &Path, login: &login::Login, query: &str, cookie: Option<&str>) -> Raw {
    let headers = cookie.map_or(String::new(), |c| format!("Cookie: domaid_login={c}\r\n"));
    send_full(
        data,
        Some(login.clone()),
        "GET",
        &format!("/auth/github/callback{query}"),
        "",
        &headers,
    )
}

fn database() -> postgres::Client {
    // 保存先の表は、domaid が最初に接続したときに作る。試験から直接読む前に、domaid に1回接続させる
    // （事例を1つ作るのが、公開された入口で接続する一番小さな操作）。
    static PREPARED: std::sync::Once = std::sync::Once::new();
    PREPARED.call_once(|| {
        let data = Data::new();
        domaid::workspace::initialize(
            &data.0.join("prepare"),
            domaid::workspace::empty_workspace("prepare".into(), "表を作る".into()),
            "試験",
            "保存先の表を作る",
        )
        .unwrap();
    });
    let url = std::env::var("DOMAID_DATABASE_URL").unwrap();
    postgres::Client::connect(&url, postgres::NoTls).unwrap()
}

/// その番号の利用者の名前（無ければ None）と、セッションの数。
fn stored(id: i64) -> (Option<String>, i64) {
    let mut db = database();
    let name = db
        .query_opt(
            "SELECT github_login FROM domaid.users WHERE github_id = $1",
            &[&id],
        )
        .unwrap()
        .map(|row| row.get(0));
    let sessions: i64 = db
        .query_one(
            "SELECT count(*) FROM domaid.sessions WHERE github_id = $1",
            &[&id],
        )
        .unwrap()
        .get(0);
    (name, sessions)
}

fn session_cookie(reply: &Raw) -> Option<(String, Vec<String>)> {
    reply.all("set-cookie").into_iter().find_map(|cookie| {
        let mut parts = cookie.split(';').map(str::trim);
        let value = parts.next()?.strip_prefix("domaid_session=")?;
        Some((value.to_owned(), parts.map(str::to_owned).collect()))
    })
}

// spec: 040-N01
#[test]
fn a_valid_return_stores_the_user_and_a_session() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(answers(id, "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, verifier, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=code-1&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    assert_eq!(reply.header("location"), Some("/"));
    let (session, attributes) = session_cookie(&reply).expect("domaid_session");
    assert!(is_base64url_43(&session), "{session}");
    for attribute in [
        "HttpOnly",
        "SameSite=Lax",
        "Path=/",
        "Max-Age=1209600",
        "Secure",
    ] {
        assert!(
            attributes.iter().any(|a| a == attribute),
            "{attribute}: {attributes:?}"
        );
    }
    let cleared = reply
        .all("set-cookie")
        .into_iter()
        .find(|c| c.starts_with("domaid_login="))
        .expect("domaid_login を消す Cookie");
    assert!(
        cleared.contains("Max-Age=0") && cleared.contains("Path=/auth/github"),
        "{cleared}"
    );

    let seen = github.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    let form = query(&format!("?{}", seen[0].body));
    assert_eq!(seen[0].path, "/login/oauth/access_token");
    assert_eq!(form["client_id"], "client-1");
    assert_eq!(form["client_secret"], "secret-xyz");
    assert_eq!(form["code"], "code-1");
    assert_eq!(
        form["redirect_uri"],
        "https://domaid.example.com/auth/github/callback"
    );
    assert_eq!(form["code_verifier"], verifier);
    assert_eq!(
        (seen[1].method.as_str(), seen[1].path.as_str()),
        ("GET", "/user")
    );
    assert!(
        seen[1]
            .headers
            .lines()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bearer token-1")),
        "{}",
        seen[1].headers
    );

    assert_eq!(stored(id), (Some("octocat".into()), 1));
    let row = database()
        .query_one(
            "SELECT token_sha, extract(epoch FROM expires_at - now())::float8
             FROM domaid.sessions WHERE github_id = $1",
            &[&id],
        )
        .unwrap();
    let sha: Vec<u8> = row.get(0);
    assert_eq!(sha, Sha256::digest(session.as_bytes()).to_vec());
    let remaining: f64 = row.get(1);
    assert!((remaining - 14.0 * 86400.0).abs() < 60.0, "{remaining}");
}

// spec: 040-N02
#[test]
fn a_second_login_keeps_one_user_and_updates_the_name() {
    let data = Data::new();
    let id = github_id();
    let first = FakeGithub::start(answers(id, "octocat"));
    let login = login_to(&first.url, "octocat,octocat2");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    let before: f64 = database()
        .query_one(
            "SELECT extract(epoch FROM last_login_at)::float8 FROM domaid.users WHERE github_id = $1",
            &[&id],
        )
        .unwrap()
        .get(0);

    let renamed = FakeGithub::start(answers(id, "OctoCat2"));
    let login = login_to(&renamed.url, "octocat,octocat2");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    assert_eq!(stored(id), (Some("OctoCat2".into()), 2));
    let after: f64 = database()
        .query_one(
            "SELECT extract(epoch FROM last_login_at)::float8 FROM domaid.users WHERE github_id = $1",
            &[&id],
        )
        .unwrap()
        .get(0);
    assert!(after > before, "{before} {after}");
}

// spec: 040-N03
#[test]
fn the_allowed_names_ignore_case() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(answers(id, "OctoCat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
}

// spec: 040-V01
#[test]
fn a_return_without_a_matching_state_and_code_is_rejected_before_github() {
    let data = Data::new();
    let github = FakeGithub::start(answers(github_id(), "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let other = "A".repeat(43);
    for (query, cookie) in [
        ("?code=c".to_owned(), Some(cookie.as_str())),
        (format!("?code=c&state={other}"), Some(cookie.as_str())),
        (format!("?code=c&state={state}"), None),
        (format!("?state={state}"), Some(cookie.as_str())),
    ] {
        let reply = callback(&data.0, &login, &query, cookie);
        assert_eq!(reply.status, 400, "{query} {cookie:?}: {}", reply.body);
        assert!(
            reply.body.contains("href=\"/auth/github\""),
            "{}",
            reply.body
        );
        assert!(session_cookie(&reply).is_none());
        // 失敗しても途中の Cookie を消す。
        assert!(
            reply
                .all("set-cookie")
                .iter()
                .any(|c| c.starts_with("domaid_login=;") && c.contains("Max-Age=0")),
            "{:?}",
            reply.all("set-cookie")
        );
    }
    assert!(github.seen().is_empty(), "{:?}", github.seen());
}

// spec: 040-V02
#[test]
fn a_refusal_on_github_is_rejected_before_calling_github() {
    let data = Data::new();
    let github = FakeGithub::start(answers(github_id(), "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?error=access_denied&error_description=The+user+denied&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert!(github.seen().is_empty());
}

// spec: 040-A01
#[test]
fn a_user_who_is_not_allowed_is_refused_and_not_stored() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(answers(id, "octocat"));
    let login = login_to(&github.url, "someone");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(reply.body.contains("octocat"), "{}", reply.body);
    assert!(session_cookie(&reply).is_none());
    assert_eq!(stored(id), (None, 0));
}

// spec: 040-B01
#[test]
fn without_login_the_return_route_does_not_exist() {
    let data = Data::new();
    let reply = send(&data.0, None, "GET", "/auth/github/callback?code=x&state=y");
    assert_eq!(reply.status, 404);
}

// spec: 040-E01
#[test]
fn a_refused_code_exchange_is_a_bad_request() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(Answers {
        token: json!({"error": "bad_verification_code", "error_description": "expired"}),
        user: (200, json!({"id": id, "login": "octocat"})),
    });
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(stored(id), (None, 0));
}

// spec: 040-E02
#[test]
fn an_unreachable_or_broken_github_is_a_bad_gateway() {
    let data = Data::new();
    // (a) 接続を受けてすぐ閉じる接続先（何も答えない GitHub）。ポートは試験の終わりまで持ち続け、
    // 同時に走るほかの試験に渡らないようにする。
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                drop(stream);
            }
        });
        url
    };
    let id = github_id();
    let broken_user = FakeGithub::start(Answers {
        token: json!({"access_token": "token-1"}),
        user: (500, json!({"message": "error"})),
    });
    let no_id = FakeGithub::start(Answers {
        token: json!({"access_token": "token-1"}),
        user: (200, json!({"login": "octocat"})),
    });
    for github in [closed, broken_user.url.clone(), no_id.url.clone()] {
        let login = login_to(&github, "octocat");
        let (state, _, cookie) = begin(&data.0, &login);
        let reply = callback(
            &data.0,
            &login,
            &format!("?code=c&state={state}"),
            Some(&cookie),
        );
        assert_eq!(reply.status, 502, "{github}: {}", reply.body);
        assert!(session_cookie(&reply).is_none());
    }
    assert_eq!(stored(id), (None, 0));
}

// spec: 040-S01
#[test]
fn the_github_token_and_app_secret_are_not_kept() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(answers(id, "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    for (name, value) in &reply.headers {
        assert!(
            !value.contains("token-1") && !value.contains("secret-xyz"),
            "{name}: {value}"
        );
    }
    assert!(!reply.body.contains("token-1") && !reply.body.contains("secret-xyz"));
    let mut db = database();
    for table in ["users", "sessions"] {
        let found: i64 = db
            .query_one(
                &format!(
                    "SELECT count(*) FROM domaid.{table} t WHERE t.github_id = $1
                     AND (row_to_json(t)::text LIKE '%token-1%' OR row_to_json(t)::text LIKE '%secret-xyz%')"
                ),
                &[&id],
            )
            .unwrap()
            .get(0);
        assert_eq!(found, 0, "{table}");
    }
}

// spec: 040-D01
#[test]
fn logging_in_removes_expired_sessions() {
    let data = Data::new();
    let other = github_id();
    let id = github_id();
    let github = FakeGithub::start(answers(id, "octocat"));
    let login = login_to(&github.url, "octocat");
    // 保存先の表は、最初の接続で作られる。先に1回ログインして表を作らせる。
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    let mut db = database();
    db.execute(
        "INSERT INTO domaid.users (github_id, github_login) VALUES ($1, 'expired-user')",
        &[&other],
    )
    .unwrap();
    db.execute(
        "INSERT INTO domaid.sessions (token_sha, github_id, operation_token, expires_at)
         VALUES (sha256(convert_to($1::text, 'UTF8')), $2, 'op', now() - interval '1 second')",
        &[&format!("expired-{other}"), &other],
    )
    .unwrap();
    // 同時に走るほかの試験のログインでも消えるので、ここでは置いた行が残っているかを確かめない。
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 303, "{}", reply.body);
    assert_eq!(stored(other).1, 0);
}

// spec: 040-V03
#[test]
fn a_doubled_or_malformed_login_cookie_is_rejected_before_github() {
    let data = Data::new();
    let github = FakeGithub::start(answers(github_id(), "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let doubled = format!("{cookie}; domaid_login={cookie}");
    for (query, cookie) in [
        (format!("?code=c&state={state}"), doubled.as_str()),
        ("?code=c&state=".to_owned(), "."),
    ] {
        let reply = callback(&data.0, &login, &query, Some(cookie));
        assert_eq!(reply.status, 400, "{cookie}: {}", reply.body);
    }
    assert!(github.seen().is_empty());
}

// spec: 040-V04
#[test]
fn text_from_github_is_escaped_in_the_page() {
    let data = Data::new();
    let github = FakeGithub::start(answers(github_id(), "octocat"));
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?error=%3Cscript%3Ealert(1)%3C%2Fscript%3E&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 400);
    assert!(!reply.body.contains("<script>"), "{}", reply.body);
    assert!(reply.body.contains("&lt;script&gt;"), "{}", reply.body);
}

// spec: 040-E03
#[test]
fn a_refused_app_setting_is_a_bad_gateway() {
    let data = Data::new();
    let id = github_id();
    let github = FakeGithub::start(Answers {
        token: json!({"error": "incorrect_client_credentials"}),
        user: (200, json!({"id": id, "login": "octocat"})),
    });
    let login = login_to(&github.url, "octocat");
    let (state, _, cookie) = begin(&data.0, &login);
    let reply = callback(
        &data.0,
        &login,
        &format!("?code=c&state={state}"),
        Some(&cookie),
    );
    assert_eq!(reply.status, 502, "{}", reply.body);
    assert_eq!(stored(id), (None, 0));
}
