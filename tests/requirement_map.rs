//! 要求の地図（No.043、docs/詳細設計/API設計/要求の地図.md）を HTTP で確かめる。
//!
//! 試験のサーバーは画面版（`call_app`）で、AIエージェントを設定しないので、ここで確かめるのは、AIエージェントへ送る前に決まる応答だけ。
//! AIエージェントを使う場合は `src/requirement_map.rs` の単体の試験で、偽のAIエージェントを立てて確かめる。
//! 事例を作る試験は、本物の PostgreSQL（`DOMAID_DATABASE_URL`）を使う。テストの ID は docs/テスト設計/要求の地図/ のもの。
mod support;
use serde_json::json;
use std::{fs, path::PathBuf};
use support::http::{call, call_app};

struct Data(PathBuf);
impl Data {
    fn new() -> Self {
        Self(
            domaid::recording::new_run_directory(
                &std::env::temp_dir().join("domaid-requirement-map-tests"),
            )
            .unwrap()
            .0,
        )
    }
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = walk(&self.0)
            .into_iter()
            .map(|p| p.strip_prefix(&self.0).unwrap().display().to_string())
            .collect();
        names.sort();
        names
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            }
            out.push(path);
        }
    }
    out
}

// spec: 043-V01
#[test]
fn the_document_id_is_required() {
    let data = Data::new();
    let reply = call_app(&data.0, "GET", "/api/v1/requirement-map", None);
    assert_eq!(reply.status, 400, "{}", reply.body);
}

// spec: 043-V03
#[test]
fn unknown_and_repeated_query_items_are_refused() {
    let data = Data::new();
    for path in [
        "/api/v1/requirement-map?document_id=abc&x=1",
        "/api/v1/requirement-map?document_id=abc&document_id=def",
    ] {
        let reply = call_app(&data.0, "GET", path, None);
        assert_eq!(reply.status, 400, "{path}: {}", reply.body);
    }
}

// spec: 043-E01
#[test]
fn without_an_agent_the_map_is_refused() {
    let data = Data::new();
    let reply = call_app(
        &data.0,
        "GET",
        "/api/v1/requirement-map?document_id=ipa-websecurity-7",
        None,
    );
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert!(
        reply.body["error"]
            .as_str()
            .unwrap()
            .contains("AIエージェントは設定されていません")
    );
}

// spec: 043-D01
#[test]
fn reading_the_map_changes_nothing() {
    let data = Data::new();
    let created = call(
        &data.0,
        "POST",
        "/api/v1/cases",
        Some(
            &json!({"title": "通知の確認", "id": "notice-001", "actor": "作成者", "reason": "新しい事例"}),
        ),
    );
    assert_eq!(created.status, 201, "{}", created.body);
    let id = created.body["case_id"].as_str().unwrap().to_owned();
    let before = data.files();
    let reply = call_app(
        &data.0,
        "GET",
        "/api/v1/requirement-map?document_id=ipa-websecurity-7",
        None,
    );
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(data.files(), before);
    let read = call(&data.0, "GET", &format!("/api/v1/cases/{id}/case"), None);
    assert_eq!(read.body["workspace"]["revision"], 1);
}
