//! 要求の地図（No.043）。AIエージェントが持つ文書の要求の一覧を読み、要求ごとの確かめ方の区分を、
//! domaid の観測の種類と故障の一覧から決める。区分は AI の値ではなく、ここで決める。
//! 設計：docs/詳細設計/API設計/要求の地図.md、方針は docs/詳細設計/要求の地図.md。
use crate::{agent, error::invalid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;

/// 確かめ方の区分（D-007）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// domaid で動かして観測し、判定条件と照合できる。
    Test,
    /// コードや、宣言された構成との突き合わせで確かめる。
    Examine,
    /// 人の申告、文書や体制で確かめる。
    Interview,
    /// 動かせば確かめられるが、domaid がその観測の種類か故障をまだ扱えない。
    Outside,
}

/// 動かさずに確かめるときの確かめ方（AIエージェントの `confirm_by`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmBy {
    Code,
    Declaration,
    Interview,
}

/// 区分を決めた結果。基盤の外なら、足りない観測の種類と故障を持つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub category: Category,
    pub missing_observation: Option<String>,
    pub missing_fault: Option<String>,
    pub reason: Option<String>,
}

/// 区分を決める（要求の地図.md#区分の決め方）。
pub fn classify(
    _observation: Option<&str>,
    _needed_fault: Option<&str>,
    _confirm_by: Option<ConfirmBy>,
) -> Classified {
    unimplemented!()
}

