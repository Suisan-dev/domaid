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
