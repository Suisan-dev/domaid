//! 事例の API（docs/詳細設計/API設計/事例.md）。HTTP の共通の検査（操作トークン・Origin・JSON 形式・
//! 本文の大きさ）は transport が済ませてから呼ばれる。ここでは入力の形と事例の作成だけを扱う。
use crate::workspace::{self, WorkspaceView};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// No.037 事例の作成の入力。
///
/// 知らない項目は拒む（【設計判断】テンプレートや事例の中身を HTTP から持ち込ませない。事例.md#no037-事例の作成）。
/// 名前・記入者・理由・事例の中の ID の検査は、CLI の `case init` と同じ `workspace::initialize` に任せる。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateRequest {
    title: String,
    id: Option<String>,
    actor: String,
    reason: String,
}

/// No.037 事例の作成の出力。
#[derive(Serialize)]
pub(super) struct Created {
    pub case_id: String,
    pub view: WorkspaceView,
}

/// 事例を `data/cases/{case_id}` に作る。同じ内容でも呼ぶたびに別の事例になる（冪等にしない）。
/// `owner` があれば（ログインあり）、作った事例の持ち主にする。
pub(super) fn create(
    data: &Path,
    request: CreateRequest,
    owner: Option<i64>,
) -> io::Result<Created> {
    let workspace =
        workspace::empty_workspace(request.id.unwrap_or_else(|| "case".into()), request.title);
    let (case_id, view) =
        workspace::create_owned_case(data, workspace, &request.actor, &request.reason, owner)
            .map_err(as_create_error)?;
    Ok(Created { case_id, view })
}

/// 作成の失敗を、設計書のエラーの3つ（400・409・500）に寄せる（事例.md#no037-事例の作成 の「エラー」）。
/// 入力の誤り（400）と接続の混雑（409）のほかは、権限や「すでにある」なども含めて、
/// 利用者の入力では直せない保存の失敗（500）にする。io のエラーの種類をそのまま HTTP に写すと、
/// 置き場所の権限で 403、名前の衝突で 409 のように、利用者に意味の違う答えを返すため。
fn as_create_error(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData | io::ErrorKind::WouldBlock => {
            error
        }
        _ => io::Error::other(format!("事例を保存できませんでした: {error}")),
    }
}

/// No.038 事例の一覧の1件。
#[derive(Serialize)]
pub(super) struct Listed {
    case_id: String,
    id: String,
    title: String,
    revision: u64,
    updated_at: String,
}

/// No.038 事例の一覧の出力。`next` は続きがあるときだけ文字列。
#[derive(Serialize)]
pub(super) struct Listing {
    cases: Vec<Listed>,
    next: Option<String>,
}

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

/// 事例の一覧を返す。`query` は `?` より後ろ（無ければ空）。
/// `owner` があれば（ログインあり）、その利用者が持ち主の事例だけを返す。
pub(super) fn list(data: &Path, query: &str, owner: Option<i64>) -> io::Result<Listing> {
    let (limit, after) = parse_list_query(query)?;
    // 1件多く読み、続きがあるかを知る。
    let mut found = workspace::list_cases(data, limit + 1, after, owner).map_err(as_read_error)?;
    let next = if found.len() > limit {
        found.truncate(limit);
        found
            .last()
            .map(|last| format!("{}.{}", last.updated_micros, last.case_id))
    } else {
        None
    };
    let cases = found
        .into_iter()
        .map(|s| Listed {
            case_id: s.case_id,
            id: s.id,
            title: s.title,
            revision: s.revision,
            updated_at: s.updated_at,
        })
        .collect();
    Ok(Listing { cases, next })
}

/// 一覧の読み取りの失敗を、設計書のエラー（409・500）に寄せる（事例.md#no038-事例の一覧 の「エラー」）。
/// クエリの誤り（400）は読み取りの前に返し終えているので、ここに来るのは保存先の問題だけである。
/// 接続の混雑（409）のほかは、権限・途中で消えたディレクトリ・保存先の形式なども含めて 500 にする。
fn as_read_error(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::WouldBlock => error,
        _ => io::Error::other(format!("事例の一覧を読めませんでした: {error}")),
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// クエリ `limit`・`after` を読む。知らない項目、同じ項目の繰り返し、空の値は拒み、
/// パーセント符号化は戻さない（事例.md#no038-事例の一覧 の「リクエスト」の【設計判断】）。
fn parse_list_query(query: &str) -> io::Result<(usize, Option<(i64, String)>)> {
    let mut limit = None;
    let mut after = None;
    for item in query.split('&').filter(|item| !item.is_empty()) {
        let (key, value) = item.split_once('=').unwrap_or((item, ""));
        let slot = match key {
            "limit" => &mut limit,
            "after" => &mut after,
            _ => return Err(invalid(format!("知らないクエリの項目です: {key}"))),
        };
        if slot.replace(value).is_some() {
            return Err(invalid(format!("クエリの項目が重なっています: {key}")));
        }
    }
    let limit = match limit {
        None => DEFAULT_LIMIT,
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=MAX_LIMIT).contains(n))
            .ok_or_else(|| invalid(format!("limit は1から{MAX_LIMIT}の整数にしてください")))?,
    };
    let after = after
        .map(|value| {
            value
                .split_once('.')
                .and_then(|(micros, case_id)| {
                    let micros = micros.parse::<i64>().ok()?;
                    workspace::is_case_id(case_id).then(|| (micros, case_id.to_owned()))
                })
                .ok_or_else(|| {
                    invalid("after が読めません。前のページの next をそのまま渡してください".into())
                })
        })
        .transpose()?;
    Ok((limit, after))
}
