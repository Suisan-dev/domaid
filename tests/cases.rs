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

// ---- No.038 事例の一覧 ----

fn list(data: &Data, query: &str) -> Reply {
    call(&data.0, "GET", &format!("/api/v1/cases{query}"), None)
}

/// 名前を変えて事例を作り、事例IDを返す。
fn create_titled(data: &Data, title: &str) -> String {
    let mut body = valid();
    body["title"] = title.into();
    let reply = create(data, &body);
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.body["case_id"].as_str().unwrap().to_owned()
}

fn ids_of(reply: &Reply) -> Vec<String> {
    reply.body["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["case_id"].as_str().unwrap().to_owned())
        .collect()
}

/// `YYYY-MM-DDTHH:MM:SS.ffffffZ` の形か（数字の位置と区切りの文字を見る）。
fn assert_rfc3339_utc(text: &str) {
    let ok = text.len() == 27
        && text.char_indices().all(|(i, c)| match i {
            4 | 7 => c == '-',
            10 => c == 'T',
            13 | 16 => c == ':',
            19 => c == '.',
            26 => c == 'Z',
            _ => c.is_ascii_digit(),
        });
    assert!(ok, "{text}");
}

// spec: 038-N01
#[test]
fn an_empty_data_directory_lists_nothing() {
    let data = Data::new();
    let reply = list(&data, "");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.body["cases"], json!([]));
    assert_eq!(reply.body["next"], Value::Null);
}

