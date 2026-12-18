//! 保存の試験。DOMAID_DATABASE_URL の PostgreSQL を使う。事例ごとに別の行を作るので、同じデータベースを共用できる。
use super::*;
use crate::workspace::{self, Audit, Change, ChangeRequest};
use rusqlite::{Connection, params};

struct Case(PathBuf);
impl Case {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("domaid-pg-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
    fn initialize(&self) {
        workspace::initialize(
            &self.0,
            workspace::empty_workspace("test".into(), "合成の保存試験".into()),
            "合成",
            "初期化",
        )
        .unwrap();
    }
    fn case_id(&self) -> String {
        read_case_file(&self.0).unwrap().unwrap()
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn set_context(directory: &Path, expected: u64, key: &str, value: String) -> io::Result<()> {
    workspace::change(
        directory,
        ChangeRequest {
            expected_revision: expected,
            actor: "合成".into(),
            reason: "保存の確認".into(),
            action: Change::SetContext {
                key: key.into(),
                value,
            },
        },
    )
    .map(|_| ())
}

/// 旧形式の合成の版。版ごとに履歴と文脈が増える。
fn legacy_revisions(id: &str, count: u64) -> Vec<Workspace> {
    let mut workspace = workspace::empty_workspace(id.into(), "旧形式の合成事例".into());
    let mut revisions = vec![];
    for revision in 1..=count {
        workspace.revision = revision;
        workspace.history.push(Audit {
            revision,
            unix_ms: revision,
            actor: "合成".into(),
            reason: "旧形式".into(),
            operation: if revision == 1 {
                "initialize".into()
            } else {
                "set_context".into()
            },
        });
        if revision == 2 {
            workspace
                .context
                .insert("large".into(), "x".repeat(128 * 1024));
        }
        workspace
            .context
            .insert(format!("k{}", revision % 5), revision.to_string());
        revisions.push(workspace.clone());
    }
    revisions
}

/// 以前の domaid と同じ表と書き方で、旧 SQLite の事例を作る。
fn write_sqlite_fixture(directory: &Path, revisions: &[Workspace]) {
    fs::create_dir_all(directory).unwrap();
    let connection = Connection::open(directory.join(SQLITE_FILE)).unwrap();
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE revisions (revision INTEGER PRIMARY KEY);
            CREATE TABLE fields (name TEXT PRIMARY KEY, kind INTEGER NOT NULL);
            CREATE TABLE objects (sha TEXT PRIMARY KEY, body BLOB NOT NULL);
            CREATE TABLE entries (
                field TEXT NOT NULL REFERENCES fields(name), position TEXT NOT NULL,
                first_revision INTEGER NOT NULL, until_revision INTEGER,
                sha TEXT NOT NULL REFERENCES objects(sha),
                PRIMARY KEY(field, position, first_revision));
            PRAGMA user_version=1;",
        )
        .unwrap();
    for workspace in revisions {
        let revision = workspace.revision as i64;
        let value = serde_json::to_value(workspace).unwrap();
        let mut next = BTreeMap::new();
        for (name, value) in value.as_object().unwrap() {
            let kind = match value {
                Value::Array(_) => 1,
                Value::Object(_) => 2,
                _ => 0,
            };
            connection
                .execute(
                    "INSERT OR IGNORE INTO fields VALUES (?1,?2)",
                    params![name, kind],
                )
                .unwrap();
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
                let body = serde_json::to_vec(item).unwrap();
                let sha = format!("{:x}", Sha256::digest(&body));
                connection
                    .execute(
                        "INSERT OR IGNORE INTO objects VALUES (?1,?2)",
                        params![sha, body],
                    )
                    .unwrap();
                next.insert((name.clone(), position), sha);
            }
        }
        let mut statement = connection
            .prepare("SELECT field,position,sha FROM entries WHERE until_revision IS NULL")
            .unwrap();
        let current: BTreeMap<(String, String), String> = statement
            .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for ((field, position), sha) in &current {
            if next.get(&(field.clone(), position.clone())) != Some(sha) {
                connection.execute(
                    "UPDATE entries SET until_revision=?1 WHERE field=?2 AND position=?3 AND until_revision IS NULL",
                    params![revision, field, position],
                ).unwrap();
            }
        }
        for ((field, position), sha) in next {
            if current.get(&(field.clone(), position.clone())) != Some(&sha) {
                connection
                    .execute(
                        "INSERT INTO entries VALUES (?1,?2,?3,NULL,?4)",
                        params![field, position, revision, sha],
                    )
                    .unwrap();
            }
        }
        connection
            .execute("INSERT INTO revisions VALUES (?1)", [revision])
            .unwrap();
    }
}

fn all_revisions(directory: &Path) -> Vec<Value> {
    let mut revisions = vec![];
    each_revision(directory, |_, w| {
        revisions.push(serde_json::to_value(w).unwrap());
        Ok(())
    })
    .unwrap();
    revisions
}

fn cases_with_workspace_id(id: &str) -> i64 {
    connect()
        .unwrap()
        .query_one(
            "SELECT count(*) FROM domaid.cases WHERE workspace_id = $1",
            &[&id],
        )
        .unwrap()
        .get(0)
}

fn unique_id(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}-{}-{nanos}", std::process::id())
}

