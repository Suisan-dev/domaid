//! 対象が送ったメールを、試験用ネットワークの中の受け口（Mailpit）から読む。
//!
//! 記録するのは、件数、宛先のアドレス、ヘッダーの名前、判定条件が指定した文字列があったかどうか。
//! 本文とヘッダーの値は記録しない（docs/understand-and-test.md の「対象が送ったメールの観測」）。
use crate::trial::{CheckMethod, Expectation, Observed, TrialCheck};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io, time::Duration};

/// 中身を読むメールの上限。これより多く届いた試行では、見つからなかったことを判定しない。
pub const MAX_MESSAGES: usize = 20;
const MAX_BODY: u64 = 1024 * 1024;

/// メールの受け口にするコンテナの指定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailSink {
    pub service: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailMessage {
    /// 宛先のアドレス（To・Cc・Bcc）。小文字にそろえる。
    pub recipients: Vec<String>,
    /// ヘッダーの名前。小文字にそろえる。値は持たない。
    pub header_names: Vec<String>,
    /// 判定条件が指定した文字列のうち、ヘッダーの値にあったもの。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header_hits: Vec<String>,
    /// 判定条件が指定した文字列のうち、本文にあったもの。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_hits: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailRead {
    pub performed: bool,
    /// 受け口に届いていたメールの件数。
    pub count: Option<u64>,
    /// 中身を読んだのが一部だけ（`MAX_MESSAGES` 通を超えて届いた）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    pub messages: Vec<MailMessage>,
    pub detail: String,
}

