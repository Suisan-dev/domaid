//! GitHub のログイン（docs/詳細設計/API設計/ログイン.md）。
//!
//! ログインは `domaid app` の起動の設定（`--public-url` と `--allow-github-users`）で有効にする。
//! 設定が無ければ、今までどおり `127.0.0.1` と操作トークンだけで動く（ログインなし）。
use axum::{body::Body, response::Response};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    time::Duration,
};

/// GitHub の OAuth App の ID と秘密の値を渡す環境変数。秘密の値は起動のオプションにしない
/// （プロセスの一覧から読めるため）。
pub const CLIENT_ID: &str = "DOMAID_GITHUB_CLIENT_ID";
pub const CLIENT_SECRET: &str = "DOMAID_GITHUB_CLIENT_SECRET";
/// GitHub の接続先。GitHub Enterprise Server と、試験で偽の GitHub を立てるときに変える。
pub const GITHUB_URL: &str = "DOMAID_GITHUB_URL";
pub const GITHUB_API_URL: &str = "DOMAID_GITHUB_API_URL";

/// ログインの開始で `state` と `code_verifier` を入れる Cookie。GitHub の承認のコードと同じ10分で消す。
const LOGIN_COOKIE: &str = "domaid_login";
const LOGIN_COOKIE_SECONDS: u32 = 600;
/// ログインで発行する Cookie。セッションの期限（14日、使っても延ばさない）と同じ長さで消す。
const SESSION_COOKIE: &str = "domaid_session";
const SESSION_DAYS: i32 = 14;
/// GitHub への1回の呼び出しの打ち切り（ログイン.md の No.040 の【設計判断】）。
const GITHUB_TIMEOUT: Duration = Duration::from_secs(10);
/// GitHub の答えを読む上限。トークンとユーザーの情報は数KBに収まる。
const GITHUB_MAX_RESPONSE: u64 = 64 * 1024;

/// ログインありの設定。起動のときに一度だけ検査して作る。
#[derive(Clone)]
pub struct Login {
    /// 利用者がブラウザで開く URL（末尾の `/` なし）。
    public_url: String,
    /// ログインを許す GitHub のユーザー名（小文字にそろえる。照合は大文字と小文字を区別しない）。
    allowed_users: Vec<String>,
    client_id: String,
    client_secret: String,
    github_url: String,
    github_api_url: String,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// 起動の設定からログインの設定を作る。両方が無ければログインなし（`None`）。片方だけ、または
/// 形の誤りがあれば止める（ログイン.md の「動かし方」）。`env` は環境変数を読む関数（試験で差し替える）。
pub fn configure(
    public_url: Option<&str>,
    allowed_users: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
) -> io::Result<Option<Login>> {
    let (public_url, allowed_users) = match (public_url, allowed_users) {
        (None, None) => return Ok(None),
        (Some(url), Some(users)) => (url, users),
        _ => {
            return Err(invalid(
                "ログインには --public-url と --allow-github-users の両方が必要です",
            ));
        }
    };
    let required = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid(format!("ログインには環境変数 {name} が必要です")))
    };
    Ok(Some(Login {
        public_url: public_url_of(public_url)?,
        allowed_users: users_of(allowed_users)?,
        client_id: required(CLIENT_ID)?,
        client_secret: required(CLIENT_SECRET)?,
        github_url: base_url(env(GITHUB_URL), "https://github.com", GITHUB_URL)?,
        github_api_url: base_url(
            env(GITHUB_API_URL),
            "https://api.github.com",
            GITHUB_API_URL,
        )?,
    }))
}

/// `--public-url` を検査する（`origin_of` の規則）。
fn public_url_of(url: &str) -> io::Result<String> {
    origin_of(url).ok_or_else(|| {
        invalid(format!(
            "--public-url は https://<ホスト>[:<ポート>] の形にしてください（手元だけ http://127.0.0.1:<ポート> も可）: {url}"
        ))
    })
}

