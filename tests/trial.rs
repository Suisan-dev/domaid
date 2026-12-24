//! 試験案（判定条件・故障・基盤による保存先の読み出し）を、架空の小さな記録アプリで確かめる。
mod support;
use domaid::{execution::*, model::*, recording::*, trial::*, workspace::*};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use support::execute;

const NOTES_V1: &str = r#"import sys, os
def main(argv):
    directory, command = argv[1], argv[2]
    path = os.path.join(directory, "notes")
    if command == "add":
        try:
            with open(path, "a") as f:
                f.write(argv[3] + "\n")
        except OSError as e:
            sys.stderr.write("error: " + str(e) + "\n")
            return 0
        print("added")
        return 0
    if command == "slow":
        # 書き込みの途中で時間がかかる操作。前半だけを書いて待ち、後半を書く。
        import time
        with open(path, "a") as f:
            f.write("partial-")
            f.flush()
            time.sleep(3)
            f.write(argv[3] + "\n")
        print("added")
        return 0
    if command == "claim":
        print("saved " + argv[3])
        return 0
    if command == "list":
        with open(path) as f:
            sys.stdout.write(f.read())
        return 0
    return 2
sys.exit(main(sys.argv))
"#;

const NOTES_MJS: &str = r#"import { appendFileSync, readFileSync } from "node:fs";
const [directory, command, value] = process.argv.slice(2);
const path = `${directory}/notes`;
if (command === "add") {
  try { appendFileSync(path, `${value}\n`); console.log("added"); }
  catch (error) { console.error(`error: ${error.message}`); process.exit(1); }
} else if (command === "list") {
  process.stdout.write(readFileSync(path, "utf8"));
}
"#;

struct Fixture {
    directory: PathBuf,
    root: PathBuf,
    commits: Vec<String>,
}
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
    String::from_utf8(output.stdout)
        .expect("gitの出力はUTF-8")
        .trim()
        .into()
}
impl Fixture {
    fn new() -> Self {
        let directory = new_run_directory(&std::env::temp_dir().join("evidence-trial-tests"))
            .expect("試験用ディレクトリ")
            .0;
        let root = directory.join("repo");
        fs::create_dir(&root).expect("リポジトリ");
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
        fs::write(root.join("notes.py"), NOTES_V1).expect("v1");
        fs::write(root.join("notes.mjs"), NOTES_MJS).expect("mjs");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "v1"]);
        let first = git(&root, &["rev-parse", "HEAD"]);
        // 修正後: 書き込み失敗を終了コード1で知らせる。
        fs::write(
            root.join("notes.py"),
            NOTES_V1.replacen(
                "            return 0\n        print",
                "            return 1\n        print",
                1,
            ),
        )
        .expect("v2");
        git(&root, &["commit", "-qam", "v2"]);
        let second = git(&root, &["rev-parse", "HEAD"]);
        Self {
            directory,
            root,
            commits: vec![first, second],
        }
    }
    fn run(&self, commit: usize, runtime: Runtime, command: &str, spec: TrialSpec) -> RunResult {
        let entrypoint = if runtime == Runtime::Node {
            "notes.mjs"
        } else {
            "notes.py"
        };
        let recipe = Recipe {
            schema_version: 1,
            check_id: "notes".into(),
            source: CodeReference {
                repository: "example/notes".into(),
                commit: self.commits[commit].clone(),
                path: entrypoint.into(),
                line: 1,
                end_line: 1,
            },
            runtime,
            entrypoint: entrypoint.into(),
            args: vec![".".into(), command.into(), TEST_VALUE.into()],
            input: serde_json::json!({}),
            criterion: Criterion {
                assertion: "eel.trial".into(),
                subject: "notes".into(),
            },
            timeout_ms: 5000,
            trial: Some(spec),
            launch: Default::default(),
            python: None,
            server: None,
            containers: None,
            http: None,
            browser: None,
        };
        git(&self.root, &["checkout", "-q", &self.commits[commit]]);
        execute(
            &self.root,
            &self.directory.join("runs"),
            recipe,
            Condition {
                id: "notes".into(),
                version: 1,
                text: "架空のメモを追加したとき、後から読み出せる".into(),
                origin: "試験".into(),
                kind: ConditionKind::Custom,
            },
            None,
        )
        .expect("試行を実行できる")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}
