# No.043 要求の地図

- 詳細設計：`docs/詳細設計/API設計/要求の地図.md` の [No.043](../../詳細設計/API設計/要求の地図.md#no043-要求の地図)、方針は [要求の地図（設計の方針）](../../詳細設計/要求の地図.md)
- テストコード（書く場所）：単体 `src/requirement_map.rs` の `#[cfg(test)]`（区分の決め方と、偽のAIエージェントを立てた読み出し）、結合 `tests/requirement_map.rs`（AIエージェントを設定しない画面版のサーバーを、`tests/support/http.rs` の `call_app` で HTTP で呼ぶ）

## 更新履歴

| 日付 | 概要 | 更新者 |
| :--- | :--- | :--- |
| 2026-12-30 | 決まりを負う側（`by_axis.owners`）の N08 を足した | Claude |
| 2026-12-24 | 軸ごとの件数と割合（`by_axis`）の N06・N07 を足した（#362・#367・#368） | Claude |
| 2026-12-21 | 決めごと（D-013 と【設計判断】）を設計書に書いたのに合わせて、N05（割合）を足し、V04・E02・E03 の期待する結果をエラーの判定順にそろえた | Claude |
| 2026-12-21 | 新規作成 | Claude |

## 1. 観点表

| 分類 | 観点 | 根拠（設計書の記述） |
| :--- | :--- | :--- |
| N | 4つの区分それぞれに分かれる要求と、区分ごとの件数。レビュー前の件数。割合（`share`）を、AIの仕分けのままの値と人が確かめた値に分けて返すこと。AIエージェントの値（文書の名前・SHA-256・`stale`）を写すこと | 要求の地図.md#区分の決め方、#no043-要求の地図 の「レスポンス」 |
| V | `document_id` が無い・形が不正・知らないクエリの項目。AIエージェントの応答の形が不正 | #no043-要求の地図 の「リクエスト」、【決定待ち】のエラー |
| A | 該当なし（操作トークンの検査は全 API 共通。この API に固有の認可は無い） | #no043-要求の地図 の「呼べる人」 |
| B | 区分の決め方の5段の順番（観測と故障の組み合わせ、`RecordedOnly`、知らない観測・故障、`declaration`）。基盤の外の理由 | 要求の地図.md#区分の決め方 |
| E | AIエージェントが設定されていない・つながらない・404（文書が無い、一覧が無い）・500 を返す | #no043-要求の地図 の「エラー」、`src/agent.rs` の既存の扱い |
| S | AIエージェントへ送るのは文書の ID だけ。共有トークンを応答に出さない | #no043-要求の地図 の「副作用」、AGENTS.md の「AIへ送る内容」 |
| D | 事例の記録を読まず、何も保存しない | #no043-要求の地図 の「処理」 |

### デシジョンテーブル：区分の決め方

| 条件 / 結果 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
| :--- | :-: | :-: | :-: | :-: | :-: | :-: | :-: | :-: | :-: |
| `observation` がある | Y | Y | Y | Y | Y | Y | N | N | N |
| 観測の種類の `Support` | Judged | Judged | Inference | RecordedOnly | Unsupported | 知らない種類 | — | — | — |
| `needed_fault` | 無い か `TrialFault` にある | `TrialFault` に無い | — | — | — | — | — | — | — |
| `confirm_by` | — | — | — | — | — | — | code | declaration | interview |
| → 区分 | 試す | 基盤の外 | 調べる | 基盤の外 | 基盤の外 | 基盤の外 | 調べる | 調べる（#261 まで判定しない） | 聞く |

## 2. テストパターン

| ID | 前提 | 操作 | 期待する結果 | レベル | 優先度 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 043-N01 | 偽のAIエージェントが、デシジョンテーブルの1〜9に当たる要求を1件ずつ持つ一覧を返す（`stale: false`、1の要求だけ `reviewed: false`） | 要求の地図を読む | 各要求の `category` がデシジョンテーブルの結果どおり。`totals` は試す1・調べる3・聞く1・基盤の外4、`unreviewed` 1。`document_id`・`source_id`・`document`・`sha256`・`stale` はAIエージェントの値と同じ | 単体 | 高 |
| 043-N02 | N01 と同じで、AIエージェントが `stale: true` を返す | 要求の地図を読む | 200 相当で `stale` は真。件数は N01 と同じ | 単体 | 中 |
| 043-N03 | 偽のAIエージェントが、要求が0件の一覧を返す | 要求の地図を読む | `requirements` は空、`totals` はすべて0 | 単体 | 低 |
| 043-N04 | N01 と同じ | 要求の地図を読む | 応答に `domaid_version` と、区分を決めたときに扱えた故障の一覧（`faults`）が入る。`faults` に `relay_cut` があり `normal` は無い | 単体 | 中 |
| 043-N05 | N01 と同じ（`reviewed: false` の1件は、デシジョンテーブルの1に当たる「試す」の要求） | 要求の地図を読む | `share.all` は `test` 1・`denominator` 5・`ratio` 0.2。`share.reviewed` は `test` 0・`denominator` 4・`ratio` 0。試すと基盤の外が0件の一覧では `ratio` が `null` | 単体 | 高 |
| 043-N06 | 偽のAIエージェントが、`rasis`・`processes`・`test_levels` を持つ要求を返す（試すの要求に `integrity` と `security`、基盤の外の要求に `integrity`、聞くの要求に値なし） | 要求の地図を読む | `by_axis.rasis.integrity` は試す1・基盤の外1・`share.all.ratio` 0.5、`by_axis.rasis.security` は試す1、値の無い要求は `by_axis.rasis.none` に数える。`requirements[]` に3つの値が写る | 単体 | 高 |
| 043-N07 | 偽のAIエージェントが、3つの項目を返さない（domaid-ai#48 より前の形） | 要求の地図を読む | 地図を返し、すべての要求が各軸の `none` に数えられ、`requirements[]` の3つは空の配列 | 単体 | 中 |
| 043-N08 | 偽のAIエージェントが、`owners` を持つ要求を返す（試すの要求に `developer` と `operator`、基盤の外の要求に `developer`、聞くの要求に値なし）。別に、`owners` を返さない一覧 | 要求の地図を読む | `by_axis.owners.developer` は試す1・基盤の外1、`by_axis.owners.operator` は試す1、値の無い要求は `by_axis.owners.none` に数える。`requirements[]` に `owners` を写す。`owners` を返さない一覧では、すべての要求が `none` に数えられる | 単体 | 高 |
| 043-V01 | AIエージェントを設定しないサーバー | `document_id` を付けずに `GET /api/v1/requirement-map` | 400 | 結合 | 中 |
| 043-V02 | 偽のAIエージェント | `document_id` を `../x`、`A`、空、65文字にして読む | どれも、AIエージェントに要求を送らずに入力の誤り | 単体 | 高 |
| 043-V03 | AIエージェントを設定しないサーバー | 知らないクエリの項目 `x=1` を付け、`document_id=abc&document_id=def` も送る | どちらも 400 | 結合 | 低 |
| 043-V04 | 偽のAIエージェントが、`observation` と `confirm_by` の両方を持つ要求、どちらも無い要求、`requirements` が配列でない応答、知らない `confirm_by`（`guess`）の要求を返す | 要求の地図を読む | どれも内部のエラー（HTTP では 500）で、「AIエージェントの応答の形が不正」。部分的な地図を返さない | 単体 | 高 |
| 043-B01 | `observation` が `Judged` の種類で、`needed_fault` が `relay_cut` | 区分を決める | 試す | 単体 | 高 |
| 043-B02 | `observation` が `Judged` の種類で、`needed_fault` が `process_kill`（`TrialFault` に無い） | 区分を決める | 基盤の外。理由に `process_kill` が足りない故障として入る | 単体 | 高 |
| 043-B03 | `observation` が `network_payload`（`Unsupported`）と、`brand_new_kind`（知らない種類）と、`traffic_summary`（`RecordedOnly`。2026-12-27 に、`screen_structure` が判定に使えるようになったので例を替えた） | 区分を決める | どれも基盤の外。理由に足りない観測の種類が入る | 単体 | 高 |
| 043-B04 | `observation` が `code_inspection` | 区分を決める | 調べる | 単体 | 中 |
| 043-B05 | `observation` が無く、`confirm_by` が `declaration` | 区分を決める | 調べる。#261 ができるまで判定しないことを示す値が付く | 単体 | 中 |
| 043-B06 | 基盤の外の要求が、足りない故障 `process_kill` で2件、足りない観測 `network_payload` で1件ある | 要求の地図を読む | 足りないものごとの件数の集計（`outside_reasons`）が `process_kill` 2・`network_payload` 1 | 単体 | 中 |
| 043-E01 | AIエージェントを設定しないサーバー | `GET /api/v1/requirement-map?document_id=ipa-websecurity-7` | 400。「AIエージェントは設定されていません」 | 結合 | 高 |
| 043-E02 | 偽のAIエージェントが 404（一覧の無い文書）を返す | 要求の地図を読む | 見つからないことのエラー（HTTP では 404）。AIエージェントの説明を含む | 単体 | 高 |
| 043-E03 | 偽のAIエージェントが 500 を返す。別に、接続先が閉じている | 要求の地図を読む | 内部のエラー（HTTP では 500）。地図を返さない | 単体 | 中 |
| 043-S01 | 偽のAIエージェントが要求の行を記録する | 要求の地図を読む | 届いた要求は `GET /v1/requirements/<document_id>` で、本文が無い。共有トークンは `X-Domaid-AI-Token` のヘッダーにだけある | 単体 | 高 |
| 043-S02 | 偽のAIエージェントが、共有トークンを含む説明付きで 500 を返す | 要求の地図を読む | エラーの文に共有トークンが出ない | 単体 | 中 |
| 043-D01 | AIエージェントを設定しないサーバーで、事例を1つ作った | 要求の地図を読んだ後、その事例を読む | 事例の版は1のまま。データの保存先に新しいファイルが増えない | 結合 | 低 |

## 3. 実環境で確かめること

- 実際の domaid-ai（Suisan-dev/domaid-ai#41）と、レビュー済みの要求の一覧（Suisan-dev/domaid-ai#43・#44）を使った地図：一覧のデータがまだ無い
- AIエージェントの応答が遅いとき：短い問い合わせ（5秒）で切れることは `Config::get` の既存の試験で確かめていて、この API では再現しない

## 4. テストしないこと

- AIエージェントの側の形の検査（`observation` と `confirm_by` の組み合わせなど）：domaid-ai の試験で確かめている。domaid では、受け取った値が区分を決められる形かだけを確かめる（V04）
- 画面版でない起動（CLI）で呼べないこと：この API は画面版のサーバーの経路にだけある