#[test]
fn unchanged_large_values_are_stored_once_and_aborted_updates_roll_back() {
    let case = Case::new("dedup");
    case.initialize();
    for revision in 1..=12 {
        let (key, value) = if revision == 1 {
            ("large", "x".repeat(128 * 1024))
        } else {
            ("small", revision.to_string())
        };
        set_context(&case.0, revision, key, value).unwrap();
    }
    let count: i64 = connect()
        .unwrap()
        .query_one(
            "SELECT count(*) FROM domaid.case_objects WHERE case_id = $1::text::uuid AND length(body) > 100000",
            &[&case.case_id()],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 1);
    {
        let mut writer = Write::open(&case.0).unwrap();
        let mut workspace = writer.load().unwrap();
        workspace.revision += 1;
        writer.append(&workspace).unwrap();
        // COMMIT前の失敗と同様に、接続を閉じる。
    }
    assert_eq!(workspace::load(&case.0).unwrap().revision, 13);
    set_context(&case.0, 13, "small", "after rollback".into()).unwrap();
    // 過去の版は、その時点の内容で読める。
    let mut seen = vec![];
    workspace::each_revision(&case.0, |_, w: Workspace| {
        seen.push((w.revision, w.context.get("small").cloned()));
        Ok(())
    })
    .unwrap();
    assert_eq!(seen.len(), 14);
    assert_eq!(seen[2], (3, Some("2".into())));
    assert_eq!(seen[13], (14, Some("after rollback".into())));
}

#[test]
fn concurrent_updates_from_the_same_revision_accept_only_one() {
    let case = Case::new("conflict");
    case.initialize();
    let results: Vec<io::Result<()>> = std::thread::scope(|scope| {
        let path = &case.0;
        let handles: Vec<_> = (0..4)
            .map(|i| scope.spawn(move || set_context(path, 1, "writer", format!("{i}"))))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for error in results.into_iter().filter_map(Result::err) {
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::WouldBlock
            ),
            "{error}"
        );
    }
    assert_eq!(workspace::load(&case.0).unwrap().revision, 2);
}

#[test]
fn a_case_larger_than_the_legacy_document_limit_can_be_backed_up_and_restored() {
    let case = Case::new("large");
    let restored = Case::new("large-restored");
    let mut workspace = workspace::empty_workspace("test".into(), "大きい合成事例".into());
    for i in 0..24 {
        workspace
            .context
            .insert(format!("value-{i}"), "x".repeat(200 * 1024));
    }
    workspace::initialize(&case.0, workspace, "合成", "4MiBを超える事例の保存").unwrap();
    let backup = crate::backup::snapshot(&case.0).unwrap();
    assert!(serde_json::to_vec(&backup).unwrap().len() > 4 * 1024 * 1024);
    let view = crate::backup::restore(&restored.0, &backup).unwrap();
    assert_eq!(view.workspace.context.len(), 24);
    assert_eq!(view.workspace.context["value-23"].len(), 200 * 1024);
    assert_ne!(case.case_id(), restored.case_id());
}

