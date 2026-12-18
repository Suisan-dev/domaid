//! 旧形式（SQLite の `workspace.sqlite3`、さらに古い `revisions/*.json`）の事例を読み、
//! 全版を PostgreSQL に移す。旧形式へは書き込まない。移した後の元のファイルは名前を変えて残す。
use super::{
    JSON_REVISIONS, SQLITE_FILE, Write, case_of, connect, has_legacy, invalid, pg, read_case_file,
    read_revision, write_case_file,
};
use crate::workspace::{MAX_WORKSPACE, Workspace};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{collections::BTreeMap, fs, io, path::Path};

/// 移行の結果。`source` は読んだ旧形式、`migrated_to` は名前を変えて残した元のファイル。
#[derive(Debug, Serialize)]
pub struct Migration {
    pub case_id: String,
    pub revisions: u64,
    pub source: &'static str,
    pub migrated_to: Vec<String>,
    pub already_migrated: bool,
}

fn sql(error: rusqlite::Error) -> io::Error {
    io::Error::other(format!("旧形式の事例（SQLite）を読めません: {error}"))
}

/// 旧形式の事例。1版ずつ読み、全版をメモリーに持たない（大きな本文を共用する事例でも移せるように）。
pub(super) enum Source {
    /// 読み取りトランザクションを開いたままの SQLite。`query_only` で書き込みを禁止する。
    Sqlite(Connection),
    /// SQLite より前の形式。版の番号とファイル。
    Json(BTreeMap<u64, std::path::PathBuf>),
}
impl Source {
    pub(super) fn sqlite(path: &Path) -> io::Result<Self> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql)?;
        connection
            .pragma_update(None, "query_only", true)
            .map_err(sql)?;
        let schema: i64 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(sql)?;
        if schema != 1 {
            return Err(invalid("未対応の旧保存形式です"));
        }
        connection.execute_batch("BEGIN DEFERRED").map_err(sql)?;
        Ok(Self::Sqlite(connection))
    }
    fn json(directory: &Path) -> io::Result<Self> {
        let mut paths = BTreeMap::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.len() == 25
                && name.ends_with(".json")
                && name[..20].bytes().all(|b| b.is_ascii_digit())
            {
                paths.insert(
                    name[..20].parse::<u64>().map_err(io::Error::other)?,
                    entry.path(),
                );
            }
        }
        Ok(Self::Json(paths))
    }
    /// 最新版の番号。版は1から欠けずに並ぶ必要がある（欠けていれば読むときに止める）。
    pub(super) fn latest(&self) -> io::Result<u64> {
        let latest = match self {
            Self::Sqlite(connection) => {
                let latest: Option<i64> = connection
                    .query_row("SELECT MAX(revision) FROM revisions", [], |r| r.get(0))
                    .map_err(sql)?;
                latest
                    .map(|n| u64::try_from(n).map_err(io::Error::other))
                    .transpose()?
            }
            Self::Json(paths) => paths.keys().next_back().copied(),
        };
        latest
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("旧形式の事例に保存済みの版がありません"))
    }
    pub(super) fn read(&self, revision: u64) -> io::Result<Workspace> {
        match self {
            Self::Sqlite(connection) => read_sqlite_revision(
                connection,
                i64::try_from(revision).map_err(io::Error::other)?,
            ),
            Self::Json(paths) => {
                let path = paths
                    .get(&revision)
                    .ok_or_else(|| invalid("旧形式の事例の版が欠けています"))?;
                if fs::metadata(path)?.len() > 4 * 1024 * 1024 {
                    return Err(invalid("旧事例が4MiBを超えています"));
                }
                let workspace: Workspace = crate::recording::read_json(path)?;
                if workspace.revision != revision {
                    return Err(invalid("事例の版とファイル名が一致しません"));
                }
                Ok(workspace)
            }
        }
    }
}