fn check(
    id: &str,
    scope: &str,
    method: CheckMethod,
    expect: Expectation,
    text: Option<&str>,
) -> TrialCheck {
    TrialCheck {
        id: id.into(),
        scope: scope.into(),
        method,
        expect,
        text: text.map(Into::into),
        target: None,
        relation: None,
    }
}
fn saved(fault: TrialFault, readback: bool) -> TrialSpec {
    let mut checks = vec![
        check(
            "accepted",
            "受付",
            CheckMethod::ExitCode,
            Expectation::Zero,
            None,
        ),
        check(
            "written",
            "書き込み",
            CheckMethod::StoredFile,
            Expectation::Contains,
            Some(TEST_VALUE),
        ),
    ];
    if readback {
        checks.push(check(
            "readback",
            "後からの読み出し",
            CheckMethod::ReadbackOutput,
            Expectation::Contains,
            Some(TEST_VALUE),
        ));
    }
    TrialSpec {
        schema_version: 1,
        recovery: None,
        fault,
        interrupt_after_ms: None,
        storage: Some("notes".into()),
        readback: readback.then(|| Readback {
            launch: Default::default(),
            entrypoint: "notes.py".into(),
            args: vec![".".into(), "list".into()],
        }),
        checks,
    }
}
fn failure_reported(fault: TrialFault) -> TrialSpec {
    TrialSpec {
        schema_version: 1,
        recovery: None,
        fault,
        interrupt_after_ms: None,
        storage: Some("notes".into()),
        readback: None,
        checks: vec![
            check(
                "exit",
                "失敗の通知",
                CheckMethod::ExitCode,
                Expectation::Nonzero,
                None,
            ),
            check(
                "not-written",
                "書き込み",
                CheckMethod::StoredFile,
                Expectation::NotContains,
                Some(TEST_VALUE),
            ),
        ],
    }
}
fn outcome(result: &RunResult) -> TrialOutcome {
    let trace: ExecutionTrace = serde_json::from_slice(
        &fs::read(result.directory.join("execution.json")).expect("execution.json"),
    )
    .expect("記録を読める");
    trace.trial.expect("試験の結果")
}

// spec: 007-N01
#[test]
fn normal_run_is_confirmed_by_storage_and_separate_readback() {
    let fixture = Fixture::new();
    let result = fixture.run(0, Runtime::Python3, "add", saved(TrialFault::Normal, true));
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{:?}",
        result.assessment
    );
    let outcome = outcome(&result);
    assert!(outcome.test_value.starts_with("eel-test-"));
    let state = outcome.state.expect("保存先を読み出した");
    assert_eq!(state.status, "file");
    assert_eq!(state.contains_test_value, Some(true));
    assert!(
        outcome
            .readback
            .expect("読み出しを実行した")
            .stdout_excerpt
            .contains(&outcome.test_value)
    );
    // 試行のたびに架空の値が変わり、前の試行の値と混ざらない。
    let again = fixture.run(0, Runtime::Python3, "add", saved(TrialFault::Normal, false));
    assert_ne!(self::outcome(&again).test_value, outcome.test_value);
}

#[test]
fn exit_code_zero_and_success_message_are_not_enough() {
    let fixture = Fixture::new();
    let result = fixture.run(
        0,
        Runtime::Python3,
        "claim",
        saved(TrialFault::Normal, false),
    );
    assert_eq!(result.assessment.verdict, Verdict::NotSatisfied);
    let outcome = outcome(&result);
    let written = outcome
        .results
        .iter()
        .find(|r| r.id == "written")
        .expect("書き込みの結果");
    assert_eq!(written.observed, Observed::Fail);
    assert_eq!(outcome.state.expect("読み出した").status, "missing");
}

