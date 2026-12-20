//! 事例の版を PostgreSQL のトランザクションで公開し、変更しない項目の本文を事例の中で共用する。
//! 事例ディレクトリの `case.json` が PostgreSQL の事例を指す。試行の出力などのファイルはディレクトリに残す。
//! 旧形式（`workspace.sqlite3`・`revisions/*.json`）は `legacy` が移行のために読むだけで、書き込まない。
use super::{MAX_WORKSPACE, Workspace, invalid, validate};
use postgres::{Client, error::SqlState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub mod accounts;
mod legacy;
mod pool;
mod tls;
pub use legacy::Migration;
pub(super) use legacy::migrate;
pub use pool::DATABASE_MAX_CONNECTIONS;
use pool::Pooled;
pub use tls::DATABASE_CA_FILE;

/// 接続先の環境変数。domaid-ai の `DOMAID_AI_DATABASE_URL` と同じ形の URL を受け取る。
pub const DATABASE_URL: &str = "DOMAID_DATABASE_URL";
const CASE_FILE: &str = "case.json";
const SQLITE_FILE: &str = "workspace.sqlite3";
const JSON_REVISIONS: &str = "revisions";
/// 表の作成を複数のプロセスで同時に行わないための、勧告ロックの番号（任意の固定値）。
const SCHEMA_LOCK: i64 = 0x646f_6d61_6964_0001;

/// 番号順に一度だけ当てる。当てた番号は `domaid.schema_migrations` に残す。
const MIGRATIONS: &[(i32, &str)] = &[(
    1,
    "
    CREATE TABLE domaid.cases (
        id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
        workspace_id text NOT NULL,
        -- 認証を入れるまでは空。入れたら利用者ごとに絞る。
        owner_id text,
        created_at timestamptz NOT NULL DEFAULT now());
    CREATE TABLE domaid.case_revisions (
        case_id uuid NOT NULL REFERENCES domaid.cases(id) ON DELETE CASCADE,
        revision bigint NOT NULL CHECK (revision > 0),
        committed_at timestamptz NOT NULL DEFAULT now(),
        PRIMARY KEY (case_id, revision));
    CREATE TABLE domaid.case_fields (
        case_id uuid NOT NULL REFERENCES domaid.cases(id) ON DELETE CASCADE,
        name text NOT NULL,
        kind smallint NOT NULL CHECK (kind IN (0, 1, 2)),
        PRIMARY KEY (case_id, name));
    -- 本文は jsonb にしない。jsonb はキーの順序を並べ替え、SHA-256 と保存時の順序が保てない。
    CREATE TABLE domaid.case_objects (
        case_id uuid NOT NULL REFERENCES domaid.cases(id) ON DELETE CASCADE,
        sha text NOT NULL,
        body bytea NOT NULL,
        PRIMARY KEY (case_id, sha));
    CREATE TABLE domaid.case_entries (
        case_id uuid NOT NULL,
        field text NOT NULL,
        position text NOT NULL,
        first_revision bigint NOT NULL,
        until_revision bigint,
        sha text NOT NULL,
        PRIMARY KEY (case_id, field, position, first_revision),
        FOREIGN KEY (case_id, field) REFERENCES domaid.case_fields ON DELETE CASCADE,
        FOREIGN KEY (case_id, sha) REFERENCES domaid.case_objects ON DELETE CASCADE);
    CREATE UNIQUE INDEX case_entries_current ON domaid.case_entries (case_id, field, position)
        WHERE until_revision IS NULL;
    CREATE INDEX case_entries_history ON domaid.case_entries (case_id, first_revision, until_revision);
    ",
), (
    2,
    "
    -- GitHub のログイン（docs/詳細設計/API設計/ログイン.md の「表」）。利用者は GitHub のユーザーの番号で見分ける。
    CREATE TABLE domaid.users (
        github_id bigint PRIMARY KEY,
        github_login text NOT NULL,
        created_at timestamptz NOT NULL DEFAULT now(),
        last_login_at timestamptz NOT NULL DEFAULT now());
    -- ブラウザの Cookie の値は置かず、その SHA-256 だけを置く。
    CREATE TABLE domaid.sessions (
        token_sha bytea PRIMARY KEY CHECK (length(token_sha) = 32),
        github_id bigint NOT NULL REFERENCES domaid.users ON DELETE CASCADE,
        operation_token text NOT NULL,
        created_at timestamptz NOT NULL DEFAULT now(),
        expires_at timestamptz NOT NULL);
    CREATE INDEX sessions_expires ON domaid.sessions (expires_at);
    -- 2026-12-20 時点で owner_id は全部空。数字でない値があれば、ここで失敗して形式を変えない。
    ALTER TABLE domaid.cases ALTER COLUMN owner_id TYPE bigint USING owner_id::bigint;
    ALTER TABLE domaid.cases ADD CONSTRAINT cases_owner FOREIGN KEY (owner_id)
        REFERENCES domaid.users (github_id);
    ",
), (
    3,
    "
    -- ログインありの一覧と経路の照合で、持ち主で絞り込む。
    CREATE INDEX cases_owner_id ON domaid.cases (owner_id);
    ",
)];

fn pg(error: postgres::Error) -> io::Error {
    if let Some(db) = error.as_db_error() {
        let code = db.code();
        if *code == SqlState::LOCK_NOT_AVAILABLE
            || *code == SqlState::T_R_SERIALIZATION_FAILURE
            || *code == SqlState::T_R_DEADLOCK_DETECTED
        {
            return io::Error::new(
                io::ErrorKind::WouldBlock,
                "別の更新が進行中です。読み直して再試行してください",
            );
        }
        if *code == SqlState::QUERY_CANCELED {
            return io::Error::new(
                io::ErrorKind::TimedOut,
                "事例の保存先の処理が時間内に終わりませんでした",
            );
        }
        if *code == SqlState::UNIQUE_VIOLATION && db.constraint() == Some("case_revisions_pkey") {
            return io::Error::new(
                io::ErrorKind::AlreadyExists,
                "別の更新があります。最新版を読み直してください",
            );
        }
    }
    // 原因の連鎖（TLS の検証の失敗、サーバーが拒否した理由など）も示す。接続文字列は含まれない。
    let mut message = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        message.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    io::Error::other(format!(
        "事例の保存先（PostgreSQL）でエラーが起きました: {message}"
    ))
}

fn database_url() -> io::Result<String> {
    std::env::var(DATABASE_URL)
        .ok()
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| {
            io::Error::other(format!(
                "事例の保存先の PostgreSQL が設定されていません。{DATABASE_URL} に接続先（例 postgresql://user@localhost/domaid）を設定してください"
            ))
        })
}

