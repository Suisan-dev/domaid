//! No.518 観測を除いた再判定（`domaid case rejudge`）の結合の試験。
//! 架空の小さな記録アプリで試験を実行して根拠を作り、その根拠から観測を除いて判定し直す。保存先は本物の PostgreSQL。
mod support;
use domaid::{
    coverage::{Aspect, AspectStatus, LinkDefinition, ObservationKind, TrialLink},
    execution::*,
    recording::*,
    review,
    trial::*,
    workspace::*,
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    thread,
};

const NOTES: &str = r#"import sys, os
def main(argv):
    directory, command = argv[1], argv[2]
    path = os.path.join(directory, "notes")
    if command == "add":
        with open(path, "a") as f:
            f.write(argv[3] + "\n")
        print("saved " + argv[3])
        return 0
    if command == "list":
        with open(path) as f:
            sys.stdout.write(f.read())
        return 0
    return 2
sys.exit(main(sys.argv))
"#;

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("gitを起動できる");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// 架空のリポジトリと、データの保存先の cases/{case_id} に置いた事例。
struct Fixture {
    directory: PathBuf,
    root: PathBuf,
    case: PathBuf,
    commit: String,
}
impl Fixture {
    fn new() -> Self {
        let directory = new_run_directory(&std::env::temp_dir().join("rejudge-tests"))
            .unwrap()
            .0;
        let root = directory.join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Synthetic test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        git(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/notes.git",
            ],
        );
        fs::write(root.join("notes.py"), NOTES).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "v1"]);
        let commit = git(&root, &["rev-parse", "HEAD"]);
        let mut workspace = empty_workspace("rejudge".into(), "再判定の合成試験".into());
        workspace.checks.push(Check {
            id: "notes".into(),
            version: 1,
            text: "追加したメモは保存され、後から読み出せる".into(),
            origin: "合成の相談".into(),
            source: Some(CodeReference {
                repository: "example/notes".into(),
                commit: commit.clone(),
                path: "notes.py".into(),
                line: 1,
                end_line: 1,
            }),
            observation: None,
            rule: Rule::ManualOnly,
            dependencies: vec![],
            questions: vec![],
            aspects: vec![],
            link_settings: vec![],
        });
        let data = directory.join("data");
        let (id, _) = create_case(&data, workspace, "合成の記入者", "再判定の試験").unwrap();
        let case = cases_root(&data).join(id);
        let fixture = Self {
            directory,
            root,
            case,
            commit,
        };
        fixture
            .apply(Change::ConfigureObservation {
                check_id: "notes".into(),
                criterion: Criterion {
                    assertion: "eel.trial".into(),
                    subject: "notes".into(),
                },
            })
            .unwrap();
        fixture
    }
    fn recipe(&self) -> Recipe {
        Recipe {
            schema_version: 1,
            check_id: "notes".into(),
            source: CodeReference {
                repository: "example/notes".into(),
                commit: self.commit.clone(),
                path: "notes.py".into(),
                line: 1,
                end_line: 1,
            },
            runtime: Runtime::Python3,
            entrypoint: "notes.py".into(),
            args: vec![".".into(), "add".into(), TEST_VALUE.into()],
            input: serde_json::json!({}),
            criterion: Criterion {
                assertion: "eel.trial".into(),
                subject: "notes".into(),
            },
            timeout_ms: 5000,
            trial: Some(storage_trial()),
            launch: Default::default(),
            python: None,
            server: None,
            containers: None,
            http: None,
            browser: None,
        }
    }
    /// 試験を実行して根拠を1件作り、部分を2つ対応づける。
    fn with_evidence() -> Self {
        let f = Self::new();
        let recipe = f.recipe();
        support::run_external(
            &f.case,
            &f.root,
            recipe.clone(),
            "合成の記入者".into(),
            "保存の試験".into(),
        )
        .unwrap();
        f.apply(Change::SetAspects {
            check_id: "notes".into(),
            aspects: vec![
                aspect(
                    &recipe,
                    "stored",
                    "保存先に書き込まれる",
                    ObservationKind::StoredFile,
                    "written",
                ),
                aspect(
                    &recipe,
                    "later",
                    "後から読み出せる",
                    ObservationKind::ReadbackOutput,
                    "readback",
                ),
            ],
        })
        .unwrap();
        f
    }
    fn apply(&self, action: Change) -> std::io::Result<WorkspaceView> {
        change(
            &self.case,
            ChangeRequest {
                expected_revision: load(&self.case).unwrap().revision,
                actor: "合成の確認者".into(),
                reason: "観測を除いた再判定の試験".into(),
                action,
            },
        )
    }
    fn rejudge(&self, evidence: &str, without: &[CheckMethod]) -> std::io::Result<WorkspaceView> {
        self.apply(Change::Rejudge {
            evidence_id: evidence.into(),
            without: without.to_vec(),
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn check(id: &str, scope: &str, method: CheckMethod) -> TrialCheck {
    TrialCheck {
        id: id.into(),
        scope: scope.into(),
        method,
        expect: Expectation::Contains,
        text: Some(TEST_VALUE.into()),
        target: None,
        relation: None,
    }
}
/// 保存の試験：標準出力の受付表示、基盤による保存先の読み出し、別プロセスでの読み直し。
fn storage_trial() -> TrialSpec {
    TrialSpec {
        schema_version: 1,
        recovery: None,
        fault: TrialFault::Normal,
        interrupt_after_ms: None,
        storage: Some("notes".into()),
        readback: Some(Readback {
            launch: Default::default(),
            entrypoint: "notes.py".into(),
            args: vec![".".into(), "list".into()],
        }),
        checks: vec![
            check("accepted", "受付", CheckMethod::Stdout),
            check("written", "書き込み", CheckMethod::StoredFile),
            check("readback", "後からの読み出し", CheckMethod::ReadbackOutput),
        ],
    }
}
fn aspect(recipe: &Recipe, id: &str, text: &str, kind: ObservationKind, link: &str) -> Aspect {
    let spec = recipe.trial.as_ref().unwrap();
    Aspect {
        id: id.into(),
        text: text.into(),
        origin: "合成の記入者".into(),
        observation: Some(kind),
        trial_checks: vec![TrialLink {
            id: link.into(),
            fingerprint: String::new(),
            label: String::new(),
            definition: spec
                .checks
                .iter()
                .find(|c| c.id == link)
                .cloned()
                .map(|check| LinkDefinition {
                    check,
                    recipe: recipe.clone(),
                }),
            basis: None,
        }],
    }
}
fn status(view: &WorkspaceView, id: &str) -> AspectStatus {
    view.checks[0]
        .coverage
        .aspects
        .iter()
        .find(|a| a.id == id)
        .unwrap_or_else(|| panic!("{id}"))
        .status
}
fn results(evidence: &Evidence) -> Vec<(String, Observed)> {
    evidence
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap()
        .results
        .iter()
        .map(|r| (r.id.clone(), r.observed))
        .collect()
}
fn readback_stdout(evidence: &Evidence) -> String {
    evidence
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap()
        .readback
        .as_ref()
        .unwrap()
        .stdout_excerpt
        .clone()
}
fn test_value(evidence: &Evidence) -> String {
    evidence
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap()
        .test_value
        .clone()
}
/// 止まったときに、根拠の件数と事例の版が変わっていないことを確かめる。
fn unchanged(f: &Fixture, result: std::io::Result<WorkspaceView>, before: &Workspace) {
    assert!(result.is_err(), "止まるはず");
    let after = load(&f.case).unwrap();
    assert_eq!(after.evidence.len(), before.evidence.len());
    assert_eq!(after.revision, before.revision);
}

// spec: 518-N01
#[test]
fn removing_the_readback_output_leaves_only_that_check_unobserved() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    assert_eq!(
        results(&before.evidence[0]),
        vec![
            ("accepted".into(), Observed::Pass),
            ("written".into(), Observed::Pass),
            ("readback".into(), Observed::Pass),
        ]
    );
    let view = f
        .rejudge("evidence-1", &[CheckMethod::ReadbackOutput])
        .unwrap();
    let w = load(&f.case).unwrap();
    assert_eq!(w.evidence.len(), 2);
    let copy = &w.evidence[1];
    assert_eq!(copy.id, "evidence-2");
    assert_eq!(
        copy.rejudge,
        Some(Rejudge {
            from: "evidence-1".into(),
            without: vec![CheckMethod::ReadbackOutput],
        })
    );
    assert_eq!(
        results(copy),
        vec![
            ("accepted".into(), Observed::Pass),
            ("written".into(), Observed::Pass),
            ("readback".into(), Observed::NotObserved),
        ]
    );
    assert_eq!(status(&view, "stored"), AspectStatus::Observed);
    assert_eq!(status(&view, "later"), AspectStatus::NotObserved);
    let detail = &copy
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap()
        .results[2]
        .detail;
    assert_eq!(
        detail,
        "観測を除いた再判定のため、この観測（readback_output）を判定に使っていない"
    );
    let shown = &view.checks[0].evidence;
    assert_eq!(shown.len(), 2);
    assert!(shown[0].rejudge.is_none());
    assert_eq!(shown[1].rejudge.as_ref().unwrap().from, "evidence-1");
    assert_eq!(
        view.checks[0].selected_evidence.as_deref(),
        Some("evidence-2")
    );
}

// spec: 518-N02
#[test]
fn the_cli_adds_the_marked_copy() {
    let f = Fixture::with_evidence();
    let output = Command::new(env!("CARGO_BIN_EXE_domaid"))
        .args([
            "case",
            "rejudge",
            f.case.to_str().unwrap(),
            "--evidence",
            "evidence-1",
            "--without",
            "readback_output",
            "--actor",
            "合成の確認者",
            "--reason",
            "記録不足の確認",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        printed["checks"][0]["evidence"][1]["rejudge"],
        serde_json::json!({"from": "evidence-1", "without": ["readback_output"]})
    );
    assert_eq!(load(&f.case).unwrap().evidence.len(), 2);
}

// spec: 518-N03
#[test]
fn two_observations_can_be_removed_together() {
    let f = Fixture::with_evidence();
    f.rejudge(
        "evidence-1",
        &[CheckMethod::ReadbackOutput, CheckMethod::StoredFile],
    )
    .unwrap();
    let w = load(&f.case).unwrap();
    assert_eq!(
        results(&w.evidence[1]),
        vec![
            ("accepted".into(), Observed::Pass),
            ("written".into(), Observed::NotObserved),
            ("readback".into(), Observed::NotObserved),
        ]
    );
    let state = w.evidence[1]
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap()
        .state
        .as_ref()
        .unwrap();
    assert!(state.excerpt.is_empty());
    assert_eq!(state.contains_test_value, None);
}

// spec: 518-V01
#[test]
fn unsupported_or_repeated_observations_are_refused() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    unchanged(&f, f.rejudge("evidence-1", &[]), &before);
    unchanged(
        &f,
        f.rejudge("evidence-1", &[CheckMethod::ExitCode]),
        &before,
    );
    unchanged(
        &f,
        f.rejudge(
            "evidence-1",
            &[CheckMethod::ReadbackOutput, CheckMethod::ReadbackOutput],
        ),
        &before,
    );
    // 知らない名前は、変更の JSON を読むところで止まる。
    let unknown = serde_json::from_value::<Change>(serde_json::json!({
        "op": "rejudge", "evidence_id": "evidence-1", "without": ["unknown"]
    }));
    assert!(unknown.is_err());
}

fn cli_rejudge(f: &Fixture, without: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_domaid"))
        .args([
            "case",
            "rejudge",
            f.case.to_str().unwrap(),
            "--evidence",
            "evidence-1",
            "--without",
            without,
            "--actor",
            "合成の確認者",
            "--reason",
            "記録不足の確認",
        ])
        .output()
        .unwrap()
}

// spec: 518-V03
#[test]
fn the_cli_refuses_unknown_or_empty_observations() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    for without in ["unknown", "", "exit_code"] {
        let output = cli_rejudge(&f, without);
        assert!(!output.status.success(), "{without:?}");
        let after = load(&f.case).unwrap();
        assert_eq!(after.revision, before.revision);
        assert_eq!(after.evidence.len(), 1);
    }
    let named = String::from_utf8_lossy(&cli_rejudge(&f, "exit_code").stderr).into_owned();
    assert!(named.contains("exit_code"), "{named}");
}

// spec: 518-V02
#[test]
fn the_cli_requires_the_observations_to_remove() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_domaid"))
        .args([
            "case",
            "rejudge",
            f.case.to_str().unwrap(),
            "--evidence",
            "evidence-1",
            "--actor",
            "合成の確認者",
            "--reason",
            "記録不足の確認",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let after = load(&f.case).unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.evidence.len(), 1);
}

fn http_change(case: &Path, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let id = case.file_name().unwrap().to_str().unwrap().to_owned();
    let data = case.parent().unwrap().parent().unwrap().to_owned();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        review::handle_connection(stream, &data, "test-token").unwrap();
    });
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "POST /api/v1/cases/{id}/change HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nOrigin: http://{address}\r\nX-Review-Token: test-token\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut result = String::new();
    stream.read_to_string(&mut result).unwrap();
    server.join().unwrap();
    result
}

