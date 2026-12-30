//! 要求の地図（No.043）。AIエージェントが持つ文書の要求の一覧を読み、要求ごとの確かめ方の区分を、
//! domaid の観測の種類と故障の一覧から決める。区分は AI の値ではなく、ここで決める。
//! 設計：docs/詳細設計/API設計/要求の地図.md、方針は docs/詳細設計/要求の地図.md。
use crate::{
    agent,
    coverage::{ObservationKind, Support},
    error::invalid,
    trial::TrialFault,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io};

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

/// 区分を決める（要求の地図.md#区分の決め方）。上から当てはまったものにする。
pub fn classify(
    observation: Option<&str>,
    needed_fault: Option<&str>,
    confirm_by: Option<ConfirmBy>,
) -> Classified {
    let outcome = |category, missing_observation: Option<&str>, missing_fault: Option<&str>| {
        let mut reasons = vec![];
        if let Some(kind) = missing_observation {
            reasons.push(format!("domaid が判定に使えない観測の種類: {kind}"));
        }
        if let Some(fault) = missing_fault {
            reasons.push(format!("domaid が起こせない故障: {fault}"));
        }
        Classified {
            category,
            missing_observation: missing_observation.map(str::to_owned),
            missing_fault: missing_fault.map(str::to_owned),
            reason: (!reasons.is_empty()).then(|| reasons.join("。")),
        }
    };
    let Some(observation) = observation else {
        return match confirm_by {
            Some(ConfirmBy::Interview) => outcome(Category::Interview, None, None),
            Some(ConfirmBy::Declaration) => Classified {
                // D-010：#261 ができるまで、宣言との突き合わせは判定しない。
                reason: Some("宣言との突き合わせは、#261 ができるまで domaid は判定しない".into()),
                ..outcome(Category::Examine, None, None)
            },
            Some(ConfirmBy::Code) | None => outcome(Category::Examine, None, None),
        };
    };
    let fault_missing = needed_fault.filter(|f| !injectable(f));
    match kind_of(observation).map(ObservationKind::support) {
        Some(Support::Judged) => match fault_missing {
            None => outcome(Category::Test, None, None),
            Some(fault) => outcome(Category::Outside, None, Some(fault)),
        },
        Some(Support::Inference) => outcome(Category::Examine, None, None),
        // 記録だけ（RecordedOnly）・観測できない・知らない種類は基盤の外（【設計判断】要求の地図.md#区分の決め方）。
        _ => outcome(Category::Outside, Some(observation), fault_missing),
    }
}

fn kind_of(name: &str) -> Option<ObservationKind> {
    serde_json::from_value(Value::String(name.to_owned())).ok()
}

/// domaid が対象に起こせる故障。故障なし（`normal`）と、基盤の側の観測を止める `skip_state_read` は入れない。
fn injectable_faults() -> Vec<TrialFault> {
    TrialFault::ALL
        .into_iter()
        .filter(|f| !matches!(f, TrialFault::Normal | TrialFault::SkipStateRead))
        .collect()
}