/// クエリから `document_id` を読み、AIエージェントから要求の一覧を読んで地図を返す。
pub fn read(_config: Option<&agent::Config>, _query: &str) -> io::Result<Value> {
    Err(io::Error::other("未実装"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trial::TrialFault;
    use serde_json::json;
    use std::io::{Read, Write};

    const TOKEN: &str = "synthetic-agent-token-0123";

    /// 1回だけ応答する偽のAIエージェント。届いた要求の先頭の部分（行とヘッダー）を返す。
    fn fake_agent(status: u16, body: Value) -> (agent::Config, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            // 要求が来なければ5秒で待つのをやめる（呼ばなかった試験を止めないため）。
            let started = std::time::Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if started.elapsed() < std::time::Duration::from_secs(5) => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => return String::new(),
                }
            };
            stream.set_nonblocking(false).unwrap();
            let mut request = [0u8; 8192];
            let n = stream.read(&mut request).unwrap();
            let text = body.to_string();
            let reason = if status == 200 { "OK" } else { "Error" };
            write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
            String::from_utf8_lossy(&request[..n]).into_owned()
        });
        (config(&format!("http://127.0.0.1:{port}")), server)
    }

    fn config(url: &str) -> agent::Config {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("domaid-requirement-map-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("token");
        std::fs::write(&token, TOKEN).unwrap();
        agent::Config::new(url, token).unwrap()
    }

    fn requirement(
        id: &str,
        observation: Value,
        fault: Value,
        confirm_by: Value,
        reviewed: bool,
    ) -> Value {
        json!({
            "id": id,
            "text": format!("架空の要求 {id}"),
            "citation": {"document": "架空の文書", "page": "1", "sha256": "a".repeat(64)},
            "observation": observation,
            "needed_fault": fault,
            "confirm_by": confirm_by,
            "reviewed": reviewed,
            "note": null
        })
    }

    /// デシジョンテーブルの1〜9に当たる要求を1件ずつ持つ一覧。1の要求だけ未確認。
    fn nine(stale: bool) -> Value {
        let n = Value::Null;
        json!({
            "document_id": "synthetic-doc",
            "source_id": "synthetic",
            "document": "架空の文書",
            "version": null,
            "domain": "common",
            "sha256": "a".repeat(64),
            "current_sha256": "a".repeat(64),
            "stale": stale,
            "counts": {"total": 9, "reviewed": 8},
            "requirements": [
                requirement("r1", json!("database_rows"), json!("relay_cut"), n.clone(), false),
                requirement("r2", json!("database_rows"), json!("process_kill"), n.clone(), true),
                requirement("r3", json!("code_inspection"), n.clone(), n.clone(), true),
                requirement("r4", json!("screen_structure"), n.clone(), n.clone(), true),
                requirement("r5", json!("network_payload"), n.clone(), n.clone(), true),
                requirement("r6", json!("brand_new_kind"), n.clone(), n.clone(), true),
                requirement("r7", n.clone(), n.clone(), json!("code"), true),
                requirement("r8", n.clone(), n.clone(), json!("declaration"), true),
                requirement("r9", n.clone(), n.clone(), json!("interview"), true),
            ]
        })
    }

    fn query() -> &'static str {
        "document_id=synthetic-doc"
    }

    // spec: 043-N01
    #[test]
    fn each_requirement_gets_the_category_of_the_decision_table() {
        let (config, server) = fake_agent(200, nine(false));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        let categories: Vec<&str> = map["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["category"].as_str().unwrap())
            .collect();
        assert_eq!(
            categories,
            [
                "test",
                "outside",
                "examine",
                "outside",
                "outside",
                "outside",
                "examine",
                "examine",
                "interview"
            ]
        );
        assert_eq!(
            map["totals"],
            json!({"test": 1, "examine": 3, "interview": 1, "outside": 4, "unreviewed": 1})
        );
        assert_eq!(map["document_id"], "synthetic-doc");
        assert_eq!(map["source_id"], "synthetic");
        assert_eq!(map["document"], "架空の文書");
        assert_eq!(map["sha256"], "a".repeat(64));
        assert_eq!(map["stale"], false);
    }

    // spec: 043-N02
    #[test]
    fn a_stale_list_is_still_mapped_and_marked() {
        let (config, server) = fake_agent(200, nine(true));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(map["stale"], true);
        assert_eq!(map["totals"]["outside"], 4);
    }

    // spec: 043-N03
    #[test]
    fn an_empty_list_gives_zero_totals() {
        let mut list = nine(false);
        list["requirements"] = json!([]);
        let (config, server) = fake_agent(200, list);
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(map["requirements"], json!([]));
        assert_eq!(
            map["totals"],
            json!({"test": 0, "examine": 0, "interview": 0, "outside": 0, "unreviewed": 0})
        );
    }

    // spec: 043-N04
    #[test]
    fn the_map_records_the_version_and_the_faults_it_could_inject() {
        let (config, server) = fake_agent(200, nine(false));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(map["domaid_version"], env!("CARGO_PKG_VERSION"));
        let faults: Vec<&str> = map["faults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap())
            .collect();
        assert!(faults.contains(&"relay_cut"));
        assert!(!faults.contains(&"normal") && !faults.contains(&"skip_state_read"));
    }

    // spec: 043-N05
    #[test]
    fn the_share_separates_ai_sorting_from_reviewed_requirements() {
        let (config, server) = fake_agent(200, nine(false));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(
            map["share"]["all"],
            json!({"test": 1, "denominator": 5, "ratio": 0.2})
        );
        assert_eq!(
            map["share"]["reviewed"],
            json!({"test": 0, "denominator": 4, "ratio": 0.0})
        );
        let mut list = nine(false);
        list["requirements"] = json!([requirement(
            "r7",
            Value::Null,
            Value::Null,
            json!("code"),
            true
        )]);
        let (config, server) = fake_agent(200, list);
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(map["share"]["all"]["ratio"], Value::Null);
    }

    // spec: 043-V02
    #[test]
    fn malformed_document_ids_are_refused_before_sending() {
        // 閉じた接続先。送っていれば「接続できません」になる。
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let config = config(&format!("http://127.0.0.1:{closed}"));
        let long = format!("document_id={}", "a".repeat(65));
        for query in [
            "document_id=../x",
            "document_id=A",
            "document_id=",
            long.as_str(),
            "",
        ] {
            let error = read(Some(&config), query).unwrap_err();
            assert_eq!(
                error.kind(),
                io::ErrorKind::InvalidInput,
                "{query}: {error}"
            );
        }
    }

    // spec: 043-V04
    #[test]
    fn malformed_agent_answers_are_refused_whole() {
        let n = Value::Null;
        let cases = [
            json!([requirement(
                "x",
                json!("database_rows"),
                n.clone(),
                json!("code"),
                true
            )]),
            json!([requirement("x", n.clone(), n.clone(), n.clone(), true)]),
            json!({"not": "an array"}),
            json!([requirement("x", n.clone(), n.clone(), json!("guess"), true)]),
        ];
        for requirements in cases {
            let mut list = nine(false);
            list["requirements"] = requirements;
            let (config, server) = fake_agent(200, list);
            let error = read(Some(&config), query()).unwrap_err();
            server.join().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::Other, "{error}");
            assert!(error.to_string().contains("応答の形が不正"), "{error}");
        }
    }

    // spec: 043-B01
    #[test]
    fn a_judged_observation_with_an_injectable_fault_is_tested() {
        assert_eq!(
            classify(Some("database_rows"), Some("relay_cut"), None).category,
            Category::Test
        );
        assert_eq!(
            classify(Some("database_rows"), None, None).category,
            Category::Test
        );
    }

    // spec: 043-B02
    #[test]
    fn a_fault_domaid_cannot_inject_puts_the_requirement_outside() {
        let c = classify(Some("database_rows"), Some("process_kill"), None);
        assert_eq!(c.category, Category::Outside);
        assert_eq!(c.missing_fault.as_deref(), Some("process_kill"));
        assert_eq!(c.missing_observation, None);
    }

    // spec: 043-B03
    #[test]
    fn observations_domaid_cannot_judge_put_the_requirement_outside() {
        for kind in ["network_payload", "brand_new_kind", "screen_structure"] {
            let c = classify(Some(kind), None, None);
            assert_eq!(c.category, Category::Outside, "{kind}");
            assert_eq!(c.missing_observation.as_deref(), Some(kind));
        }
    }

    // spec: 043-B04
    #[test]
    fn code_inspection_is_examined() {
        assert_eq!(
            classify(Some("code_inspection"), None, None).category,
            Category::Examine
        );
        assert_eq!(
            classify(None, None, Some(ConfirmBy::Code)).category,
            Category::Examine
        );
    }

    // spec: 043-B05
    #[test]
    fn declarations_are_examined_but_not_judged_until_261() {
        let c = classify(None, None, Some(ConfirmBy::Declaration));
        assert_eq!(c.category, Category::Examine);
        assert!(c.reason.as_deref().unwrap().contains("#261"));
        assert_eq!(
            classify(None, None, Some(ConfirmBy::Interview)).category,
            Category::Interview
        );
    }

    // spec: 043-B06
    #[test]
    fn outside_reasons_count_each_missing_thing() {
        let n = Value::Null;
        let mut list = nine(false);
        list["requirements"] = json!([
            requirement(
                "a",
                json!("database_rows"),
                json!("process_kill"),
                n.clone(),
                true
            ),
            requirement(
                "b",
                json!("stored_file"),
                json!("process_kill"),
                n.clone(),
                true
            ),
            requirement("c", json!("network_payload"), n.clone(), n.clone(), true),
        ]);
        let (config, server) = fake_agent(200, list);
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        assert_eq!(
            map["outside_reasons"],
            json!({"observations": {"network_payload": 1}, "faults": {"process_kill": 2}})
        );
    }

    // spec: 043-E02
    #[test]
    fn a_404_from_the_agent_is_not_found() {
        let (config, server) = fake_agent(
            404,
            json!({"detail": "この文書の要求の一覧はまだありません: synthetic-doc"}),
        );
        let error = read(Some(&config), query()).unwrap_err();
        server.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("まだありません"));
    }

    // spec: 043-E03
    #[test]
    fn agent_failures_are_internal_errors() {
        let (agent, server) = fake_agent(500, json!({"detail": "壊れた一覧"}));
        let error = read(Some(&agent), query()).unwrap_err();
        server.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let error = read(
            Some(&config(&format!("http://127.0.0.1:{closed}"))),
            query(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(error.to_string().contains("接続できません"));
    }

    // spec: 043-S01
    #[test]
    fn only_the_document_id_is_sent() {
        let (config, server) = fake_agent(200, nine(false));
        read(Some(&config), query()).unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /v1/requirements/synthetic-doc HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(request.to_ascii_lowercase().contains(&format!(
            "x-domaid-ai-token: {}",
            TOKEN.to_ascii_lowercase()
        )));
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(body.is_empty());
    }

    // spec: 043-S02
    #[test]
    fn the_shared_token_never_appears_in_errors() {
        let (config, server) = fake_agent(500, json!({"detail": format!("token was {TOKEN}")}));
        let error = read(Some(&config), query()).unwrap_err();
        server.join().unwrap();
        assert!(!error.to_string().contains(TOKEN));
    }

    #[test]
    fn all_faults_are_listed() {
        // 種類を足したのに TrialFault::ALL に足し忘れると、この match がコンパイルできない。
        for fault in TrialFault::ALL {
            match fault {
                TrialFault::Normal
                | TrialFault::StorageReadOnly
                | TrialFault::StorageIsDirectory
                | TrialFault::SkipStateRead
                | TrialFault::NetworkUnavailable
                | TrialFault::StorageDirectoryReadOnly
                | TrialFault::ServerNotStarted
                | TrialFault::DatabaseStopped
                | TrialFault::DatabaseUnreachable
                | TrialFault::VolumeReadOnly
                | TrialFault::HttpRejected
                | TrialFault::RelayCut => {}
            }
        }
        let distinct: std::collections::BTreeSet<_> =
            TrialFault::ALL.iter().map(|f| format!("{f:?}")).collect();
        assert_eq!(distinct.len(), TrialFault::ALL.len());
    }
}