// spec: 518-A01
#[test]
fn the_http_change_route_refuses_a_rejudge() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    let body = serde_json::json!({
        "expected_revision": before.revision,
        "actor": "合成の確認者",
        "reason": "画面から",
        "action": {"op": "rejudge", "evidence_id": "evidence-1", "without": ["readback_output"]}
    })
    .to_string();
    let response = http_change(&f.case, &body);
    assert!(response.starts_with("HTTP/1.1 403"), "{response}");
    assert_eq!(load(&f.case).unwrap().evidence.len(), 1);
}

// spec: 518-B01
#[test]
fn a_missing_evidence_is_refused() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    unchanged(
        &f,
        f.rejudge("evidence-9", &[CheckMethod::ReadbackOutput]),
        &before,
    );
}

// spec: 518-B02
#[test]
fn a_copy_is_not_rejudged_again() {
    let f = Fixture::with_evidence();
    f.rejudge("evidence-1", &[CheckMethod::ReadbackOutput])
        .unwrap();
    let before = load(&f.case).unwrap();
    unchanged(
        &f,
        f.rejudge("evidence-2", &[CheckMethod::StoredFile]),
        &before,
    );
}

// spec: 518-B03
#[test]
fn evidence_without_a_trial_is_refused() {
    // 報告の取り込み（試験の設定を使った実行の記録が無い根拠）だけを持つ事例。
    let directory = new_run_directory(&std::env::temp_dir().join("rejudge-tests"))
        .unwrap()
        .0;
    let data = directory.join("data");
    let (id, _) = create_case(&data, support::workspace(), "合成の記入者", "報告の試験").unwrap();
    let case = cases_root(&data).join(id);
    support::import_pass(&case);
    let before = load(&case).unwrap();
    assert_eq!(before.evidence.len(), 1);
    let result = change(
        &case,
        ChangeRequest {
            expected_revision: before.revision,
            actor: "合成の確認者".into(),
            reason: "報告の根拠から".into(),
            action: Change::Rejudge {
                evidence_id: "evidence-1".into(),
                without: vec![CheckMethod::ReadbackOutput],
            },
        },
    );
    assert!(result.is_err());
    let after = load(&case).unwrap();
    assert_eq!(after.evidence.len(), 1);
    assert_eq!(after.revision, before.revision);
    let _ = fs::remove_dir_all(&directory);
}

