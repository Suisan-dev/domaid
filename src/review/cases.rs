//! 事例の API（docs/詳細設計/API設計/事例.md）。HTTP の共通の検査（操作トークン・Origin・JSON 形式・
//! 本文の大きさ）は transport が済ませてから呼ばれる。ここでは入力の形と事例の作成だけを扱う。
use super::*;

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
#[derive(serde::Serialize)]
pub(super) struct Created {
    pub case_id: String,
    pub view: WorkspaceView,
}

/// 事例を `data/cases/{case_id}` に作る。同じ内容でも呼ぶたびに別の事例になる（冪等にしない）。
pub(super) fn create(data: &Path, request: CreateRequest) -> io::Result<Created> {
    let workspace =
        workspace::empty_workspace(request.id.unwrap_or_else(|| "case".into()), request.title);
    let (case_id, view) = workspace::create_case(data, workspace, &request.actor, &request.reason)?;
    Ok(Created { case_id, view })
}