// spec: 038-N02
#[test]
fn cases_are_listed_newest_first_with_their_summary() {
    let data = Data::new();
    let older = create_titled(&data, "先に作った事例");
    let newer = create_titled(&data, "後に作った事例");
    let reply = list(&data, "");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(ids_of(&reply), [newer.clone(), older]);
    for (case, title) in reply.body["cases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["後に作った事例", "先に作った事例"])
    {
        assert_eq!(case["id"], "notice-001");
        assert_eq!(case["title"], title);
        assert_eq!(case["revision"], 1);
        assert_rfc3339_utc(case["updated_at"].as_str().unwrap());
    }
    assert_eq!(reply.body["next"], Value::Null);
}

// spec: 038-N03
#[test]
fn an_updated_case_moves_to_the_top() {
    let data = Data::new();
    let older = create_titled(&data, "先に作った事例");
    let newer = create_titled(&data, "後に作った事例");
    let change = json!({"expected_revision": 1, "actor": "作成者", "reason": "版を足す",
        "action": {"op": "set_context", "key": "environment", "value": "test"}});
    let changed = call(
        &data.0,
        "POST",
        &format!("/api/v1/cases/{older}/change"),
        Some(&change),
    );
    assert_eq!(changed.status, 200, "{}", changed.body);
    let reply = list(&data, "");
    assert_eq!(ids_of(&reply), [older, newer]);
    let cases = reply.body["cases"].as_array().unwrap();
    assert_eq!(cases[0]["revision"], 2);
    assert!(cases[0]["updated_at"].as_str().unwrap() > cases[1]["updated_at"].as_str().unwrap());
}

// spec: 038-N04
#[test]
fn pages_follow_next_until_every_case_appears_once() {
    let data = Data::new();
    for i in 0..5 {
        create_titled(&data, &format!("事例{i}"));
    }
    let all = ids_of(&list(&data, ""));
    assert_eq!(all.len(), 5);
    let mut seen = vec![];
    let mut sizes = vec![];
    let mut query = "?limit=2".to_owned();
    loop {
        let reply = list(&data, &query);
        assert_eq!(reply.status, 200, "{}", reply.body);
        let page = ids_of(&reply);
        sizes.push(page.len());
        seen.extend(page);
        match reply.body["next"].as_str() {
            Some(next) => query = format!("?limit=2&after={next}"),
            None => break,
        }
    }
    assert_eq!(sizes, [2, 2, 1]);
    assert_eq!(seen, all);
}

// spec: 038-N05
#[test]
fn cases_saved_at_the_same_time_are_ordered_by_case_id_descending() {
    let data = Data::new();
    let a = create_titled(&data, "事例A");
    let b = create_titled(&data, "事例B");
    let url = std::env::var("DOMAID_DATABASE_URL").unwrap();
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    client
        .execute(
            "UPDATE domaid.case_revisions SET committed_at = '2026-01-01T00:00:00Z'
             WHERE case_id = ANY($1::text[]::uuid[])",
            &[&vec![a.clone(), b.clone()]],
        )
        .unwrap();
    let mut seen = vec![];
    let mut query = "?limit=1".to_owned();
    loop {
        let reply = list(&data, &query);
        assert_eq!(reply.status, 200, "{}", reply.body);
        seen.extend(ids_of(&reply));
        match reply.body["next"].as_str() {
            Some(next) => query = format!("?limit=1&after={next}"),
            None => break,
        }
    }
    let mut expected = vec![a, b];
    expected.sort();
    expected.reverse();
    assert_eq!(seen, expected);
}

// spec: 038-V01
#[test]
fn a_limit_outside_1_to_200_is_rejected() {
    let data = Data::new();
    create_titled(&data, "事例");
    for limit in ["0", "201", "abc", "-1"] {
        let reply = list(&data, &format!("?limit={limit}"));
        assert_eq!(reply.status, 400, "{limit}: {}", reply.body);
    }
}

// spec: 038-V02
#[test]
fn a_limit_of_1_or_200_is_accepted() {
    let data = Data::new();
    create_titled(&data, "事例");
    let one = list(&data, "?limit=1");
    assert_eq!(one.status, 200, "{}", one.body);
    assert_eq!(ids_of(&one).len(), 1);
    assert_eq!(one.body["next"], Value::Null);
    assert_eq!(list(&data, "?limit=200").status, 200);
}

// spec: 038-V03
#[test]
fn an_unreadable_after_is_rejected() {
    let data = Data::new();
    create_titled(&data, "事例");
    for after in ["x", "1.not-a-case"] {
        let reply = list(&data, &format!("?after={after}"));
        assert_eq!(reply.status, 400, "{after}: {}", reply.body);
    }
}

// spec: 038-V04
#[test]
fn an_unknown_query_item_is_rejected() {
    let data = Data::new();
    create_titled(&data, "事例");
    assert_eq!(list(&data, "?offset=1").status, 400);
}

// spec: 038-V05
#[test]
fn a_repeated_or_empty_query_item_is_rejected() {
    let data = Data::new();
    create_titled(&data, "事例");
    for query in ["?limit=1&limit=2", "?limit=", "?after="] {
        let reply = list(&data, query);
        assert_eq!(reply.status, 400, "{query}: {}", reply.body);
    }
}

// spec: 038-V06
#[test]
fn a_percent_encoded_query_is_rejected() {
    let data = Data::new();
    create_titled(&data, "事例");
    for query in ["?%6Cimit=1", "?limit=%35"] {
        let reply = list(&data, query);
        assert_eq!(reply.status, 400, "{query}: {}", reply.body);
    }
}

// spec: 038-B01
#[test]
fn only_cases_under_the_data_directory_with_revisions_are_listed() {
    let data = Data::new();
    let listed = create_titled(&data, "一覧に出る事例");
    // DATA_DIR/cases の外に CLI と同じ方法で作った事例。
    workspace::initialize(
        &data.0.join("outside"),
        workspace::empty_workspace("outside".into(), "外の事例".into()),
        "作成者",
        "外に作る",
    )
    .unwrap();
    let root = workspace::cases_root(&data.0);
    // case.json の無いディレクトリ。
    fs::create_dir(root.join("00000000-0000-4000-8000-000000000001")).unwrap();
    // case.json はあるが、その事例IDの版が PostgreSQL に無いディレクトリ。
    let missing = "00000000-0000-4000-8000-000000000002";
    fs::create_dir(root.join(missing)).unwrap();
    fs::write(
        root.join(missing).join("case.json"),
        json!({"schema_version": 1, "case_id": missing}).to_string(),
    )
    .unwrap();
    let reply = list(&data, "");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(ids_of(&reply), [listed]);
}

// spec: 038-B02
#[test]
fn a_directory_whose_name_differs_from_its_case_file_is_not_listed() {
    let data = Data::new();
    let id = create_titled(&data, "元の事例");
    let root = workspace::cases_root(&data.0);
    let copy = root.join("00000000-0000-4000-8000-000000000003");
    fs::create_dir(&copy).unwrap();
    fs::copy(root.join(&id).join("case.json"), copy.join("case.json")).unwrap();
    let reply = list(&data, "");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(ids_of(&reply), [id]);
}

// spec: 038-D01
#[test]
fn listing_does_not_change_a_case() {
    let data = Data::new();
    let id = create_titled(&data, "事例");
    for _ in 0..2 {
        assert_eq!(list(&data, "").status, 200);
    }
    let read = call(&data.0, "GET", &format!("/api/v1/cases/{id}/case"), None);
    assert_eq!(read.body["workspace"]["revision"], 1);
}