/// 保存先への接続をプールから借りる。新しく開くときだけ、TLS・待ち時間の設定と表の準備をする。
fn connect() -> io::Result<Pooled> {
    let url = database_url()?;
    let ca_file = tls::ca_file();
    pool::Pool::global()?.get((url.clone(), ca_file.clone()), || {
        let mut client = Client::connect(&url, tls::connector(ca_file)?).map_err(pg)?;
        // SQLite の busy_timeout（5秒）と同じ待ち時間で、他の更新を待つのをやめる。
        // 接続ごとの設定なので、使い回しても残る。
        client
            .batch_execute("SET lock_timeout = '5s'; SET statement_timeout = '60s'")
            .map_err(pg)?;
        prepare_schema(&mut client, &url)?;
        Ok(client)
    })
}

/// 事例ディレクトリを作る前に、保存先へ接続できることを確かめる（失敗して空のディレクトリを残さない）。
pub(super) fn check_available() -> io::Result<()> {
    connect().map(drop)
}

fn prepare_schema(client: &mut Client, url: &str) -> io::Result<()> {
    static PREPARED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let prepared = PREPARED.get_or_init(Default::default);
    if prepared
        .lock()
        .map_err(|_| io::Error::other("lock poisoned"))?
        .contains(url)
    {
        return Ok(());
    }
    let mut transaction = client.transaction().map_err(pg)?;
    transaction
        .execute("SELECT pg_advisory_xact_lock($1)", &[&SCHEMA_LOCK])
        .map_err(pg)?;
    transaction
        .batch_execute(
            "CREATE SCHEMA IF NOT EXISTS domaid;
             CREATE TABLE IF NOT EXISTS domaid.schema_migrations (
                 version integer PRIMARY KEY,
                 applied_at timestamptz NOT NULL DEFAULT now())",
        )
        .map_err(pg)?;
    let done: HashSet<i32> = transaction
        .query("SELECT version FROM domaid.schema_migrations", &[])
        .map_err(pg)?
        .iter()
        .map(|row| row.get(0))
        .collect();
    let known = MIGRATIONS.iter().map(|(v, _)| *v).max().unwrap_or(0);
    if done.iter().any(|v| *v > known) {
        return Err(invalid(
            "事例の保存先が、この版の domaid より新しい形式です。domaid を更新してください",
        ));
    }
    for (version, sql) in MIGRATIONS {
        if !done.contains(version) {
            transaction.batch_execute(sql).map_err(pg)?;
            transaction
                .execute(
                    "INSERT INTO domaid.schema_migrations (version) VALUES ($1)",
                    &[version],
                )
                .map_err(pg)?;
        }
    }
    transaction.commit().map_err(pg)?;
    prepared
        .lock()
        .map_err(|_| io::Error::other("lock poisoned"))?
        .insert(url.to_owned());
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseFile {
    schema_version: u32,
    case_id: String,
}

fn has_legacy(directory: &Path) -> bool {
    directory.join(SQLITE_FILE).exists() || directory.join(JSON_REVISIONS).is_dir()
}

/// UUID の形（8-4-4-4-12 の16進数）か。大文字も受け付ける（`case.json` を読むとき小文字にそろえる）。
pub(super) fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// 事例ディレクトリの `case.json` が指す事例の ID。`case.json` が無ければ None。
pub(super) fn case_id(directory: &Path) -> io::Result<Option<String>> {
    read_case_file(directory)
}

fn read_case_file(directory: &Path) -> io::Result<Option<String>> {
    let path = directory.join(CASE_FILE);
    if !path.exists() {
        return Ok(None);
    }
    if fs::metadata(&path)?.len() > 4096 {
        return Err(invalid("case.json が大きすぎます"));
    }
    let file: CaseFile = crate::recording::read_json(&path)?;
    let id = file.case_id;
    if file.schema_version != 1 || !is_uuid(&id) {
        return Err(invalid("case.json の形式が不正です"));
    }
    Ok(Some(id.to_ascii_lowercase()))
}

/// 事例ディレクトリが指す PostgreSQL の事例。新しい（空の）ディレクトリなら None。
fn case_of(directory: &Path) -> io::Result<Option<String>> {
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "事例の保存先がありません",
        ));
    }
    let case = read_case_file(directory)?;
    if has_legacy(directory) {
        return Err(invalid(match case {
            Some(_) => {
                "case.json と古い保存形式の記録が両方あります。domaid case migrate で移行を完了させてください"
            }
            None => {
                "この事例は古い保存形式（SQLite または JSON）です。domaid case migrate <事例ディレクトリ> で PostgreSQL に移してください"
            }
        }));
    }
    Ok(case)
}

