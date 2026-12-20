//! ログインした利用者とセッション（docs/詳細設計/API設計/ログイン.md の「表」）。
//! 事例と同じ PostgreSQL（`DOMAID_DATABASE_URL`）に置く。
use super::{connect, pg};
use std::io;

/// ログインの照合を通った利用者を保存し、新しいセッションを作る。
///
/// 期限切れのセッションを消した後、1つのトランザクションで、利用者を番号で入れるか名前と最後のログインの
/// 時刻を更新し、セッションを足す。`token_sha` はブラウザに渡す値の SHA-256。期限は今から `days` 日。
pub fn sign_in(
    github_id: i64,
    github_login: &str,
    token_sha: &[u8; 32],
    operation_token: &str,
    days: i32,
) -> io::Result<()> {
    let mut client = connect()?;
    // 期限切れのセッションの片付けは、ログインとは別の文にし、ほかの人の片付けが取った行は飛ばす。
    // 同時のログインが互いの片付けを待って失敗しないように、失敗しても無視する（次のログインで消える）。
    let _ = client.execute(
        "DELETE FROM domaid.sessions WHERE token_sha IN (
             SELECT token_sha FROM domaid.sessions WHERE expires_at <= now()
             FOR UPDATE SKIP LOCKED)",
        &[],
    );
    let mut transaction = client.transaction().map_err(pg)?;
    transaction
        .execute(
            "INSERT INTO domaid.users (github_id, github_login) VALUES ($1, $2)
             ON CONFLICT (github_id) DO UPDATE
             SET github_login = EXCLUDED.github_login, last_login_at = now()",
            &[&github_id, &github_login],
        )
        .map_err(pg)?;
    transaction
        .execute(
            "INSERT INTO domaid.sessions (token_sha, github_id, operation_token, expires_at)
             VALUES ($1, $2, $3, now() + make_interval(days => $4))",
            &[&token_sha.as_slice(), &github_id, &operation_token, &days],
        )
        .map_err(pg)?;
    transaction.commit().map_err(pg)
}

/// 期限内のセッション。
pub struct Session {
    pub github_id: i64,
    pub github_login: String,
    /// 画面に埋め込み、API の `X-Review-Token` と照らす値。
    pub operation_token: String,
    /// 期限（RFC 3339、UTC）。
    pub expires_at: String,
}

/// Cookie の値の SHA-256 から、期限内のセッションを読む。無いか期限切れなら `None`。
pub fn session(token_sha: &[u8; 32]) -> io::Result<Option<Session>> {
    let mut client = connect()?;
    let row = client
        .query_opt(
            "SELECT s.github_id, u.github_login, s.operation_token,
                    to_char(s.expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')
             FROM domaid.sessions s JOIN domaid.users u USING (github_id)
             WHERE s.token_sha = $1 AND s.expires_at > now()",
            &[&token_sha.as_slice()],
        )
        .map_err(pg)?;
    Ok(row.map(|row| Session {
        github_id: row.get(0),
        github_login: row.get(1),
        operation_token: row.get(2),
        expires_at: row.get(3),
    }))
}

/// No.041 ログアウト。Cookie の値の SHA-256 のセッションの行だけを消す（同じ人のほかのセッションは残す）。
pub fn sign_out(token_sha: &[u8; 32]) -> io::Result<()> {
    let mut client = connect()?;
    client
        .execute(
            "DELETE FROM domaid.sessions WHERE token_sha = $1",
            &[&token_sha.as_slice()],
        )
        .map_err(pg)?;
    Ok(())
}

/// No.516 事例の持ち主を付ける。`github_login` の利用者（大文字と小文字は区別しない）を、持ち主の空の事例に付ける。
///
/// 戻り値は、保存先にある利用者の名前と、持ち主を付けたか（すでに同じ人なら `false`）。
/// 別の人が持ち主なら止める。照合と書き込みは1つの UPDATE 文で行う。
pub fn assign_owner(case_id: &str, github_login: &str) -> io::Result<(String, bool)> {
    let mut client = connect()?;
    let users = client
        .query(
            "SELECT github_id, github_login FROM domaid.users
             WHERE lower(github_login) = lower($1) ORDER BY github_id",
            &[&github_login],
        )
        .map_err(pg)?;
    let (github_id, stored_login): (i64, String) = match users.as_slice() {
        [] => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "GitHub ユーザー {github_login} はまだ domaid にログインしていません。一度ログインしてから実行してください"
                ),
            ));
        }
        [user] => (user.get(0), user.get(1)),
        many => {
            let ids: Vec<String> = many
                .iter()
                .map(|u| u.get::<_, i64>(0).to_string())
                .collect();
            return Err(io::Error::other(format!(
                "同じ名前 {github_login} の利用者が複数います（GitHub の番号 {}）。GitHub で名前を変えた人の古い名前が残っている可能性があります",
                ids.join(", ")
            )));
        }
    };
    let changed = client
        .execute(
            "UPDATE domaid.cases SET owner_id = $2 WHERE id = $1::text::uuid AND owner_id IS NULL",
            &[&case_id, &github_id],
        )
        .map_err(pg)?;
    if changed == 1 {
        return Ok((stored_login, true));
    }
    match client
        .query_opt(
            "SELECT owner_id FROM domaid.cases WHERE id = $1::text::uuid",
            &[&case_id],
        )
        .map_err(pg)?
    {
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "事例が保存先にありません。古い形式の事例は先に case migrate で移してください",
        )),
        Some(row) if row.get::<_, Option<i64>>(0) == Some(github_id) => Ok((stored_login, false)),
        Some(_) => Err(io::Error::other(
            "別の利用者が持ち主の事例です。持ち主は替えません",
        )),
    }
}

/// 事例の持ち主（`domaid.cases.owner_id`）。事例が無いか持ち主が空なら `None`。
pub fn owner(case_id: &str) -> io::Result<Option<i64>> {
    let mut client = connect()?;
    Ok(client
        .query_opt(
            "SELECT owner_id FROM domaid.cases WHERE id = $1::text::uuid",
            &[&case_id],
        )
        .map_err(pg)?
        .and_then(|row| row.get(0)))
}

/// 事例に持ち主を付ける。
pub(in crate::workspace) fn set_owner(case_id: &str, github_id: i64) -> io::Result<()> {
    let mut client = connect()?;
    let changed = client
        .execute(
            "UPDATE domaid.cases SET owner_id = $2 WHERE id = $1::text::uuid",
            &[&case_id, &github_id],
        )
        .map_err(pg)?;
    if changed == 1 {
        Ok(())
    } else {
        Err(io::Error::other("持ち主を付ける事例が保存先にありません"))
    }
}
