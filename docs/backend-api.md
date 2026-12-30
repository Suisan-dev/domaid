# 汎用バックエンドv1の使い方

2026-10-14の方針により、画面は操作確認に必要な範囲に留め、バックエンドを優先する。#133で扱う。現在のv1は同じ端末で使う基盤。任意の公開Webサービスへそのまま配備する仕様ではない。

## 起動と接続

Rust 1.99.0でビルドする。公開GitHubの読取・静的解析はRustで行い、Node.jsを必要としない。汎用の報告観測と事例管理・比較・バックアップもRustで処理する。対象がNode.js製のときの実行と、任意設定のAI説明は別の経路。

```bash
cargo build --locked
cargo run -- case init /tmp/new-case --template general --id general-001 --title "通知の確認" --actor 作成者 --reason 新しい事例
# API はデータの保存先を受け取り、事例は <データの保存先>/cases/<case_id> に置く（case_id は case.json の値）
mkdir -p data/api/cases
mv /tmp/new-case "data/api/cases/$(python3 -c 'import json;print(json.load(open("/tmp/new-case/case.json"))["case_id"])')"
cargo run -- api data/api --port 8765 --token-file /tmp/eel-api-token
```

トークンファイルは起動ごとに新規のパスを指定する。既存ファイルは置き換えない。作成時の権限は所有者の読書きだけで、トークンを標準出力へ表示しない。停止後は不要なトークンファイルを削除する。

```bash
curl -H "X-Review-Token: $(cat /tmp/eel-api-token)" http://127.0.0.1:8765/api/v1/cases/<case_id>/case
```