// spec: 007-B03
#[test]
fn missing_observation_stays_unknown() {
    let fixture = Fixture::new();
    let result = fixture.run(
        0,
        Runtime::Python3,
        "add",
        saved(TrialFault::SkipStateRead, false),
    );
    assert_eq!(
        result.assessment.verdict,
        Verdict::Unknown,
        "{:?}",
        result.assessment
    );
    let outcome = outcome(&result);
    assert!(!outcome.state.expect("読み出しの記録").performed);
}

// spec: 007-B01
#[test]
fn read_only_storage_distinguishes_silent_failure_from_reported_failure() {
    let fixture = Fixture::new();
    let before = fixture.run(
        0,
        Runtime::Python3,
        "add",
        failure_reported(TrialFault::StorageReadOnly),
    );
    assert_eq!(
        before.assessment.verdict,
        Verdict::NotSatisfied,
        "{:?}",
        before.assessment
    );
    let outcome = outcome(&before);
    assert!(outcome.fault_effective, "{}", outcome.fault_applied);
    let after = fixture.run(
        1,
        Runtime::Python3,
        "add",
        failure_reported(TrialFault::StorageReadOnly),
    );
    assert_eq!(
        after.assessment.verdict,
        Verdict::Satisfied,
        "{:?}",
        after.assessment
    );
    // 前の試行の記録は残る。
    assert!(before.directory.join("execution.json").is_file());
}

// spec: 007-B02
#[test]
fn directory_at_storage_path_is_a_real_fault() {
    let fixture = Fixture::new();
    let result = fixture.run(
        1,
        Runtime::Python3,
        "add",
        failure_reported(TrialFault::StorageIsDirectory),
    );
    let outcome = outcome(&result);
    assert!(outcome.fault_effective);
    assert_eq!(outcome.state.expect("読み出した").status, "directory");
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{:?}",
        result.assessment
    );
}

#[test]
fn node_target_runs_with_the_same_checks() {
    let fixture = Fixture::new();
    let mut spec = saved(TrialFault::Normal, false);
    spec.checks.push(check(
        "stdout",
        "受付",
        CheckMethod::Stdout,
        Expectation::Contains,
        Some("added"),
    ));
    let result = fixture.run(0, Runtime::Node, "add", spec);
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{:?}",
        result.assessment
    );
}

#[test]
fn conflicting_observations_in_one_scope_are_unknown() {
    let fixture = Fixture::new();
    let mut spec = saved(TrialFault::Normal, false);
    // 同じ「書き込み」の範囲で、対象の出力と基盤の読み出しが食い違う条件を置く。
    spec.checks.push(check(
        "claimed",
        "書き込み",
        CheckMethod::Stdout,
        Expectation::Contains,
        Some("never-printed"),
    ));
    let result = fixture.run(0, Runtime::Python3, "add", spec);
    assert_eq!(
        result.assessment.verdict,
        Verdict::Unknown,
        "{:?}",
        result.assessment
    );
}

#[test]
fn invalid_specs_are_rejected_before_running() {
    let fixture = Fixture::new();
    let only_exit = TrialSpec {
        schema_version: 1,
        recovery: None,
        fault: TrialFault::Normal,
        interrupt_after_ms: None,
        storage: None,
        readback: None,
        checks: vec![check(
            "exit",
            "受付",
            CheckMethod::ExitCode,
            Expectation::Zero,
            None,
        )],
    };
    let escape = TrialSpec {
        storage: Some("../outside".into()),
        ..saved(TrialFault::Normal, false)
    };
    for spec in [only_exit, escape] {
        let recipe = Recipe {
            schema_version: 1,
            check_id: "notes".into(),
            source: CodeReference {
                repository: "example/notes".into(),
                commit: fixture.commits[0].clone(),
                path: "notes.py".into(),
                line: 1,
                end_line: 1,
            },
            runtime: Runtime::Python3,
            entrypoint: "notes.py".into(),
            args: vec![],
            input: serde_json::json!({}),
            criterion: Criterion {
                assertion: "eel.trial".into(),
                subject: "notes".into(),
            },
            timeout_ms: 5000,
            trial: Some(spec),
            launch: Default::default(),
            python: None,
            server: None,
            containers: None,
            http: None,
            browser: None,
        };
        assert!(validate_recipe(&recipe).is_err());
    }
}