/// スキームとホスト（とポート）だけの URL を検査し、末尾の `/` 1つを落として、ホストを小文字にそろえて返す。
/// `http` は手元で試すための `127.0.0.1` と `localhost` だけ（Cookie に `Secure` を付けられず、
/// GitHub へ秘密の値を平文で送ることになるため）。ホストは DNS の名前の形（ラベルは1〜63文字の
/// 英数字とハイフンで、ハイフンで始まらず終わらない）、ポートは1〜65535。形が違えば `None`。
fn origin_of(url: &str) -> Option<String> {
    let trimmed = url.strip_suffix('/').unwrap_or(url);
    let (scheme, authority) = trimmed.split_once("://")?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let label_ok = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let host = host.to_ascii_lowercase();
    let host_ok = host.len() <= 253 && host.split('.').all(label_ok);
    let port_ok = port.is_none_or(|p| {
        p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|p| p > 0)
    });
    let scheme_ok = match scheme {
        "https" => true,
        "http" => matches!(host.as_str(), "127.0.0.1" | "localhost") && port.is_some(),
        _ => false,
    };
    // ブラウザが送る Origin と同じ形にする（既定のポートは書かない、先頭の0は付けない）。
    let port = port
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|&p| !(scheme == "https" && p == 443));
    (host_ok && port_ok && scheme_ok).then(|| match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// `--allow-github-users` をカンマで分けて検査する。GitHub のユーザー名は英数字とハイフンで39文字まで、
/// ハイフンで始まる・終わる・2つ続くものは無い。
/// GitHub のユーザー名の形か（英数字とハイフン、39文字まで。ハイフンで始まる・終わる・2つ続くものは不可）。
pub fn is_github_login(name: &str) -> bool {
    (1..=39).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

fn users_of(users: &str) -> io::Result<Vec<String>> {
    users
        .split(',')
        .map(|name| {
            if is_github_login(name) {
                Ok(name.to_ascii_lowercase())
            } else {
                Err(invalid(format!(
                    "--allow-github-users に GitHub のユーザー名でないものがあります: {name:?}"
                )))
            }
        })
        .collect()
}

/// GitHub の接続先を検査する。`--public-url` と同じ規則（`https`、`http` は手元だけ）。
/// No.040 で App の秘密の値とコードを送る先なので、ほかの場所への平文の送信を許さない。
fn base_url(value: Option<String>, default: &str, name: &str) -> io::Result<String> {
    let url = value.unwrap_or_else(|| default.to_owned());
    origin_of(&url).ok_or_else(|| {
        invalid(format!(
            "{name} は https://<ホスト>[:<ポート>] の形にしてください（手元だけ http://127.0.0.1:<ポート> も可）"
        ))
    })
}

impl Login {
    /// 利用者がブラウザで開く URL（`Origin` と照らす）。
    pub fn origin(&self) -> &str {
        &self.public_url
    }

    /// `Host` ヘッダーと照らす値（`--public-url` のホストとポート）。
    pub fn host(&self) -> &str {
        self.public_url
            .split_once("://")
            .map_or(self.public_url.as_str(), |(_, host)| host)
    }

    fn secure(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    fn callback_url(&self) -> String {
        format!("{}/auth/github/callback", self.public_url)
    }

    /// No.039 ログインの開始。`query` は `?` より後ろ（無ければ `None`）。
    pub(super) fn start(&self, query: Option<&str>) -> io::Result<Response> {
        if query.is_some() {
            // 戻り先を指定させない（任意の URL へ戻すと、別のサイトへ送る踏み台になるため）。
            return Err(invalid("ログインの開始にクエリは指定できません"));
        }
        let state = base64url(&random()?);
        let verifier = base64url(&random()?);
        let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
        let location = format!(
            "{}/login/oauth/authorize?client_id={}&redirect_uri={}&state={state}&code_challenge={challenge}&code_challenge_method=S256&allow_signup=false",
            self.github_url,
            encode(&self.client_id),
            encode(&self.callback_url()),
        );
        // state と code_verifier は保存先に置かず、この Cookie に入れる。GitHub から戻るときは
        // サイトをまたぐトップレベルの移動なので、SameSite=Lax の Cookie は送られる。
        let cookie = format!(
            "{LOGIN_COOKIE}={state}.{verifier}; HttpOnly; SameSite=Lax; Path=/auth/github; Max-Age={LOGIN_COOKIE_SECONDS}{}",
            if self.secure() { "; Secure" } else { "" }
        );
        // ほかの応答と同じ共通のヘッダー（`no-store`、`connection: close` など）を付ける。
        let mut response = Response::new(Body::empty());
        super::respond(&mut response, 303, "text/plain; charset=utf-8", b"")?;
        let headers = response.headers_mut();
        headers.insert("location", location.parse().map_err(io::Error::other)?);
        headers.insert("set-cookie", cookie.parse().map_err(io::Error::other)?);
        Ok(response)
    }
}

/// No.040 の失敗。どれも利用者が読む HTML のページで返す。
enum Failure {
    /// 400：戻り方が正しくない。もう一度ログインすれば直る。
    Again(String),
    /// 403：許可していない GitHub ユーザー。
    NotAllowed(String),
    /// 502：GitHub が答えない、形の違う答え。
    Github(String),
    /// 409・500：保存先の失敗。
    Storage(io::Error),
}

impl Login {
    /// No.040 ログインの戻り先。`query` は `?` より後ろ、`cookies` は `Cookie` ヘッダーの値。
    /// GitHub と保存先へ同期の呼び出しをするので、呼ぶ側は非同期の処理の外（`spawn_blocking`）で呼ぶ。
    pub(super) fn callback(&self, query: Option<&str>, cookies: &[&str]) -> io::Result<Response> {
        match self.sign_in(query.unwrap_or(""), cookies) {
            Ok(session) => self.signed_in(&session),
            Err(failure) => failure_page(failure, self.secure()),
        }
    }

    /// 処理の順はログイン.md の No.040 の「処理」の 1〜6。
    fn sign_in(&self, query: &str, cookies: &[&str]) -> Result<String, Failure> {
        let mut code = None;
        let mut state = None;
        let mut refused = None;
        for (key, value) in query
            .split('&')
            .filter(|item| !item.is_empty())
            .map(|item| item.split_once('=').unwrap_or((item, "")))
        {
            // ほかの項目は読み飛ばす（送り手は GitHub で、項目が増えても止めない）。
            match key {
                "code" => code = Some(decode(value)),
                "state" => state = Some(decode(value)),
                "error" => refused = Some(decode(value)),
                _ => {}
            }
        }
        // 1. state を Cookie と比べる。ここまでで止まるものは GitHub に送らない。
        // 同じ名前の Cookie が2つ届いたら止める（別のサブドメインから差し込まれた値を選ばないため）。
        // 値は No.039 が作った形（43文字の base64url を `.` でつないだもの）だけを受け付ける。
        let (expected, verifier) = cookie(cookies, LOGIN_COOKIE)
            .and_then(|value| value.split_once('.').map(|(s, v)| (s.to_owned(), v.to_owned())))
            .filter(|(state, verifier)| is_random_value(state) && is_random_value(verifier))
            .ok_or_else(|| Failure::Again("ログインの途中の情報がありません（10分を過ぎたか、別のブラウザで開いた可能性があります）".into()))?;
        let state = state
            .ok_or_else(|| Failure::Again("GitHub から戻った情報に state がありません".into()))?;
        if !same(state.as_bytes(), expected.as_bytes()) {
            return Err(Failure::Again(
                "ログインを始めたときの情報と合いません".into(),
            ));
        }
        if let Some(refused) = refused {
            return Err(Failure::Again(format!(
                "GitHub でログインが完了しませんでした（{refused}）"
            )));
        }
        let code =
            code.ok_or_else(|| Failure::Again("GitHub から戻った情報に code がありません".into()))?;
        // 2・3. GitHub でコードをトークンに換え、ユーザーを読む。トークンは保存しない。
        let agent = github_agent();
        let token = self.exchange(&agent, &code, &verifier)?;
        let (github_id, github_login) = self.user(&agent, &token)?;
        // 4. 許可の照合（大文字と小文字を区別しない）。
        if !self
            .allowed_users
            .contains(&github_login.to_ascii_lowercase())
        {
            return Err(Failure::NotAllowed(github_login));
        }
        // 5・6. 利用者とセッションを保存する。保存先には Cookie の値の SHA-256 だけを置く。
        let session = base64url(&random().map_err(Failure::Storage)?);
        let operation_token = hex(&random().map_err(Failure::Storage)?[..24]);
        let token_sha: [u8; 32] = Sha256::digest(session.as_bytes()).into();
        crate::workspace::accounts::sign_in(
            github_id,
            &github_login,
            &token_sha,
            &operation_token,
            SESSION_DAYS,
        )
        .map_err(Failure::Storage)?;
        Ok(session)
    }

    fn exchange(&self, agent: &ureq::Agent, code: &str, verifier: &str) -> Result<String, Failure> {
        let callback = self.callback_url();
        let response = agent
            .post(format!("{}/login/oauth/access_token", self.github_url))
            .header("accept", "application/json")
            .header("user-agent", "domaid")
            .send_form([
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", callback.as_str()),
                ("code_verifier", verifier),
            ])
            .map_err(|_| Failure::Github("GitHub に接続できませんでした".into()))?;
        let answer = read_json(response)?;
        if let Some(error) = answer["error"].as_str() {
            // コードの期限切れや使い済み（bad_verification_code）だけは、もう一度ログインすれば直る。
            // App の ID・秘密の値・戻り先の誤り（incorrect_client_credentials、redirect_uri_mismatch など）は
            // サーバーの設定の誤りで、繰り返しても直らない。502 にして運用する人が気づけるようにする。
            if error != "bad_verification_code" {
                return Err(Failure::Github(format!(
                    "GitHub がこのサーバーの設定を受け付けませんでした（{error}）。運用する人に連絡してください"
                )));
            }
            return Err(Failure::Again(format!(
                "GitHub がログインのコードを受け付けませんでした（{error}）"
            )));
        }
        answer["access_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Failure::Github("GitHub の答えにトークンがありません".into()))
    }

    fn user(&self, agent: &ureq::Agent, token: &str) -> Result<(i64, String), Failure> {
        let response = agent
            .get(format!("{}/user", self.github_api_url))
            .header("accept", "application/vnd.github+json")
            .header("authorization", format!("Bearer {token}"))
            .header("user-agent", "domaid")
            .call()
            .map_err(|_| Failure::Github("GitHub に接続できませんでした".into()))?;
        let user = read_json(response)?;
        match (user["id"].as_i64(), user["login"].as_str()) {
            (Some(id), Some(login)) if id > 0 && !login.is_empty() => Ok((id, login.to_owned())),
            _ => Err(Failure::Github(
                "GitHub のユーザーの情報を読めませんでした".into(),
            )),
        }
    }

    fn signed_in(&self, session: &str) -> io::Result<Response> {
        let secure = if self.secure() { "; Secure" } else { "" };
        let mut response = Response::new(Body::empty());
        super::respond(&mut response, 303, "text/plain; charset=utf-8", b"")?;
        let headers = response.headers_mut();
        headers.insert("location", axum::http::HeaderValue::from_static("/"));
        let max_age = i64::from(SESSION_DAYS) * 86_400;
        headers.append(
            "set-cookie",
            format!("{SESSION_COOKIE}={session}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure}")
                .parse()
                .map_err(io::Error::other)?,
        );
        headers.append(
            "set-cookie",
            clear_login_cookie(self.secure())
                .parse()
                .map_err(io::Error::other)?,
        );
        Ok(response)
    }
}

impl Login {
    /// No.041 ログアウトの応答。204 で、セッションの Cookie を作ったときと同じ属性で消す。
    pub(super) fn logged_out(&self) -> io::Result<Response> {
        let mut response = Response::new(Body::empty());
        super::respond(&mut response, 204, "text/plain; charset=utf-8", b"")?;
        // 204 は本文を持たないので、共通の応答が付ける本文の長さと種類は外す（RFC 9110）。
        response.headers_mut().remove("content-length");
        response.headers_mut().remove("content-type");
        response.headers_mut().append(
            "set-cookie",
            format!(
                "{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{}",
                if self.secure() { "; Secure" } else { "" }
            )
            .parse()
            .map_err(io::Error::other)?,
        );
        Ok(response)
    }
}

fn clear_login_cookie(secure: bool) -> String {
    format!(
        "{LOGIN_COOKIE}=; HttpOnly; SameSite=Lax; Path=/auth/github; Max-Age=0{}",
        if secure { "; Secure" } else { "" }
    )
}

fn github_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(GITHUB_TIMEOUT))
        .build()
        .into()
}

fn read_json(mut response: ureq::http::Response<ureq::Body>) -> Result<Value, Failure> {
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(GITHUB_MAX_RESPONSE)
        .read_to_string()
        .map_err(|_| Failure::Github("GitHub の答えを読めませんでした".into()))?;
    if status != 200 {
        return Err(Failure::Github(format!(
            "GitHub が HTTP {status} を返しました"
        )));
    }
    serde_json::from_str(&text)
        .map_err(|_| Failure::Github("GitHub の答えが JSON ではありません".into()))
}

/// 失敗を、利用者が読む短い HTML のページにする（ログイン.md の No.040 の「エラー」）。
fn failure_page(failure: Failure, secure: bool) -> io::Result<Response> {
    let (status, message) = match failure {
        Failure::Again(message) => (400, message),
        Failure::NotAllowed(name) => (
            403,
            format!("GitHub のユーザー {name} は、このサーバーでのログインを許可されていません"),
        ),
        Failure::Github(message) => (502, message),
        Failure::Storage(error) if error.kind() == io::ErrorKind::WouldBlock => (
            409,
            "混み合っています。しばらくしてからもう一度ログインしてください".into(),
        ),
        Failure::Storage(_) => (500, "ログインの情報を保存できませんでした".into()),
    };
    let html = format!(
        "<!doctype html><html lang=\"ja\"><meta charset=\"utf-8\"><title>ログインできませんでした</title><h1>ログインできませんでした</h1><p>{}</p><p><a href=\"/auth/github\">もう一度ログインする</a></p></html>",
        escape(&message)
    );
    let mut response = Response::new(Body::empty());
    super::respond(
        &mut response,
        status,
        "text/html; charset=utf-8",
        html.as_bytes(),
    )?;
    // 失敗しても途中の Cookie を消す。同じ Cookie で何度も戻り先を呼ばせない。
    response.headers_mut().append(
        "set-cookie",
        clear_login_cookie(secure)
            .parse()
            .map_err(io::Error::other)?,
    );
    Ok(response)
}

/// `Cookie` ヘッダーから名前の値を読む。
fn cookie(headers: &[&str], name: &str) -> Option<String> {
    let mut found = headers
        .iter()
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned());
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// `Cookie` ヘッダーからセッションの Cookie の値を読む。1つだけで、No.040 が作った形のときだけ返す。
pub(super) fn session_cookie(headers: &[&str]) -> Option<String> {
    cookie(headers, SESSION_COOKIE).filter(|value| is_random_value(value))
}

/// `random()` の32バイトを base64url にした値（43文字）の形か。
fn is_random_value(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 長さと中身を、途中で止めずに比べる（比べる時間から中身を推測させない）。
pub(crate) fn same(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// クエリの値のパーセント符号化と `+` を戻す。戻せない値はそのまま返す（後の照合で合わずに止まる）。
fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                match std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_owned())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 32バイトの乱数（操作トークンと同じく `/dev/urandom` から読む）。
fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// base64url（`=` なし。RFC 4648 の5節）。32バイトは43文字になる。
fn base64url(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

/// クエリの値のパーセント符号化（RFC 3986 の非予約文字のほかを `%XX` にする）。
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_matches_rfc4648_vectors() {
        // RFC 4648 の10節の例（`=` を除く）。
        for (input, output) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64url(input.as_bytes()), output);
        }
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }
}
