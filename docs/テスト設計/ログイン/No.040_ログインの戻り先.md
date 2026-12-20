# No.040 ログインの戻り先

- 詳細設計：`docs/詳細設計/API設計/ログイン.md` の [No.040](../../詳細設計/API設計/ログイン.md#no040-ログインの戻り先)と「利用者とセッション」「表」
- テストコード（書く場所）：結合 `tests/login.rs`（HTTP で呼ぶ。GitHub は同じ試験の中に立てた偽の GitHub（`127.0.0.1`）で置き換える。保存先は本物の PostgreSQL）

## 更新履歴

| 日付 | 概要 | 更新者 |
| :--- | :--- | :--- |
| 2026-12-20 | 別の目のレビューを受けて、V03（Cookie の重複と形）、V04（HTML のエスケープ）、E03（設定の誤りは 502）、失敗のときに途中の Cookie を消すことを足し、E01 を期限切れのコードに絞った | Claude |
| 2026-12-20 | 新規作成 | Claude |

## 1. 観点表

| 分類 | 観点 | 根拠（設計書の記述） |
| :--- | :--- | :--- |
| N | 正しい `state` と `code` で戻ると、GitHub にコードと `code_verifier` を送ってトークンを受け取り、ユーザーを読み、利用者とセッションを保存して `/` へ 303。Cookie `domaid_session` の属性。同じ人の2回目のログインは利用者を1人のまま名前と時刻を更新する。許可の照合は大文字と小文字を区別しない | No.040 の「処理」、「利用者とセッション」 |
| V | `state` が無い・Cookie と合わない・Cookie が無い、`code` が無い、GitHub が `error` を付けて戻した、Cookie が2つある・形が違う：400 で GitHub に送らない。失敗しても途中の Cookie を消す。GitHub から来た文字は HTML でエスケープする | No.040 の「エラー」2 |
| A | 許可していない GitHub ユーザーは 403 で、利用者もセッションも作らない | No.040 の「エラー」3、D-005 |
| B | ログインなしでは 404 | No.040 の「エラー」1 |
| E | GitHub がコードの期限切れ（`bad_verification_code`）で断った：400。App の設定の誤りで断った・GitHub に届かない・形の違う答え・ユーザーの読み取りの失敗：502 | No.040 の「エラー」4 と【設計判断】 |
| S | GitHub のアクセストークンと App の秘密の値は、応答にも保存先にも残らない。保存先のセッションは Cookie の値そのものでなく SHA-256 | 「利用者とセッション」、No.040 の【設計判断】 |
| D | ログインのたびに期限切れのセッションを消す。期限は14日 | 「表」 |

### デシジョンテーブル：どこで止まるか

| 条件 / 結果 | 1 | 2 | 3 | 4 | 5 |
| :--- | :-: | :-: | :-: | :-: | :-: |
| `state` と Cookie が合い、`code` がある | N | Y | Y | Y | Y |
| GitHub がトークンを渡す | — | N（期限切れのコード） | N（届かない・設定の誤り） | Y | Y |
| ユーザー名が許可にある | — | — | — | N | Y |
| → 結果 | 400、GitHub に送らない | 400 | 502 | 403、保存しない | 303、保存する |

## 2. テストパターン

| ID | 前提 | 操作 | 期待する結果 | レベル | 優先度 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 040-N01 | ログインあり（`https`、許可 `octocat`）。偽の GitHub はコード `code-1` にトークン `token-1` を返し、`/user` で番号（試験ごとに別の値）と `octocat` を返す。`/auth/github` で受け取った Cookie を持つ | その `state` と `code=code-1` で戻る | 303 `Location: /`。Cookie `domaid_session`（43文字、`HttpOnly`・`SameSite=Lax`・`Path=/`・`Max-Age=1209600`・`Secure`）と、`domaid_login` を消す Cookie（`Max-Age=0`・`Path=/auth/github`）。偽の GitHub は、トークンの交換で `client_id`・`client_secret`・`code`・`redirect_uri`・`code_verifier`（Cookie の値）を、`/user` で `Authorization: Bearer token-1` を受けた。保存先に利用者（番号・`octocat`）が1人、セッションが1つ（`token_sha` は Cookie の値の SHA-256、期限は今から14日後の前後1分） | 結合 | 高 |
| 040-N02 | N01 の後、GitHub での名前が `octocat` から `OctoCat2` に変わり、許可は `octocat,octocat2` | もう一度ログインする | 303。利用者はその番号で1人のまま、名前は `OctoCat2`、最後のログインの時刻が進む。セッションは2つ | 結合 | 中 |
| 040-N03 | 許可は `octocat`。GitHub の名前は `OctoCat` | ログインする | 303（大文字と小文字を区別しない） | 結合 | 中 |
| 040-V01 | `/auth/github` で受け取った Cookie を持つ | (a) `state` なし (b) 違う `state` (c) Cookie なし (d) `code` なし で戻る | どれも 400 の HTML で、`/auth/github` へのリンクがあり、`domaid_login` を消す Cookie（`Max-Age=0`）を返す。偽の GitHub に要求が届かない | 結合 | 高 |
| 040-V02 | V01 と同じ | `?error=access_denied&state=<正しい値>` で戻る | 400。偽の GitHub に要求が届かない | 結合 | 中 |
| 040-V03 | `/auth/github` で受け取った Cookie を持つ | (a) 同じ `domaid_login` を2つ付ける (b) `domaid_login=.` と空の `state` で戻る | どちらも 400。偽の GitHub に要求が届かない | 結合 | 中 |
| 040-V04 | V01 と同じ | `?error=<script>alert(1)</script>`（符号化して）と正しい `state` で戻る | 400 の HTML に `<script>` がそのまま出ず、`&lt;script&gt;` になる | 結合 | 中 |
| 040-A01 | 許可は `someone`。GitHub の名前は `octocat` | ログインする | 403 の HTML で、名前 `octocat` を示す。その番号の利用者もセッションも保存されない。`domaid_session` を発行しない | 結合 | 高 |
| 040-B01 | ログインなし | `GET /auth/github/callback?code=x&state=y` | 404 | 結合 | 中 |
| 040-E01 | 偽の GitHub がトークンの交換に `{"error":"bad_verification_code"}` を返す | ログインする | 400。保存しない | 結合 | 中 |
| 040-E02 | (a) GitHub の接続先が接続を受けてすぐ閉じる (b) `/user` が 500 を返す (c) `/user` の答えに `id` が無い | ログインする | どれも 502。保存しない | 結合 | 中 |
| 040-E03 | 偽の GitHub がトークンの交換に `{"error":"incorrect_client_credentials"}` を返す | ログインする | 502。保存しない | 結合 | 中 |
| 040-S01 | N01 と同じ | ログインする | 応答のヘッダーと本文に `token-1` と App の秘密の値が無い。保存先の `domaid.sessions` と `domaid.users` のどの列にも `token-1` が無い | 結合 | 高 |
| 040-D01 | 期限切れのセッションの行（別の利用者）を保存先に置く | ログインする | その行が消える（同時に走るほかの試験のログインでも消えるので、置いた直後に残っていることは確かめない） | 結合 | 中 |

## 3. 実環境で確かめること

- 実際の GitHub とのやりとり（OAuth App は未登録。登録後に手で確かめる）
- GitHub への呼び出しの10秒の打ち切り：決まった値を待つ試験は遅いので、実装（`timeout_global`）をレビューで確かめる
- 保存先への接続の混雑の 409：接続プールの試験で確かめている

## 4. テストしないこと

- 戻り先を同時に処理する数の上限（4つ）を超えたときの 503：4つの呼び出しを GitHub の側で止めておく必要があり、時間に頼る試験になるので、実装（`src/review/transport.rs` の `logins`）をレビューで確かめる

- `state` の比較が時間で漏れないこと：`state` は1回きりで10分で切れ、比べる相手は利用者のブラウザの Cookie なので、比較の時間から推測される危険は小さい
