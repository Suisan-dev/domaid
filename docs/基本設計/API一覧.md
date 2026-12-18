# API一覧

番号はここで振る。消しても番号は詰めない（欠番にする）。API は No.001〜499 を使う（CLI のコマンドと画面は [機能一覧.md](機能一覧.md) の No.501〜。理由は [docs/README.md](../README.md) の「番号の付け方」）。

## 更新履歴

| 日付 | 概要 |
| :--- | :--- |
| 2026-12-18 | 新規作成。[backend-api.md](../backend-api.md) の「APIの契約」の表の20件に、表の順で番号を振った |

## 一覧

認証は、`/api/v1/capabilities` を除くすべての `/api/v1/` で `X-Review-Token` が要る（`src/review/transport.rs` の `authorize`）。GET・HEAD 以外は、Origin と `Content-Type: application/json` も確かめる。

| No. | 名前 | メソッド | パス | 認証 | 備考 | 詳細設計 | 状態 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 001 | capabilities | GET | `/api/v1/capabilities` | 不要 | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 002 | case | GET | `/api/v1/case` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 003 | change | POST | `/api/v1/change` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 004 | compare | POST | `/api/v1/compare` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 005 | backup | GET | `/api/v1/backup` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 006 | execution | GET | `/api/v1/execution` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 007 | execute | POST | `/api/v1/execute` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 008 | understand | POST | `/api/v1/understand` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 009 | observation-kinds | GET | `/api/v1/observation-kinds` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 010 | agent | GET | `/api/v1/agent` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 011 | agent/propose | POST | `/api/v1/agent/propose` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 012 | agent/explain | POST | `/api/v1/agent/explain` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 013 | agent/scan | POST | `/api/v1/agent/scan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 014 | agent/flow-profile | POST | `/api/v1/agent/flow-profile` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 015 | agent/flow-scan | POST | `/api/v1/agent/flow-scan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 016 | agent/investigate | POST | `/api/v1/agent/investigate` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 017 | agent/ask | POST | `/api/v1/agent/ask` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 018 | agent/plan | POST | `/api/v1/agent/plan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 019 | flow | GET/POST | `/api/v1/flow` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 020 | link-changes | POST | `/api/v1/link-changes` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |

状態：未着手 → スタブ（形だけ作った）→ 実装中 → 実装済み

2026-12-18 時点で「実装済み」の API は、この型を入れる前に作ったもので、テスト設計はまだない。手を入れる単位で、先にテスト設計を作る。

## 契約の表に無い経路

コード（`src/`）には、[backend-api.md](../backend-api.md) の「APIの契約」の表に無い `/api/v1/` の経路が次のとおりある（2026-12-18、`grep` で文字列を拾って文書と突き合わせただけで、実際に受け付けるかは未確認）。番号を振る前に、契約の表に足すか、廃止するかを決める（[決定待ち一覧.md](決定待ち一覧.md) の D-001）。

| パス | 書いてある文書 |
| :--- | :--- |
| `/api/v1/architecture` | [backend-api.md](../backend-api.md) の本文（表の外）、[architecture.md](../architecture.md) |
| `/api/v1/browser-screenshot/` | [backend-api.md](../backend-api.md) の本文、[browser-trials.md](../browser-trials.md) |
| `/api/v1/jobs/` | [backend-api.md](../backend-api.md) の本文 |
| `/api/v1/profiles` | [backend-api.md](../backend-api.md) の本文 |
| `/api/v1/report`、`/api/v1/report-html` | [backend-api.md](../backend-api.md) の本文 |
| `/api/v1/repository` | [backend-api.md](../backend-api.md)：廃止して HTTP 410 を返す |
| `/api/v1/browser-recipes` | [dialogue-browser-handoff.md](../dialogue-browser-handoff.md) |
| `/api/v1/system-diagram`、`/api/v1/system-diagram/dialogue`、`/api/v1/system-diagram/dialogue/read`、`/api/v1/system-diagram/question` | [diagram-dialogue.md](../diagram-dialogue.md)、[repository-architecture.md](../repository-architecture.md) |
| `/api/v1/ai`、`/api/v1/branches`、`/api/v1/prepare`、`/api/v1/runnable` | [repository-architecture.md](../repository-architecture.md) |
