# No.039 ログインの開始

- 詳細設計：`docs/詳細設計/API設計/ログイン.md` の [No.039](../../詳細設計/API設計/ログイン.md#no039-ログインの開始)と「動かし方（ログインの有効化）」
- テストコード（書く場所）：結合 `tests/login.rs`（HTTP で呼ぶ。GitHub には送らない。設定の検査は `domaid::review::login` を直接呼ぶ）

## 更新履歴

| 日付 | 概要 | 更新者 |
| :--- | :--- | :--- |
| 2026-12-20 | 別の目のレビューを受けて、V02 の末尾の `/` と小文字、V03 のホストとポートの形、V04 の39文字、V05 を40文字に、V08（GitHub の接続先）、V09（途中の版の止め方）、B03（本文付きの GET）、D01 を下の階層まで、を直した | Claude |
| 2026-12-20 | 新規作成 | Claude |

## 1. 観点表

| 分類 | 観点 | 根拠（設計書の記述） |
| :--- | :--- | :--- |
| N | ログインありで GitHub の承認の画面へ 303。`Location` のクエリ（`client_id`・戻り先・`state`・`code_challenge`・`S256`・`allow_signup=false`、`scope` なし）と、Cookie `domaid_login`（`state` と `code_verifier`、属性）。呼ぶたびに別の値。`https` のときだけ `Secure` | ログイン.md#no039-ログインの開始 の「レスポンス」「処理」 |
| V | クエリを付けた呼び出しは 400。起動の設定の検査（`--public-url` の形、`--allow-github-users` の形、片方だけの指定、GitHub の App の ID と秘密の値が空、GitHub の接続先の形）。途中の版ではログインありで起動しない | ログイン.md の「動かし方」、No.039 の「リクエスト」 |
| A | 該当なし（ログインする前の入口で、誰でも呼べる） | No.039 の「呼べる人」 |
| B | ログインなしでは 404。GET 以外は 404。本文付きの GET は 400 | No.039 の「エラー」 |
| E | 該当なし（GitHub へは送らない。ブラウザを移すだけ） | No.039 の「副作用」 |
| S | `Location` と Cookie に App の秘密の値が出ない | ログイン.md の「動かし方」（秘密の値の扱い） |
| D | 呼んでもデータの保存先に何も作らない | No.039 の「処理」の【設計判断】（`state` を保存先に置かない） |

### デシジョンテーブル：ログインありで起動するか

| 条件 / 結果 | 1 | 2 | 3 | 4 |
| :--- | :-: | :-: | :-: | :-: |
| `--public-url` がある | Y | Y | N | N |
| `--allow-github-users` がある | Y | N | Y | N |
| → 起動 | ログインあり（ほかの検査へ） | 止める | 止める | ログインなし |

## 2. テストパターン

| ID | 前提 | 操作 | 期待する結果 | レベル | 優先度 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 039-N01 | ログインあり（`--public-url https://domaid.example.com`、App の ID `client-1`） | `GET /auth/github` | 303。`Location` は `<GitHub>/login/oauth/authorize?` で始まり、`client_id=client-1`、`redirect_uri` は `https://domaid.example.com/auth/github/callback`、`code_challenge_method=S256`、`allow_signup=false`、`scope` なし。Cookie `domaid_login` の値は `<state>.<code_verifier>` で、`state` は `Location` の `state` と同じ、`code_challenge` は `code_verifier` の SHA-256 の base64url（`=` なし）。Cookie は `HttpOnly`・`SameSite=Lax`・`Path=/auth/github`・`Max-Age=600`・`Secure` | 結合 | 高 |
| 039-N02 | N01 と同じ | 2回呼ぶ | `state` も `code_verifier` も2回で違う。どちらも base64url の43文字 | 結合 | 高 |
| 039-N03 | ログインあり（`--public-url http://127.0.0.1:8765`） | `GET /auth/github` | 303。Cookie に `Secure` が無い。`redirect_uri` は `http://127.0.0.1:8765/auth/github/callback` | 結合 | 中 |
| 039-V01 | N01 と同じ | `GET /auth/github?next=/x` | 400 | 結合 | 中 |
| 039-V02 | — | `--public-url` に `https://domaid.example.com`、`https://domaid.example.com:8443`、`https://domaid.example.com/`、`https://Domaid.Example.com`、`http://127.0.0.1:8765`、`http://localhost:8765` を渡す。末尾が `/` のものと大文字のもので `GET /auth/github` を呼ぶ | どれも受け付ける。`redirect_uri` は `https://domaid.example.com/auth/github/callback`（`//` にならず、ホストは小文字） | 単体・結合 | 高 |
| 039-V03 | — | `--public-url` に空、`domaid.example.com`、`ftp://domaid.example.com`、`http://domaid.example.com`、`https://domaid.example.com/app`、`https://domaid.example.com?x=1`、`https://user@domaid.example.com`、`https://`、`https://-`、`https://a..b`、`https://a-.example.com`、`https://domaid.example.com:0`、`https://domaid.example.com:65536`、`https://[::1]` を渡す | どれも止める | 単体 | 高 |
| 039-V04 | — | `--allow-github-users` に `octocat,Mona-Lisa` と、39文字の名前を渡す | 受け付ける | 単体 | 中 |
| 039-V05 | — | `--allow-github-users` に空、`a,,b`、`a b`、`-a`、`a-`、`a--b`、40文字の名前を渡す | どれも止める | 単体 | 中 |
| 039-V06 | — | デシジョンテーブルの4通り | 1 はログインありの設定、2・3 は止める、4 はログインなし | 単体 | 高 |
| 039-V07 | — | App の ID か秘密の値が空、または無い | 止める | 単体 | 中 |
| 039-V08 | — | `DOMAID_GITHUB_URL` に `http://github.example.com`、`https://github.example.com/path`、`github.example.com` を渡す。`http://127.0.0.1:9` と `https://github.example.com/` も渡す | 前の3つは止める。後の2つは受け付ける | 単体 | 中 |
| 039-V09 | 設定がそろっている | `review::serve_app` をログインありで呼ぶ | 「作業中」で止まり、データの保存先を作らない | 単体 | 高 |
| 039-B01 | ログインなし | `GET /auth/github` | 404 | 結合 | 高 |
| 039-B02 | N01 と同じ | `POST /auth/github` | 404 | 結合 | 低 |
| 039-B03 | N01 と同じ | 本文付きの `GET /auth/github` | 400。Cookie を発行しない | 結合 | 低 |
| 039-S01 | N01 と同じ（秘密の値 `secret-xyz`） | `GET /auth/github` | 応答のヘッダーのどこにも `secret-xyz` が無い | 結合 | 高 |
| 039-D01 | N01 と同じ | `GET /auth/github` を呼ぶ | データの保存先の中身（下の階層まで）が呼ぶ前と同じ | 結合 | 低 |

## 3. 実環境で確かめること

- 実際の GitHub の承認の画面が開き、`code_challenge` を受け付けること：OAuth App が未登録（公開する場所が決まってから本人が登録する）なので、登録後に手で確かめる
- 逆プロキシを通したときの Cookie の `Secure` と `SameSite`：公開する場所が決まってから

## 4. テストしないこと

- 乱数の質：`/dev/urandom` を読む既存の方法（操作トークンと同じ）を使い、ここでは長さと毎回違うことだけを見る
- Host の検査をログインありで公開の URL に変えること：利用者ごとの分離の PR（[ログイン.md の「移す順番」](../../詳細設計/API設計/ログイン.md#移す順番)の4）で扱う
