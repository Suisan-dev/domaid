//! ログイン（docs/詳細設計/API設計/ログイン.md）の結合の試験。GitHub には送らない。
//! テスト設計：docs/テスト設計/ログイン/。
use domaid::review::{self, login};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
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
}
impl Raw {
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
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Review-Token: test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    server.join().unwrap();
    let (head, _) = response.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
    Raw {
        status: status.parse().unwrap(),
        headers: lines
            .filter_map(|line| line.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .collect(),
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
