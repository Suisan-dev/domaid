//! 事例の API（docs/詳細設計/API設計/事例.md、No.037〜）を HTTP で確かめる。
//!
//! 保存先は本物の PostgreSQL（`DOMAID_DATABASE_URL`）。データの保存先は試験ごとに一時ディレクトリを作る。
//! テストの ID は docs/テスト設計/事例/ のもの。
mod support;
use domaid::workspace;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, thread};
use support::http::{Reply, call};

/// 試験ごとのデータの保存先。終わったら消す。
struct Data(PathBuf);
impl Data {
    fn new() -> Self {
        Self(
            domaid::recording::new_run_directory(&std::env::temp_dir().join("domaid-cases-tests"))
                .unwrap()
                .0,
        )
    }
    /// `DATA_DIR/cases` の中の名前（一時的なディレクトリも含む）。
    fn entries(&self) -> Vec<String> {
        match fs::read_dir(workspace::cases_root(&self.0)) {
            Ok(entries) => entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => vec![],
        }
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create(data: &Data, body: &Value) -> Reply {
    call(&data.0, "POST", "/api/v1/cases", Some(body))
}

fn valid() -> Value {
    json!({"title": "通知の確認", "id": "notice-001", "actor": "作成者", "reason": "新しい事例"})
}

// spec: 037-N01
#[test]
fn a_case_is_created_with_its_first_revision_and_its_location() {
    let data = Data::new();
    let reply = create(&data, &valid());
    assert_eq!(reply.status, 201, "{}", reply.body);
    let id = reply.body["case_id"].as_str().unwrap();
    assert!(workspace::is_case_id(id), "{id}");
    let created = &reply.body["view"]["workspace"];
    assert_eq!(created["revision"], 1);
    assert_eq!(created["id"], "notice-001");
    assert_eq!(created["title"], "通知の確認");
    assert_eq!(
        reply.header("location"),
        Some(format!("/api/v1/cases/{id}/case").as_str())
    );
    assert!(
        workspace::cases_root(&data.0)
            .join(id)
            .join("case.json")
            .is_file()
    );
}

// spec: 037-N02
#[test]
fn the_inner_id_defaults_to_case() {
    let data = Data::new();
    let mut body = valid();
    body.as_object_mut().unwrap().remove("id");
    let reply = create(&data, &body);
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(reply.body["view"]["workspace"]["id"], "case");
}

// spec: 037-N03
#[test]
fn a_created_case_is_read_under_its_case_id() {
    let data = Data::new();
    let created = create(&data, &valid());
    let id = created.body["case_id"].as_str().unwrap();
    let read = call(&data.0, "GET", &format!("/api/v1/cases/{id}/case"), None);
    assert_eq!(read.status, 200, "{}", read.body);
    assert_eq!(read.body["workspace"]["revision"], 1);
    assert_eq!(read.body["workspace"]["title"], "通知の確認");
}

/// 拒まれる本文。どれも 400 で、事例を作らない（037-D02）。
fn assert_rejected(data: &Data, body: Value) {
    let reply = create(data, &body);
    assert_eq!(reply.status, 400, "{body}: {}", reply.body);
    assert!(reply.body["error"].is_string());
    assert!(data.entries().is_empty(), "{body}: {:?}", data.entries());
}

// spec: 037-V01 037-D02
#[test]
fn an_empty_title_is_rejected_without_a_case() {
    let data = Data::new();
    for title in ["", "   "] {
        let mut body = valid();
        body["title"] = title.into();
        assert_rejected(&data, body);
    }
}

// spec: 037-V02 037-D02
#[test]
fn an_empty_actor_or_reason_is_rejected_without_a_case() {
    let data = Data::new();
    for (key, value) in [("actor", ""), ("reason", "  ")] {
        let mut body = valid();
        body[key] = value.into();
        assert_rejected(&data, body);
    }
}

// spec: 037-V03 037-D02
#[test]
fn an_inner_id_outside_the_identifier_form_is_rejected() {
    let data = Data::new();
    for id in ["通知".to_owned(), "a/b".to_owned(), "a".repeat(129)] {
        let mut body = valid();
        body["id"] = id.into();
        assert_rejected(&data, body);
    }
}

// spec: 037-V04
#[test]
fn an_inner_id_of_exactly_128_characters_is_accepted() {
    let data = Data::new();
    let mut body = valid();
    body["id"] = "a".repeat(128).into();
    let reply = create(&data, &body);
    assert_eq!(reply.status, 201, "{}", reply.body);
}

// spec: 037-V05 037-D02
#[test]
fn templates_and_case_contents_are_not_accepted() {
    let data = Data::new();
    for (key, value) in [
        ("template", json!("general")),
        ("workspace", json!({"id": "x", "title": "持ち込み"})),
    ] {
        let mut body = valid();
        body[key] = value;
        assert_rejected(&data, body);
    }
}

// spec: 037-V06
#[test]
fn a_title_up_to_16384_bytes_is_accepted_and_one_more_byte_is_rejected() {
    let data = Data::new();
    let mut body = valid();
    body["title"] = "a".repeat(16_384).into();
    assert_eq!(create(&data, &body).status, 201);
    let other = Data::new();
    body["title"] = "a".repeat(16_385).into();
    assert_rejected(&other, body);
}

// spec: 037-B01
#[test]
fn the_same_request_twice_makes_two_cases() {
    let data = Data::new();
    let first = create(&data, &valid());
    let second = create(&data, &valid());
    assert_eq!((first.status, second.status), (201, 201));
    assert_ne!(first.body["case_id"], second.body["case_id"]);
    assert_eq!(workspace::case_ids(&data.0).unwrap().len(), 2);
}

// spec: 037-B02
#[test]
fn simultaneous_requests_get_distinct_case_ids() {
    let data = Data::new();
    let ids = thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| create(&data, &valid())))
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                let reply = handle.join().unwrap();
                assert_eq!(reply.status, 201, "{}", reply.body);
                reply.body["case_id"].as_str().unwrap().to_owned()
            })
            .collect::<std::collections::BTreeSet<_>>()
    });
    assert_eq!(ids.len(), 4);
    assert_eq!(workspace::case_ids(&data.0).unwrap().len(), 4);
}

// spec: 037-E01
#[test]
fn a_cases_root_that_cannot_be_made_fails_without_creating_anything() {
    let data = Data::new();
    let root = workspace::cases_root(&data.0);
    fs::write(&root, "ファイル").unwrap();
    let reply = create(&data, &valid());
    assert_eq!(reply.status, 500, "{}", reply.body);
    assert!(root.is_file());
    // 一時的なディレクトリ（.new-…）も作らない。
    let leftovers: Vec<_> = fs::read_dir(&data.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".new-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// spec: 037-B03
#[test]
fn input_errors_are_reported_before_the_cases_root_is_touched() {
    let data = Data::new();
    let root = workspace::cases_root(&data.0);
    fs::write(&root, "ファイル").unwrap();
    let mut body = valid();
    body["title"] = "".into();
    let reply = create(&data, &body);
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert!(root.is_file());
}

// spec: 037-D01
#[test]
fn the_history_records_who_created_the_case_and_why() {
    let data = Data::new();
    let reply = create(&data, &valid());
    let history = reply.body["view"]["workspace"]["history"]
        .as_array()
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["operation"], "initialize");
    assert_eq!(history[0]["actor"], "作成者");
    assert_eq!(history[0]["reason"], "新しい事例");
}