fn write_case_file(directory: &Path, case: &str) -> io::Result<()> {
    crate::recording::write_json_new(
        &directory.join(CASE_FILE),
        &CaseFile {
            schema_version: 1,
            case_id: case.to_owned(),
        },
    )?;
    fs::File::open(directory)?.sync_all()
}

fn latest(client: &mut Client, case: &str) -> io::Result<Option<u64>> {
    let latest: Option<i64> = client
        .query_one(
            "SELECT MAX(revision) FROM domaid.case_revisions WHERE case_id = $1::text::uuid",
            &[&case],
        )
        .map_err(pg)?
        .get(0);
    latest
        .map(|n| u64::try_from(n).map_err(io::Error::other))
        .transpose()
}

pub(super) struct Write {
    client: Pooled,
    directory: PathBuf,
    /// 既存の事例。新しいディレクトリでは最初の保存で作る。
    case: Option<String>,
    created: bool,
    finished: bool,
}
impl Drop for Write {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.client.end("ROLLBACK");
        }
    }
}
impl Write {
    pub(super) fn open(directory: &Path) -> io::Result<Self> {
        let case = case_of(directory)?;
        let mut client = connect()?;
        client.begin("BEGIN").map_err(pg)?;
        let mut writer = Self {
            client,
            directory: directory.to_path_buf(),
            case: None,
            created: false,
            finished: false,
        };
        if let Some(case) = case {
            writer.lock(&case)?;
            writer.case = Some(case);
        }
        Ok(writer)
    }
    /// 同じ事例を更新する他の書き手を、このトランザクションが終わるまで待たせる。
    fn lock(&mut self, case: &str) -> io::Result<()> {
        let rows = self
            .client
            .query(
                "SELECT 1 FROM domaid.cases WHERE id = $1::text::uuid FOR UPDATE",
                &[&case],
            )
            .map_err(pg)?;
        if rows.is_empty() {
            return Err(invalid(
                "case.json が指す事例が PostgreSQL にありません。DOMAID_DATABASE_URL の接続先を確認してください",
            ));
        }
        Ok(())
    }
    fn latest(&mut self) -> io::Result<Option<u64>> {
        match self.case.clone() {
            Some(case) => latest(&mut self.client, &case),
            None => Ok(None),
        }
    }
    pub(super) fn load(&mut self) -> io::Result<Workspace> {
        let revision = self
            .latest()?
            .ok_or_else(|| invalid("事例の保存済みの版がありません"))?;
        let case = self.case.clone().unwrap_or_default();
        read_revision(&mut self.client, &case, revision)
    }
    fn append(&mut self, workspace: &Workspace) -> io::Result<()> {
        validate(workspace)?;
        let revision = i64::try_from(workspace.revision).map_err(io::Error::other)?;
        let value = serde_json::to_value(workspace).map_err(io::Error::other)?;
        if serde_json::to_vec(&value).map_err(io::Error::other)?.len() as u64 > MAX_WORKSPACE {
            return Err(invalid(
                "事例が64MiBを超えています。別の事例に分けてください",
            ));
        }
        let expected = self.latest()?.unwrap_or(0) + 1;
        if workspace.revision != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "別の更新があります。最新版を読み直してください",
            ));
        }
        let case = match self.case.clone() {
            Some(case) => case,
            None => {
                let case: String = self
                    .client
                    .query_one(
                        "INSERT INTO domaid.cases (workspace_id) VALUES ($1) RETURNING id::text",
                        &[&workspace.id],
                    )
                    .map_err(pg)?
                    .get(0);
                self.case = Some(case.clone());
                self.created = true;
                case
            }
        };
        let object = value
            .as_object()
            .ok_or_else(|| invalid("事例の形式が不正です"))?;
        let kinds: BTreeMap<String, i16> = self
            .client
            .query(
                "SELECT name, kind FROM domaid.case_fields WHERE case_id = $1::text::uuid",
                &[&case],
            )
            .map_err(pg)?
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        let current: BTreeMap<(String, String), String> = self
            .client
            .query(
                "SELECT field, position, sha FROM domaid.case_entries
                 WHERE case_id = $1::text::uuid AND until_revision IS NULL",
                &[&case],
            )
            .map_err(pg)?
            .iter()
            .map(|row| ((row.get(0), row.get(1)), row.get(2)))
            .collect();
        let mut next = BTreeMap::new();
        for (name, value) in object {
            let kind: i16 = match value {
                Value::Array(_) => 1,
                Value::Object(_) => 2,
                _ => 0,
            };
            match kinds.get(name) {
                Some(previous) if *previous != kind => {
                    return Err(invalid("事例の項目の形式が変わっています"));
                }
                Some(_) => {}
                None => {
                    self.client
                        .execute(
                            "INSERT INTO domaid.case_fields VALUES ($1::text::uuid, $2, $3)",
                            &[&case, name, &kind],
                        )
                        .map_err(pg)?;
                }
            }
            let items: Vec<(String, &Value)> = match value {
                Value::Array(items) => items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (format!("{i:020}"), v))
                    .collect(),
                Value::Object(items) => items.iter().map(|(k, v)| (k.clone(), v)).collect(),
                _ => vec![(String::new(), value)],
            };
            for (position, item) in items {
                let body = serde_json::to_vec(item).map_err(io::Error::other)?;
                let sha = format!("{:x}", Sha256::digest(&body));
                let key = (name.clone(), position);
                // 変わらない項目は本文を送らない（遠い PostgreSQL への往復を減らす）。
                if current.get(&key) != Some(&sha) {
                    self.client
                        .execute(
                            "INSERT INTO domaid.case_objects VALUES ($1::text::uuid, $2, $3)
                             ON CONFLICT DO NOTHING",
                            &[&case, &sha, &body],
                        )
                        .map_err(pg)?;
                }
                next.insert(key, sha);
            }
        }
        for ((field, position), sha) in &current {
            if next.get(&(field.clone(), position.clone())) != Some(sha) {
                self.client
                    .execute(
                        "UPDATE domaid.case_entries SET until_revision = $1
                         WHERE case_id = $2::text::uuid AND field = $3 AND position = $4
                           AND until_revision IS NULL",
                        &[&revision, &case, field, position],
                    )
                    .map_err(pg)?;
            }
        }
        for ((field, position), sha) in next {
            if current.get(&(field.clone(), position.clone())) != Some(&sha) {
                self.client
                    .execute(
                        "INSERT INTO domaid.case_entries VALUES ($1::text::uuid, $2, $3, $4, NULL, $5)",
                        &[&case, &field, &position, &revision, &sha],
                    )
                    .map_err(pg)?;
            }
        }
        self.client
            .execute(
                "INSERT INTO domaid.case_revisions (case_id, revision) VALUES ($1::text::uuid, $2)",
                &[&case, &revision],
            )
            .map_err(pg)?;
        Ok(())
    }
    fn commit(&mut self) -> io::Result<()> {
        self.client.end("COMMIT").map_err(pg)?;
        self.finished = true;
        if self.created
            && let Some(case) = &self.case
        {
            // 確定してから印を置く。ここで止まっても、事例の行が使われずに残るだけ。
            write_case_file(&self.directory, case)?;
        }
        Ok(())
    }
    pub(super) fn save(mut self, workspace: &Workspace) -> io::Result<()> {
        self.append(workspace)?;
        self.commit()
    }
}