/// 判定条件の文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition<'a> {
    Count(u64),
    To(&'a str),
    Header(&'a str),
    Headers(&'a str),
    Body(&'a str),
}

pub fn condition(text: &str) -> Option<Condition<'_>> {
    let (key, value) = text.split_once('=')?;
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return None;
    }
    match key {
        "count" => {
            let digits = value.len() <= 4 && value.bytes().all(|b| b.is_ascii_digit());
            digits
                .then(|| value.parse().ok())
                .flatten()
                .map(Condition::Count)
        }
        "to" => Some(Condition::To(value)),
        "header" => crate::browser::attribute_name(value).then_some(Condition::Header(value)),
        "headers" => Some(Condition::Headers(value)),
        "body" => Some(Condition::Body(value)),
        _ => None,
    }
}

/// 文と期待の組み合わせが、判定できる形か。
pub fn accepts(text: &str, expect: Expectation) -> bool {
    let _ = (text, expect);
    true
}

/// 判定条件が指定した、ヘッダーの値と本文から探す文字列。
pub fn needles(checks: &[TrialCheck], test_value: &str) -> (Vec<String>, Vec<String>) {
    let (mut headers, mut body) = (BTreeSet::new(), BTreeSet::new());
    for check in checks.iter().filter(|c| c.method == CheckMethod::SentMail) {
        let text = crate::trial::substitute(check.text.as_deref().unwrap_or(""), test_value);
        match condition(&text) {
            Some(Condition::Headers(v)) => {
                headers.insert(v.to_owned());
            }
            Some(Condition::Body(v)) => {
                body.insert(v.to_owned());
            }
            _ => {}
        }
    }
    (headers.into_iter().collect(), body.into_iter().collect())
}

fn get(agent: &ureq::Agent, port: u16, path: &str) -> io::Result<serde_json::Value> {
    let mut response = agent
        .get(&format!("http://127.0.0.1:{port}{path}"))
        .call()
        .map_err(io::Error::other)?;
    if response.status().as_u16() != 200 {
        return Err(io::Error::other(format!(
            "受け口が状態 {} を返しました",
            response.status().as_u16()
        )));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(io::Error::other)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn addresses(message: &serde_json::Value) -> Vec<String> {
    let mut found = BTreeSet::new();
    for field in ["To", "Cc", "Bcc"] {
        for address in message[field].as_array().into_iter().flatten() {
            if let Some(a) = address["Address"].as_str().filter(|a| a.len() <= 320) {
                found.insert(a.to_ascii_lowercase());
            }
        }
    }
    found.into_iter().take(100).collect()
}

/// 受け口の API（ホストの `port`）から、届いたメールを読む。
pub fn read(port: u16, header_needles: &[String], body_needles: &[String]) -> MailRead {
    let _ = (port, header_needles, body_needles);
    MailRead::default()
}

/// 読んだ記録と判定条件を照合する。`text` は試験値を置き換えた後の文。
pub fn judge(read: Option<&MailRead>, expect: Expectation, text: &str) -> (Observed, String) {
    let _ = (read, expect, text);
    (Observed::NotObserved, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// 受け口の API の代わりに、決めた応答を返すサーバー。届いたパスごとに応答を返し、`requests` 回で終わる。
    fn fake_sink(
        routes: Vec<(&'static str, u16, String)>,
        requests: usize,
    ) -> (u16, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            let mut served = 0;
            while served < requests && std::time::Instant::now() < until {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut buffer = [0u8; 4096];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("");
                let (status, body) = routes
                    .iter()
                    .find(|(route, _, _)| path.starts_with(route))
                    .map(|(_, status, body)| (*status, body.clone()))
                    .unwrap_or((404, "{}".into()));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                served += 1;
            }
        });
        (port, server)
    }

    fn summary(ids: &[&str], total: u64) -> String {
        serde_json::json!({"total": total, "messages": ids.iter().map(|id| serde_json::json!({"ID": id})).collect::<Vec<_>>()}).to_string()
    }

    /// 架空のメール2通。1通目は宛先・ヘッダー・本文に目印があり、2通目には無い。
    fn two_messages() -> MailRead {
        let routes = vec![
            ("/api/v1/messages", 200, summary(&["a1", "b2"], 2)),
            ("/api/v1/message/a1/headers", 200, serde_json::json!({"Subject": ["EEL-SUBJECT-1"], "X-Trace": ["EEL-HEADER-MARK"], "To": ["Taro <Taro@Example.Invalid>"]}).to_string()),
            ("/api/v1/message/a1", 200, serde_json::json!({"To": [{"Address": "Taro@Example.Invalid", "Name": "Taro"}], "Cc": [], "Bcc": [{"Address": "audit@example.invalid"}], "Text": "本文 EEL-BODY-MARK と EEL-UNASKED-BODY", "HTML": ""}).to_string()),
            ("/api/v1/message/b2/headers", 200, serde_json::json!({"Subject": ["別の件名 EEL-UNASKED-HEADER"]}).to_string()),
            ("/api/v1/message/b2", 200, serde_json::json!({"To": [{"Address": "hanako@example.invalid"}], "Text": "別の本文", "HTML": "<p>別の本文</p>"}).to_string()),
        ];
        let (port, server) = fake_sink(routes, 5);
        let read = read(
            port,
            &["EEL-HEADER-MARK".into(), "EEL-NOT-THERE".into()],
            &["EEL-BODY-MARK".into(), "EEL-NOT-THERE".into()],
        );
        server.join().unwrap();
        read
    }

    fn observed(read: &MailRead, expect: Expectation, text: &str) -> Observed {
        judge(Some(read), expect, text).0
    }

    // spec: 007-B12
    #[test]
    fn the_number_of_messages_is_judged() {
        let (port, server) = fake_sink(
            vec![
                ("/api/v1/messages", 200, summary(&["a1"], 1)),
                ("/api/v1/message/a1/headers", 200, "{}".into()),
                ("/api/v1/message/a1", 200, "{}".into()),
            ],
            3,
        );
        let read = read(port, &[], &[]);
        server.join().unwrap();
        assert!(read.performed, "{}", read.detail);
        assert_eq!(
            observed(&read, Expectation::Equal, "count=1"),
            Observed::Pass
        );
        assert_eq!(
            observed(&read, Expectation::NotEqual, "count=1"),
            Observed::Fail
        );
        assert_eq!(
            observed(&read, Expectation::Equal, "count=0"),
            Observed::Fail
        );
        assert_eq!(
            observed(&read, Expectation::NotEqual, "count=0"),
            Observed::Pass
        );
    }

    // spec: 007-B13
    #[test]
    fn recipients_header_names_and_asked_strings_are_judged() {
        let read = two_messages();
        assert!(read.performed, "{}", read.detail);
        for (text, there) in [
            ("to=taro@example.invalid", true),
            ("to=AUDIT@example.invalid", true),
            ("to=nobody@example.invalid", false),
            ("header=x-trace", true),
            ("header=X-Trace", true),
            ("header=bcc", false),
            ("headers=EEL-HEADER-MARK", true),
            ("headers=EEL-NOT-THERE", false),
            ("body=EEL-BODY-MARK", true),
            ("body=EEL-NOT-THERE", false),
        ] {
            let (yes, no) = if there {
                (Observed::Pass, Observed::Fail)
            } else {
                (Observed::Fail, Observed::Pass)
            };
            assert_eq!(observed(&read, Expectation::Contains, text), yes, "{text}");
            assert_eq!(
                observed(&read, Expectation::NotContains, text),
                no,
                "{text}"
            );
        }
    }

    // spec: 007-B14
    #[test]
    fn no_message_does_not_satisfy_a_condition_on_the_contents() {
        let (port, server) = fake_sink(vec![("/api/v1/messages", 200, summary(&[], 0))], 1);
        let read = read(port, &["EEL-HEADER-MARK".into()], &["EEL-BODY-MARK".into()]);
        server.join().unwrap();
        assert!(read.performed, "{}", read.detail);
        assert_eq!(
            observed(&read, Expectation::Equal, "count=0"),
            Observed::Pass
        );
        for text in [
            "to=evil@example.invalid",
            "header=bcc",
            "headers=EEL-HEADER-MARK",
            "body=EEL-BODY-MARK",
        ] {
            for expect in [Expectation::NotContains, Expectation::Contains] {
                assert_eq!(
                    observed(&read, expect, text),
                    Observed::NotObserved,
                    "{text}"
                );
            }
        }
    }

    // spec: 007-B15
    #[test]
    fn more_messages_than_the_limit_leave_absence_undetermined() {
        let read = MailRead {
            performed: true,
            count: Some(MAX_MESSAGES as u64 + 1),
            truncated: true,
            messages: vec![MailMessage {
                recipients: vec!["taro@example.invalid".into()],
                ..MailMessage::default()
            }],
            detail: String::new(),
        };
        assert_eq!(
            observed(&read, Expectation::Equal, "count=21"),
            Observed::Pass
        );
        assert_eq!(
            observed(&read, Expectation::Contains, "to=taro@example.invalid"),
            Observed::Pass
        );
        for expect in [Expectation::NotContains, Expectation::Contains] {
            assert_eq!(
                observed(&read, expect, "to=nobody@example.invalid"),
                Observed::NotObserved
            );
        }
    }

    // spec: 007-E01
    #[test]
    fn an_unreadable_sink_is_not_observed() {
        // 応答しない受け口（閉じたポート）。
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let mut reads = vec![read(closed, &[], &[])];
        // JSON でない応答、エラーの状態、形の違う応答、途中のメールだけ読めない。
        for (routes, requests) in [
            (vec![("/api/v1/messages", 200, "<html>".to_string())], 1),
            (vec![("/api/v1/messages", 500, "{}".to_string())], 1),
            (
                vec![("/api/v1/messages", 200, "{\"messages\":[]}".to_string())],
                1,
            ),
            (vec![("/api/v1/messages", 200, summary(&["a1"], 1))], 2),
        ] {
            let (port, server) = fake_sink(routes, requests);
            reads.push(read(port, &[], &[]));
            server.join().unwrap();
        }
        for read in &reads {
            assert!(!read.performed && read.count.is_none() && read.messages.is_empty());
            assert!(read.detail.contains("読めなかった"), "{}", read.detail);
            assert_eq!(
                observed(read, Expectation::Equal, "count=0"),
                Observed::NotObserved
            );
            assert_eq!(
                observed(read, Expectation::NotContains, "header=bcc"),
                Observed::NotObserved
            );
        }
        assert_eq!(
            judge(None, Expectation::Equal, "count=0").0,
            Observed::NotObserved
        );
    }

    // spec: 007-S01
    #[test]
    fn bodies_and_header_values_are_not_recorded() {
        let read = two_messages();
        let recorded = serde_json::to_string(&read).unwrap();
        for unasked in [
            "EEL-UNASKED-BODY",
            "EEL-UNASKED-HEADER",
            "EEL-SUBJECT-1",
            "別の本文",
            "Taro <",
        ] {
            assert!(!recorded.contains(unasked), "{unasked} が記録に残っている");
        }
        // 判定条件が指定した文字列は、あったものだけが残る。
        assert_eq!(read.messages[0].header_hits, vec!["EEL-HEADER-MARK"]);
        assert_eq!(read.messages[0].body_hits, vec!["EEL-BODY-MARK"]);
        assert!(read.messages[1].header_hits.is_empty() && read.messages[1].body_hits.is_empty());
        assert!(!recorded.contains("EEL-NOT-THERE"));
        assert_eq!(
            read.messages[0].header_names,
            vec!["subject", "to", "x-trace"]
        );
    }
}
