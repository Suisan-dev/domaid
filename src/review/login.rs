//! GitHub のログイン（docs/詳細設計/API設計/ログイン.md）。
//!
//! ログインは `domaid app` の起動の設定（`--public-url` と `--allow-github-users`）で有効にする。
//! 設定が無ければ、今までどおり `127.0.0.1` と操作トークンだけで動く（ログインなし）。
use axum::{body::Body, response::Response};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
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

/// ログインありの設定。起動のときに一度だけ検査して作る。
#[derive(Clone)]
pub struct Login {
    /// 利用者がブラウザで開く URL（末尾の `/` なし）。
    public_url: String,
    /// ログインを許す GitHub のユーザー名（小文字にそろえる。照合は大文字と小文字を区別しない）。
    #[allow(dead_code)] // No.040 の許可の照合で使う
    allowed_users: Vec<String>,
    client_id: String,
    #[allow(dead_code)] // No.040 のトークンの交換で使う
    client_secret: String,
    github_url: String,
    #[allow(dead_code)] // No.040 のユーザーの読み取りで使う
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
    (host_ok && port_ok && scheme_ok).then(|| match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// `--allow-github-users` をカンマで分けて検査する。GitHub のユーザー名は英数字とハイフンで39文字まで、
/// ハイフンで始まる・終わる・2つ続くものは無い。
fn users_of(users: &str) -> io::Result<Vec<String>> {
    users
        .split(',')
        .map(|name| {
            let ok = (1..=39).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !name.starts_with('-')
                && !name.ends_with('-')
                && !name.contains("--");
            if ok {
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
    fn secure(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    fn callback(&self) -> String {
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
            encode(&self.callback()),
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
