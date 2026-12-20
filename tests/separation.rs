//! ログインありの利用者ごとの分離（docs/詳細設計/API設計/ログイン.md の「利用者ごとの分離」）の結合の試験。
//! GitHub は使わず、利用者とセッションを保存先に直接作る。保存先は本物の PostgreSQL。
use domaid::{
    review::{self, login},
    workspace,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
};

struct Data(PathBuf);
impl Data {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("domaid-separation-{}", random_text(8)));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    bytes
}

fn random_text(n: usize) -> String {
    random_bytes::<32>()[..n]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// ログインした利用者（GitHub の番号、Cookie の値、操作トークン）。
struct User {
    id: i64,
    cookie: String,
    token: String,
}

/// 利用者とセッションを保存先に作る（ログインの戻り先と同じ関数で）。
fn user() -> User {
    let n = random_bytes::<6>()
        .iter()
        .fold(0_i64, |n, b| n * 256 + i64::from(*b));
    let id = n % 900_000_000_000 + 100_000_000_000;
    // 43文字の base64url の形（ログインが作る値と同じ形）。
    let cookie: String = random_bytes::<43>()
        .iter()
        .map(|b| {
            char::from(
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
                    [usize::from(*b) % 64],
            )
        })
        .collect();
    let token = random_text(24);
    let sha: [u8; 32] = Sha256::digest(cookie.as_bytes()).into();
    workspace::accounts::sign_in(id, &format!("user{id}"), &sha, &token, 14).unwrap();
    User { id, cookie, token }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}
impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// 要求の作り方。既定は、ログインした `user` の Cookie と操作トークン、公開の URL の Host と Origin。
#[derive(Default)]
struct Ask<'a> {
    user: Option<&'a User>,
    token: Option<&'a str>,
    host: Option<&'a str>,
    origin: Option<&'a str>,
    body: Option<Value>,
    /// 公開の URL（既定は `http://<待ち受けのアドレス>`）。
    public: Option<&'a str>,
    /// ログインなしのサーバーに送る（操作トークンはサーバーのもの）。
    without_login: bool,
    /// 本文をこの文字列のまま送る（`body` より優先）。
    raw: Option<&'a str>,
}

/// ログインありのサーバー（公開の URL は `http://127.0.0.1:<port>`）に要求を1回送る。
fn ask(data: &Path, method: &str, path: &str, how: Ask) -> Reply {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let public = how
        .public
        .map_or_else(|| format!("http://{address}"), str::to_owned);
    let login = login::configure(Some(&public), Some("octocat"), &|name: &str| match name {
        "DOMAID_GITHUB_CLIENT_ID" => Some("client-1".into()),
        "DOMAID_GITHUB_CLIENT_SECRET" => Some("secret-xyz".into()),
        _ => None,
    })
    .unwrap()
    .unwrap();
    let login_host = login.host().to_owned();
    let data = data.to_owned();
    let without_login = how.without_login;
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        if without_login {
            review::handle_connection(stream, &data, "server-token").unwrap();
        } else {
            review::handle_connection_login_app(stream, &data, "server-token", &login).unwrap();
        }
    });
    let body = match how.raw {
        Some(raw) => raw.to_owned(),
        None => how.body.map(|b| b.to_string()).unwrap_or_default(),
    };
    let default_host = if without_login {
        address.to_string()
    } else {
        login_host
    };
    let mut headers = format!(
        "Host: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        how.host.unwrap_or(&default_host),
        how.origin.unwrap_or(&public),
        body.len()
    );
    if without_login {
        headers.push_str("X-Review-Token: server-token\r\n");
    }
    if let Some(user) = how.user {
        headers.push_str(&format!("Cookie: domaid_session={}\r\n", user.cookie));
        headers.push_str(&format!(
            "X-Review-Token: {}\r\n",
            how.token.unwrap_or(&user.token)
        ));
    }
    let mut stream = TcpStream::connect(address).unwrap();
    write!(stream, "{method} {path} HTTP/1.1\r\n{headers}\r\n{body}").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    server.join().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    Reply {
        status: head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

fn as_user(user: &User) -> Ask<'_> {
    Ask {
        user: Some(user),
        ..Ask::default()
    }
}