// spec: 518-B04
#[test]
fn an_observation_no_check_reads_is_refused() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    unchanged(&f, f.rejudge("evidence-1", &[CheckMethod::Stderr]), &before);
}

// spec: 518-B05
#[test]
fn a_stale_revision_is_refused() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    let result = change(
        &f.case,
        ChangeRequest {
            expected_revision: before.revision - 1,
            actor: "合成の確認者".into(),
            reason: "古い版から".into(),
            action: Change::Rejudge {
                evidence_id: "evidence-1".into(),
                without: vec![CheckMethod::ReadbackOutput],
            },
        },
    );
    unchanged(&f, result, &before);
}

// spec: 518-S01
#[test]
fn the_copy_no_longer_holds_the_removed_output() {
    let f = Fixture::with_evidence();
    f.rejudge("evidence-1", &[CheckMethod::ReadbackOutput])
        .unwrap();
    let w = load(&f.case).unwrap();
    let value = test_value(&w.evidence[1]);
    let copy = w.evidence[1]
        .execution
        .as_ref()
        .unwrap()
        .trial
        .as_ref()
        .unwrap();
    let readback = copy.readback.as_ref().unwrap();
    assert!(readback.stdout_excerpt.is_empty());
    assert!(readback.stderr_excerpt.is_empty());
    assert!(!serde_json::to_string(readback).unwrap().contains(&value));
}

