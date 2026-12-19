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
pub(super) fn create(data: &Path, request: CreateRequest) -> io::Result<Created> {
    let workspace =
        workspace::empty_workspace(request.id.unwrap_or_else(|| "case".into()), request.title);
    let (case_id, view) = workspace::create_case(data, workspace, &request.actor, &request.reason)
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