fn create(data: &Path, user: &User, title: &str) -> String {
    let reply = ask(
        data,
        "POST",
        "/api/v1/cases",
        Ask {
            body: Some(json!({"title": title, "actor": "作成者", "reason": "試験"})),
            ..as_user(user)
        },
    );
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["case_id"].as_str().unwrap().to_owned()
}

fn listed(data: &Path, user: &User) -> Vec<String> {
    let reply = ask(data, "GET", "/api/v1/cases", as_user(user));
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["case_id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn without_a_session_screens_go_to_login_and_apis_are_refused() {
    let data = Data::new();
    let screen = ask(&data.0, "GET", "/", Ask::default());
    assert_eq!(screen.status, 303);
    assert_eq!(screen.header("location"), Some("/auth/github"));
    let api = ask(&data.0, "GET", "/api/v1/cases", Ask::default());
    assert_eq!(api.status, 401, "{}", api.body);
    // ログインの入口と、事例を含まない資源は通す。
    assert_eq!(
        ask(&data.0, "GET", "/api/v1/capabilities", Ask::default()).status,
        200
    );
    assert_eq!(
        ask(&data.0, "GET", "/ui/api.js", Ask::default()).status,
        200
    );
    assert_eq!(
        ask(&data.0, "GET", "/auth/github", Ask::default()).status,
        303
    );
}

#[test]
fn an_unknown_or_malformed_session_is_not_logged_in() {
    let data = Data::new();
    let stranger = User {
        id: 1,
        cookie: "A".repeat(43),
        token: "x".into(),
    };
    let reply = ask(&data.0, "GET", "/api/v1/cases", as_user(&stranger));
    assert_eq!(reply.status, 401);
    let malformed = User {
        id: 1,
        cookie: "short".into(),
        token: "x".into(),
    };
    assert_eq!(
        ask(&data.0, "GET", "/api/v1/cases", as_user(&malformed)).status,
        401
    );
}

#[test]
fn only_the_public_host_is_accepted() {
    let data = Data::new();
    let user = user();
    let reply = ask(
        &data.0,
        "GET",
        "/api/v1/cases",
        Ask {
            host: Some("evil.example.com"),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 403);
}

#[test]
fn the_api_needs_the_token_of_the_session() {
    let data = Data::new();
    let user = user();
    let reply = ask(
        &data.0,
        "GET",
        "/api/v1/cases",
        Ask {
            token: Some("server-token"),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 403);
    assert_eq!(
        ask(&data.0, "GET", "/api/v1/cases", as_user(&user)).status,
        200
    );
}

#[test]
fn a_write_from_another_origin_is_refused() {
    let data = Data::new();
    let user = user();
    let reply = ask(
        &data.0,
        "POST",
        "/api/v1/cases",
        Ask {
            origin: Some("https://evil.example.com"),
            body: Some(json!({"title": "t", "actor": "a", "reason": "r"})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 403);
}

#[test]
fn cases_belong_to_their_creator() {
    let data = Data::new();
    let alice = user();
    let bob = user();
    let mine = create(&data.0, &alice, "アリスの事例");
    let theirs = create(&data.0, &bob, "ボブの事例");
    assert_eq!(listed(&data.0, &alice), std::slice::from_ref(&mine));
    assert_eq!(listed(&data.0, &bob), std::slice::from_ref(&theirs));
    let own = ask(
        &data.0,
        "GET",
        &format!("/api/v1/cases/{mine}/case"),
        as_user(&alice),
    );
    assert_eq!(own.status, 200, "{}", own.body);
    for path in [
        format!("/api/v1/cases/{theirs}/case"),
        format!("/cases/{theirs}/workbench"),
    ] {
        let other = ask(&data.0, "GET", &path, as_user(&alice));
        assert_eq!(other.status, 404, "{path}: {}", other.body);
    }
    // 書き込みも、本文を読む前に持ち主で止まる。
    for rest in ["change", "backup", "execute"] {
        let path = format!("/api/v1/cases/{theirs}/{rest}");
        let other = ask(
            &data.0,
            "POST",
            &path,
            Ask {
                body: Some(json!({})),
                ..as_user(&alice)
            },
        );
        assert_eq!(other.status, 404, "{path}: {}", other.body);
    }
}

#[test]
fn writes_to_screens_need_the_token_of_the_session() {
    let data = Data::new();
    let user = user();
    let mine = create(&data.0, &user, "自分の事例");
    let reply = ask(
        &data.0,
        "POST",
        &format!("/cases/{mine}/workbench"),
        Ask {
            token: Some("wrong-token"),
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 403, "{}", reply.body);
}

#[test]
fn the_diagram_dialogue_is_closed_because_its_records_are_shared() {
    let data = Data::new();
    let user = user();
    let mine = create(&data.0, &user, "自分の事例");
    for path in [
        "/api/v1/system-diagram/dialogue/read".to_owned(),
        format!("/api/v1/cases/{mine}/system-diagram/dialogue"),
    ] {
        let reply = ask(
            &data.0,
            "POST",
            &path,
            Ask {
                body: Some(json!({})),
                ..as_user(&user)
            },
        );
        assert_eq!(reply.status, 403, "{path}: {}", reply.body);
    }
}

#[test]
fn the_default_port_is_left_out_of_the_origin() {
    let login = login::configure(
        Some("https://domaid.example:443/"),
        Some("octocat"),
        &|name: &str| match name {
            "DOMAID_GITHUB_CLIENT_ID" => Some("client-1".into()),
            "DOMAID_GITHUB_CLIENT_SECRET" => Some("secret-xyz".into()),
            _ => None,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(login.origin(), "https://domaid.example");
    assert_eq!(login.host(), "domaid.example");
}

#[test]
fn a_case_without_an_owner_is_hidden() {
    let data = Data::new();
    let user = user();
    let (ownerless, _) = workspace::create_case(
        &data.0,
        workspace::empty_workspace("old".into(), "ログインなしで作った事例".into()),
        "作成者",
        "試験",
    )
    .unwrap();
    // 一覧に出ず、開けない。
    let mine = create(&data.0, &user, "自分の事例");
    assert_eq!(listed(&data.0, &user), [mine]);
    let reply = ask(
        &data.0,
        "GET",
        &format!("/api/v1/cases/{ownerless}/case"),
        as_user(&user),
    );
    assert_eq!(reply.status, 404);
}

#[test]
fn the_screen_embeds_the_token_of_the_session() {
    let data = Data::new();
    let user = user();
    let id = create(&data.0, &user, "事例");
    let reply = ask(
        &data.0,
        "GET",
        &format!("/cases/{id}/workbench"),
        as_user(&user),
    );
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(
        reply.body.contains(&user.token),
        "操作トークンが埋め込まれていない"
    );
    assert!(!reply.body.contains("server-token"));
}

#[test]
fn the_bare_screen_goes_to_the_users_own_case() {
    let data = Data::new();
    let user = user();
    // 事例が無ければ1つ作って移す。
    let first = ask(&data.0, "GET", "/workbench", as_user(&user));
    assert_eq!(first.status, 303, "{}", first.body);
    let created = listed(&data.0, &user);
    assert_eq!(created.len(), 1);
    assert_eq!(
        first.header("location"),
        Some(format!("/cases/{}/workbench", created[0]).as_str())
    );
    // 他人の事例は数えない。
    let other = user_with_case(&data.0);
    let again = ask(&data.0, "GET", "/workbench", as_user(&user));
    assert_eq!(again.status, 303);
    assert_eq!(listed(&data.0, &user), created);
    drop(other);
    // 自分の事例が2つなら 409。
    create(&data.0, &user, "2つ目");
    assert_eq!(
        ask(&data.0, "GET", "/workbench", as_user(&user)).status,
        409
    );
}

fn user_with_case(data: &Path) -> User {
    let other = user();
    create(data, &other, "他人の事例");
    other
}

#[test]
fn the_ai_setting_cannot_be_changed_from_the_screen() {
    let data = Data::new();
    let user = user();
    let reply = ask(
        &data.0,
        "POST",
        "/api/v1/ai",
        Ask {
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 403, "{}", reply.body);
}

#[test]
fn an_expired_session_is_not_logged_in() {
    let data = Data::new();
    let user = user();
    let url = std::env::var("DOMAID_DATABASE_URL").unwrap();
    let mut db = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    db.execute(
        "UPDATE domaid.sessions SET expires_at = now() - interval '1 second' WHERE github_id = $1",
        &[&user.id],
    )
    .unwrap();
    assert_eq!(
        ask(&data.0, "GET", "/api/v1/cases", as_user(&user)).status,
        401
    );
}

fn logout<'a>(data: &Path, how: Ask<'a>) -> Reply {
    ask(data, "POST", "/api/v1/logout", how)
}

fn signed_in(user: &User) -> bool {
    let sha: [u8; 32] = Sha256::digest(user.cookie.as_bytes()).into();
    workspace::accounts::session(&sha).unwrap().is_some()
}

/// 同じ利用者の、もう1つのセッション（別のブラウザ）。
fn another_session(user: &User) -> User {
    let cookie: String = random_bytes::<43>()
        .iter()
        .map(|b| {
            char::from(
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
                    [usize::from(*b) % 64],
            )
        })
        .collect();
    let token = random_text(24);
    let sha: [u8; 32] = Sha256::digest(cookie.as_bytes()).into();
    workspace::accounts::sign_in(user.id, &format!("user{}", user.id), &sha, &token, 14).unwrap();
    User {
        id: user.id,
        cookie,
        token,
    }
}

// spec: 041-N01
#[test]
fn logging_out_ends_the_session_and_clears_the_cookie() {
    let data = Data::new();
    let user = user();
    let reply = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 204, "{}", reply.body);
    let cookie = reply.header("set-cookie").unwrap();
    assert!(cookie.starts_with("domaid_session=;"), "{cookie}");
    for part in ["Max-Age=0", "Path=/", "HttpOnly", "SameSite=Lax"] {
        assert!(cookie.contains(part), "{part}: {cookie}");
    }
    assert!(!cookie.contains("Secure"), "{cookie}");
    assert_eq!(reply.header("content-length"), None);
    assert!(!signed_in(&user));
    let after = ask(&data.0, "GET", "/api/v1/cases", as_user(&user));
    assert_eq!(after.status, 401, "{}", after.body);
}

// spec: 041-N02
#[test]
fn on_https_the_cleared_cookie_is_secure() {
    let data = Data::new();
    let user = user();
    let reply = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            public: Some("https://domaid.example"),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(reply.header("set-cookie").unwrap().contains("Secure"));
}

// spec: 041-V01
#[test]
fn logging_out_needs_an_empty_object() {
    let data = Data::new();
    let user = user();
    for raw in [r#"{"all":true}"#, "[]", ""] {
        let reply = logout(
            &data.0,
            Ask {
                raw: Some(raw),
                ..as_user(&user)
            },
        );
        assert_eq!(reply.status, 400, "{raw}: {}", reply.body);
        assert!(signed_in(&user), "{raw}");
    }
}

// spec: 041-A01
#[test]
fn logging_out_needs_the_session_and_its_token() {
    let data = Data::new();
    let user = user();
    let without = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            ..Ask::default()
        },
    );
    assert_eq!(without.status, 401, "{}", without.body);
    let wrong = logout(
        &data.0,
        Ask {
            token: Some("wrong-token"),
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(wrong.status, 403, "{}", wrong.body);
    let elsewhere = logout(
        &data.0,
        Ask {
            origin: Some("https://evil.example"),
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(elsewhere.status, 403, "{}", elsewhere.body);
    assert!(signed_in(&user));
}

// spec: 041-B01
#[test]
fn without_login_there_is_no_logout() {
    let data = Data::new();
    let reply = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            without_login: true,
            ..Ask::default()
        },
    );
    assert_eq!(reply.status, 404, "{}", reply.body);
}

// spec: 041-S01
#[test]
fn other_sessions_of_the_same_user_stay() {
    let data = Data::new();
    let user = user();
    let other = another_session(&user);
    let reply = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 204, "{}", reply.body);
    let still = ask(&data.0, "GET", "/api/v1/cases", as_user(&other));
    assert_eq!(still.status, 200, "{}", still.body);
}

// spec: 041-D01
#[test]
fn logging_out_keeps_the_user_and_the_cases() {
    let data = Data::new();
    let user = user();
    let case = create(&data.0, &user, "ログアウトの前の事例");
    let other = another_session(&user);
    let reply = logout(
        &data.0,
        Ask {
            body: Some(json!({})),
            ..as_user(&user)
        },
    );
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(listed(&data.0, &other), vec![case]);
}

// spec: 042-N01
#[test]
fn me_returns_the_logged_in_user() {
    let data = Data::new();
    let user = user();
    let reply = ask(&data.0, "GET", "/api/v1/me", as_user(&user));
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys.len(), 3, "{body}");
    assert_eq!(body["login"], true);
    assert_eq!(body["github_login"], format!("user{}", user.id));
    // 期限が保存先のセッションの期限（ログインから14日、No.040 で確かめている）と同じ値で返る。
    let sha: [u8; 32] = Sha256::digest(user.cookie.as_bytes()).into();
    let stored = workspace::accounts::session(&sha).unwrap().unwrap();
    let expires = body["expires_at"].as_str().unwrap();
    assert_eq!(expires, stored.expires_at);
    assert!(
        expires.len() == 20 && expires.ends_with('Z') && expires.as_bytes()[10] == b'T',
        "{expires}"
    );
}

// spec: 042-N02
#[test]
fn without_login_me_says_so() {
    let data = Data::new();
    let reply = ask(
        &data.0,
        "GET",
        "/api/v1/me",
        Ask {
            without_login: true,
            ..Ask::default()
        },
    );
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.json(), json!({"login": false}));
}

// spec: 042-V01
#[test]
fn me_takes_no_query() {
    let data = Data::new();
    let user = user();
    let with_login = ask(&data.0, "GET", "/api/v1/me?x=1", as_user(&user));
    assert_eq!(with_login.status, 400, "{}", with_login.body);
    assert!(with_login.body.contains("クエリ"), "{}", with_login.body);
    let without_login = ask(
        &data.0,
        "GET",
        "/api/v1/me?x=1",
        Ask {
            without_login: true,
            ..Ask::default()
        },
    );
    assert_eq!(without_login.status, 400, "{}", without_login.body);
    assert!(
        without_login.body.contains("クエリ"),
        "{}",
        without_login.body
    );
    // 本文付きの GET も、ログインあり・なしとも 400。
    for without_login in [false, true] {
        let reply = ask(
            &data.0,
            "GET",
            "/api/v1/me",
            Ask {
                raw: Some("{}"),
                without_login,
                ..if without_login {
                    Ask::default()
                } else {
                    as_user(&user)
                }
            },
        );
        assert_eq!(reply.status, 400, "{without_login}: {}", reply.body);
        assert!(reply.body.contains("本文"), "{}", reply.body);
    }
}

// spec: 042-A01
#[test]
fn me_needs_the_session_and_its_token() {
    let data = Data::new();
    let user = user();
    let without = ask(&data.0, "GET", "/api/v1/me", Ask::default());
    assert_eq!(without.status, 401, "{}", without.body);
    let wrong = ask(
        &data.0,
        "GET",
        "/api/v1/me",
        Ask {
            token: Some("wrong-token"),
            ..as_user(&user)
        },
    );
    assert_eq!(wrong.status, 403, "{}", wrong.body);
}

// spec: 042-S01
#[test]
fn me_does_not_return_the_token_or_the_number() {
    let data = Data::new();
    let user = user();
    let reply = ask(&data.0, "GET", "/api/v1/me", as_user(&user));
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!reply.body.contains(&user.token), "{}", reply.body);
    let body = reply.json();
    let mut values = body
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| *k != "github_login");
    assert!(
        values.all(|(_, v)| !v.to_string().contains(&user.id.to_string())),
        "{body}"
    );
}