#[test]
fn a_directory_without_a_case_or_with_a_missing_row_is_rejected() {
    let case = Case::new("missing");
    fs::create_dir_all(&case.0).unwrap();
    assert!(workspace::load(&case.0).is_err());
    fs::write(
        case.0.join(CASE_FILE),
        r#"{"schema_version":1,"case_id":"00000000-0000-4000-8000-000000000000"}"#,
    )
    .unwrap();
    let error = workspace::change(
        &case.0,
        ChangeRequest {
            expected_revision: 1,
            actor: "合成".into(),
            reason: "存在しない事例".into(),
            action: Change::SetContext {
                key: "k".into(),
                value: "v".into(),
            },
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("PostgreSQL にありません"),
        "{error}"
    );
    fs::write(
        case.0.join(CASE_FILE),
        r#"{"schema_version":1,"case_id":"x"}"#,
    )
    .unwrap();
    assert!(workspace::load(&case.0).is_err());
}

#[test]
fn legacy_sqlite_cases_are_migrated_with_every_revision_intact() {
    let case = Case::new("sqlite");
    let id = unique_id("sqlite");
    let legacy = legacy_revisions(&id, 30);
    write_sqlite_fixture(&case.0, &legacy);
    let error = workspace::load(&case.0).unwrap_err();
    assert!(error.to_string().contains("case migrate"), "{error}");

    let migration = workspace::migrate(&case.0).unwrap();
    assert_eq!(migration.revisions, 30);
    assert_eq!(migration.source, "sqlite");
    assert!(!case.0.join(SQLITE_FILE).exists());
    assert!(case.0.join("workspace.sqlite3.migrated").exists());
    let expected: Vec<Value> = legacy
        .iter()
        .map(|w| serde_json::to_value(w).unwrap())
        .collect();
    assert_eq!(all_revisions(&case.0), expected);
    // 移した後も、通常の更新が続けられる。
    set_context(&case.0, 30, "after", "migration".into()).unwrap();
    // 2回目は何もしない。
    let again = workspace::migrate(&case.0).unwrap();
    assert!(again.already_migrated);
    assert_eq!(again.revisions, 31);
    assert_eq!(cases_with_workspace_id(&id), 1);
    // 移行済みの控えは元の SQLite のまま読める。
    let kept = legacy::Source::sqlite(&case.0.join("workspace.sqlite3.migrated")).unwrap();
    assert_eq!(kept.latest().unwrap(), 30);
}

#[test]
fn legacy_json_cases_are_migrated() {
    let case = Case::new("json");
    let id = unique_id("json");
    let legacy = legacy_revisions(&id, 3);
    fs::create_dir_all(case.0.join(JSON_REVISIONS)).unwrap();
    for workspace in &legacy {
        crate::recording::write_json_new(
            &case
                .0
                .join(JSON_REVISIONS)
                .join(format!("{:020}.json", workspace.revision)),
            workspace,
        )
        .unwrap();
    }
    assert!(workspace::load(&case.0).is_err());
    let migration = workspace::migrate(&case.0).unwrap();
    assert_eq!((migration.source, migration.revisions), ("json", 3));
    assert!(case.0.join("revisions.migrated").is_dir());
    assert_eq!(workspace::load(&case.0).unwrap().revision, 3);
    assert_eq!(crate::backup::snapshot(&case.0).unwrap().revisions.len(), 3);
}

#[test]
fn a_failed_migration_changes_nothing() {
    let case = Case::new("failed");
    let id = unique_id("failed");
    let mut legacy = legacy_revisions(&id, 5);
    // 旧形式としては読めるが、保存の検証で拒否される版を混ぜる。
    legacy[3].schema_version = 9;
    write_sqlite_fixture(&case.0, &legacy);
    let before = fs::read(case.0.join(SQLITE_FILE)).unwrap();
    assert!(workspace::migrate(&case.0).is_err());
    assert_eq!(cases_with_workspace_id(&id), 0);
    assert!(!case.0.join(CASE_FILE).exists());
    assert!(case.0.join(SQLITE_FILE).exists());
    assert_eq!(fs::read(case.0.join(SQLITE_FILE)).unwrap(), before);
}

#[test]
fn a_migration_interrupted_before_setting_aside_the_source_is_completed() {
    let case = Case::new("interrupted");
    let id = unique_id("interrupted");
    let legacy = legacy_revisions(&id, 4);
    write_sqlite_fixture(&case.0, &legacy);
    workspace::migrate(&case.0).unwrap();
    // case.json を置いた後、元のファイルを改名する前に止まった状態を作る。
    fs::rename(
        case.0.join("workspace.sqlite3.migrated"),
        case.0.join(SQLITE_FILE),
    )
    .unwrap();
    let error = workspace::load(&case.0).unwrap_err();
    assert!(error.to_string().contains("両方"), "{error}");
    let migration = workspace::migrate(&case.0).unwrap();
    assert!(!migration.already_migrated);
    assert_eq!(cases_with_workspace_id(&id), 1);
    assert_eq!(workspace::load(&case.0).unwrap().revision, 4);
    // 元の記録と PostgreSQL が食い違うときは、どちらも動かさずに止める。
    set_context(&case.0, 4, "after", "migration".into()).unwrap();
    fs::rename(
        case.0.join("workspace.sqlite3.migrated"),
        case.0.join(SQLITE_FILE),
    )
    .unwrap();
    assert!(workspace::migrate(&case.0).is_err());
    assert!(case.0.join(SQLITE_FILE).exists());
}

#[test]
fn readers_observe_one_committed_revision_during_updates() {
    let case = Case::new("concurrent");
    case.initialize();
    let path = &case.0;
    let barrier = std::sync::Barrier::new(5);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            barrier.wait();
            for revision in 1..=30 {
                set_context(path, revision, "revision", (revision + 1).to_string()).unwrap();
            }
        });
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                for _ in 0..100 {
                    let workspace = workspace::load(path).unwrap();
                    if workspace.revision > 1 {
                        assert_eq!(
                            workspace.context["revision"],
                            workspace.revision.to_string()
                        );
                    }
                }
            });
        }
    });
}