1つのサーバーで複数の事例を扱う。事例に属するAPIは`/api/v1/cases/{case_id}/`の下に置き、`{case_id}`で事例を選ぶ（2026-12-19、本人が「経路に事例IDを入れる」を選択。設計は[事例のAPI設計](詳細設計/API設計/事例.md#事例の経路)）。`{case_id}`は`case.json`の`case_id`（小文字のUUID）。形が違えば400、事例が無ければ404。事例に属するAPIを事例IDなしで呼ぶと410を返し、移った先を示す（別名は残さない）。下の表で`/api/v1/cases/{case_id}/`から始まるものが事例に属し、それ以外はサーバー全体のAPI。`api`の起動に事例のディレクトリ（`case.json`のあるディレクトリ）を渡すと、置き場所を示して止まる。画面版（`app DATA_DIR`）も同じ形で、画面は`/cases/{case_id}/`（構成と質問）、`/cases/{case_id}/workbench`、`/cases/{case_id}/flow`、`/cases/{case_id}/user-trial`、`/cases/{case_id}/architecture`。`/`などの事例IDなしの画面は、事例が1つならその事例の画面へ303で移す（事例が複数なら409）。以前の`DATA_DIR/case`は、`app`の起動時に`DATA_DIR/cases/{case_id}`へ名前を変えて移す。

APIを呼ぶクライアントは`X-Review-Token`を指定する。POSTは`Content-Type: application/json`も必要。Originがある場合は起動したlocalhostと一致する必要がある。CLIなどOriginのないクライアントはトークンで操作する。ブラウザの別OriginへのCORS許可は提供しない。同一Originへフロントエンドを配置するか、フロントエンド用サーバーからAPIへ接続する。トークンを外部へ配布しない。

旧`/api/case`・`/api/change`などと`/api/v1/repository`は廃止し、HTTP 410を返す。APIは`/api/v1/`を使う。固定版を実行する場合はAPI起動にも`--repository-root DIR --execution-mode local|bubblewrap`を指定する。指定しないAPIサーバーは実行を有効にしない。現在の対応OSはLinux・macOS。Unix固有の処理を使うためWindowsではビルドできない。

## APIの契約

| メソッド・パス | 入力 | 出力・処理 |
| --- | --- | --- |
| GET `/api/v1/capabilities` | なし。トークン不要 | API版、機能、上限、解析の限界 |
| POST `/api/v1/cases` | `{title, id?, actor, reason}` | 事例を作る（No.037）。201 と `{case_id, view}`、`Location: /api/v1/cases/{case_id}/case`。`id` を省くと `case`。知らない項目（テンプレートや事例の中身）は400。同じ内容でも呼ぶたびに別の事例になる。詳細は[事例のAPI設計](詳細設計/API設計/事例.md#no037-事例の作成) |
| GET `/api/v1/cases` | クエリ `limit`（1〜200、省略時50）、`after`（前のページの `next`） | 事例の一覧（No.038）。`{cases: [{case_id, id, title, revision, updated_at}], next}`。`DATA_DIR/cases/` にあり版のある事例を、最後に更新した時刻の新しい順に返す。続きがなければ `next` は `null`。知らないクエリの項目は400。詳細は[事例のAPI設計](詳細設計/API設計/事例.md#no038-事例の一覧) |
| GET `/auth/github` | なし（クエリは400） | ログインの開始（No.039）。ログインあり（`app` の `--public-url` と `--allow-github-users`）でだけ使える。GitHub の承認の画面へ303で移し、`state` と PKCE の `code_verifier` を Cookie `domaid_login`（10分）に入れる。ログインなしでは404。詳細は[ログインのAPI設計](詳細設計/API設計/ログイン.md#no039-ログインの開始) |
| GET `/auth/github/callback` | クエリ `code`・`state`（GitHub が付ける）と Cookie `domaid_login` | ログインの戻り先（No.040）。`state` を Cookie と比べ、GitHub でコードをトークンに換えてユーザーを読み、`--allow-github-users` にあれば利用者とセッション（14日）を PostgreSQL に保存して、Cookie `domaid_session` を付けて `/` へ303。GitHub のトークンは保存しない。失敗は HTML の説明で返す（400 戻り方の誤り・コードの期限切れ、403 許可していないユーザー、502 GitHub の失敗）。ログインなしでは404。詳細は[ログインのAPI設計](詳細設計/API設計/ログイン.md#no040-ログインの戻り先) |
| POST `/api/v1/logout` | `{}`（Cookie `domaid_session` と、そのセッションの `X-Review-Token`） | ログアウト（No.041）。今のセッションの行だけを PostgreSQL から消し、Cookie `domaid_session` を消して204。同じ人のほかのセッションは残す。本文が `{}` でなければ400。ログインなしでは404。詳細は[ログインのAPI設計](詳細設計/API設計/ログイン.md#no041-ログアウト) |
| GET `/api/v1/me` | なし（ログインありは Cookie `domaid_session` とそのセッションの `X-Review-Token`、ログインなしはサーバーの操作トークン） | 自分の情報（No.042）。ログインありは `{"login": true, "github_login", "expires_at"}`、ログインなしは `{"login": false}`。操作トークンと GitHub の番号は返さない。クエリを付けると400。詳細は[ログインのAPI設計](詳細設計/API設計/ログイン.md#no042-自分の情報) |
| GET `/api/v1/cases/{case_id}/case` | 操作トークン | 最新のWorkspaceView。現在と観測時の判定、適用範囲、未回答、次の確認 |
| POST `/api/v1/cases/{case_id}/change` | ChangeRequest | 条件・出所・質問・依存先・判断の更新、報告観測の取り込み。更新後のWorkspaceView |
| POST `/api/v1/cases/{case_id}/compare` | expected_revision、check_id、before_id、after_id | 同じ確認事項の異なる二試行の判定と構成の差・不足 |
| GET `/api/v1/cases/{case_id}/backup` | 操作トークン | 開始時に読んだ版までの全履歴。取得中の新しい更新は含めない |
| GET `/api/v1/cases/{case_id}/execution` | 操作トークン | 起動時に許可した固定版実行の対象・方式・現在のジョブ |
| POST `/api/v1/cases/{case_id}/execute` | expected_revision、actor、reason、recipe | 指定したリポジトリの固定版実行を受付。HTTP 202 |
| POST `/api/v1/understand` | UnderstandRequest | 公開GitHubの読取、サーバーが保存した読取記録の参照・解析。コード本文は受け付けない |
| GET `/api/v1/observation-kinds` | 操作トークン | 確かめたい部分に対応づける観測の種類。判定に使える種類、記録のみ、推定、基盤が未対応の種類を区別する |
| GET `/api/v1/agent` | — | 画面版のみ。AIエージェント（domaid-ai）の設定の有無。接続先と共有トークンは返さない |
| POST `/api/v1/cases/{case_id}/agent/propose` | `{check_id, request?, confirm?}` | 画面版のみ。読み取り専用。`confirm` が無ければ送らずに、送る内容（確認項目の文・追加の依頼・確かめたい部分のID・文・観測の種類と、固定の説明文）とその SHA-256 を返す（`stage: "preview"`）。`confirm: {payload_sha256, synthetic_only: true}` のときだけ、組み立て直した内容が同じ SHA-256 なら送り、「確かめる部分」の案（下書き）・質問・試験で扱わない範囲を返す。判定条件の対応づけを含む案・domaidにない観測の種類の案は受け取らない。保存はしない（人が選んだ案を画面から `set_aspects` で追加する） |
| POST `/api/v1/cases/{case_id}/agent/explain` | `{check_id, confirm?}` | 画面版のみ。読み取り専用。送る内容は確認項目の文（Check）と、判定・確認項目の通過・部分ごとのID・文・観測の種類の名前・状態・詳細（CheckView）。`confirm` の扱いは propose と同じ。判定と状態はdomaidの値で上書きして返し、AIの文は `explanation` だけ |
| POST `/api/v1/agent/scan` | `{summary, confirm?}` | 画面版のみ。事例の記録は読まず、保存もしない。送る内容は人が書いたシステムの説明だけ（`{system: {summary, excerpts: []}}`。コード・実行記録・ログは送らない）。`confirm` の扱いは propose と同じ。ガイドラインとの照合の候補（要求・該当の見込み・出典・確かめ方・未確認の点）、照合できなかったこと、出典ごとの状態を返す。文書・ページ・SHA-256のそろった出典がない候補を含む応答は受け取らない。domaidの試験で確かめられるか（`executable_check`・`support`）は、AIの値ではなくdomaidの観測の種類の一覧で決める。候補は適合・準拠・安全性の判断ではなく、確認項目にも判定にも入らない |
| GET `/api/v1/requirement-map` | クエリ `document_id`（英小文字・数字・ハイフンの64文字まで） | 画面版のみ。要求の地図（No.043）。AIエージェントから文書の要求の一覧を読み、要求ごとの確かめ方の区分（`test`・`examine`・`interview`・`outside`）を domaid の観測の種類と故障の一覧から決めて返す。`{document_id, source_id, document, sha256, stale, domaid_version, faults, totals, share, outside_reasons, by_axis, requirements[]}`（`by_axis` は RASIS の観点・共通フレームの工程・V字のテストの段階・決まりを負う側（`owners`）ごとの件数と割合）。AIエージェントへは文書の ID だけを送り、事例の記録は読まず、保存もしない。AIエージェントが未設定・形の不正なクエリは400、一覧の無い文書は404。詳細は[要求の地図のAPI設計](詳細設計/API設計/要求の地図.md#no043-要求の地図) |
| GET・POST `/api/v1/prepublish` | GET はクエリ `lang=ja\|en`（省略可）。POST は `{url?, lang?}` | `domaid prepublish DIR --serve` で起動したサーバーだけ（画面版・API だけのサーバーには無い）。公開前チェック（No.044・No.606）。対象のディレクトリは起動のときに決まり、本文では受け付けない。GET は `{root, lang, text}`、POST は `{found, display, report}`。事例の記録は読まず、何も保存しない。詳細は[公開前チェック](prepublish-check.md#経路no044) |
| POST `/api/v1/agent/flow-profile` | `{repository, commit, summary?, confirm?}` | 画面版のみ。照合に使う文書の分野を決める、リポジトリの特徴の推定。保存した読取記録のファイルのパス（秘密の値を持つことが多い種類は除く、2万件まで）、依存関係の定義（`package.json`・`pyproject.toml`・`Cargo.toml`・`go.mod`・`requirements*.txt`。`node_modules`・`vendor` の中は除く。20件まで、1件20万文字で切る）、説明を `{summary, paths, manifests[{path,text}]}` としてAIエージェントの `/v1/profile` に送る。AIエージェントは決まった手がかりと照らすだけで、モデルへは送らない。`confirm` の扱いは propose と同じで、確認の段階の `destination` にモデルへ送らないことを示す。返す内容は `traits[{id,label,evidence[{kind,signal,ref,matched}]}]`、`known_traits[{id,label}]`、`uncovered_traits`、`manifests_skipped`。一覧（`known_traits`）にない特徴を返す応答は受け取らない |
| POST `/api/v1/cases/{case_id}/agent/flow-scan` | `{repository, commit, files[], summary?, answers[{question,answer}]?, confirm?, screen_evidence?, traits?}` | 画面版のみ。新しい流れの照合。`traits` は人が確かめたリポジトリの特徴のID（英小文字・数字・`_`・`-`、50件まで）で、指定するとAIエージェントへ `traits` として送り、AIエージェントは分野を問わない文書と、条件に当てはまる分野の文書だけで照合する。指定しない場合の送信内容は従来と同じ。`screen_evidence`に事例の試行のIDを指定すると、その試行の画面の構造の記録を `system.screens`（`run_id`、`image_digests`、`records[]`）として添え、読んだコミットを `system.code_commit` で別に送る。指定しない場合の送信内容は従来と同じ。候補には根拠の種類 `basis`（`code`、`screen`）が付く。画面の参照は、渡した記録の `ref`（`screen:<SHA-256>`）と全体が一致するものだけを受け取る。渡していない画面を指す参照と、`ref` に欄などを指す文字を続けた参照を含む応答は受け取らない。送る内容の形は `tests/contract/agent/` のファイルに固定し、AIエージェントの側が同じファイルを入力にして試験する。保存した読取記録から選んだファイル（1〜40件、1件2万文字・合計40万文字まで）を読み、`{system: {summary, excerpts[{ref,text}]}, answers}` を送る。`confirm` の扱いは propose と同じ。返す内容は `/api/v1/agent/scan` に加えて、ヒアリングの質問 `questions[{id,text,why,options}]`、候補ごとの `priority`（`high`・`medium`・`low`。AIエージェントが決まった規則で付ける）・`patient_data`・`system_refs` |
| POST `/api/v1/cases/{case_id}/agent/investigate` | `{repository, commit, operation, summary?, architecture?, exclusions[]?, rounds?, confirm?}` | 画面版のみ。操作を出発点に、AIエージェントとの往復で固定したコミットのコードをたどり、懸念を受け取る（#230）。`confirm` が無ければ送らずに、範囲（リポジトリ、コミット、対象の操作、説明、送らないパスの全体、往復と量の上限）とその SHA-256 を返す（`stage: "preview"`）。`confirm: {scope_sha256}` が同じ値のときだけ、固定したコミットを取得して往復を回す。AIが求めた検索・一覧・読み取りに、送らないパスを除いて答える。返すのは `stage: "done"`、`stopped_by`（`concluded`、`rounds`）、`rounds`、懸念 `concerns[{id,estimate,evidence[{path,start,end}],concern,basis,check}]`、`questions`、送った資料の要約 `material`（読み取りはファイルと範囲とオブジェクトID、検索は語と、送ったファイルと行の範囲 `ranges`。中身は含まない）、往復の記録のID `record`、トークン数の合計 `usage`（送った往復の数 `calls`、トークン数を受け取れた往復の数 `reported`、`input_tokens`、`cached_input_tokens`、`output_tokens`。受け取れなかった往復があるか、分からない数がある項目は `null`）。往復の記録は事例の `investigations/` に残る。この調べで返していない行を根拠にした懸念を含む応答は受け取らない。AIエージェントの呼び出しが失敗した往復は、同じ送信内容で1回だけやり直す。AIエージェントが渡せなかった求め（`rejected`）は、理由を資料に入れて次の往復で伝える。懸念はコードからの推定で、観測でも判定でもない |
| POST `/api/v1/agent/ask` | `{question, confirm?}` | 画面版のみ。利用者からの質問を、取り込んだ文書だけを根拠に答えてもらう。文書・ページ・SHA-256のそろわない出典を含む回答は受け取らない |
| POST `/api/v1/cases/{case_id}/agent/plan` | `{repository, commit, files[], summary?, answers?, findings[{id,requirement,how,source?}], confirm?, screen_evidence?, evidence[{path,start,end,commit?}]?}` | 画面版のみ。試験の案（`tests[{id,name,kind,finding_ids,steps,pass,observation,observation_label}]`）。渡していない候補・二つの試験に入った候補・判定に使えない観測の種類・手順か合格の条件のない試験を含む案は受け取らない。案は人が了承するまで実行されない。`source: "concern"` の候補は、コードをたどって出た懸念で、懸念が起きていないことを確かめる試験にする（省略はガイドラインの候補で、AIエージェントへ送る形は従来どおり）。`evidence` は懸念の候補の根拠の行で、行の前後10行を行番号つきで切り出し、照合で読んだファイルの抜粋とは別に送る（範囲は60件まで、1つ400行まで、合計10万文字まで、同じ範囲は一度だけ）。`files` が空でも `evidence` があれば受け付ける。`evidence.commit` を書くと、そのコミットの行を読み、参照に `@コミット` を付ける（前のコミットから引き継いだ懸念） |
| GET/POST `/api/v1/cases/{case_id}/flow` | POST は `{repository, commit, record}` | 画面版のみ。新しい流れの途中の記録（照合の結果・ヒアリング・試験の案・了承した試験・結果の控え）を事例のディレクトリの `flow.json` に保存する。判定と観測の状態は事例の記録が正で、ここには画面の流れを続けるための控えだけを置く。2MiBまで |
| POST `/api/v1/cases/{case_id}/link-changes` | `{check_id, recipe}` | 読み取り専用。確認項目に保存した対応づけごとに、これから実行する試験設定と指紋が一致するか（`unchanged`・`changed`・`not_in_trial`）と、対応づけた時点から変わった設定の値（区分・場所・前・後）を返す。比較できないことは`uncomparable`に示す。コンテナの環境変数の値は記録・比較しない |
| GET `/api/v1/cases/{case_id}/architecture` | 操作トークン | 事例の版、保存した構成モデルと対応づけ。返す項目は下の「図の配置との照合」を参照 |
| GET `/api/v1/profiles` | 操作トークン | 確認候補のテンプレートとカタログ版。業務要件や判定結果ではない |
| GET `/api/v1/cases/{case_id}/report` | 操作トークン | 事例から組み立てた確認資料（JSON） |
| GET/POST `/api/v1/cases/{case_id}/report-html` | POST は `{expected_revision}` | 確認資料の単独HTML。POST は版が違えば409 |
| GET `/api/v1/cases/{case_id}/browser-screenshot/{evidence_id}/{step_id}` | 操作トークン | ブラウザ試行の画面写真（`image/png`）。対応するものが無ければ404 |
| GET/DELETE `/api/v1/jobs/{id}` | 操作トークン | `Prefer: respond-async` で受け付けた処理の状態と結果。DELETE は待機中の処理を取り消す |
| GET `/api/v1/ai` | 操作トークン | 画面版のみ。AI説明の設定の状態 |
| POST `/api/v1/ai` | `{repository, commit, question, path?, line?}` | 画面版のみ。読取記録のコードについてのAIの説明 |
| POST `/api/v1/branches` | `{url}` | 画面版のみ。読み取り専用。リポジトリのブランチの一覧。対象のコードは読まない |
| POST `/api/v1/runnable` | `{repository, commit}` | 画面版のみ。読み取り専用。読み取ったコードから、依存の少ないアプリとして動かせるかを判定する。対象は起動しない |
| POST `/api/v1/prepare` | `{repository, commit}` | 画面版のみ。実行の設定が要る。固定コミットの取得だけを行い、対象のコード・インストールスクリプトは起動しない |
| GET `/api/v1/browser-recipes` | 操作トークン | 画面版のみ。運営者が指定したディレクトリにあるブラウザ試行の手順の一覧。未指定なら空 |
| POST `/api/v1/system-diagram` | `{repository, commit, refresh?, revision?}` | 画面版のみ。システム構成図の生成（AIを使う） |
| POST `/api/v1/system-diagram/question` | `{repository, commit, revision, object_id?, question}` | 画面版のみ。構成図についての質問への回答（AIを使う） |
| POST `/api/v1/system-diagram/dialogue/read` | `{repository, commit, revision, object_id?}` | 画面版のみ。図の固定版に対応する対話の記録を読む |
| POST `/api/v1/cases/{case_id}/system-diagram/dialogue` | `{binding, expected_turn, audience, question}` | 画面版のみ。図についての対話を1往復進める（AI または Dify）。結果は AI の下書きとして保存する |

POST入力は1MiBまで。更新は`expected_revision`を照合し、別の更新があればHTTP 409を返す。不正な形式や対応しない操作は400、トークン・Origin・権限の不一致は403、未定義のパス、未保存の読取記録・構成図は404。HTTP受付にはaxumを使い、長い読取・AI処理は4件まで同時に処理する。超過時は503。失敗した更新を成功した事例版として保存しない。

`ChangeRequest`は次の形を使う。利用者や入力元が期待する動作を記入する。初期条件や回答を自動では生成しない。

```json
{
  "expected_revision": 1,
  "actor": "記入者",
  "reason": "条件を追加する理由",
  "action": {
    "op": "add_check",
    "check": {
      "id": "delivered",
      "version": 1,
      "text": "通知を読み出した結果が入力と一致する",
      "origin": "この条件を決めた発言・資料",
      "source": null,
      "observation": null,
      "rule": "manual_only",
      "dependencies": [],
      "questions": []
    }
  }
}
```

`set_aspects`は、確認項目のどの部分を、どの観測の種類とどの判定条件で確かめるかを登録し直す。`aspects`の各要素は`id`、`text`、`origin`、`observation`（`observation-kinds`のidか`null`）、`trial_checks`。`trial_checks`の各要素は`id`と、登録時に送る`definition`（`check`: 試験案の`TrialCheck`、`recipe`: その判定条件が属する試験設定）または内容の指紋`fingerprint`（試験案を使わない試行では`Criterion`の指紋）。指紋は判定条件の内容と、起動・引数・入力・故障・保存先・読み直し・待つプロセス・コンテナ・HTTP操作・ブラウザ操作（準備・操作・DBの問い合わせ先）から計算し、固定版（コミット）・確認項目ID・待機上限は含めない。サーバーは`definition`を指紋と説明`label`に変えて保存し、本体は残さない。`definition`を送らない対応づけは保存済みの指紋をそのまま保ち、現在の試験設定に合わせて更新しない。内容も指紋もない対応づけ、識別子と内容が食い違う対応づけ、判定に使えない種類への対応づけは400。登録は試行結果の解釈であり、条件の版は変えない。`WorkspaceView.checks[].coverage`は、適用できる最新の試行の判定条件ID・観測方法・内容の指紋に照合した部分ごとの状態（`observed`、`contradicted`、`not_observed`、`not_in_trial`、`method_mismatch`、`definition_changed`、`unlinked`、`undefined`、`unsupported`、`not_judged`、`no_evidence`）を返す。識別子と観測方法、判定条件の文面が同じでも、範囲・期待・対象、または操作対象・引数・観測先などの試験設定が変わった試験には前の対応づけを適用しない（`definition_changed`）。`verdict`は試行の判定、`verification_passed`は試行の判定が満たされ、かつ登録した部分をすべて観測した場合だけ真。部分が未登録の確認項目は通過にならず、「採用する」の判断を記録できない。文章の一致から対応づけを自動で決めない。

actionのその他の型は`src/workspace.rs`の`Change`を参照する。HTTPでは、サーバー上の任意ディレクトリを読む`import`操作は受け付けない。ファイルのバックアップ・復元は下のCLIを使い、HTTPで復元先を指定する操作は提供しない。

## 言語に依存しない報告観測

`configure_reported_observation`で`criterion`の観測名`assertion`と対象`subject`を条件へ対応づける。条件版が変わり、依存先`report-CHECK_ID`を追加する。固定版Node.js/Python実行の`configure_observation`とは別の規則`reported_assertion`になる。対応する条件の識別子は121文字以内で指定する。

```json
{
  "op": "configure_reported_observation",
  "check_id": "delivered",
  "criterion": {"assertion": "readback_matches", "subject": "notification-1"}
}
```

取り込みは`import_reported`を使う。conditionの識別子・版・文・出所と、trace.sourceを現在の条件と照合する。code sourceがない条件では両方nullにする。ある場合は同じ固定コード参照を渡す。sourceは報告者が対応づけた参照先で、基盤がそのコードを実行した証明ではない。

```json
{
  "op": "import_reported",
  "condition": {
    "id": "delivered", "version": 2,
    "text": "通知を読み出した結果が入力と一致する",
    "origin": "この条件を決めた発言・資料", "kind": "custom"
  },
  "trace": {
    "schema_version": 1,
    "correlation": {"run_id": "trial-1", "record_id": "notification-1", "attempt_id": "trial-1-attempt"},
    "producer": "報告するアプリ・観測器", "origin": "観測方法と報告の出所",
    "completed": true, "source": null,
    "context": {"input": {"message": "合成の通知"}, "runtime": "使用した実行環境"},
    "observations": [{
      "sequence": 1,
      "correlation": {"run_id": "trial-1", "record_id": "notification-1", "attempt_id": "trial-1-attempt"},
      "assertion": "readback_matches", "subject": "notification-1",
      "outcome": "pass", "detail": "実際に確認した方法と結果", "source": null
    }]
  }
}
```

報告は1MiB・2000観測まで。順序番号は1から連続し、全観測の試行・データ・試行内の識別子がtraceと一致する必要がある。同じ試行を同じ条件へ二度取り込まない。producer・origin・source・contextを構成として保存し、その値が変わった場合は古い根拠の適用範囲を確認する。宣言した他の依存先も取り込み時の値を保存する。

| 報告 | 観測時の判定 |
| --- | --- |
| 選んだ観測名・対象のpassだけ | 条件を満たす（報告された範囲） |
| 選んだ観測名・対象のfailだけ | 条件を満たさない |
| 同じ対象にpassとfail | 判定できない |
| 観測なし・completedがfalse | 判定できない |
| 順序・識別子・形式が不正 | 取り込みを拒否する |

終了コード0や以前の成功を、不足する報告の代わりに使わない。未回答の利用条件、参照コード・条件版・依存先の変更がある場合は、観測時の成功とは別に現在の判定を再確認待ちにする。

reportedのmanifestは取り込みを処理した基盤の情報と取り込み時刻を含む。外部アプリの実行環境・入力・計測条件はtrace.contextへ記録する。基盤側のOS等を外部アプリの環境の証明として読まない。署名・本人確認・独立検証は提供しない。

## コード読取と解析

ReaderRequestは次の三形式を使う。

```json
{"operation":"read","url":"https://github.com/OWNER/REPO","reference":"main"}
```

```json
{"operation":"analyze","snapshot":{},"path":"src/main.rs","line":1}
```

```json
{"operation":"file","snapshot":{},"path":"src/storage.rs"}
```

analyze・fileのsnapshotには以前返したsnapshotの実値を渡す。空のオブジェクトは有効な記録ではない。応答にschema_version、snapshot、model、guide、callers、limitsがある。関数を指定すると、入力・分岐・待機・戻りの記述と呼び出し候補、呼び出し元を返す。コードの本文・宣言・作者の説明を同じ版に固定する。対象リポジトリのプログラムは実行しない。

初回は最大4並列で24ファイル、各128KiBまで。読取と解析は同じ30秒の期限を使い、解析の反復で期限を確認する。Rustの処理は子プロセスの強制終了ではないため、期限を超えた直後の停止は保証しない。宣言の解析は中括弧の入れ子128段までとし、超えた入力は結果を返さずエラーにする。出力はread・analyze・fileが8MiB、その他が16MiBまで。HTTPSの接続先はapi.github.comとraw.githubusercontent.comだけで、リダイレクトには従わない。サーバーが設定したHTTP(S)プロキシとNO_PROXYを使い、証明書はOSの信頼設定で検証する。Linuxで独自CAを使う場合はSSL_CERT_FILE・SSL_CERT_DIRも利用できる。NODE_EXTRA_CA_CERTSはRustの読取には使わない。HTTPからこれらの値を上書きする操作はない。未読・取得失敗・途中で切れた一覧を、リポジトリ全体の解析として扱わない。AIによる業務上の意味の説明と完全な束縛解析は未実装。保存したsnapshotの真正性は保証しない。詳しい構文の範囲は[理解の仕様](repository-understanding.md)。

## 比較とバックアップ・復元

Rustの比較はHTTPとCLIで同じ関数を使う。JSONの整数をJavaScriptの数値へ変換せずに比較する。参照コード、条件と観測規則、実行／報告の構成、入力、環境、宣言した依存先を比較し、不足する項目をunknownにする。結果の差だけで改修の因果効果を特定しない。

```bash
cargo run -- case compare CASE_DIR --before evidence-1 --after evidence-2 --condition delivered
cargo run -- case backup CASE_DIR --output NEW_BACKUP.json
cargo run -- case restore NEW_CASE_DIR NEW_BACKUP.json
```

バックアップは全版の事例、取り込まれた観測、質問・回答、判断、判断当時の根拠、更新履歴を保存する。形式・連続した版・事例ID・以前の根拠と判断の保持・判断当時の条件版・試行識別子・質問と参照版との対応を検査して復元する。旧版の判定器が残した説明・判断を現在の規則で再計算して書き換えない。最大1000版・32MiB。既存のディレクトリへ復元しない。途中で失敗した復元先はrestore.pendingを残し、正常な事例として開かない。

元のrunsの作業領域、Gitのコピー、答え合わせ用のtruth、出力全文は含めない。取り込み時に保存した観測・出力の抜粋は含む。再試験には対象のGit固定版と実行環境を別途用意する。バックアップの内部整合性を確認しても、その報告の真正性や外部状態を証明したことにはならない。

## 観測を除いた再判定

`case rejudge` は、事例の根拠の写しから、指定した観測（`stdout`・`stderr`・`readback_output`・`stored_file`）を除いて判定し直し、印（`rejudge`：元の根拠のIDと除いた観測）を付けた新しい根拠として足す。除いた観測を読む判定条件は未観測になり、写しからその出力の抜粋を消す。元の根拠と `runs/` は書き換えない。事例の結果は最後の根拠から作るので、足した後の結果は写しの結果になり、新しい流れ（`/flow`）の結果の画面と比較の表に印を示す。HTTP の `POST /api/v1/change` では受け付けない（403）。比較実験 #390 の記録不足のための機能で、詳しくは[試行の詳細設計](詳細設計/API設計/試行.md#no518-観測を除いた再判定cli)。

```bash
cargo run -- case rejudge CASE_DIR --evidence evidence-3 --without readback_output --actor TEXT --reason TEXT
```

## 再現と読む順番

```bash
cargo build --locked
npm run test:backend
```

`tools/backend-demo.mjs`は合成のPython接続例を別プロセスで動かし、報告の取り込み、判断、再試験、比較、バックアップ、復元をAPIとCLIで確認する。`examples/general-observations/producer.py`を他言語の接続例へ置き換える場合も、同じJSON形式で報告する。

読む順番は`src/reported.rs` → `src/workspace.rs`の報告取り込み → `src/comparison.rs` → `src/backup.rs` → `src/review.rs` → `tools/backend-demo.mjs`。旧VitalSensing専用アダプターは廃止し、現在の固定版実行・報告観測を使う。現在の実行状態はサーバー単位の一件で、サーバー停止・再起動後のジョブ再開やキャンセルは未対応。複数人の公開サービス、任意アプリの自動ビルド・自動計測、実参加者の理解評価、実CASE-001・AWS・iOSは別の残件。


## Rustによる読取・解析（#144）

`src/reader.rs`が要求を受け、`src/reader/github.rs`で固定版を取得する。`analysis.rs`と`comprehension.rs`が宣言・参照・呼び出し候補を抽出し、`overview.rs`・`inquiry.rs`・`plan.rs`が概要・質問への箇所集め・試験計画を返す。読取・解析のためのスクリプトや一時ディレクトリを作らず、対象のコードも実行しない。

入力済みのsnapshotの解析は通信せず、トークンファイルも読まない。追加の本文が必要な操作だけがHTTPクライアントを作る。EEL_GITHUB_TOKEN_FILEの値はサーバーだけが読み、api.github.comへの要求ヘッダーにだけ付ける。raw.githubusercontent.comへは付けない。通信エラーにはURL・ヘッダー・応答本文を含めない。

候補の優先順位と24ファイルの上限を保つ。候補内の同順位はロケール依存の並びからパスのバイト順へ変更し、並列取得した本文も候補順で記録する。同じ優先順位に大小文字・記号が混在する場合、初回に選ぶファイルが従来と異なることがある。必要な本文は追加で読める。

旧`explore`画面とJavaScript側の解析は2026年10月24日に廃止した。現在の画面はRustの読取・解析APIを使う。


ブラウザ試行の画面写真は、認証付きの `GET /api/v1/browser-screenshot/{evidence_id}/{step_id}` で取得する。成功時は`image/png`、対応するファイルがない場合は404。任意のファイルパスは指定できない。事例内の実行フォルダーにある宣言済みの写真だけを扱い、バックアップのJSONには写真を含めない。


## 確認モードと確認資料（2026-10-18、#159）

事例の読取は形式1・2に対応する。初めてモードを記録すると形式2へ移行する。モード未選択の旧形式では汎用の候補を表示し、選択済みの履歴は補わない。全版バックアップは移行前後を保存する。形式2の事例には対応したバイナリを使う。

| 操作 | 内容 |
| --- | --- |
| GET /api/v1/profiles | 確認候補とカタログ版を返す。業務要件や判定結果ではない |
| POST /api/v1/cases/{case_id}/change、select_profile | actionにdomainをgeneralで指定する。選択履歴を追記する。medical は2026-12-13に廃止し、指定すると拒否する（保存済みの事例の medical の記録は読める） |
| POST /api/v1/cases/{case_id}/change、add_profile_check | template_idとselection_versionを指定する。現在の候補を未確認の条件として追加する |
| GET /api/v1/cases/{case_id}/report | 一つの事例版の確認資料をJSONで返す |
| GET /api/v1/report-html | 読み出した事例版の単独HTMLを返す |
| POST /api/v1/report-html | expected_revisionをプレビューの事例版と照合してHTMLを返す。更新されていれば409 |

すべて既存のv1 APIのトークンを使う。確認資料を認証なしの旧/api/report経路からは返さない。変更操作には従来どおりexpected_revision・actor・reasonが必要。医療モードを選んでも権限や実行方式は変わらない。

詳細と出力に含めない情報は[確認モードと参照アプリ](modes-and-queue.md)を参照する。説明の詳しさの変更はブラウザだけで行い、APIの判定結果は変更しない。


## 図の配置との照合（#161）

GET /api/v1/architectureのlayoutsに、保存した構成モデルのmodel_id・model_versionと表示に使えるlayout_model_idを返す。図に描く構成と環境が一致しないモデルには対応を返さない。コードのコミットとモデルの版、根拠の参照はmodelsとlinksで保持する。配置の一致だけでは観測済みとしない。

### 読取記録の参照

`read`または`open`にGitHub URLとreferenceを渡すと、サーバーが取得したコミットと本文を保存する。`analyze`・`overview`・`architecture`・`inquire`・`function`・`file`・`plan`はrepositoryと40桁のcommitで保存済みの記録を参照する。snapshotやfilesを入力すると400を返す。ライブラリのReaderRequestによるオフライン解析はHTTPには公開しない。

```json
{"operation":"analyze","repository":"owner/repository","commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","path":"src/main.rs","line":1}
```

画面版のトークンはHTMLにも含まれ、同じ端末内の別プロセス・利用者を認証するものではない。API専用モードはHTMLを配信せず、所有者だけが読めるトークンファイルを使う。

### 長い処理

読取・AI・環境準備のPOSTに`Prefer: respond-async`を指定すると202と`kind: request`のジョブを返す。`GET /api/v1/jobs/{id}`で待機中・実行中・完了と結果のHTTPステータスを取得する。画面はこの経路を使う。ジョブは最大12件を受け付け、結果を含む履歴は最大16件をメモリーに保持する。再起動で失われる。

`DELETE /api/v1/jobs/{id}`は待機中の処理を取り消す。実行開始後は結果の待受を中止するが、送信済みのAI処理や保存の完了までは取り消せない。同期クライアントはPreferなしで従来どおり結果を受け取れる。

### 事例の保存形式

事例は`DOMAID_DATABASE_URL`で指定したPostgreSQLの`domaid`スキーマへ保存する（2026-12-15の本人の判断。SQLiteには保存しない）。版ごとにトランザクションで確定し、変更しない項目の本文はSHA-256で事例の中だけで共用する。本文はJSONのバイト列（`bytea`）で持ち、`jsonb`にはしない（キーの順序が変わり、SHA-256と保存時の順序が保てないため）。表は最初の接続で作り、当てた番号を`domaid.schema_migrations`に残す。設定がないと、事例を扱う操作は設定方法を示して止まる。

事例ディレクトリの`case.json`が、PostgreSQLの事例（`domaid.cases`の`id`）を指す。試行の出力・画面の写し・調査の記録などのファイルは、今までどおり事例ディレクトリに置く。同じ事例の書き手は`SELECT ... FOR UPDATE`で1つに絞り、5秒待っても進めなければ「別の更新が進行中です」を返す。古い版を元にした更新は、今までどおり「別の更新があります」で拒否する。読み込みは`REPEATABLE READ`の1つのスナップショットから読み、確定途中の版を混ぜない。全表に`case_id`を持ち、`domaid.cases.owner_id`は利用者の認証を入れるまで空のまま置く。

旧形式（`workspace.sqlite3`、さらに古い`revisions/*.json`）の事例は、開くと`domaid case migrate CASE_DIR`を案内して止まる。移行コマンドは旧形式を読むだけで書き込まず、全版を1つのトランザクションでPostgreSQLへ書き、確定前に全版を読み直して元と一致することを確かめる。一致しなければ何も確定しない。確定後に`case.json`を置き、元のファイルを`workspace.sqlite3.migrated`（または`revisions.migrated`）へ改名して残す。2回目以降は何もしない。`case.json`を置いた後、改名の前に止まった場合は、次の実行が全版の一致を確かめてから改名を終える。移行前の版のdomaidへ戻す場合は、`.migrated`を元の名前に戻し、`case.json`を消す（移行後に足した版は戻らない）。

PostgreSQLへの接続を暗号化するかは、URLの`sslmode`で決める。`disable`は暗号化しない。`prefer`（省略時）はサーバーがTLSに対応していれば使い、対応していなければ暗号化せずにつなぐ。`require`はTLSでつなげなければ止まる。【設計判断】TLSを使うときは、`sslmode`によらずサーバーの証明書と名前を必ず検証する（libpqの`require`は検証しないが、検証しないTLSは成りすましを防げないため、`verify-full`と同じ扱いにする）。検証に使う認証局は、`DOMAID_DATABASE_CA_FILE`にPEMのファイルを指定すればそのファイルの証明書だけ、指定しなければOSの信頼する認証局（`rustls-platform-verifier`。GitHubの読み取りと同じ）を使う。TLSは`rustls`（暗号の実装は`ring`）で行い、SCRAMのチャネルバインディング（`channel_binding=require`）にも対応する。接続に失敗したときは、原因の連鎖（証明書の検証の失敗、サーバーが拒否した理由など）をエラーに含める。接続文字列は含めない。

PostgreSQLへの接続は使い回す。使い終わった接続を取っておき、次の読み書きで使う（TLSの握手と認証を毎回しないため）。同時に開く接続は`DOMAID_DATABASE_MAX_CONNECTIONS`（既定10）までで、上限に達したら接続が空くのを5秒待ち、空かなければ「事例の保存先への接続が混み合っています」を返す（HTTPでは409）。トランザクションの途中で手放された接続（失敗やパニックで確定・取り消しまで行かなかったもの）は使い回さずに閉じる。サーバーの再起動などで切れた接続は、取り出すときに捨てる。

全版JSONバックアップと復元の形式は維持する。通常保存の上限は64MiB、互換バックアップは1000版・32MiBの上限がある。