fn fault_name(fault: TrialFault) -> String {
    serde_json::to_value(fault)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn injectable(name: &str) -> bool {
    injectable_faults()
        .into_iter()
        .any(|f| fault_name(f) == name)
}

/// AIエージェントが返す、文書の要求の一覧（Suisan-dev/domaid-ai の `GET /v1/requirements/{document_id}`）。
#[derive(Deserialize)]
struct AgentList {
    document_id: String,
    source_id: String,
    document: String,
    sha256: String,
    stale: bool,
    requirements: Vec<AgentRequirement>,
}

#[derive(Deserialize)]
struct AgentRequirement {
    id: String,
    text: String,
    citation: Value,
    observation: Option<String>,
    needed_fault: Option<String>,
    confirm_by: Option<ConfirmBy>,
    reviewed: bool,
    // RASIS の観点・共通フレームの工程・V字のテストの段階（#362・#367・#368）。
    // domaid-ai#48 より前の一覧には無いので、無ければ空にする。
    #[serde(default)]
    rasis: Vec<String>,
    #[serde(default)]
    processes: Vec<String>,
    #[serde(default)]
    test_levels: Vec<String>,
    // その決まりを負う側（要求の地図.md#no043-要求の地図 の `by_axis.owners`）。人が書くまでは空。
    #[serde(default)]
    owners: Vec<String>,
}

fn malformed() -> io::Error {
    io::Error::other("AIエージェントの応答の形が不正です")
}

/// 文書の ID の形（AIエージェントと同じ。【設計判断】要求の地図.md#no043-要求の地図 の「リクエスト」）。
fn valid_document_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// クエリ `document_id` を読む。知らない項目、同じ項目の繰り返し、形の不正は拒む。
fn parse_query(query: &str) -> io::Result<String> {
    let mut document_id = None;
    for item in query.split('&').filter(|item| !item.is_empty()) {
        let (key, value) = item.split_once('=').unwrap_or((item, ""));
        if key != "document_id" {
            return Err(invalid(format!("知らないクエリの項目です: {key}")));
        }
        if document_id.replace(value).is_some() {
            return Err(invalid("クエリの項目が重なっています: document_id"));
        }
    }
    let id = document_id.ok_or_else(|| invalid("document_id を指定してください"))?;
    if !valid_document_id(id) {
        return Err(invalid(
            "document_id は英小文字・数字・ハイフンで、英小文字か数字で始まる64文字までにしてください",
        ));
    }
    Ok(id.to_owned())
}

/// 軸の値1つぶんの区分の件数と割合（`by_axis`）。
#[derive(Default)]
struct AxisCell {
    counts: BTreeMap<&'static str, usize>,
    all: Share,
    reviewed: Share,
}
impl AxisCell {
    fn add(&mut self, key: &'static str, category: Category, reviewed: bool) {
        *self.counts.entry(key).or_default() += 1;
        self.all.add(category);
        if reviewed {
            self.reviewed.add(category);
        }
    }
    fn to_json(&self) -> Value {
        let count = |k: &str| self.counts.get(k).copied().unwrap_or(0);
        json!({
            "test": count("test"),
            "examine": count("examine"),
            "interview": count("interview"),
            "outside": count("outside"),
            "share": {"all": self.all.to_json(), "reviewed": self.reviewed.to_json()},
        })
    }
}

/// 1件の要求を軸の値ごとに数える。複数の値に当たれば各値に、どれにも当たらなければ `none` に数える
/// （【設計判断】要求の地図.md#no043-要求の地図 の `by_axis`）。
fn add_to_axis(
    axis: &mut BTreeMap<String, AxisCell>,
    values: &[String],
    key: &'static str,
    category: Category,
    reviewed: bool,
) {
    if values.is_empty() {
        axis.entry("none".into())
            .or_default()
            .add(key, category, reviewed);
    }
    for value in values {
        axis.entry(value.clone())
            .or_default()
            .add(key, category, reviewed);
    }
}

fn axis_json(axis: &BTreeMap<String, AxisCell>) -> Value {
    Value::Object(axis.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
}

#[derive(Default)]
struct Share {
    test: usize,
    denominator: usize,
}
impl Share {
    fn add(&mut self, category: Category) {
        match category {
            Category::Test => {
                self.test += 1;
                self.denominator += 1;
            }
            Category::Outside => self.denominator += 1,
            Category::Examine | Category::Interview => {}
        }
    }
    fn to_json(&self) -> Value {
        let ratio = (self.denominator > 0).then(|| self.test as f64 / self.denominator as f64);
        json!({"test": self.test, "denominator": self.denominator, "ratio": ratio})
    }
}

/// クエリから `document_id` を読み、AIエージェントから要求の一覧を読んで地図を返す。保存はしない。
/// エラーの判定順は 要求の地図.md#no043-要求の地図 の「エラー」の【設計判断】。
pub fn read(config: Option<&agent::Config>, query: &str) -> io::Result<Value> {
    let document_id = parse_query(query)?;
    let config = config.ok_or_else(|| invalid("AIエージェントは設定されていません"))?;
    let answer = config.get_or_not_found(&format!("/v1/requirements/{document_id}"))?;
    let list: AgentList = serde_json::from_value(answer).map_err(|_| malformed())?;
    let mut totals: BTreeMap<&str, usize> =
        ["test", "examine", "interview", "outside", "unreviewed"]
            .into_iter()
            .map(|k| (k, 0))
            .collect();
    let mut all = Share::default();
    let mut reviewed = Share::default();
    let mut missing_observations: BTreeMap<String, usize> = BTreeMap::new();
    let mut missing_faults: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_rasis: BTreeMap<String, AxisCell> = BTreeMap::new();
    let mut by_process: BTreeMap<String, AxisCell> = BTreeMap::new();
    let mut by_level: BTreeMap<String, AxisCell> = BTreeMap::new();
    let mut by_owner: BTreeMap<String, AxisCell> = BTreeMap::new();
    let mut requirements = vec![];
    for r in &list.requirements {
        // AIエージェントの側でも確かめている組み合わせを、区分を決める前にもう一度確かめる（地図を一部だけ返さない）。
        if r.observation.is_some() == r.confirm_by.is_some()
            || (r.observation.is_none() && r.needed_fault.is_some())
        {
            return Err(malformed());
        }
        let c = classify(
            r.observation.as_deref(),
            r.needed_fault.as_deref(),
            r.confirm_by,
        );
        let key = match c.category {
            Category::Test => "test",
            Category::Examine => "examine",
            Category::Interview => "interview",
            Category::Outside => "outside",
        };
        *totals.entry(key).or_default() += 1;
        if !r.reviewed {
            *totals.entry("unreviewed").or_default() += 1;
        }
        all.add(c.category);
        if r.reviewed {
            reviewed.add(c.category);
        }
        add_to_axis(&mut by_rasis, &r.rasis, key, c.category, r.reviewed);
        add_to_axis(&mut by_process, &r.processes, key, c.category, r.reviewed);
        add_to_axis(&mut by_level, &r.test_levels, key, c.category, r.reviewed);
        add_to_axis(&mut by_owner, &r.owners, key, c.category, r.reviewed);
        if let Some(kind) = &c.missing_observation {
            *missing_observations.entry(kind.clone()).or_default() += 1;
        }
        if let Some(fault) = &c.missing_fault {
            *missing_faults.entry(fault.clone()).or_default() += 1;
        }
        requirements.push(json!({
            "id": r.id,
            "text": r.text,
            "citation": r.citation,
            "observation": r.observation,
            "needed_fault": r.needed_fault,
            "confirm_by": r.confirm_by,
            "category": c.category,
            "reason": c.reason,
            "reviewed": r.reviewed,
            "rasis": r.rasis,
            "processes": r.processes,
            "test_levels": r.test_levels,
            "owners": r.owners,
        }));
    }
    Ok(json!({
        "document_id": list.document_id,
        "source_id": list.source_id,
        "document": list.document,
        "sha256": list.sha256,
        "stale": list.stale,
        "domaid_version": env!("CARGO_PKG_VERSION"),
        "faults": injectable_faults().into_iter().map(fault_name).collect::<Vec<_>>(),
        "totals": totals,
        "share": {"all": all.to_json(), "reviewed": reviewed.to_json()},
        "outside_reasons": {"observations": missing_observations, "faults": missing_faults},
        "by_axis": {
            "rasis": axis_json(&by_rasis),
            "processes": axis_json(&by_process),
            "test_levels": axis_json(&by_level),
            "owners": axis_json(&by_owner),
        },
        "requirements": requirements,
    }))
}

/// 地図（`read` の結果）から、人が読む日本語の文を作る（No.517、要求の地図.md#no517-要求の地図を読むcli）。
pub fn text(map: &Value) -> String {
    let count = |key: &str| map["totals"][key].as_u64().unwrap_or(0);
    let (test, examine, interview, outside) = (
        count("test"),
        count("examine"),
        count("interview"),
        count("outside"),
    );
    let total = test + examine + interview + outside;
    let mut out = format!("{}\n", map["document"].as_str().unwrap_or_default());
    if map["stale"] == Value::Bool(true) {
        out.push_str("（要求の一覧は、今取り込んでいる文書より前の版から作ったものです）\n");
    }
    if total == 0 {
        out.push_str("この文書の要求の一覧に、決まりがありません。\n");
    } else {
        out.push_str(&format!(
            "決まり {total}件のうち、domaidで確かめられるのは {test}件（{}%）です。\n",
            percent(test, total)
        ));
        let runnable = test + outside;
        if runnable > 0 {
            // 目標 90% は #360 の目標（本人、2026-12-21）。分母は D-013 の share.all と同じ。
            out.push_str(&format!(
                "動かせば確かめられるはずの決まり {runnable}件のうち、domaidで確かめられるのは {test}件（{}%、目標 90%）です。\n",
                percent(test, runnable)
            ));
        }
        out.push_str(&format!(
            "\n確かめられない {}件の内訳\n  domaidに機能が足りないもの  {outside}件\n  アプリを動かしても分からないもの  {}件\n",
            total - test,
            examine + interview
        ));
        let missing = missing_features(map);
        if !missing.is_empty() {
            out.push_str("\n足りない機能（作れば確かめられるようになる件数）\n");
            for (name, n) in missing {
                out.push_str(&format!("  {name}  {n}件\n"));
            }
        }
    }
    let unreviewed = count("unreviewed");
    out.push_str(&if unreviewed > 0 {
        format!("\n※ 仕分けのうち {unreviewed}件は AI が行ったもので、人は確認していません。\n")
    } else {
        "\n※ 仕分けはすべて人が確認しています。\n".to_owned()
    });
    out
}

/// 小数点以下を四捨五入した整数の百分率（【設計判断】要求の地図.md#no517-要求の地図を読むcli）。
fn percent(part: u64, whole: u64) -> u64 {
    (part * 200 + whole) / (whole * 2)
}

/// 足りない観測の種類と故障を、件数の多い順、同じなら表示する名前の順に並べる。名前は domaid の日本語の名前で、
/// domaid の知らない名前は ID のまま。
fn missing_features(map: &Value) -> Vec<(String, u64)> {
    let mut items: Vec<(String, u64)> = vec![];
    let reasons = &map["outside_reasons"];
    for (id, n) in reasons["observations"].as_object().into_iter().flatten() {
        let name = kind_of(id).map_or_else(|| id.clone(), |k| k.label().to_owned());
        items.push((name, n.as_u64().unwrap_or(0)));
    }
    for (id, n) in reasons["faults"].as_object().into_iter().flatten() {
        let name = TrialFault::ALL
            .into_iter()
            .find(|f| fault_name(*f) == *id)
            .map_or_else(|| id.clone(), |f| f.label().to_owned());
        items.push((name, n.as_u64().unwrap_or(0)));
    }
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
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
                requirement("r4", json!("traffic_summary"), n.clone(), n.clone(), true),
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
        for kind in ["network_payload", "brand_new_kind", "traffic_summary"] {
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

    fn map_of(totals: [u64; 4], unreviewed: u64, observations: Value, faults: Value) -> Value {
        let [test, examine, interview, outside] = totals;
        json!({
            "document": "安全なウェブサイトの作り方 改訂第7版",
            "stale": false,
            "totals": {"test": test, "examine": examine, "interview": interview, "outside": outside, "unreviewed": unreviewed},
            "share": {"all": {"test": test, "denominator": test + outside}},
            "outside_reasons": {"observations": observations, "faults": faults},
        })
    }

    // spec: 517-N01
    #[test]
    fn the_text_follows_the_designed_layout() {
        let map = map_of(
            [31, 22, 18, 13],
            84,
            json!({"network_payload": 7}),
            json!({"process_kill": 4}),
        );
        let network = ObservationKind::NetworkPayload.label();
        let expected = format!(
            "安全なウェブサイトの作り方 改訂第7版\n\
             決まり 84件のうち、domaidで確かめられるのは 31件（37%）です。\n\
             動かせば確かめられるはずの決まり 44件のうち、domaidで確かめられるのは 31件（70%、目標 90%）です。\n\
             \n\
             確かめられない 53件の内訳\n\
             \u{20}\u{20}domaidに機能が足りないもの  13件\n\
             \u{20}\u{20}アプリを動かしても分からないもの  40件\n\
             \n\
             足りない機能（作れば確かめられるようになる件数）\n\
             \u{20}\u{20}{network}  7件\n\
             \u{20}\u{20}process_kill  4件\n\
             \n\
             ※ 仕分けのうち 84件は AI が行ったもので、人は確認していません。\n"
        );
        assert_eq!(text(&map), expected);
    }

    // spec: 517-N02
    #[test]
    fn a_stale_list_is_noted() {
        let mut map = map_of([1, 0, 0, 0], 0, json!({}), json!({}));
        map["stale"] = json!(true);
        let lines: Vec<String> = text(&map).lines().map(str::to_owned).collect();
        assert_eq!(
            lines[1],
            "（要求の一覧は、今取り込んでいる文書より前の版から作ったものです）"
        );
    }

    // spec: 517-N03
    #[test]
    fn a_fully_reviewed_list_says_so() {
        let map = map_of([1, 0, 0, 0], 0, json!({}), json!({}));
        assert!(text(&map).ends_with("※ 仕分けはすべて人が確認しています。\n"));
    }

    // spec: 517-B01
    #[test]
    fn percentages_are_rounded_half_up() {
        for (test, outside, percent) in [(1, 2, "33%"), (2, 1, "67%"), (1, 7, "13%")] {
            let map = map_of([test, 0, 0, outside], 0, json!({}), json!({}));
            let out = text(&map);
            assert!(out.contains(&format!("（{percent}、目標 90%）")), "{out}");
        }
    }

    // spec: 517-B02
    #[test]
    fn an_empty_list_says_there_are_no_requirements() {
        let out = text(&map_of([0, 0, 0, 0], 0, json!({}), json!({})));
        assert!(out.contains("この文書の要求の一覧に、決まりがありません。"));
        assert!(!out.contains("決まり 0件") && !out.contains("内訳"));
    }

    // spec: 517-B03
    #[test]
    fn without_runnable_requirements_the_target_line_and_missing_features_are_omitted() {
        let out = text(&map_of([0, 3, 2, 0], 0, json!({}), json!({})));
        assert!(out.contains("決まり 5件のうち、domaidで確かめられるのは 0件（0%）です。"));
        assert!(!out.contains("目標 90%") && !out.contains("足りない機能"));
    }

    // spec: 517-B04
    #[test]
    fn missing_features_are_sorted_and_named() {
        let map = map_of(
            [0, 0, 0, 6],
            0,
            json!({"zzz_new": 2, "aaa_new": 2}),
            json!({"relay_cut": 2}),
        );
        let out = text(&map);
        let relay = TrialFault::RelayCut.label();
        let block: Vec<&str> = out
            .lines()
            .skip_while(|l| !l.starts_with("足りない機能"))
            .skip(1)
            .take(3)
            .collect();
        let mut expected = vec![
            "  aaa_new  2件".to_owned(),
            format!("  {relay}  2件"),
            "  zzz_new  2件".to_owned(),
        ];
        expected.sort_by(|a, b| a.trim().cmp(b.trim()));
        assert_eq!(block, expected);
    }

    // spec: 043-N06
    #[test]
    fn axes_count_each_value_and_unassigned_requirements() {
        let n = Value::Null;
        let mut list = nine(false);
        let mut tested = requirement("a", json!("database_rows"), n.clone(), n.clone(), true);
        tested["rasis"] = json!(["integrity", "security"]);
        tested["processes"] = json!(["development"]);
        tested["test_levels"] = json!(["system"]);
        let mut outside = requirement("b", json!("network_payload"), n.clone(), n.clone(), true);
        outside["rasis"] = json!(["integrity"]);
        let asked = requirement("c", n.clone(), n.clone(), json!("interview"), true);
        list["requirements"] = json!([tested, outside, asked]);
        let (config, server) = fake_agent(200, list);
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        let integrity = &map["by_axis"]["rasis"]["integrity"];
        assert_eq!(
            (integrity["test"].as_u64(), integrity["outside"].as_u64()),
            (Some(1), Some(1))
        );
        assert_eq!(integrity["share"]["all"]["ratio"], 0.5);
        assert_eq!(map["by_axis"]["rasis"]["security"]["test"], 1);
        assert_eq!(map["by_axis"]["rasis"]["none"]["interview"], 1);
        assert_eq!(map["by_axis"]["processes"]["development"]["test"], 1);
        assert_eq!(map["by_axis"]["test_levels"]["system"]["test"], 1);
        assert_eq!(
            map["requirements"][0]["rasis"],
            json!(["integrity", "security"])
        );
        assert_eq!(map["requirements"][2]["test_levels"], json!([]));
    }

    // spec: 043-N08
    #[test]
    fn owners_are_counted_as_written_and_unassigned_when_missing() {
        let n = Value::Null;
        let mut list = nine(false);
        let mut tested = requirement("a", json!("database_rows"), n.clone(), n.clone(), true);
        tested["owners"] = json!(["developer", "operator"]);
        let mut outside = requirement("b", json!("network_payload"), n.clone(), n.clone(), true);
        outside["owners"] = json!(["developer"]);
        let asked = requirement("c", n.clone(), n.clone(), json!("interview"), true);
        list["requirements"] = json!([tested, outside, asked]);
        let (config, server) = fake_agent(200, list);
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        let owners = &map["by_axis"]["owners"];
        assert_eq!(
            (
                owners["developer"]["test"].as_u64(),
                owners["developer"]["outside"].as_u64()
            ),
            (Some(1), Some(1))
        );
        assert_eq!(owners["operator"]["test"], 1);
        assert_eq!(owners["none"]["interview"], 1);
        assert_eq!(
            map["requirements"][0]["owners"],
            json!(["developer", "operator"])
        );
        assert_eq!(map["requirements"][2]["owners"], json!([]));

        // `owners` を返さない一覧では、すべての要求が未分類に数えられる。
        let (config, server) = fake_agent(200, nine(false));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        let none = &map["by_axis"]["owners"]["none"];
        let sum: u64 = ["test", "examine", "interview", "outside"]
            .iter()
            .map(|k| none[*k].as_u64().unwrap())
            .sum();
        assert_eq!(sum, 9);
        assert_eq!(map["by_axis"]["owners"].as_object().unwrap().len(), 1);
    }

    // spec: 043-N07
    #[test]
    fn lists_without_axes_are_counted_as_unassigned() {
        let (config, server) = fake_agent(200, nine(false));
        let map = read(Some(&config), query()).unwrap();
        server.join().unwrap();
        for axis in ["rasis", "processes", "test_levels"] {
            let none = &map["by_axis"][axis]["none"];
            let sum: u64 = ["test", "examine", "interview", "outside"]
                .iter()
                .map(|k| none[*k].as_u64().unwrap())
                .sum();
            assert_eq!(sum, 9, "{axis}");
        }
        assert_eq!(map["requirements"][0]["processes"], json!([]));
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
                | TrialFault::RelayCut
                | TrialFault::ProcessTerminated
                | TrialFault::ProcessKilled => {}
            }
        }
        let distinct: std::collections::BTreeSet<_> =
            TrialFault::ALL.iter().map(|f| format!("{f:?}")).collect();
        assert_eq!(distinct.len(), TrialFault::ALL.len());
    }
}