fn database_read(
    id: &str,
    performed: bool,
    exit_code: Option<i32>,
    text: &str,
) -> domaid::browser::DatabaseRead {
    domaid::browser::DatabaseRead {
        id: id.into(),
        performed,
        exit_code,
        text: text.into(),
        detail: String::new(),
    }
}

#[test]
fn recovery_comparison_never_reads_an_unreadable_state_as_no_rows() {
    let before = [
        database_read("patient", false, None, ""),
        database_read("visit", true, Some(0), "v\t1\n"),
        database_read("failed", true, Some(1), ""),
        database_read("soap", true, Some(0), "a\t1\n"),
        database_read("note", true, Some(0), "a\t1\n"),
        database_read("dup", true, Some(0), "a\t1\n"),
        database_read("gone", true, Some(0), "a\t1\nb\t2\n"),
        database_read("unknown", true, None, ""),
        database_read("truncated", true, Some(0), "a\t1\n"),
        database_read("empty", true, Some(0), ""),
        database_read("missing", true, Some(0), "a\t1\n"),
    ];
    let after = [
        database_read("patient", true, Some(0), "p\t1\n"),
        database_read("visit", true, Some(1), ""),
        database_read("failed", true, Some(0), "f\t1\n"),
        database_read("soap", true, Some(0), "a\t1\n"),
        database_read("note", true, Some(0), ""),
        database_read("dup", true, Some(0), "a\t1\na\t1\n"),
        database_read("gone", true, Some(0), "a\t1\n"),
        database_read("unknown", true, None, ""),
        database_read("truncated", true, None, ""),
        database_read("empty", true, Some(0), ""),
    ];
    let changes = compare_state(&before, &after, &[], &[]);
    let by_id = |id: &str| changes.iter().find(|c| c.id == id).unwrap();
    // 停止中に読めなかった行は「行がなかった」ではなく「復旧後に読めた」とする。
    assert_eq!(by_id("patient").change, "readable_after_recovery");
    assert_eq!(by_id("patient").rows_during_fault, None);
    assert_eq!(by_id("patient").rows_after_recovery, Some(1));
    // 失敗した読み出しも同様に、行がないとは扱わない。
    assert_eq!(by_id("visit").change, "unreadable_after_recovery");
    assert_eq!(by_id("failed").change, "readable_after_recovery");
    assert_eq!(by_id("failed").rows_during_fault, None);
    assert_eq!(by_id("soap").change, "unchanged");
    assert_eq!(by_id("note").change, "rows_removed");
    assert_eq!(by_id("dup").change, "rows_added");
    assert_eq!(by_id("dup").rows_after_recovery, Some(2));
    assert_eq!(by_id("gone").change, "rows_removed");
    assert_eq!(by_id("unknown").change, "not_observed");
    assert_eq!(by_id("unknown").rows_during_fault, None);
    assert_eq!(by_id("unknown").rows_after_recovery, None);
    assert_eq!(by_id("truncated").change, "unreadable_after_recovery");
    assert_eq!(by_id("truncated").rows_after_recovery, None);
    assert_eq!(by_id("empty").change, "unchanged");
    assert_eq!(by_id("empty").rows_after_recovery, Some(0));
    assert_eq!(by_id("missing").change, "unreadable_after_recovery");
}