fn read_sqlite_revision(connection: &Connection, number: i64) -> io::Result<Workspace> {
    let exists: Option<i64> = connection
        .query_row(
            "SELECT revision FROM revisions WHERE revision=?1",
            [number],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    if exists.is_none() {
        return Err(invalid("旧形式の事例の版が欠けています"));
    }
    let mut object = Map::new();
    let mut fields = connection
        .prepare("SELECT name,kind FROM fields ORDER BY name")
        .map_err(sql)?;
    for row in fields
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(sql)?
    {
        let (name, kind) = row.map_err(sql)?;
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
    let mut statement = connection
        .prepare(
            "SELECT field,position,objects.body FROM entries JOIN objects USING(sha)
             WHERE first_revision<=?1 AND (until_revision IS NULL OR until_revision>?1)
             ORDER BY field,position",
        )
        .map_err(sql)?;
    let mut size = 0_u64;
    for row in statement
        .query_map([number], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(sql)?
    {
        let (field, position, body) = row.map_err(sql)?;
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
    if workspace.revision != u64::try_from(number).map_err(io::Error::other)? {
        return Err(invalid("事例の版が一致しません"));
    }
    Ok(workspace)
}

fn same(a: &Workspace, b: &Workspace) -> io::Result<bool> {
    Ok(serde_json::to_value(a).map_err(io::Error::other)?
        == serde_json::to_value(b).map_err(io::Error::other)?)
}

/// 旧形式の事例を開く。SQLite があればそれを正とする（旧 JSON は SQLite へ取り込み済みの控え）。
/// 移行の再開（`case.json` がある）では、改名済みの SQLite も移行元として扱う。
/// SQLite を改名した後、`revisions/` の改名の前に止まった場合に、残った旧 JSON を正としないため。
fn open_legacy(directory: &Path, resuming: bool) -> io::Result<(&'static str, Source)> {
    let sqlite = directory.join(SQLITE_FILE);
    let set_aside = directory.join(format!("{SQLITE_FILE}.migrated"));
    if sqlite.exists() {
        Ok(("sqlite", Source::sqlite(&sqlite)?))
    } else if resuming && set_aside.exists() {
        Ok(("sqlite", Source::sqlite(&set_aside)?))
    } else {
        Ok(("json", Source::json(&directory.join(JSON_REVISIONS))?))
    }
}

/// 元のファイルを `.migrated` を付けた名前で残す。SQLite の -wal・-shm も一緒に動かす。
fn set_aside(directory: &Path) -> io::Result<Vec<String>> {
    let names: Vec<String> = [
        SQLITE_FILE.to_owned(),
        format!("{SQLITE_FILE}-wal"),
        format!("{SQLITE_FILE}-shm"),
        JSON_REVISIONS.to_owned(),
    ]
    .into_iter()
    .filter(|name| directory.join(name).exists())
    .collect();
    let mut moved = vec![];
    for name in names {
        let target = format!("{name}.migrated");
        fs::rename(directory.join(&name), directory.join(&target))?;
        moved.push(target);
    }
    fs::File::open(directory)?.sync_all()?;
    Ok(moved)
}

fn check_targets_free(directory: &Path) -> io::Result<()> {
    for name in [SQLITE_FILE, JSON_REVISIONS] {
        if directory.join(format!("{name}.migrated")).exists() && directory.join(name).exists() {
            return Err(invalid(format!(
                "{name}.migrated が既にあります。移行済みの控えを確認してから、片方を別の場所へ移してください"
            )));
        }
    }
    Ok(())
}

/// 旧形式の事例を PostgreSQL へ移す。
///
/// 全版を1つのトランザクションで書き、確定前に PostgreSQL から読み直して全版が一致することを確かめる。
/// 一致しなければ何も確定しない。確定後に `case.json` を置き、元のファイルを `.migrated` へ改名する。
/// 何度実行しても、移行済みなら何もしない。途中で止まった場合（`case.json` と元のファイルが両方ある）は、
/// 全版が一致することを確かめてから元のファイルを改名して完了させる。
pub fn migrate(directory: &Path) -> io::Result<Migration> {
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "事例の保存先がありません",
        ));
    }
    if directory.join("restore.pending").exists() {
        return Err(invalid("復元が完了していません"));
    }
    let existing = read_case_file(directory)?;
    if !has_legacy(directory) {
        let case = case_of(directory)?.ok_or_else(|| invalid("移す旧形式の事例がありません"))?;
        let mut client = connect()?;
        let revisions = super::latest(&mut client, &case)?.unwrap_or(0);
        return Ok(Migration {
            case_id: case,
            revisions,
            source: "postgresql",
            migrated_to: vec![],
            already_migrated: true,
        });
    }
    check_targets_free(directory)?;
    let (source_kind, source) = open_legacy(directory, existing.is_some())?;
    let count = source.latest()?;
    let mut client = connect()?;
    if let Some(case) = existing {
        // case.json を置いた後、元のファイルの改名を終える前に止まった場合。
        client
            .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .map_err(pg)?;
        if super::latest(&mut client, &case)? != Some(count) {
            return Err(invalid(
                "case.json が指す事例と旧形式の記録の版の数が違います。どちらが正しいか確認してください",
            ));
        }
        for revision in 1..=count {
            if !same(
                &read_revision(&mut client, &case, revision)?,
                &source.read(revision)?,
            )? {
                return Err(invalid(
                    "case.json が指す事例と旧形式の記録の内容が違います。どちらが正しいか確認してください",
                ));
            }
        }
        client.batch_execute("COMMIT").map_err(pg)?;
        drop(source);
        let migrated_to = set_aside(directory)?;
        return Ok(Migration {
            case_id: case,
            revisions: count,
            source: source_kind,
            migrated_to,
            already_migrated: false,
        });
    }
    client.batch_execute("BEGIN").map_err(pg)?;
    let mut writer = Write {
        client,
        directory: directory.to_path_buf(),
        case: None,
        created: false,
        finished: false,
    };
    // 1版ずつ書いて、同じトランザクションの中で読み直して比べる。全版をメモリーに持たない。
    for revision in 1..=count {
        let workspace = source.read(revision)?;
        writer.append(&workspace)?;
        let case = writer.case.clone().unwrap_or_default();
        if !same(
            &read_revision(&mut writer.client, &case, revision)?,
            &workspace,
        )? {
            return Err(invalid(format!(
                "版{revision}を移した結果が元と一致しません。移行を取り消しました"
            )));
        }
    }
    let case = writer
        .case
        .clone()
        .ok_or_else(|| invalid("旧形式の事例に保存済みの版がありません"))?;
    // 確定 → case.json → 元のファイルの改名の順。改名を終える前に止まると、次の実行が上の分岐で完了させる。
    writer.client.batch_execute("COMMIT").map_err(pg)?;
    writer.finished = true;
    drop(source);
    write_case_file(directory, &case)?;
    let migrated_to = set_aside(directory)?;
    Ok(Migration {
        case_id: case,
        revisions: count,
        source: source_kind,
        migrated_to,
        already_migrated: false,
    })
}
