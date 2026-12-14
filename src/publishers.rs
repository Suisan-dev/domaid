//! 分野の発行元の洗い出しと了承（AIエージェント domaid-ai の /v1/publishers/*）と、今月の利用額。
//!
//! 洗い出しは、人が書いたシステムの説明と分野の名前をモデルへ送り、モデルが公開のWebを検索して、その分野の
//! ガイドラインを出している団体（官公庁・業界団体・標準化団体・学会）を挙げる。AIエージェントは状態を持たないので、
//! 前の周の地図（map）を domaid が送り返して周を回す。送る前の確認は、人が書いた部分（分野と説明）だけに掛ける。
//! 地図は AIエージェントが返したもので、人の書いたデータを含まないため、周ごとに確かめ直させない。
//! 団体の了承・却下はモデルを呼ばない。了承した団体は、その分野の文書を集めるときの検索先・取得先になる。
use crate::agent::{Config, Confirm, preview_or_check_to};
use crate::error::invalid;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;

const MAX_SUMMARY: usize = 8000;
const MAX_LABEL: usize = 100;
const MAX_WHY: usize = 500;
const MAX_NAME: usize = 200;
/// 地図の大きさの上限（画面から受け取る本文は1MiBまで）。
const MAX_MAP_BYTES: usize = 800 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// AIエージェントの一覧にある特徴のID（例 payment）。label とどちらか一方。
    #[serde(default, rename = "trait")]
    pub trait_id: String,
    /// 一覧にない分野の名前（例 車載ソフトウェア）。
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub why: String,
}

impl Target {
    fn checked(&self) -> io::Result<Value> {
        let (id, label, why) = (self.trait_id.trim(), self.label.trim(), self.why.trim());
        if id.is_empty() == label.is_empty() {
            return Err(invalid(
                "分野は、一覧の特徴か、一覧にない分野の名前のどちらか一つを指定してください",
            ));
        }
        if label.chars().count() > MAX_LABEL || why.chars().count() > MAX_WHY {
            return Err(invalid(
                "分野の名前は100文字、理由は500文字以内にしてください",
            ));
        }
        if !id.is_empty() && !is_trait_id(id) {
            return Err(invalid(
                "特徴のIDは英小文字で始まる英小文字・数字・_ の2〜40文字です",
            ));
        }
        Ok(if id.is_empty() {
            json!({"label": label, "why": why})
        } else {
            json!({"trait": id, "why": why})
        })
    }
}

fn is_trait_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && (2..=40).contains(&id.len())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverRequest {
    pub target: Target,
    #[serde(default)]
    pub summary: String,
    /// 前の周の応答の map。初回は省く。
    #[serde(default)]
    pub map: Option<Value>,
    #[serde(default)]
    pub confirm: Option<Confirm>,
}

/// 1周分を洗い出す。confirm がなければ送らずに、送る内容（分野と説明）と SHA-256 を返す。
pub fn discover(config: Option<&Config>, request: DiscoverRequest) -> io::Result<Value> {
    let config = config.ok_or_else(|| invalid("AIエージェントは設定されていません"))?;
    let summary = request.summary.trim();
    if summary.chars().count() > MAX_SUMMARY {
        return Err(invalid("システムの説明は8000文字以内にしてください"));
    }
    let confirmed = json!({"target": request.target.checked()?, "summary": summary});
    if let Some(preview) = preview_or_check_to(
        "/v1/publishers/discover",
        &confirmed,
        request.confirm.as_ref(),
        "運営者が設定したAIエージェント（domaid-ai）。分野と説明をモデルの提供元へ送り、モデルが公開のWebを検索する。周を重ねるときは、前の周にAIエージェントが返した地図も送る",
    )? {
        return Ok(preview);
    }
    let mut payload = confirmed;
    if let Some(map) = request.map {
        if !map.is_object() {
            return Err(invalid("前の周の地図の形が違います"));
        }
        if serde_json::to_vec(&map).map_err(io::Error::other)?.len() > MAX_MAP_BYTES {
            return Err(invalid("前の周の地図が大きすぎます"));
        }
        payload["map"] = map;
    }
    let mut answer = config.post("/v1/publishers/discover", &payload)?;
    answer["stage"] = json!("sent");
    Ok(answer)
}

/// 人が了承した団体を、その分野の文書を集めるときの検索先・取得先に足す。モデルは呼ばない。
pub fn approve(config: Option<&Config>, body: Value) -> io::Result<Value> {
    let config = config.ok_or_else(|| invalid("AIエージェントは設定されていません"))?;
    require_person(&body, "approved_by")?;
    config.post("/v1/publishers/approve", &checked_object(body)?)
}

/// 人が却下した団体を理由とともに記録する。次の洗い出しで除かれる。モデルは呼ばない。
pub fn reject(config: Option<&Config>, body: Value) -> io::Result<Value> {
    let config = config.ok_or_else(|| invalid("AIエージェントは設定されていません"))?;
    require_person(&body, "rejected_by")?;
    config.post("/v1/publishers/reject", &checked_object(body)?)
}

/// 今月の利用額（AIエージェントが記録した見積もり）と上限。
pub fn usage(config: Option<&Config>) -> io::Result<Value> {
    let config = config.ok_or_else(|| invalid("AIエージェントは設定されていません"))?;
    config.get("/v1/usage")
}

fn require_person(body: &Value, key: &str) -> io::Result<()> {
    let name = body[key].as_str().map(str::trim).unwrap_or_default();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(invalid("判断した人の名前を200文字以内で書いてください"));
    }
    Ok(())
}

fn checked_object(body: Value) -> io::Result<Value> {
    if !body.is_object() {
        return Err(invalid("JSONのオブジェクトで送ってください"));
    }
    // 中身の検証は AIエージェントが行う（一覧の特徴・ホストの形など）。ここでは大きさだけを見る。
    if serde_json::to_vec(&body).map_err(io::Error::other)?.len() > MAX_MAP_BYTES {
        return Err(invalid("送る内容が大きすぎます"));
    }
    Ok(body)
}
