# API一覧

番号はここで振る。消しても番号は詰めない（欠番にする）。API は No.001〜499 を使う（CLI のコマンドと画面は [機能一覧.md](機能一覧.md) の No.501〜。理由は [docs/README.md](../README.md) の「番号の付け方」）。

## 更新履歴

| 日付 | 概要 |
| :--- | :--- |
| 2026-12-18 | 新規作成。[backend-api.md](../backend-api.md) の「APIの契約」の表の20件に、表の順で番号を振った |
| 2026-12-18 | 契約の表に無かった経路のうち、残す15の経路を表に足し（`/api/v1/ai` は GET と POST を分けて16行）、No.021〜036 を振った（[決定待ち一覧](決定待ち一覧.md) の D-001） |
| 2026-12-19 | 事例に属する経路のパスを `/api/v1/cases/{case_id}/` の下に書き換えた（経路の移動の実装と同じ PR） |
| 2026-12-20 | ログインの開始・戻り先・ログアウト・自分の情報（No.039〜042）を足した（D-004・D-005、[ログインの API 設計](../詳細設計/API設計/ログイン.md)）。ログインありでは、操作トークンはセッションごとに発行し、Cookie のセッションとあわせて確かめる |
| 2026-12-19 | 事例の作成（No.037）と一覧（No.038）を足した。事例に属する経路は `/api/v1/cases/{case_id}/` の下へ移す（D-003、[事例の API 設計](../詳細設計/API設計/事例.md#事例の経路)） |
| 2026-12-21 | 要求の地図（No.043）を足した（D-007〜D-012、[要求の地図の API 設計](../詳細設計/API設計/要求の地図.md)） |
| 2026-12-21 | No.043 を実装済みにした |

## 一覧

認証は、`/api/v1/capabilities` を除くすべての `/api/v1/` で `X-Review-Token` が要る（`src/review/transport.rs` の `authorize`）。GET・HEAD 以外は、Origin と `Content-Type: application/json` も確かめる。

| No. | 名前 | メソッド | パス | 認証 | 備考 | 詳細設計 | 状態 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 001 | capabilities | GET | `/api/v1/capabilities` | 不要 | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 002 | case | GET | `/api/v1/cases/{case_id}/case` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 003 | change | POST | `/api/v1/cases/{case_id}/change` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 004 | compare | POST | `/api/v1/cases/{case_id}/compare` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 005 | backup | GET | `/api/v1/cases/{case_id}/backup` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 006 | execution | GET | `/api/v1/cases/{case_id}/execution` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 007 | execute | POST | `/api/v1/cases/{case_id}/execute` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 008 | understand | POST | `/api/v1/understand` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 009 | observation-kinds | GET | `/api/v1/observation-kinds` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 010 | agent | GET | `/api/v1/agent` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 011 | agent/propose | POST | `/api/v1/cases/{case_id}/agent/propose` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 012 | agent/explain | POST | `/api/v1/cases/{case_id}/agent/explain` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 013 | agent/scan | POST | `/api/v1/agent/scan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 014 | agent/flow-profile | POST | `/api/v1/agent/flow-profile` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 015 | agent/flow-scan | POST | `/api/v1/cases/{case_id}/agent/flow-scan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 016 | agent/investigate | POST | `/api/v1/cases/{case_id}/agent/investigate` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 017 | agent/ask | POST | `/api/v1/agent/ask` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 018 | agent/plan | POST | `/api/v1/cases/{case_id}/agent/plan` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 019 | flow | GET/POST | `/api/v1/cases/{case_id}/flow` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 020 | link-changes | POST | `/api/v1/cases/{case_id}/link-changes` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 021 | architecture | GET | `/api/v1/cases/{case_id}/architecture` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 022 | profiles | GET | `/api/v1/profiles` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 023 | report | GET | `/api/v1/cases/{case_id}/report` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 024 | report-html | GET/POST | `/api/v1/cases/{case_id}/report-html` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 025 | browser-screenshot/{evidence_id}/{step_id} | GET | `/api/v1/cases/{case_id}/browser-screenshot/{evidence_id}/{step_id}` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 026 | jobs/{id} | GET/DELETE | `/api/v1/jobs/{id}` | 操作トークン | — | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 027 | ai | GET | `/api/v1/ai` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 028 | ai | POST | `/api/v1/ai` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 029 | branches | POST | `/api/v1/branches` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 030 | runnable | POST | `/api/v1/runnable` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 031 | prepare | POST | `/api/v1/prepare` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 032 | browser-recipes | GET | `/api/v1/browser-recipes` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 033 | system-diagram | POST | `/api/v1/system-diagram` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 034 | system-diagram/question | POST | `/api/v1/system-diagram/question` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 035 | system-diagram/dialogue/read | POST | `/api/v1/system-diagram/dialogue/read` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 036 | system-diagram/dialogue | POST | `/api/v1/cases/{case_id}/system-diagram/dialogue` | 操作トークン | 画面版のみ | [backend-api.md](../backend-api.md#apiの契約) | 実装済み |
| 037 | cases（作成） | POST | `/api/v1/cases` | 操作トークン | — | [事例.md](../詳細設計/API設計/事例.md#no037-事例の作成) | 実装済み |
| 038 | cases（一覧） | GET | `/api/v1/cases` | 操作トークン | — | [事例.md](../詳細設計/API設計/事例.md#no038-事例の一覧) | 実装済み |
| 039 | ログインの開始 | GET | `/auth/github` | 不要 | ログインありのみ | [ログイン.md](../詳細設計/API設計/ログイン.md#no039-ログインの開始) | 実装済み |
| 040 | ログインの戻り先 | GET | `/auth/github/callback` | 不要 | ログインありのみ | [ログイン.md](../詳細設計/API設計/ログイン.md#no040-ログインの戻り先) | 実装済み |
| 041 | ログアウト | POST | `/api/v1/logout` | セッション | ログインありのみ | [ログイン.md](../詳細設計/API設計/ログイン.md#no041-ログアウト) | 実装済み |
| 042 | 自分の情報 | GET | `/api/v1/me` | 操作トークン・セッション | — | [ログイン.md](../詳細設計/API設計/ログイン.md#no042-自分の情報) | 実装済み |
| 043 | 要求の地図 | GET | `/api/v1/requirement-map` | 操作トークン | 画面版のみ | [要求の地図.md](../詳細設計/API設計/要求の地図.md#no043-要求の地図) | 実装済み |
| 044 | prepublish | GET・POST | `/api/v1/prepublish` | 操作トークン | `prepublish --serve` のサーバーのみ | [prepublish-check.md](../prepublish-check.md#経路no044) | 実装済み |

状態：未着手 → スタブ（形だけ作った）→ 実装中 → 実装済み

2026-12-19 の D-003 により、No.002〜007・011・012・015・016・018〜021・023〜025・036 の経路は `/api/v1/cases/{case_id}/` の下へ移した（[事例の経路](../詳細設計/API設計/事例.md#事例の経路)）。事例IDなしの元の経路は 410 を返す。

2026-12-18 時点で「実装済み」の API は、この型を入れる前に作ったもので、テスト設計はまだない。手を入れる単位で、先にテスト設計を作る。

## 廃止した経路

| パス | 扱い |
| :--- | :--- |
| POST `/api/v1/repository` | 廃止。HTTP 410 を返す（[backend-api.md](../backend-api.md) の「起動と接続」）。番号は振らない |
