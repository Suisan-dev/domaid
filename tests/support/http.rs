//! API を HTTP で1回だけ呼ぶ、結合の試験の補助。操作トークン `test-token` と同じ Origin を付ける。
use domaid::review;
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
};

/// 応答のステータス・ヘッダー・本文（JSON）。
pub struct Reply {
    pub status: u16,
    pub headers: String,
    pub body: Value,
}
impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// `data` をデータの保存先とする API サーバーに、要求を1回だけ送る。
pub fn call(data: &Path, method: &str, path: &str, body: Option<&Value>) -> Reply {
    send(data, method, path, body, review::handle_connection)
}

/// 画面版（AIエージェントは未設定）のサーバーに、要求を1回だけ送る。画面版にしかない経路の試験に使う。
#[allow(dead_code)]
pub fn call_app(data: &Path, method: &str, path: &str, body: Option<&Value>) -> Reply {
    send(
        data,
        method,
        path,
        body,
        review::handle_connection_plain_app,
    )
}

fn send(
    data: &Path,
    method: &str,
    path: &str,
    body: Option<&Value>,
    handle: fn(TcpStream, &Path, &str) -> std::io::Result<()>,
) -> Reply {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let data = data.to_owned();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        handle(stream, &data, "test-token").unwrap();
    });
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Review-Token: test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    server.join().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    Reply {
        status: head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        headers: head.to_owned(),
        body: serde_json::from_str(body).unwrap_or(Value::Null),
    }
}
