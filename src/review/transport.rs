//! HTTPの構文解析はhyper、受付と共通検査はaxumに任せる。
use super::*;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request as HttpRequest, State},
    middleware::{self, Next},
    response::Response,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
struct Server {
    /// データの保存先。事例は `cases/{case_id}` に置く。
    data: PathBuf,
    token: String,
    port: u16,
    controller: Option<Controller>,
    app: Option<App>,
    /// ログインありの設定（無ければログインなし）。
    login: Option<Arc<super::login::Login>>,
    store: crate::understanding::Store,
    slow: Arc<tokio::sync::Semaphore>,
    /// ログインの戻り先で GitHub を同時に呼ぶ数の枠（ログイン.md の No.040 の【設計判断】）。
    logins: Arc<tokio::sync::Semaphore>,
    jobs: super::jobs::Queue,
    /// 公開前チェックの画面として起動したときの対象（`prepublish --serve`）。あれば、ほかの経路は返さない。
    prepublish: Option<Arc<super::prepublish::Target>>,
}
/// ログインの戻り先で GitHub を同時に呼ぶ上限。1回の呼び出しは最大10秒で、ログインは人の操作なので、
/// 数人が同時にログインする程度を超えたら 503 にして、GitHub への呼び出しを積み上げない。
const LOGINS_AT_ONCE: usize = 4;
pub(super) fn failure(status: u16, message: &str) -> Response {
    let mut response = Response::new(Body::empty());
    let _ = json(&mut response, status, &serde_json::json!({"error":message}));
    response
}
struct Rejection(u16, &'static str);

/// ログインありで、共通の検査を通った利用者（`request.extensions()` に入れて渡す）。
#[derive(Clone)]
struct Visitor {
    github_id: i64,
    /// このセッションの操作トークン。画面に埋め込み、API の `X-Review-Token` と照らす。
    operation_token: String,
    /// このセッションの Cookie の値の SHA-256（ログアウトで消す行）。
    token_sha: [u8; 32],
    /// No.042 自分の情報で返す、GitHub のユーザー名とセッションの期限（RFC 3339、UTC）。
    github_login: String,
    expires_at: String,
}

fn duplicated_headers(request: &HttpRequest) -> Result<(), Rejection> {
    for name in [
        "host",
        "origin",
        "x-review-token",
        "content-type",
        "content-length",
        "cookie",
    ] {
        if request.headers().get_all(name).iter().count() > 1 {
            return Err(Rejection(400, "HTTPヘッダーが重複しています"));
        }
    }
    Ok(())
}

fn retired(path: &str) -> Result<(), Rejection> {
    if path.starts_with("/api/") && !path.starts_with("/api/v1/") {
        return Err(Rejection(
            410,
            "旧APIは廃止しました。/api/v1/を使用してください",
        ));
    }
    Ok(())
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> &'a str {
    request
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// 共通の検査。ログインなしは `authorize`、ログインありは `authorize_login`（ログイン.md の「共通の検査」）。
/// 通れば、ログインありの利用者を `request` に入れる。
async fn admit(server: &Server, mut request: HttpRequest) -> Result<HttpRequest, Box<Response>> {
    let Some(login) = server.login.clone() else {
        return authorize(&request, server)
            .map(|()| request)
            .map_err(|Rejection(status, message)| Box::new(failure(status, message)));
    };
    // 要求への参照は await をまたいで持たない（本文の型が Sync でないため）。要る値だけ写す。
    let head = Head::of(&request).map_err(|Rejection(s, m)| Box::new(failure(s, m)))?;
    if let Some(visitor) = authorize_login(head, &login).await? {
        request.extensions_mut().insert(visitor);
    }
    Ok(request)
}

/// ログインありの検査に使う、要求の頭の値。
struct Head {
    host: String,
    path: String,
    reading: bool,
    cookie: String,
    token: String,
    origin: String,
    content_type: String,
}
impl Head {
    fn of(request: &HttpRequest) -> Result<Self, Rejection> {
        duplicated_headers(request)?;
        Ok(Self {
            host: header(request, "host").to_owned(),
            path: request.uri().path().to_owned(),
            reading: matches!(
                *request.method(),
                axum::http::Method::GET | axum::http::Method::HEAD
            ),
            cookie: header(request, "cookie").to_owned(),
            token: header(request, "x-review-token").to_owned(),
            origin: header(request, "origin").to_owned(),
            content_type: header(request, "content-type").to_owned(),
        })
    }
}

/// ログインありの共通の検査。順はログイン.md の「共通の検査（ログインあり）」の 1〜7。
/// ログインありで、セッションなしで通す経路。ログインの入口と、事例の中身を含まない画面の資源だけ。
/// 共通の検査（`authorize_login`）と `handle` の両方がこの1か所で決める。
fn open_without_session(path: &str) -> bool {
    matches!(
        path,
        "/auth/github" | "/auth/github/callback" | "/api/v1/capabilities"
    ) || path.starts_with("/ui/")
}
/// ログインありで使わせない経路（事例の中の経路は `route` で直した後の形）。
///
/// - `/api/v1/ai`：AI の接続先と API キーはサーバーの全員が使う設定なので、起動する人が起動の前に行う
/// - システム図の対話：記録の置き場が事例の外（リポジトリとコミットごと）で利用者の間で共有されるので、
///   利用者ごとの置き場を決めるまで止める
fn closed_with_login(method: &str, path: &str) -> Option<&'static str> {
    match (method, path.split('?').next().unwrap_or(path)) {
        ("POST", "/api/v1/ai") => {
            Some("ログインありのサーバーでは、AI の設定は起動する人が起動の前に行います")
        }
        ("POST", "/api/v1/system-diagram/dialogue" | "/api/v1/system-diagram/dialogue/read") => {
            Some("ログインありのサーバーでは、システム図の対話はまだ使えません")
        }
        _ => None,
    }
}
async fn authorize_login(
    head: Head,
    login: &super::login::Login,
) -> Result<Option<Visitor>, Box<Response>> {
    if !head.host.eq_ignore_ascii_case(login.host()) {
        return Err(Box::new(failure(
            403,
            "公開の URL の Host だけを受け付けます",
        )));
    }
    let path = head.path.as_str();
    retired(path).map_err(|Rejection(status, message)| Box::new(failure(status, message)))?;
    // ログインの入口と、事例の中身を含まない画面の資源は、セッションなしで通す。
    if open_without_session(path) {
        return Ok(None);
    }
    let api = path.starts_with("/api/");
    let unauthenticated = || {
        if api {
            failure(401, "ログインが必要です")
        } else {
            // 画面はログインの入口へ移す。
            let mut response = Response::new(Body::empty());
            let _ = respond(&mut response, 303, "text/plain; charset=utf-8", b"");
            response.headers_mut().insert(
                "location",
                axum::http::HeaderValue::from_static("/auth/github"),
            );
            response
        }
    };
    let cookies = [head.cookie.as_str()];
    let Some(cookie) = super::login::session_cookie(&cookies) else {
        return Err(Box::new(unauthenticated()));
    };
    let sha: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(cookie.as_bytes()).into();
    let session =
        match tokio::task::spawn_blocking(move || workspace::accounts::session(&sha)).await {
            Ok(Ok(Some(session))) => session,
            Ok(Ok(None)) => return Err(Box::new(unauthenticated())),
            Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(Box::new(failure(
                    409,
                    "混み合っています。後で再試行してください",
                )));
            }
            _ => return Err(Box::new(failure(500, "ログインの情報を読めませんでした"))),
        };
    // API と、画面の経路への GET・HEAD 以外は、セッションの操作トークンを求める。
    if (api || !head.reading)
        && !super::login::same(head.token.as_bytes(), session.operation_token.as_bytes())
    {
        return Err(Box::new(failure(403, "APIの操作トークンが必要です")));
    }
    if !head.reading && (head.origin != login.origin() || head.content_type != "application/json") {
        return Err(Box::new(failure(
            403,
            "画面のOrigin・操作トークン・JSON形式が必要です",
        )));
    }
    Ok(Some(Visitor {
        github_id: session.github_id,
        operation_token: session.operation_token,
        token_sha: sha,
        github_login: session.github_login,
        expires_at: session.expires_at,
    }))
}