fn read_revision(client: &mut Client, case: &str, revision: u64) -> io::Result<Workspace> {
    let number = i64::try_from(revision).map_err(io::Error::other)?;
    let exists = client
        .query_opt(
            "SELECT 1 FROM domaid.case_revisions WHERE case_id = $1::text::uuid AND revision = $2",
            &[&case, &number],
        )
        .map_err(pg)?;
    if exists.is_none() {
        return Err(invalid("事例の版がありません"));
    }
    let mut object = Map::new();
    // 並び順は SQLite と同じバイト順にする（データベースの照合順序に左右されない）。
    for row in client
        .query(
            r#"SELECT name, kind FROM domaid.case_fields WHERE case_id = $1::text::uuid
               ORDER BY name COLLATE "C""#,
            &[&case],
        )
        .map_err(pg)?
    {
        let (name, kind): (String, i16) = (row.get(0), row.get(1));
        object.insert(
            name,
            match kind {
                1 => Value::Array(vec![]),
                2 => Value::Object(Map::new()),
                0 => Value::Null,
                _ => return Err(invalid("事例の項目の形式が不正です")),
            },
        );
    }
    let latest = latest(client, case)?;
    let query = if latest == Some(revision) {
        r#"SELECT e.field, e.position, o.body FROM domaid.case_entries e
           JOIN domaid.case_objects o ON o.case_id = e.case_id AND o.sha = e.sha
           WHERE e.case_id = $1::text::uuid AND e.until_revision IS NULL AND e.first_revision <= $2
           ORDER BY e.field COLLATE "C", e.position COLLATE "C""#
    } else {
        r#"SELECT e.field, e.position, o.body FROM domaid.case_entries e
           JOIN domaid.case_objects o ON o.case_id = e.case_id AND o.sha = e.sha
           WHERE e.case_id = $1::text::uuid AND e.first_revision <= $2
             AND (e.until_revision IS NULL OR e.until_revision > $2)
           ORDER BY e.field COLLATE "C", e.position COLLATE "C""#
    };
    let mut size = 0_u64;
    for row in client.query(query, &[&case, &number]).map_err(pg)? {
        let (field, position, body): (String, String, Vec<u8>) =
            (row.get(0), row.get(1), row.get(2));
        size += body.len() as u64;
        if size > MAX_WORKSPACE {
            return Err(invalid("事例が64MiBを超えています"));
        }
        let item = serde_json::from_slice(&body).map_err(io::Error::other)?;
        match object
            .get_mut(&field)
            .ok_or_else(|| invalid("事例の項目がありません"))?
        {
            Value::Array(items) => {
                if position != format!("{:020}", items.len()) {
                    return Err(invalid("事例の項目の順序が不正です"));
                }
                items.push(item);
            }
            Value::Object(items) => {
                items.insert(position, item);
            }
            scalar => {
                if !position.is_empty() {
                    return Err(invalid("事例の項目の位置が不正です"));
                }
                *scalar = item;
            }
        }
    }
    let workspace: Workspace =
        serde_json::from_value(Value::Object(object)).map_err(io::Error::other)?;
    if workspace.revision != revision {
        return Err(invalid("事例の版が一致しません"));
    }
    validate(&workspace)?;
    Ok(workspace)
}