#[test]
fn recovery_is_only_allowed_for_faults_that_can_be_undone() {
    let mut spec = saved(TrialFault::StorageReadOnly, false);
    spec.recovery = Some(Recovery {
        ready_timeout_ms: 1000,
    });
    assert!(domaid::trial::validate(&spec, false, true, false, |_| Ok(())).is_err());
    let mut database = saved(TrialFault::DatabaseStopped, false);
    database.recovery = Some(Recovery {
        ready_timeout_ms: 0,
    });
    assert!(domaid::trial::validate(&database, false, true, true, |_| Ok(())).is_err());
    database.recovery = Some(Recovery {
        ready_timeout_ms: 1000,
    });
    assert!(domaid::trial::validate(&database, false, true, true, |_| Ok(())).is_ok());
    // 復旧後の待機上限は、初回の起動を待つ上限とは別に、300秒のままにしている。
    database.recovery = Some(Recovery {
        ready_timeout_ms: 300_000,
    });
    assert!(domaid::trial::validate(&database, false, true, true, |_| Ok(())).is_ok());
    database.recovery = Some(Recovery {
        ready_timeout_ms: 300_001,
    });
    assert!(
        domaid::trial::validate(&database, false, true, true, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("1〜300000ミリ秒")
    );
    database.recovery = Some(Recovery {
        ready_timeout_ms: 1000,
    });
    // 復旧を指定しない設定の保存形式は変わらない。
    assert!(
        !serde_json::to_string(&saved(TrialFault::Normal, false))
            .unwrap()
            .contains("recovery")
    );
}

/// コンテナのログの判定は、記録用の末尾ではなく読み出した全文で行い、
/// 最後まで読めていない場合は「含まない」を期待どおりにしない。
#[test]
fn container_log_checks_use_the_whole_log_and_never_pass_absence_on_a_partial_read() {
    use domaid::trial::{Observed, Outputs, evaluate};
    let phase = |text: &str, complete: bool| {
        let mut phase: domaid::container::ContainerPhase = serde_json::from_value(serde_json::json!({
            "engine": "合成", "network": "合成", "volumes": [], "leftovers": [],
            "database_query": null, "http": null, "detail": "",
            "services": [{"name": "app", "role": "app", "image": "合成", "digest": "", "container": "c",
                "port": 1, "started": true, "ready": true, "ready_after_ms": null, "running_after_stop": false,
                "log_excerpt": "末尾だけ", "detail": ""}]
        }))
        .unwrap();
        phase.services[0].log_text = text.into();
        phase.services[0].log_complete = complete;
        phase
    };
    let spec = |expect: Expectation| TrialSpec {
        schema_version: 1,
        fault: TrialFault::Normal,
        interrupt_after_ms: None,
        storage: None,
        readback: None,
        recovery: None,
        checks: vec![TrialCheck {
            id: "log".into(),
            scope: "ログ".into(),
            method: CheckMethod::ContainerLog,
            expect,
            text: Some("{{test_value}}".into()),
            target: Some("app".into()),
            relation: None,
        }],
    };
    let judge = |phase: &domaid::container::ContainerPhase, expect: Expectation| {
        let out = Outputs {
            exit_code: None,
            completed: true,
            stdout: "",
            stderr: "",
            readback: None,
            state: None,
            state_text: None,
            server: None,
            containers: Some(phase),
        };
        evaluate(&spec(expect), "EEL-TEST-1", &out)[0].observed
    };
    // 記録用の末尾には無いが、全文（前半や標準エラー）にある値は「含む」と判定する。
    let leaked = phase("起動\nERROR saved EEL-TEST-1\n末尾だけ", true);
    assert_eq!(judge(&leaked, Expectation::NotContains), Observed::Fail);
    assert_eq!(judge(&leaked, Expectation::Contains), Observed::Pass);
    let clean = phase("起動\n末尾だけ", true);
    assert_eq!(judge(&clean, Expectation::NotContains), Observed::Pass);
    // 最後まで読めていなければ、読めた範囲に無くても「含まない」とはしない。
    let partial = phase("起動\n末尾だけ", false);
    assert_eq!(
        judge(&partial, Expectation::NotContains),
        Observed::NotObserved
    );
    assert_eq!(
        judge(&partial, Expectation::Contains),
        Observed::NotObserved
    );
    // 読めた範囲にあれば、一部でも「含む」は確かめられる。
    let partial_leak = phase("EEL-TEST-1", false);
    assert_eq!(
        judge(&partial_leak, Expectation::NotContains),
        Observed::Fail
    );
    // ブラウザ試験で操作を行っていない（準備で止まった）場合、ログに無いことは操作の結果を示さない。
    let mut not_acted = phase("起動\n末尾だけ", true);
    not_acted.browser = Some(
        serde_json::from_value(serde_json::json!({
            "schema_version": 1, "run_id": "合成", "version": "合成", "prepared": false, "completed": false,
            "steps": [{"id": "login", "phase": "preparation", "completed": false, "text": null, "screenshot": null, "detail": ""}],
            "responses": [], "blocked_requests": 0, "detail": "ブラウザの版が試験設定と異なる"
        }))
        .unwrap(),
    );
    assert_eq!(
        judge(&not_acted, Expectation::NotContains),
        Observed::NotObserved
    );
    // 準備の途中で試験値がログに出てから操作前に止まった場合、検出済みの値は隠さず「含まない」を失敗にする。
    let mut leaked_in_preparation = not_acted.clone();
    leaked_in_preparation.services[0].log_text = "準備中 EEL-TEST-1 を入力".into();
    assert_eq!(
        judge(&leaked_in_preparation, Expectation::NotContains),
        Observed::Fail
    );
    assert_eq!(
        judge(&leaked_in_preparation, Expectation::Contains),
        Observed::Pass
    );
    let mut acted = not_acted.clone();
    let browser = acted.browser.as_mut().unwrap();
    browser.prepared = true;
    browser.steps[0].phase = "action".into();
    assert_eq!(judge(&acted, Expectation::NotContains), Observed::Pass);
    // 記録から読み直した場合（全文は残さない）も、「含まない」を期待どおりにはしない。
    let reloaded: domaid::container::ContainerPhase =
        serde_json::from_str(&serde_json::to_string(&clean).unwrap()).unwrap();
    assert!(reloaded.services[0].log_text.is_empty() && !reloaded.services[0].log_complete);
    assert_eq!(
        judge(&reloaded, Expectation::NotContains),
        Observed::NotObserved
    );
}

fn interrupted(fault: TrialFault, after_ms: u64) -> TrialSpec {
    let mut spec = saved(fault, false);
    spec.interrupt_after_ms = Some(after_ms);
    spec
}

// spec: 007-B06
#[test]
fn killing_the_process_mid_write_leaves_the_value_unsaved() {
    let fixture = Fixture::new();
    let result = fixture.run(
        0,
        Runtime::Python3,
        "slow",
        interrupted(TrialFault::ProcessKilled, 500),
    );
    let outcome = outcome(&result);
    assert!(outcome.fault_effective, "{}", outcome.fault_applied);
    assert!(
        outcome.fault_applied.contains("SIGKILL"),
        "{}",
        outcome.fault_applied
    );
    assert_eq!(
        result.assessment.verdict,
        Verdict::NotSatisfied,
        "{:?}",
        result.assessment
    );
}

// spec: 007-B07
#[test]
fn terminating_the_process_mid_write_is_recorded_as_sigterm() {
    let fixture = Fixture::new();
    let result = fixture.run(
        0,
        Runtime::Python3,
        "slow",
        interrupted(TrialFault::ProcessTerminated, 500),
    );
    let outcome = outcome(&result);
    assert!(outcome.fault_effective, "{}", outcome.fault_applied);
    assert!(
        outcome.fault_applied.contains("SIGTERM"),
        "{}",
        outcome.fault_applied
    );
    assert_eq!(
        result.assessment.verdict,
        Verdict::NotSatisfied,
        "{:?}",
        result.assessment
    );
}

// spec: 007-B08
#[test]
fn a_process_that_finished_before_the_signal_is_not_a_fault() {
    let fixture = Fixture::new();
    let result = fixture.run(
        0,
        Runtime::Python3,
        "add",
        interrupted(TrialFault::ProcessKilled, 4000),
    );
    let outcome = outcome(&result);
    assert!(!outcome.fault_effective, "{}", outcome.fault_applied);
    assert!(
        outcome.fault_applied.contains("送っていない"),
        "{}",
        outcome.fault_applied
    );
    // 効いていない故障は、故障を与えた結果として判定しない（判定の順番2）。
    assert_eq!(
        result.assessment.verdict,
        Verdict::Unknown,
        "{:?}",
        result.assessment
    );
}

// spec: 007-V02
#[test]
fn process_faults_require_a_delay_and_only_they_accept_one() {
    let mut missing = saved(TrialFault::ProcessKilled, false);
    missing.interrupt_after_ms = None;
    assert!(domaid::trial::validate(&missing, false, false, false, |_| Ok(())).is_err());
    let mut zero = saved(TrialFault::ProcessTerminated, false);
    zero.interrupt_after_ms = Some(0);
    assert!(domaid::trial::validate(&zero, false, false, false, |_| Ok(())).is_err());
    let mut other = saved(TrialFault::Normal, false);
    other.interrupt_after_ms = Some(100);
    assert!(domaid::trial::validate(&other, false, false, false, |_| Ok(())).is_err());
    assert!(
        domaid::trial::validate(
            &interrupted(TrialFault::ProcessKilled, 100),
            false,
            false,
            false,
            |_| Ok(())
        )
        .is_ok()
    );
}

// spec: 007-V04
#[test]
fn process_faults_are_refused_in_bubblewrap_mode() {
    let fixture = Fixture::new();
    let spec = interrupted(TrialFault::ProcessTerminated, 500);
    let recipe = Recipe {
        schema_version: 1,
        check_id: "notes".into(),
        source: CodeReference {
            repository: "example/notes".into(),
            commit: fixture.commits[0].clone(),
            path: "notes.py".into(),
            line: 1,
            end_line: 1,
        },
        runtime: Runtime::Python3,
        entrypoint: "notes.py".into(),
        args: vec![".".into(), "slow".into(), TEST_VALUE.into()],
        input: serde_json::json!({}),
        criterion: Criterion {
            assertion: "eel.trial".into(),
            subject: "notes".into(),
        },
        timeout_ms: 5000,
        trial: Some(spec),
        launch: Default::default(),
        python: None,
        server: None,
        containers: None,
        http: None,
        browser: None,
    };
    let error = execute_with_dependencies(
        &fixture.root,
        None,
        &fixture.directory.join("runs"),
        recipe,
        Condition {
            id: "notes".into(),
            version: 1,
            text: "架空のメモを追加したとき、後から読み出せる".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
        ExecutionMode::Bubblewrap,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("bubblewrap方式では、プロセスを止める故障"),
        "{error}"
    );
}

/// 架空のメモの対象を、1つのプロセスで動かす試験設定。
fn notes_recipe(commit: &str, spec: TrialSpec) -> Recipe {
    Recipe {
        schema_version: 1,
        check_id: "notes".into(),
        source: CodeReference {
            repository: "example/notes".into(),
            commit: commit.into(),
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
        trial: Some(spec),
        launch: Default::default(),
        python: None,
        server: None,
        containers: None,
        http: None,
        browser: None,
    }
}

// spec: 007-V01
#[test]
fn cutting_the_network_is_refused_in_local_mode() {
    let fixture = Fixture::new();
    let runs = fixture.directory.join("runs");
    let error = execute(
        &fixture.root,
        &runs,
        notes_recipe(
            &fixture.commits[0],
            saved(TrialFault::NetworkUnavailable, false),
        ),
        Condition {
            id: "notes".into(),
            version: 1,
            text: "架空のメモを追加したとき、後から読み出せる".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("local方式では通信を遮断できません"),
        "{error}"
    );
    // 受け付けなかった試行の記録は作らない。
    let recorded = fs::read_dir(&runs).map(|d| d.count()).unwrap_or(0);
    assert_eq!(recorded, 0);
}

// spec: 007-V03
#[test]
fn the_signal_must_come_before_the_time_limit() {
    let commit = "0".repeat(40);
    let at_limit = notes_recipe(&commit, interrupted(TrialFault::ProcessKilled, 5000));
    let error = validate_recipe(&at_limit).unwrap_err().to_string();
    assert!(error.contains("待機上限（timeout_ms）より短く"), "{error}");
    let before_limit = notes_recipe(&commit, interrupted(TrialFault::ProcessKilled, 4999));
    assert!(validate_recipe(&before_limit).is_ok());
}

// spec: 007-V05
#[test]
fn a_fault_is_refused_when_the_setting_lacks_what_it_needs() {
    let refused = |spec: &TrialSpec, has_server: bool, has_containers: bool| {
        domaid::trial::validate(spec, has_server, true, has_containers, |_| Ok(()))
            .map(|_| String::new())
            .unwrap_or_else(|e| e.to_string())
    };
    // 保存先を使う故障には、保存先のパスが要る。
    for fault in [
        TrialFault::StorageReadOnly,
        TrialFault::StorageIsDirectory,
        TrialFault::SkipStateRead,
    ] {
        let mut spec = failure_reported(fault);
        assert_eq!(refused(&spec, false, false), "", "{fault:?}");
        // 保存先を読む条件が無くても、故障そのものが保存先のパスを要る。
        spec.storage = None;
        spec.checks[1] = check(
            "reported",
            "失敗の通知",
            CheckMethod::Stderr,
            Expectation::Contains,
            Some("could not save"),
        );
        assert!(
            refused(&spec, false, false).contains("この故障には保存先のパスが必要"),
            "{fault:?}: {}",
            refused(&spec, false, false)
        );
    }
    // 保存先のディレクトリを書き込み不可にする故障には、ディレクトリを含むパスが要る。
    let mut directory = failure_reported(TrialFault::StorageDirectoryReadOnly);
    assert!(refused(&directory, true, false).contains("ディレクトリを含む保存先のパス"));
    directory.storage = Some("received/file".into());
    assert_eq!(refused(&directory, true, false), "");
    // 待つプロセスを起動しない故障には、待つプロセスの設定が要る。
    let server = failure_reported(TrialFault::ServerNotStarted);
    assert!(refused(&server, false, false).contains("待つプロセスが必要"));
    assert_eq!(refused(&server, true, false), "");
    // データベースの故障には、コンテナの設定が要る。
    for fault in [
        TrialFault::DatabaseStopped,
        TrialFault::DatabaseUnreachable,
        TrialFault::VolumeReadOnly,
    ] {
        let spec = failure_reported(fault);
        assert!(
            refused(&spec, false, false).contains("この故障にはコンテナが必要"),
            "{fault:?}"
        );
        assert_eq!(refused(&spec, false, true), "", "{fault:?}");
    }
}

// spec: 007-V06 007-V07
#[test]
fn relay_cut_and_http_rejection_need_their_settings() {
    let commit = "0".repeat(40);
    let cut = notes_recipe(&commit, saved(TrialFault::RelayCut, false));
    let error = validate_recipe(&cut).unwrap_err().to_string();
    assert!(error.contains("relay.cut を指定してください"), "{error}");
    let rejected = notes_recipe(&commit, saved(TrialFault::HttpRejected, false));
    let error = validate_recipe(&rejected).unwrap_err().to_string();
    assert!(
        error.contains("HTTP拒否の故障にはブラウザーの観測先"),
        "{error}"
    );
}