fn authorize(request: &HttpRequest, server: &Server) -> Result<(), Rejection> {
    duplicated_headers(request)?;
    let host = request
        .headers()
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if host != format!("127.0.0.1:{}", server.port) && host != format!("localhost:{}", server.port)
    {
        return Err(Rejection(403, "localhostのHostだけを受け付けます"));
    }
    let path = request.uri().path();
    retired(path)?;
    let authenticated = request
        .headers()
        .get("x-review-token")
        .and_then(|v| v.to_str().ok())
        == Some(&server.token);
    if path.starts_with("/api/v1/") && path != "/api/v1/capabilities" && !authenticated {
        return Err(Rejection(403, "APIの操作トークンが必要です"));
    }
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) {
        let origin = request.headers().get("origin");
        if !authenticated
            || origin.is_some_and(|v| v != format!("http://{host}").as_str())
            || request
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                != Some("application/json")
        {
            return Err(Rejection(
                403,
                "画面のOrigin・操作トークン・JSON形式が必要です",
            ));
        }
    }
    Ok(())
}
async fn gate(State(server): State<Server>, request: HttpRequest, next: Next) -> Response {
    match admit(&server, request).await {
        Ok(request) => next.run(request).await,
        Err(response) => *response,
    }
}
/// AIと外部読取の待ちが、事例・結果の読出しの枠を使い切らないようにする。
/// この経路は同時実行の枠を取り、`Prefer: respond-async` なら受付と待ち合わせで回す。
fn slow(method: &str, path: &str) -> bool {
    method == "POST"
        && matches!(
            path,
            "/api/v1/system-diagram"
                | "/api/v1/system-diagram/question"
                | "/api/v1/system-diagram/dialogue"
                | "/api/v1/ai"
                | "/api/v1/understand"
                | "/api/v1/prepare"
                | "/api/v1/agent/investigate"
        )
}
/// 経路の事例IDから事例のディレクトリを決め、経路を事例の中の経路（今までの形）に直す。
///
/// - `/api/v1/cases/{case_id}/<rest>`：`rest` が事例に属する API（`case_route`）なら `/api/v1/<rest>` にする
/// - `/cases/{case_id}/<rest>`：画面版で、`rest` が事例の画面（`case_screen`）なら `/<rest>` にする
/// - 事例に属する API を事例IDなしで呼んだら 410（移った先を示す）。別名は残さない
/// - 画面版で事例の画面を事例IDなしで開いたら、事例が1つならその事例の画面へ 303 で移す
///
/// 事例IDの形が違えば 400、事例が無ければ 404。クエリは残す。
///
/// ログインありでは、持ち主が `owner` でない事例を 404 にする（他人の事例があることを示さない）。
fn route(
    server: &Server,
    method: &axum::http::Method,
    path: String,
    owner: Option<i64>,
) -> Result<(String, Option<PathBuf>), Box<Response>> {
    let (bare, query) = match path.split_once('?') {
        Some((bare, query)) => (bare.to_owned(), format!("?{query}")),
        None => (path.clone(), String::new()),
    };
    let directory = |id: &str| {
        let directory = workspace::case_directory(&server.data, id).map_err(|error| {
            let status = if error.kind() == io::ErrorKind::NotFound {
                404
            } else {
                400
            };
            Box::new(failure(status, &error.to_string()))
        })?;
        if server.login.is_some() {
            let stored = workspace::accounts::owner(id).map_err(|error| {
                Box::new(if error.kind() == io::ErrorKind::WouldBlock {
                    failure(409, "混み合っています。後で再試行してください")
                } else {
                    failure(500, "事例の持ち主を読めませんでした")
                })
            })?;
            if owner.is_none() || stored != owner {
                return Err(Box::new(failure(404, "事例がありません")));
            }
        }
        Ok(directory)
    };
    if let Some(inner) = bare.strip_prefix("/api/v1/cases/") {
        let (id, rest) = inner.split_once('/').unwrap_or((inner, ""));
        if !case_route(rest) {
            return Err(Box::new(failure(404, "この操作はありません")));
        }
        let case = directory(id)?;
        return Ok((format!("/api/v1/{rest}{query}"), Some(case)));
    }
    if let Some(rest) = bare.strip_prefix("/api/v1/")
        && case_route(rest)
    {
        return Err(Box::new(failure(
            410,
            &format!("事例に属する経路は /api/v1/cases/{{case_id}}/{rest} に移りました"),
        )));
    }
    if server.app.is_none() {
        return Ok((path, None));
    }
    if let Some(inner) = bare.strip_prefix("/cases/") {
        let Some((id, rest)) = inner.split_once('/') else {
            return Err(Box::new(failure(
                404,
                "事例の画面は /cases/{case_id}/ です",
            )));
        };
        if !case_screen(rest) {
            return Err(Box::new(failure(404, "この画面はありません")));
        }
        let case = directory(id)?;
        return Ok((format!("/{rest}{query}"), Some(case)));
    }
    if *method == axum::http::Method::GET
        && let Some(rest) = bare.strip_prefix('/')
        && case_screen(rest)
    {
        // 事例の一覧の画面ができるまでは、事例が1つのときだけその事例へ移す。
        // ログインありでは自分の事例で数え、0なら1つ作る（ログイン.md の「事例の持ち主」）。
        let ids = match (&server.login, owner) {
            (None, _) => workspace::case_ids(&server.data),
            (Some(_), owner) => own_cases(&server.data, owner),
        }
        .map_err(|e| Box::new(failure(500, &e.to_string())))?;
        let [id] = ids.as_slice() else {
            return Err(Box::new(failure(
                409,
                "事例が複数あります。/cases/{case_id}/ を開いてください",
            )));
        };
        let mut response = Response::new(Body::empty());
        *response.status_mut() = axum::http::StatusCode::SEE_OTHER;
        if let Ok(location) = format!("/cases/{id}/{rest}{query}").parse() {
            response.headers_mut().insert("location", location);
        }
        return Err(Box::new(response));
    }
    Ok((path, None))
}
/// ログインありで、自分の事例の ID（2つまで）。無ければ空の事例を1つ作る。
///
/// 同じ利用者が2つのタブで同時に開いても事例が2つできないように、確かめて作るまでを1つずつ行う
/// （サーバーのプロセスは1つの前提）。
fn own_cases(data: &Path, owner: Option<i64>) -> io::Result<Vec<String>> {
    static CREATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let owner = owner.ok_or_else(|| io::Error::other("ログインが必要です"))?;
    let _creating = CREATING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = workspace::list_cases(data, 2, None, Some(owner))?;
    if !found.is_empty() {
        return Ok(found.into_iter().map(|c| c.case_id).collect());
    }
    let (id, _) = workspace::create_owned_case(
        data,
        workspace::empty_workspace("app".into(), "期待する動作と試験の記録".into()),
        "基盤",
        "ログインした利用者が最初に画面を開いたので、空の事例を作成した",
        Some(owner),
    )?;
    Ok(vec![id])
}
/// No.041 ログアウト。共通の検査（セッション・操作トークン・Origin・JSON）を通った後で呼ぶ。
async fn logout(login: &super::login::Login, token_sha: [u8; 32], body: &[u8]) -> Response {
    // 本文は `{}` だけ。後で項目を足したときに、古い画面の送る値の意味が変わらないように。
    if !serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(body)
        .is_ok_and(|object| object.is_empty())
    {
        return failure(400, "ログアウトの本文は {} だけです");
    }
    // 応答を先に作り、行を消した後で応答を作れずに Cookie が残ることがないようにする。
    let Ok(response) = login.logged_out() else {
        return failure(500, "ログアウトを完了できませんでした");
    };
    match tokio::task::spawn_blocking(move || workspace::accounts::sign_out(&token_sha)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {
            return failure(409, "混み合っています。後で再試行してください");
        }
        _ => return failure(500, "ログアウトを保存できませんでした"),
    }
    response
}
async fn handle(server: Server, request: HttpRequest) -> Response {
    let asynchronous = request
        .headers()
        .get("prefer")
        .is_some_and(|v| v == "respond-async");
    let visitor = request.extensions().get::<Visitor>().cloned();
    let (parts, body) = request.into_parts();
    let body = match tokio::time::timeout(Duration::from_secs(3), to_bytes(body, MAX_BODY)).await {
        Ok(Ok(body)) => body.to_vec(),
        _ => return failure(400, "本文のサイズまたは待機上限を超えています"),
    };
    if let Some(target) = server.prepublish.clone() {
        return prepublish(server, target, parts, body, asynchronous).await;
    }
    if let Some(login) = server.login.clone()
        && parts.method == axum::http::Method::GET
        && parts.uri.path() == "/auth/github/callback"
    {
        // No.040 ログインの戻り先。GitHub と保存先を同期で呼ぶので、非同期の処理の外で回す。
        if !body.is_empty() {
            return failure(400, "GETに本文は指定できません");
        }
        let query = parts.uri.query().map(str::to_owned);
        let cookies: Vec<String> = parts
            .headers
            .get_all("cookie")
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_owned))
            .collect();
        let Ok(permit) = server.logins.clone().try_acquire_owned() else {
            return failure(
                503,
                "ログインが混み合っています。しばらくしてからもう一度ログインしてください",
            );
        };
        return match tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let cookies: Vec<&str> = cookies.iter().map(String::as_str).collect();
            login.callback(query.as_deref(), &cookies)
        })
        .await
        {
            Ok(Ok(response)) => response,
            _ => failure(500, "ログインを完了できませんでした"),
        };
    }
    if let Some(login) = &server.login
        && parts.method == axum::http::Method::GET
        && parts.uri.path() == "/auth/github"
    {
        // No.039 ログインの開始。ログインなしと GET 以外は、ほかの知らない経路と同じく 404 になる。
        if !body.is_empty() {
            return failure(400, "GETに本文は指定できません");
        }
        return login.start(parts.uri.query()).unwrap_or_else(|error| {
            let mut response = Response::new(Body::empty());
            let _ = result_response::<()>(&mut response, Err(error));
            response
        });
    }
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_owned();
    if server.login.is_some() && visitor.is_none() && !open_without_session(parts.uri.path()) {
        // 共通の検査がセッションなしで通すのは上の経路だけ。ほかに来たら（入口の誤りなど）止める。
        return failure(401, "ログインが必要です");
    }
    if let (Some(login), Some(visitor)) = (&server.login, &visitor)
        && parts.method == axum::http::Method::POST
        && parts.uri.path() == "/api/v1/logout"
    {
        return logout(login, visitor.token_sha, &body).await;
    }
    if let (Some(_), Some(visitor)) = (&server.login, &visitor)
        && parts.method == axum::http::Method::GET
        && parts.uri.path() == "/api/v1/me"
    {
        // No.042 自分の情報。セッションは共通の検査で読んだものを使う。
        if parts.uri.query().is_some() {
            return failure(400, "自分の情報にクエリは指定できません");
        }
        if !body.is_empty() {
            return failure(400, "GETに本文は指定できません");
        }
        let mut response = Response::new(Body::empty());
        let body = serde_json::json!({
            "login": true,
            "github_login": visitor.github_login,
            "expires_at": visitor.expires_at,
        });
        if respond(
            &mut response,
            200,
            "application/json; charset=utf-8",
            body.to_string().as_bytes(),
        )
        .is_err()
        {
            return failure(500, "自分の情報を返せませんでした");
        }
        return response;
    }
    let owner = visitor.as_ref().map(|v| v.github_id);
    // 経路の事例IDの照合は、保存先（ファイルと PostgreSQL）を読むので、非同期の処理の外で行う。
    let routed = {
        let server = server.clone();
        let method = parts.method.clone();
        tokio::task::spawn_blocking(move || route(&server, &method, path, owner)).await
    };
    let (path, case) = match routed {
        Ok(Ok(routed)) => routed,
        Ok(Err(response)) => return *response,
        Err(_) => return failure(500, "操作を完了できませんでした"),
    };
    let request = Request {
        method: parts.method.to_string(),
        path,
        body,
    };
    if server.login.is_some()
        && let Some(message) = closed_with_login(&request.method, &request.path)
    {
        return failure(403, message);
    }
    let slow = slow(&request.method, &request.path);
    if let Some(id) = request
        .path
        .strip_prefix("/api/v1/jobs/")
        .and_then(|id| id.parse::<u64>().ok())
    {
        let result = match request.method.as_str() {
            "GET" => server.jobs.get(id, owner),
            "DELETE" => server.jobs.cancel(id, owner),
            _ => return failure(404, "この操作はありません"),
        };
        let mut response = Response::new(Body::empty());
        let _ = result_response(&mut response, result);
        return response;
    }
    if slow && asynchronous {
        let queue = server.jobs.clone();
        let result = queue.start(owner, move || {
            dispatch(&server, request, case.as_deref(), visitor.as_ref())
        });
        let mut response = Response::new(Body::empty());
        match result {
            Ok(job) => {
                let _ = json(&mut response, 202, &job);
            }
            Err(error) => {
                let _ = result_response::<()>(&mut response, Err(error));
            }
        }
        return response;
    }
    let permit = if slow {
        match server.slow.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => return failure(503, "読取・AI処理が進行中です。後で再試行してください"),
        }
    } else {
        None
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        dispatch(&server, request, case.as_deref(), visitor.as_ref())
    })
    .await
    {
        Ok(response) => response,
        Err(_) => failure(500, "処理を完了できませんでした"),
    }
}
/// 公開前チェックの画面のサーバー（No.606）。共通の検査は `gate` が通した後で、事例の経路と保存先には触れない。
async fn prepublish(
    server: Server,
    target: Arc<super::prepublish::Target>,
    parts: axum::http::request::Parts,
    body: Vec<u8>,
    asynchronous: bool,
) -> Response {
    let request = Request {
        method: parts.method.to_string(),
        path: parts
            .uri
            .path_and_query()
            .map_or("/", |p| p.as_str())
            .to_owned(),
        body,
    };
    if let Some(id) = request
        .path
        .strip_prefix("/api/v1/jobs/")
        .and_then(|id| id.parse::<u64>().ok())
    {
        let result = match request.method.as_str() {
            "GET" => server.jobs.get(id, None),
            "DELETE" => server.jobs.cancel(id, None),
            _ => return failure(404, "この操作はありません"),
        };
        let mut response = Response::new(Body::empty());
        let _ = result_response(&mut response, result);
        return response;
    }
    let slow = super::prepublish::slow(&request.method, &request.path);
    let token = server.token.clone();
    let answer = move || {
        let mut response = Response::new(Body::empty());
        match super::prepublish::handle_request(&request, &mut response, &target, &token) {
            Ok(()) => response,
            Err(_) => failure(500, "操作を完了できませんでした"),
        }
    };
    if slow && asynchronous {
        let mut response = Response::new(Body::empty());
        match server.jobs.start(None, answer) {
            Ok(job) => {
                let _ = json(&mut response, 202, &job);
            }
            Err(error) => {
                let _ = result_response::<()>(&mut response, Err(error));
            }
        }
        return response;
    }
    let permit = if slow {
        match server.slow.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => return failure(503, "公開前チェックが進行中です。後で再試行してください"),
        }
    } else {
        None
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        answer()
    })
    .await
    {
        Ok(response) => response,
        Err(_) => failure(500, "処理を完了できませんでした"),
    }
}
fn dispatch(
    server: &Server,
    request: Request,
    case: Option<&Path>,
    visitor: Option<&Visitor>,
) -> Response {
    let mut response = Response::new(Body::empty());
    match handle_request(
        request,
        &mut response,
        Place {
            data: &server.data,
            case,
            owner: visitor.map(|v| v.github_id),
        },
        // ログインありでは、画面に埋め込む操作トークンはセッションごとのもの。
        visitor.map_or(&server.token, |v| &v.operation_token),
        server.controller.as_ref(),
        server.app.as_ref(),
        &server.store,
    ) {
        Ok(()) => response,
        Err(_) => failure(500, "操作を完了できませんでした"),
    }
}
async fn endpoint(State(server): State<Server>, request: HttpRequest) -> Response {
    handle(server, request).await
}
fn state(
    listener: &TcpListener,
    data: PathBuf,
    token: String,
    controller: Option<Controller>,
    app: Option<App>,
    login: Option<super::login::Login>,
) -> io::Result<Server> {
    let store = match &app {
        Some(app) => app.store.clone(),
        None => crate::understanding::Store::new(data.join("snapshots"))?,
    };
    let slow = Arc::new(tokio::sync::Semaphore::new(4));
    Ok(Server {
        data,
        token,
        port: listener.local_addr()?.port(),
        controller,
        app,
        login: login.map(Arc::new),
        store,
        jobs: super::jobs::Queue::new(slow.clone()),
        slow,
        logins: Arc::new(tokio::sync::Semaphore::new(LOGINS_AT_ONCE)),
        prepublish: None,
    })
}
pub(super) fn serve(
    listener: TcpListener,
    data: PathBuf,
    token: String,
    controller: Option<Controller>,
    app: Option<App>,
    login: Option<super::login::Login>,
) -> io::Result<()> {
    let server = state(&listener, data, token, controller, app, login)?;
    run(listener, server)
}