/// 1つのスナップショットから読む。途中で他の版が確定しても、混ざった事例は返さない。
fn read_only<T>(
    directory: &Path,
    read: impl FnOnce(&mut Client, &str) -> io::Result<T>,
) -> io::Result<T> {
    if directory.join("restore.pending").exists() {
        return Err(invalid(
            "復元が完了していません。復元元と新しい保存先を確認してください",
        ));
    }
    let case = case_of(directory)?.ok_or_else(|| invalid("事例の保存済みの版がありません"))?;
    let mut client = connect()?;
    client
        .begin("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .map_err(pg)?;
    let result = read(&mut client, &case);
    let _ = client.end(if result.is_ok() { "COMMIT" } else { "ROLLBACK" });
    result
}

pub(super) fn load(directory: &Path, revision: Option<u64>) -> io::Result<Workspace> {
    read_only(directory, |client, case| {
        let latest =
            latest(client, case)?.ok_or_else(|| invalid("事例の保存済みの版がありません"))?;
        read_revision(client, case, revision.unwrap_or(latest))
    })
}

/// 版1から最新版までを、同じスナップショットから順に渡す。`visit` には最新版の番号も渡す。
pub(super) fn each_revision(
    directory: &Path,
    mut visit: impl FnMut(u64, Workspace) -> io::Result<()>,
) -> io::Result<()> {
    read_only(directory, |client, case| {
        let latest =
            latest(client, case)?.ok_or_else(|| invalid("事例の保存済みの版がありません"))?;
        for revision in 1..=latest {
            visit(latest, read_revision(client, case, revision)?)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;

/// 一覧の1件（No.038）。名前と中の ID は最新版の値。
pub struct CaseSummary {
    pub case_id: String,
    pub id: String,
    pub title: String,
    pub revision: u64,
    /// 最新版を保存した時刻（UNIX 時刻のマイクロ秒）。次のページの位置に使う。
    pub updated_micros: i64,
    /// 同じ時刻の RFC 3339（UTC、マイクロ秒まで、末尾 `Z`）。桁をそろえてあり、文字列の順が時刻の順になる。
    pub updated_at: String,
}

/// `ids` の事例のうち版のあるものを、最新版の時刻の新しい順（同じ時刻は事例IDの降順）に `limit` 件まで読む。
/// `after` は前のページの最後の（時刻, 事例ID）で、それより後ろだけを返す。
///
/// 名前と中の ID は1つの問い合わせでまとめて読む（事例ごとに問い合わせない。事例.md#no038-事例の一覧）。
/// `id`・`title` は保存のたびに必ず書く項目なので内部結合で読む。どちらかの行が無い壊れた事例は一覧に出ない。
pub(super) fn summaries(
    ids: &[String],
    limit: usize,
    after: Option<(i64, String)>,
    owner: Option<i64>,
) -> io::Result<Vec<CaseSummary>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let limit = i64::try_from(limit).map_err(io::Error::other)?;
    let (after_micros, after_case) = after.unzip();
    let mut client = connect()?;
    let rows = client
        .query(
            "WITH latest AS (
                 SELECT DISTINCT ON (case_id) case_id, revision,
                        (extract(epoch FROM committed_at) * 1000000)::bigint AS micros,
                        to_char(committed_at AT TIME ZONE 'UTC',
                                'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at
                 FROM domaid.case_revisions
                 WHERE case_id = ANY($1::text[]::uuid[])
                 ORDER BY case_id, revision DESC)
             SELECT l.case_id::text, l.revision, l.micros, l.updated_at,
                    convert_from(oi.body, 'UTF8'), convert_from(ot.body, 'UTF8')
             FROM latest l
             JOIN domaid.case_entries ei ON ei.case_id = l.case_id AND ei.field = 'id'
                  AND ei.position = '' AND ei.until_revision IS NULL
             JOIN domaid.case_objects oi ON oi.case_id = ei.case_id AND oi.sha = ei.sha
             JOIN domaid.case_entries et ON et.case_id = l.case_id AND et.field = 'title'
                  AND et.position = '' AND et.until_revision IS NULL
             JOIN domaid.case_objects ot ON ot.case_id = et.case_id AND ot.sha = et.sha
             JOIN domaid.cases c ON c.id = l.case_id
             WHERE ($2::bigint IS NULL OR (l.micros, l.case_id) < ($2, $3::text::uuid))
               AND ($5::bigint IS NULL OR c.owner_id = $5)
             ORDER BY l.micros DESC, l.case_id DESC
             LIMIT $4",
            &[&ids, &after_micros, &after_case, &limit, &owner],
        )
        .map_err(pg)?;
    rows.iter()
        .map(|row| {
            let text = |index: usize| -> io::Result<String> {
                serde_json::from_str(row.get::<_, &str>(index)).map_err(io::Error::other)
            };
            Ok(CaseSummary {
                case_id: row.get(0),
                revision: u64::try_from(row.get::<_, i64>(1)).map_err(io::Error::other)?,
                updated_micros: row.get(2),
                updated_at: row.get(3),
                id: text(4)?,
                title: text(5)?,
            })
        })
        .collect()
}
