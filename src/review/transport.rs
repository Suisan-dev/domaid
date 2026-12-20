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
fn authorize(request: &HttpRequest, server: &Server) -> Result<(), Rejection> {
    for name in [
        "host",
        "origin",
        "x-review-token",
        "content-type",
        "content-length",
    ] {
        if request.headers().get_all(name).iter().count() > 1 {
            return Err(Rejection(400, "HTTPヘッダーが重複しています"));
        }
    }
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
    if path.starts_with("/api/") && !path.starts_with("/api/v1/") {
        return Err(Rejection(
            410,
            "旧APIは廃止しました。/api/v1/を使用してください",
        ));
    }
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
    match authorize(&request, &server) {
        Ok(()) => next.run(request).await,
        Err(Rejection(status, message)) => failure(status, message),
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
fn route(
    server: &Server,
    method: &axum::http::Method,
    path: String,
) -> Result<(String, Option<PathBuf>), Box<Response>> {
    let (bare, query) = match path.split_once('?') {
        Some((bare, query)) => (bare.to_owned(), format!("?{query}")),
        None => (path.clone(), String::new()),
    };
    let directory = |id: &str| {
        workspace::case_directory(&server.data, id).map_err(|error| {
            let status = if error.kind() == io::ErrorKind::NotFound {
                404
            } else {
                400
            };
            Box::new(failure(status, &error.to_string()))
        })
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
        let ids = workspace::case_ids(&server.data)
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
async fn handle(server: Server, request: HttpRequest) -> Response {
    let asynchronous = request
        .headers()
        .get("prefer")
        .is_some_and(|v| v == "respond-async");
    let (parts, body) = request.into_parts();
    let body = match tokio::time::timeout(Duration::from_secs(3), to_bytes(body, MAX_BODY)).await {
        Ok(Ok(body)) => body.to_vec(),
        _ => return failure(400, "本文のサイズまたは待機上限を超えています"),
    };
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
    let (path, case) = match route(&server, &parts.method, path) {
        Ok(routed) => routed,
        Err(response) => return *response,
    };
    let request = Request {
        method: parts.method.to_string(),
        path,
        body,
    };
    let slow = slow(&request.method, &request.path);
    if let Some(id) = request
        .path
        .strip_prefix("/api/v1/jobs/")
        .and_then(|id| id.parse::<u64>().ok())
    {
        let result = match request.method.as_str() {
            "GET" => server.jobs.get(id),
            "DELETE" => server.jobs.cancel(id),
            _ => return failure(404, "この操作はありません"),
        };
        let mut response = Response::new(Body::empty());
        let _ = result_response(&mut response, result);
        return response;
    }
    if slow && asynchronous {
        let queue = server.jobs.clone();
        let result = queue.start(move || dispatch(&server, request, case.as_deref()));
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
        dispatch(&server, request, case.as_deref())
    })
    .await
    {
        Ok(response) => response,
        Err(_) => failure(500, "処理を完了できませんでした"),
    }
}
fn dispatch(server: &Server, request: Request, case: Option<&Path>) -> Response {
    let mut response = Response::new(Body::empty());
    match handle_request(
        request,
        &mut response,
        Place {
            data: &server.data,
            case,
        },
        &server.token,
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
                    let response = match authorize(&request, &server) {
                        Ok(()) => handle(server, request).await,
                        Err(Rejection(status, message)) => failure(status, message),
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