/// 公開前チェックの画面だけを返すサーバーを起動する。事例の保存先（PostgreSQL）は使わない。
pub(super) fn serve_prepublish(
    listener: TcpListener,
    token: String,
    target: super::prepublish::Target,
) -> io::Result<()> {
    // 読取記録の置き場は使わないが、サーバーの型が持つので、一時ディレクトリの下に空で作る。
    // 対象のディレクトリには何も書かない。
    let scratch = std::env::temp_dir().join(format!("domaid-prepublish-{}", std::process::id()));
    let mut server = state(&listener, scratch, token, None, None, None)?;
    server.prepublish = Some(Arc::new(target));
    run(listener, server)
}

fn run(listener: TcpListener, server: Server) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(64)
        .build()?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let router = Router::new()
            .fallback(endpoint)
            .layer(middleware::from_fn_with_state(server.clone(), gate))
            .with_state(server);
        axum::serve(listener, router).await
    })
}
pub(super) fn connection(
    stream: TcpStream,
    data: &Path,
    token: &str,
    controller: Option<&Controller>,
    app: Option<&App>,
    login: Option<&super::login::Login>,
) -> io::Result<()> {
    let store = match &app {
        Some(app) => app.store.clone(),
        None => crate::understanding::Store::new(data.join("snapshots"))?,
    };
    let slow = Arc::new(tokio::sync::Semaphore::new(4));
    let server = Server {
        data: data.to_owned(),
        token: token.to_owned(),
        port: stream.local_addr()?.port(),
        controller: controller.cloned(),
        app: app.cloned(),
        login: login.cloned().map(Arc::new),
        store,
        jobs: super::jobs::Queue::new(slow.clone()),
        slow,
        logins: Arc::new(tokio::sync::Semaphore::new(LOGINS_AT_ONCE)),
        prepublish: None,
    };
    stream.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let stream = tokio::net::TcpStream::from_std(stream)?;
        let service =
            hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let server = server.clone();
                async move {
                    let request = request.map(Body::new);
                    let response = match admit(&server, request).await {
                        Ok(request) => handle(server, request).await,
                        Err(response) => *response,
                    };
                    Ok::<_, std::convert::Infallible>(response)
                }
            });
        hyper::server::conn::http1::Builder::new()
            .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
            .await
            .map_err(io::Error::other)
    })
}

#[cfg(test)]
mod tests {
    use super::slow;

    #[test]
    fn long_running_routes_are_queued_and_limited() {
        // コードをたどる往復は、取得と複数回のAIの呼び出しを含むので、受付と待ち合わせで回す。
        assert!(slow("POST", "/api/v1/agent/investigate"));
        assert!(slow("POST", "/api/v1/understand"));
        assert!(!slow("GET", "/api/v1/agent/investigate"));
        assert!(!slow("POST", "/api/v1/flow"));
    }
}