// spec: 518-S02
#[test]
fn removing_the_standard_output_clears_its_excerpt() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    let value = test_value(&before.evidence[0]);
    assert!(
        before.evidence[0]
            .execution
            .as_ref()
            .unwrap()
            .stdout_excerpt
            .contains(&value)
    );
    f.rejudge("evidence-1", &[CheckMethod::Stdout]).unwrap();
    let w = load(&f.case).unwrap();
    let trace = w.evidence[1].execution.as_ref().unwrap();
    assert!(trace.stdout_excerpt.is_empty());
    assert_eq!(
        results(&w.evidence[1]),
        vec![
            ("accepted".into(), Observed::NotObserved),
            ("written".into(), Observed::Pass),
            ("readback".into(), Observed::Pass),
        ]
    );
}

// spec: 518-D01
#[test]
fn the_original_evidence_is_left_as_it_was() {
    let f = Fixture::with_evidence();
    let before = load(&f.case).unwrap();
    f.rejudge("evidence-1", &[CheckMethod::ReadbackOutput])
        .unwrap();
    let after = load(&f.case).unwrap();
    assert_eq!(results(&after.evidence[0]), results(&before.evidence[0]));
    assert_eq!(
        readback_stdout(&after.evidence[0]),
        readback_stdout(&before.evidence[0])
    );
    assert!(readback_stdout(&after.evidence[0]).contains(&test_value(&after.evidence[0])));
    assert!(after.evidence[0].rejudge.is_none());
}

// spec: 518-D02
#[test]
fn evidence_saved_before_the_mark_reads_without_it() {
    let f = Fixture::with_evidence();
    let w = load(&f.case).unwrap();
    // 以前の版の形：印の項目そのものが無い根拠。
    let json = serde_json::to_value(&w.evidence[0]).unwrap();
    assert!(
        json.get("rejudge").is_none(),
        "印の無い根拠に rejudge を書かない"
    );
    let old: Evidence = serde_json::from_value(json).unwrap();
    assert!(old.rejudge.is_none());
    let shown = serde_json::to_value(view(w)).unwrap();
    assert!(shown["checks"][0]["evidence"][0].get("rejudge").is_none());
}