#[test]
fn a_migration_interrupted_between_renaming_the_sqlite_and_the_older_json_is_completed() {
    // 旧 JSON から SQLite へ取り込んだ事例には、取り込み前の revisions/ が控えとして残る。
    let case = Case::new("partial-rename");
    let id = unique_id("partial-rename");
    let legacy = legacy_revisions(&id, 6);
    write_sqlite_fixture(&case.0, &legacy);
    fs::create_dir_all(case.0.join(JSON_REVISIONS)).unwrap();
    for workspace in &legacy[..2] {
        crate::recording::write_json_new(
            &case
                .0
                .join(JSON_REVISIONS)
                .join(format!("{:020}.json", workspace.revision)),
            workspace,
        )
        .unwrap();
    }
    let migration = workspace::migrate(&case.0).unwrap();
    assert_eq!((migration.source, migration.revisions), ("sqlite", 6));
    assert_eq!(migration.migrated_to.len(), 2);
    // SQLite を改名した後、revisions/ の改名の前に止まった状態を作る。
    fs::rename(
        case.0.join("revisions.migrated"),
        case.0.join(JSON_REVISIONS),
    )
    .unwrap();
    assert!(workspace::load(&case.0).is_err());
    let resumed = workspace::migrate(&case.0).unwrap();
    assert_eq!((resumed.source, resumed.revisions), ("sqlite", 6));
    assert_eq!(resumed.migrated_to, vec!["revisions.migrated".to_string()]);
    assert_eq!(workspace::load(&case.0).unwrap().revision, 6);
    assert_eq!(cases_with_workspace_id(&id), 1);
}
