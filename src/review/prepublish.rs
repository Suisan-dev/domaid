//! 公開前チェックの画面（No.606、docs/prepublish-check.md）。
//!
//! `domaid prepublish DIR --serve` で起動したサーバーだけが使う。対象のディレクトリは起動のときに決まり、
//! 画面からは選べない（任意のファイルへのアクセスを HTTP で受け付けない）。事例の経路は返さず、
//! PostgreSQL にも AI エージェントにも接続しない。共通の検査（Host・操作トークン・Origin・JSON・本文の大きさ）は
//! transport がほかの画面と同じものを通す。
use super::*;
use crate::prepublish::{self, Lang};

/// 起動のときに決めた、公開前チェックの対象と表示の言語。
pub struct Target {
    pub root: PathBuf,
    pub lang: Lang,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    /// 手元で起動した対象の URL。無ければファイルだけを確かめる。
    #[serde(default)]
    url: Option<String>,
    /// 表示の言語。無ければ起動のときの言語。
    #[serde(default)]
    lang: Option<String>,
}

fn language(value: Option<&str>, default: Lang) -> io::Result<Lang> {
    match value {
        None => Ok(default),
        Some(value) => Lang::parse(value)
            .ok_or_else(|| crate::error::invalid("lang は ja か en を指定してください")),
    }
}

/// `?lang=ja|en` だけを受け付ける。ほかのクエリは断る。
fn query_language(query: Option<&str>, default: Lang) -> io::Result<Lang> {
    match query {
        None | Some("") => Ok(default),
        Some(query) => match query.strip_prefix("lang=") {
            Some(value) if !value.contains('&') => language(Some(value), default),
            _ => Err(crate::error::invalid(
                "指定できるクエリは lang=ja か lang=en だけです",
            )),
        },
    }
}

/// POST `/api/v1/prepublish` か（長い処理として受け付ける経路）。
pub(super) fn slow(method: &str, path: &str) -> bool {
    method == "POST" && path == "/api/v1/prepublish"
}

fn run(target: &Target, body: &[u8]) -> io::Result<serde_json::Value> {
    let request: RunRequest = parse_body(body)?;
    let lang = language(request.lang.as_deref(), target.lang)?;
    let url = request
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(prepublish::local_url)
        .transpose()?;
    let report = prepublish::check(&target.root, url.as_deref())?;
    Ok(serde_json::json!({
        "found": report.found(),
        "display": prepublish::display(&report, lang),
        "report": report,
    }))
}

/// 公開前チェックのサーバーへの要求に応える。知らない経路は 404。
pub(super) fn handle_request(
    request: &Request,
    stream: &mut Response,
    target: &Target,
    token: &str,
) -> io::Result<()> {
    let (path, query) = match request.path.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (request.path.as_str(), None),
    };
    if request.method == "GET" && !request.body.is_empty() {
        return json(
            stream,
            400,
            &serde_json::json!({"error": "GETに本文は指定できません"}),
        );
    }
    match (request.method.as_str(), path) {
        ("GET", "/") if query.is_none() => html_response(
            stream,
            &styled_app(&assets::text("ui/prepublish.html")?, token),
        ),
        ("GET", "/ui/styles.css") if query.is_none() => respond(
            stream,
            200,
            "text/css; charset=utf-8",
            app_styles()?.as_bytes(),
        ),
        ("GET", "/ui/api.js" | "/ui/prepublish.js") if query.is_none() => {
            script_response(stream, &assets::text(path.trim_start_matches('/'))?)
        }
        ("GET", "/api/v1/prepublish") => {
            let result = query_language(query, target.lang).map(|lang| {
                serde_json::json!({
                    "root": target.root.display().to_string(),
                    "lang": match lang { Lang::Ja => "ja", Lang::En => "en" },
                    "text": prepublish::screen_text(lang),
                })
            });
            result_response(stream, result)
        }
        ("POST", "/api/v1/prepublish") if query.is_none() => {
            result_response(stream, run(target, &request.body))
        }
        _ => json(
            stream,
            404,
            &serde_json::json!({"error": "この操作はありません"}),
        ),
    }
}

/// 公開前チェックの画面を起動する。`root` は確かめるディレクトリ。domaid はそこへ何も書かない。
pub fn serve(root: &Path, port: u16, lang: Lang) -> io::Result<()> {
    if !root.is_dir() {
        return Err(crate::error::invalid("対象のディレクトリがありません"));
    }
    let root = std::fs::canonicalize(root)?;
    let token = new_token()?;
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!(
        "{}: http://{}\n{}: {}\n{}",
        prepublish::text(lang, "serve_screen"),
        listener.local_addr()?,
        prepublish::text(lang, "target_dir"),
        root.display(),
        prepublish::text(lang, "serve_stop"),
    );
    transport::serve_prepublish(listener, token, Target { root, lang })
}
