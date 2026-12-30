//! ダイジェスト付きの公式イメージで、試験専用コンテナの起動・HTTP操作・故障・掃除を確かめる。
//! Dockerのエンジンがない環境では省略し、成功とは書かない。
mod support;
use domaid::{container::*, execution::*, model::*, recording::*, trial::*, workspace::*};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use support::execute;

const NGINX: &str =
    "nginx:1.27.4-alpine@sha256:4ff102c5d78d254a6f0da062b3cf39eaf07f01eec0927fd21e219d0af8bc0591";

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().into()
}

fn fixture() -> (std::path::PathBuf, std::path::PathBuf, String) {
    let directory = new_run_directory(&std::env::temp_dir().join("evidence-containers"))
        .expect("dir")
        .0;
    let root = directory.join("repo");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Synthetic test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/web.git",
        ],
    );
    fs::write(
        root.join("README.md"),
        "架空の対象。コンテナは公式イメージをダイジェストで固定する。\n",
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "synthetic"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    (directory, root, commit)
}

fn nginx(name: &str, role: ServiceRole) -> Service {
    Service {
        name: name.into(),
        image: NGINX.into(),
        role,
        expose: 80,
        env: Default::default(),
        volumes: vec![],
        web_build: None,
        start_after: vec![],
        files: vec![],
        aliases: vec![],
        engine: Default::default(),
        command: vec![],
        ready: ReadyCheck::Http {
            path: "/".into(),
            tls: false,
        },
        ready_timeout_ms: 20000,
    }
}

fn recipe(
    commit: &str,
    services: Vec<Service>,
    fault: TrialFault,
    checks: Vec<TrialCheck>,
) -> Recipe {
    let http_service = services
        .iter()
        .find(|s| s.role == ServiceRole::App)
        .expect("app")
        .name
        .clone();
    Recipe {
        schema_version: 1,
        check_id: "web".into(),
        source: CodeReference {
            repository: "example/web".into(),
            commit: commit.into(),
            path: "README.md".into(),
            line: 1,
            end_line: 1,
        },
        runtime: Runtime::Http,
        entrypoint: "/".into(),
        args: vec![],
        input: serde_json::json!({}),
        criterion: Criterion {
            assertion: "eel.trial".into(),
            subject: "web".into(),
        },
        timeout_ms: 30000,
        trial: Some(TrialSpec {
            schema_version: 1,
            recovery: None,
            fault,
            interrupt_after_ms: None,
            storage: None,
            readback: None,
            checks,
        }),
        launch: Default::default(),
        python: None,
        server: None,
        containers: Some(ContainerSpec {
            services,
            egress: Default::default(),
            relay: None,
            mail: None,
            session_sample: None,
        }),
        browser: None,
        http: Some(HttpOp {
            service: http_service,
            method: "GET".into(),
            path: "/".into(),
            body_file: None,
            content_type: None,
        }),
    }
}

fn check(
    id: &str,
    scope: &str,
    method: CheckMethod,
    expect: Expectation,
    text: &str,
) -> TrialCheck {
    TrialCheck {
        id: id.into(),
        scope: scope.into(),
        method,
        expect,
        text: if text.is_empty() {
            None
        } else {
            Some(text.into())
        },
        target: None,
        relation: None,
    }
}

/// 試行名の接頭辞と対象の名前から、起動中の対象のコンテナ名を探す。試験の並列実行で連番が変わる。
fn container_named(trial: &str, service: &str) -> String {
    let output = Command::new("docker")
        .args(["ps", "--format", "{{.Names}}", "--filter"])
        .arg(format!("name=eel-{trial}-"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|name| name.ends_with(&format!("-{service}")))
        .unwrap_or_else(|| panic!("{service} のコンテナが見つかりません"))
        .to_owned()
}

fn docker_available() -> bool {
    match engine() {
        Ok(_) => true,
        Err(error) => {
            eprintln!("Dockerがないためコンテナ試験を省略: {error}");
            false
        }
    }
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn blocked_egress_keeps_the_target_from_reaching_outside() {
    if !docker_available() {
        return;
    }
    let spec = ContainerSpec {
        services: vec![nginx("web", ServiceRole::App)],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    };
    let mut session = Session::start("egress-blocked", &spec).unwrap();
    assert!(session.all_ready());
    let port = session.port_of("web").unwrap();
    // ホストの127.0.0.1からはゲートウェイ経由で届く。
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    let container = container_named("egress-blocked", "web");
    let container = container.as_str();
    // 対象のコンテナから外部のIPへ接続できない。
    let outside = Command::new("docker")
        .args([
            "exec",
            container,
            "wget",
            "-q",
            "-T",
            "3",
            "-O",
            "-",
            "http://1.1.1.1/",
        ])
        .output()
        .unwrap();
    assert!(!outside.status.success(), "遮断したはずが外部へ接続できた");
    // 権限を絞っている。
    let caps = Command::new("docker")
        .args([
            "inspect",
            "--format",
            "{{.HostConfig.CapDrop}} {{.HostConfig.SecurityOpt}}",
            container,
        ])
        .output()
        .unwrap();
    let caps = String::from_utf8_lossy(&caps.stdout);
    assert!(
        caps.contains("ALL") && caps.contains("no-new-privileges"),
        "{caps}"
    );
    let phase = session.snapshot();
    let host = phase
        .traffic
        .iter()
        .find(|t| t.from == HOST_CLIENT && t.to == "web")
        .expect("ホストから対象への接続が記録されていない");
    assert!(host.connections >= 1, "{host:?}");
    assert_eq!(phase.egress, "blocked");
    assert!(phase.egress_confirmed);
    let leftovers = session.cleanup().unwrap();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn traffic_between_targets_and_failures_are_recorded() {
    if !docker_available() {
        return;
    }
    let spec = ContainerSpec {
        services: vec![
            nginx("web", ServiceRole::App),
            nginx("back", ServiceRole::Other),
        ],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    };
    let mut session = Session::start("traffic", &spec).unwrap();
    assert!(session.all_ready());
    let web = container_named("traffic", "web");
    let web = web.as_str();
    let back = container_named("traffic", "back");
    let fetch = |url: &str| {
        Command::new("docker")
            .args(["exec", web, "wget", "-q", "-T", "3", "-O", "-", url])
            .output()
            .unwrap()
            .status
            .success()
    };
    // 対象どうしの通信は中継を通って届く。
    assert!(fetch("http://back/"));
    // 接続先が止まると失敗し、その失敗も記録される。
    Command::new("docker")
        .args(["stop", "-t", "1", &back])
        .output()
        .unwrap();
    assert!(!fetch("http://back/"));
    std::thread::sleep(std::time::Duration::from_secs(3));
    let phase = session.snapshot();
    let peer = phase
        .traffic
        .iter()
        .find(|t| t.from == "web" && t.to == "back")
        .unwrap_or_else(|| panic!("対象どうしの接続が記録されていない: {:?}", phase.traffic));
    assert!(peer.connections >= 2, "{peer:?}");
    // 止まった接続先への接続は、失敗として閉じるか、閉じないまま残る。どちらも「成功」には数えない。
    assert!(peer.failed + peer.unfinished >= 1, "{peer:?}");
    assert!(peer.bytes_to_client > 0, "{peer:?}");
    assert!(phase.traffic_note.contains("中継を通った"));
    assert!(session.cleanup().unwrap().is_empty());
}

#[test]
fn tag_without_digest_is_rejected() {
    let mut spec = ContainerSpec {
        services: vec![nginx("web", ServiceRole::App)],
        egress: Default::default(),
        relay: None,
        mail: None,
        session_sample: None,
    };
    spec.services[0].image = "nginx:1.27.4-alpine".into();
    assert!(validate_spec(&spec).is_err());
}

#[test]
fn a_file_missing_from_the_pinned_commit_is_rejected_before_anything_starts() {
    let (directory, root, commit) = fixture();
    let mut web = nginx("web", ServiceRole::App);
    web.files = vec![FileMount {
        from: "configs/missing.conf".into(),
        to: "/etc/nginx/conf.d/missing.conf".into(),
    }];
    let mut absent = check(
        "absent",
        "ログの値",
        CheckMethod::ContainerLog,
        Expectation::NotContains,
        "EEL-NEVER",
    );
    absent.target = Some("web".into());
    let error = execute(
        &root,
        &directory.join("runs"),
        recipe(&commit, vec![web], TrialFault::Normal, vec![absent]),
        Condition {
            id: "web".into(),
            version: 1,
            text: "ファイルを置く".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .expect_err("拒否")
    .to_string();
    assert!(
        error.contains("configs/missing.conf") && error.contains("固定コミットにありません"),
        "{error}"
    );
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn nginx_http_is_satisfied() {
    if !docker_available() {
        return;
    }
    let (directory, root, commit) = fixture();
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe(
            &commit,
            vec![nginx("web", ServiceRole::App)],
            TrialFault::Normal,
            vec![
                check(
                    "status",
                    "受付",
                    CheckMethod::ExitCode,
                    Expectation::Zero,
                    "",
                ),
                check(
                    "welcome",
                    "応答",
                    CheckMethod::Stdout,
                    Expectation::Contains,
                    "Welcome to nginx",
                ),
                check(
                    "log",
                    "ログ",
                    CheckMethod::ContainerLog,
                    Expectation::Contains,
                    "Configuration complete",
                ),
            ],
        ),
        Condition {
            id: "web".into(),
            version: 1,
            text: "試験用のnginxが応答する".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        result.assessment.reason
    );
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let phase = trace.containers.expect("containers");
    assert!(phase.leftovers.is_empty(), "{:?}", phase.leftovers);
    assert!(phase.services[0].ready);
    assert!(phase.services[0].digest.contains("sha256:"));
    assert!(!phase.services[0].running_after_stop);
}

// spec: 007-R01
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn stopping_the_database_container_is_effective() {
    if !docker_available() {
        return;
    }
    let (directory, root, commit) = fixture();
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe(
            &commit,
            vec![
                nginx("web", ServiceRole::App),
                nginx("db", ServiceRole::Database),
            ],
            TrialFault::DatabaseStopped,
            vec![
                check(
                    "welcome",
                    "応答",
                    CheckMethod::Stdout,
                    Expectation::Contains,
                    "Welcome to nginx",
                ),
                check(
                    "log",
                    "ログ",
                    CheckMethod::ContainerLog,
                    Expectation::Contains,
                    "Configuration complete",
                ),
            ],
        ),
        Condition {
            id: "web".into(),
            version: 1,
            text: "データベースを止めても、止めたことを記録する".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let trial = trace.trial.expect("trial");
    assert!(trial.fault_effective, "{}", trial.fault_applied);
    let db = trial
        .containers
        .as_ref()
        .unwrap()
        .services
        .iter()
        .find(|s| s.name == "db")
        .unwrap();
    assert!(!db.running_after_stop);
    assert!(trial.containers.as_ref().unwrap().leftovers.is_empty());
}

// spec: 007-R02
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn disconnecting_the_database_is_effective() {
    if !docker_available() {
        return;
    }
    let (directory, root, commit) = fixture();
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe(
            &commit,
            vec![
                nginx("web", ServiceRole::App),
                nginx("db", ServiceRole::Database),
            ],
            TrialFault::DatabaseUnreachable,
            vec![check(
                "welcome",
                "応答",
                CheckMethod::Stdout,
                Expectation::Contains,
                "Welcome to nginx",
            )],
        ),
        Condition {
            id: "web".into(),
            version: 1,
            text: "データベースとの通信を切ったことを記録する".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    assert!(trace.trial.as_ref().unwrap().fault_effective);
}

/// 故障の後に解除して、復旧後の状態を読み直す。解除の実行と、解除後の準備を記録する。
fn recovery_after(fault: TrialFault, database_volume: bool) -> TrialOutcome {
    let (directory, root, commit) = fixture();
    let mut db = nginx("db", ServiceRole::Database);
    if database_volume {
        db.volumes = vec![VolumeMount {
            name: "data".into(),
            path: "/data".into(),
        }];
    }
    let mut recipe = recipe(
        &commit,
        vec![nginx("web", ServiceRole::App), db],
        fault,
        vec![check(
            "welcome",
            "応答",
            CheckMethod::Stdout,
            Expectation::Contains,
            "Welcome to nginx",
        )],
    );
    recipe.trial.as_mut().unwrap().recovery = Some(Recovery {
        ready_timeout_ms: 30_000,
    });
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "故障を解除した後の状態を記録する".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    assert!(
        trace
            .trial
            .as_ref()
            .unwrap()
            .containers
            .as_ref()
            .unwrap()
            .leftovers
            .is_empty()
    );
    trace.trial.expect("trial")
}

fn assert_recovered(trial: &TrialOutcome) {
    assert!(trial.fault_effective, "{}", trial.fault_applied);
    let recovery = trial.recovery.as_ref().expect("復旧の記録");
    assert!(
        recovery.attempted && recovery.effective,
        "{}",
        recovery.applied
    );
    assert!(
        recovery.services.iter().all(|s| s.ready),
        "{:?}",
        recovery.services
    );
    assert!(
        recovery.limits.contains("再実行"),
        "分からないことを記録している"
    );
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn stopped_database_comes_back_after_recovery() {
    if !docker_available() {
        return;
    }
    assert_recovered(&recovery_after(TrialFault::DatabaseStopped, false));
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn disconnected_database_is_reachable_again_after_recovery() {
    if !docker_available() {
        return;
    }
    assert_recovered(&recovery_after(TrialFault::DatabaseUnreachable, false));
}

// spec: 007-R03
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn read_only_volume_is_writable_again_after_recovery() {
    if !docker_available() {
        return;
    }
    assert_recovered(&recovery_after(TrialFault::VolumeReadOnly, true));
}

const ORTHANC: &str = "orthancteam/orthanc:26.9.1@sha256:d2705f2c56547e55ce9bc2250fd22d05d326493b3f3d9fa191ecb7db8ca6b5a2";
const OPENEMR: &str = "openemr/openemr:latest@sha256:f0bfbc17fae13503ab64bbd271f74d80dd4a0786f5a8d0683841aeef4e159700";
const MARIADB: &str =
    "mariadb:12.3.3@sha256:2bdff1534a7e569fecaf4b10b66ad0d410806e382d9db29ba305448addda97c4";

fn sample_dicom(root: &Path) -> bool {
    let src = PathBuf::from(format!(
        "{}/.cache/pynetdicom/pynetdicom/tests/dicom_files/CTImageStorage.dcm",
        std::env::var("HOME").unwrap_or_default()
    ));
    if !src.is_file() {
        eprintln!("試験用DICOMがないため Orthanc の登録試験を省略");
        return false;
    }
    fs::copy(src, root.join("sample.dcm")).unwrap();
    Command::new("git")
        .args(["-C", root.to_str().unwrap(), "add", "sample.dcm"])
        .status()
        .ok();
    git(root, &["commit", "-qm", "sample"]);
    true
}

#[test]
#[ignore = "Orthancのイメージ取得が必要"]
fn orthanc_stores_the_sample_dicom() {
    if !docker_available() {
        return;
    }
    let (directory, root, _) = fixture();
    if !sample_dicom(&root) {
        return;
    }
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let mut env = std::collections::BTreeMap::new();
    env.insert("DICOM_WEB_PLUGIN_ENABLED".into(), "true".into());
    env.insert("ORTHANC__REMOTE_ACCESS_ALLOWED".into(), "true".into());
    env.insert("ORTHANC__AUTHENTICATION_ENABLED".into(), "false".into());
    let mut recipe = recipe(
        &commit,
        vec![Service {
            name: "orthanc".into(),
            image: ORTHANC.into(),
            role: ServiceRole::App,
            expose: 8042,
            env,
            volumes: vec![],
            web_build: None,
            start_after: vec![],
            files: vec![],
            aliases: vec![],
            engine: Default::default(),
            command: vec![],
            ready: ReadyCheck::Http {
                path: "/system".into(),
                tls: false,
            },
            ready_timeout_ms: 60000,
        }],
        TrialFault::Normal,
        vec![
            check(
                "status",
                "受付",
                CheckMethod::ExitCode,
                Expectation::Zero,
                "",
            ),
            check(
                "stored",
                "書き込み",
                CheckMethod::Stdout,
                Expectation::Contains,
                "ParentStudy",
            ),
        ],
    );
    recipe.http = Some(HttpOp {
        service: "orthanc".into(),
        method: "POST".into(),
        path: "/instances".into(),
        body_file: Some("sample.dcm".into()),
        content_type: Some("application/dicom".into()),
    });
    recipe.entrypoint = "/instances".into();
    recipe.timeout_ms = 60000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "試験用のDICOMをOrthancへ登録できる".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        result.assessment.reason
    );
}

#[test]
#[ignore = "OpenEMRとMariaDBのイメージ取得と数分の起動が必要"]
fn openemr_becomes_ready_with_pinned_images() {
    if !docker_available() {
        return;
    }
    let (directory, root, commit) = fixture();
    let mut db_env = std::collections::BTreeMap::new();
    db_env.insert("MYSQL_ROOT_PASSWORD".into(), "eel-root-trial".into());
    db_env.insert("MARIADB_AUTO_UPGRADE".into(), "1".into());
    let mut app_env = std::collections::BTreeMap::new();
    app_env.insert("MYSQL_HOST".into(), "mysql".into());
    app_env.insert("MYSQL_ROOT_PASS".into(), "eel-root-trial".into());
    app_env.insert("MYSQL_USER".into(), "openemr".into());
    app_env.insert("MYSQL_PASS".into(), "eel-openemr-trial".into());
    app_env.insert("OE_USER".into(), "eel-operator".into());
    app_env.insert("OE_PASS".into(), "eel-pass-trial".into());
    let mut recipe = recipe(
        &commit,
        vec![
            Service {
                name: "mysql".into(),
                image: MARIADB.into(),
                role: ServiceRole::Database,
                expose: 3306,
                env: db_env,
                volumes: vec![VolumeMount {
                    name: "db".into(),
                    path: "/var/lib/mysql".into(),
                }],
                web_build: None,
                start_after: vec![],
                files: vec![],
                aliases: vec![],
                engine: Default::default(),
                command: vec!["mariadbd".into(), "--character-set-server=utf8mb4".into()],
                ready: ReadyCheck::Exec {
                    args: vec![
                        "/usr/local/bin/healthcheck.sh".into(),
                        "--su-mysql".into(),
                        "--connect".into(),
                        "--innodb_initialized".into(),
                    ],
                },
                ready_timeout_ms: 120000,
            },
            Service {
                name: "openemr".into(),
                image: OPENEMR.into(),
                role: ServiceRole::App,
                expose: 443,
                env: app_env,
                volumes: vec![],
                web_build: None,
                start_after: vec![],
                files: vec![],
                aliases: vec![],
                engine: Default::default(),
                command: vec![],
                ready: ReadyCheck::Http {
                    path: "/meta/health/readyz".into(),
                    tls: true,
                },
                ready_timeout_ms: 240000,
            },
        ],
        TrialFault::Normal,
        vec![
            check(
                "status",
                "受付",
                CheckMethod::ExitCode,
                Expectation::Zero,
                "",
            ),
            check(
                "ready",
                "応答",
                CheckMethod::Stdout,
                Expectation::Contains,
                "HTTP 200",
            ),
            check(
                "db",
                "保存先",
                CheckMethod::DatabaseQuery,
                Expectation::Contains,
                "SELECT 1",
            ),
        ],
    );
    recipe.http = Some(HttpOp {
        service: "openemr".into(),
        method: "GET".into(),
        path: "/meta/health/readyz".into(),
        body_file: None,
        content_type: None,
    });
    recipe.timeout_ms = 300000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "固定したイメージでOpenEMRが準備できる".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        result.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        result.assessment.reason
    );
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let phase = trace.containers.expect("containers");
    // 実際のOpenEMRからMariaDBへの接続が、中継を通って記録されている。
    let to_db = phase
        .traffic
        .iter()
        .find(|t| t.from == "openemr" && t.to == "mysql")
        .unwrap_or_else(|| {
            panic!(
                "OpenEMRからDBへの接続が記録されていない: {:?}",
                phase.traffic
            )
        });
    assert!(
        to_db.connections >= 1 && to_db.bytes_to_client > 0,
        "{to_db:?}"
    );
    assert!(phase.egress_confirmed);
}

#[test]
#[ignore = "CIのPlaywright導入後にDockerとChromiumで実行"]
fn browser_observes_nginx_and_preserves_screenshots() {
    assert!(engine().is_ok(), "この明示試験にはDockerが必要");
    let (directory, root, commit) = fixture();
    let browsers: serde_json::Value = serde_json::from_str(
        &fs::read_to_string("node_modules/playwright-core/browsers.json").unwrap(),
    )
    .unwrap();
    let version = browsers["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "chromium")
        .unwrap()["browserVersion"]
        .as_str()
        .unwrap();
    let mut trial_check = check(
        "display",
        "表示",
        CheckMethod::BrowserText,
        Expectation::Contains,
        "Welcome to nginx",
    );
    trial_check.target = Some("welcome".into());
    let mut recipe = recipe(
        &commit,
        vec![nginx("web", ServiceRole::App)],
        TrialFault::Normal,
        vec![trial_check],
    );
    recipe.runtime = Runtime::Browser;
    recipe.http = None;
    recipe.browser = Some(serde_json::from_value(serde_json::json!({"service":"web","tls":false,"start_path":"/","expected_version":version,"actions":[{"id":"welcome","action":"read_text","target":{"locator":{"by":"role","role":"heading","name":"Welcome to nginx!"}}}]})).unwrap());
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "画面の見出しを読む".into(),
            origin: "合成の接続試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace = read_json(&result.directory.join("execution.json")).unwrap();
    let report = trace.containers.as_ref().unwrap().browser.as_ref().unwrap();
    assert!(report.completed, "{report:?}");
    assert_eq!(
        trace.trial.as_ref().unwrap().results[0].observed,
        Observed::Pass
    );
    assert!(
        result
            .directory
            .join(report.steps[0].screenshot.as_ref().unwrap())
            .is_file()
    );
    assert!(trace.containers.as_ref().unwrap().leftovers.is_empty());
    validate_trace(&trace, &result.manifest).unwrap();
    // 手順ごとの画面の構造は、基盤が検査してから別のファイルへ保存し、記録からは参照だけを持つ。
    assert_eq!(
        report.screens.len(),
        report.steps.len(),
        "{}",
        report.screens_note
    );
    assert!(
        report.screens_note.contains("記録した"),
        "{}",
        report.screens_note
    );
    let browser_directory = result.directory.join("browser");
    let screens = domaid::screen::load(&browser_directory)
        .unwrap()
        .expect("画面の記録");
    assert_eq!(screens.run_id, report.run_id);
    assert_eq!(screens.screens[0].sha256, report.screens[0].sha256);
    assert_eq!(screens.screens[0].sha256.len(), 64);
    let first = screens.screens[0]
        .content
        .as_ref()
        .expect("最初の画面の内容");
    assert_eq!(first.path, "/");
    assert_eq!(first.document.as_ref().map(|d| d.status), Some(200));
    // 操作器が書いた検査前のファイルは残さない。
    assert!(!browser_directory.join(domaid::screen::RAW_FILE).exists());
}

#[test]
#[ignore = "OpenEMRの画面とMariaDBをCIで操作する。Playwrightと試験用の認証ファイルが必要"]
fn openemr_browser_registers_patient_and_reads_back_visit() {
    assert!(engine().is_ok(), "この明示試験にはDockerが必要");
    assert!(
        std::env::var_os("EEL_BROWSER_SECRETS_FILE").is_some(),
        "試験用の認証ファイルが必要"
    );
    let original: Recipe =
        read_json(Path::new("examples/medical/openemr-browser/recipe.json")).unwrap();
    let root = fetch_commit(
        Path::new("target/browser-sources"),
        &original.source.repository,
        &original.source.commit,
    )
    .unwrap();
    for fault in [TrialFault::Normal, TrialFault::DatabaseStopped] {
        let mut recipe = original.clone();
        recipe.trial.as_mut().unwrap().fault = fault;
        if fault == TrialFault::DatabaseStopped {
            // 患者登録と受診理由の入力までは済ませ、保存ボタンを押す直前にDBを止める。
            let browser = recipe.browser.as_mut().unwrap();
            let save = browser
                .actions
                .iter()
                .position(|s| s.id == "save-visit")
                .unwrap();
            browser.preparation.extend(browser.actions.drain(..save));
            recipe
                .trial
                .as_mut()
                .unwrap()
                .checks
                .retain(|c| c.id.starts_with("visit-"));
        }
        let label = if fault == TrialFault::Normal {
            "normal"
        } else {
            "database-stopped"
        };
        let result = execute(
            &root,
            &Path::new("evaluations/ci-openemr").join(label),
            recipe,
            Condition {
                id: "openemr".into(),
                version: 1,
                text: "架空の患者と受診理由を保存し再表示できる".into(),
                origin: "実OSSの試験用構成".into(),
                kind: ConditionKind::Custom,
            },
            None,
        )
        .unwrap();
        let trace: ExecutionTrace = read_json(&result.directory.join("execution.json")).unwrap();
        // 実際の正常・DB停止の記録を、同じ固定版の構成へ対応づける。
        let case = Path::new("evaluations/ci-openemr").join(label).join("case");
        let mut w =
            domaid::workspace::empty_workspace("openemr".into(), "OpenEMRの構成と実試験".into());
        w.architecture_models.push(
            serde_json::from_str(include_str!(
                "../examples/medical/openemr-browser/architecture.json"
            ))
            .unwrap(),
        );
        w.checks.push(domaid::workspace::Check {
            id: "openemr".into(),
            version: 1,
            text: result.manifest.condition.text.clone(),
            origin: result.manifest.condition.origin.clone(),
            source: Some(original.source.clone()),
            observation: Some(original.criterion.clone()),
            rule: domaid::workspace::Rule::ObservedAssertion,
            dependencies: vec!["execution-openemr".into()],
            questions: vec![],
            aspects: vec![],
            link_settings: vec![],
        });
        domaid::workspace::initialize(&case, w, "CI", "実試験と構成の対応づけ").unwrap();
        let mut w = domaid::workspace::change(
            &case,
            domaid::workspace::ChangeRequest {
                expected_revision: 1,
                actor: "CI".into(),
                reason: "実際の試行を取り込む".into(),
                action: domaid::workspace::Change::Import {
                    check_id: "openemr".into(),
                    run_directory: result.directory.to_string_lossy().into_owned(),
                    use_run_context: true,
                },
            },
        )
        .unwrap()
        .workspace;
        for check in &trace.recipe.trial.as_ref().unwrap().checks {
            let object = match check.method {
                CheckMethod::BrowserText => "browser",
                CheckMethod::BrowserResponse => "https",
                CheckMethod::DatabaseRows => "db",
                _ => unreachable!(),
            };
            w = domaid::workspace::change(
                &case,
                domaid::workspace::ChangeRequest {
                    expected_revision: w.revision,
                    actor: "CI".into(),
                    reason: "観測条件を構成要素へ対応づける".into(),
                    action: domaid::workspace::Change::AddArchitectureLink {
                        link: domaid::architecture::Link {
                            id: check.id.clone(),
                            model_id: "openemr-trial".into(),
                            model_version: 1,
                            object_id: object.into(),
                            target: domaid::architecture::Target::Evidence {
                                evidence_id: w.evidence[0].id.clone(),
                                observation_id: check.id.clone(),
                            },
                        },
                    },
                },
            )
            .unwrap()
            .workspace;
        }
        let links = domaid::architecture::links(&w);
        assert_eq!(
            links.len(),
            trace.recipe.trial.as_ref().unwrap().checks.len()
        );
        assert!(links.iter().all(|l| l.applicable && l.current_model));
        if fault == TrialFault::DatabaseStopped {
            assert!(
                links
                    .iter()
                    .filter(|l| l.link.object_id == "db")
                    .all(|l| l.observed == Some(Observed::NotObserved))
            );
        }
        domaid::backup::validate(&domaid::backup::snapshot(&case).unwrap()).unwrap();
        let phase = trace.containers.as_ref().unwrap();
        let browser = phase.browser.as_ref().expect("ブラウザ記録");
        println!("{}",serde_json::to_string(&serde_json::json!({"condition":label,"directory":result.directory,"browser":browser,"database_reads":phase.database_reads,"results":trace.trial.as_ref().unwrap().results,"containers":phase.services.iter().map(|s|(&s.name,s.ready,&s.detail)).collect::<Vec<_>>()})).unwrap());
        assert!(browser.prepared, "{browser:?}");
        assert!(phase.leftovers.is_empty(), "試験用の資源が残った");
        if fault == TrialFault::Normal {
            assert!(browser.completed, "{browser:?}");
            assert!(
                browser.responses.iter().any(|r| r.watch == "visit-reload"
                    && r.request_step.as_deref() == Some("refresh-visit")
                    && r.status == 200),
                "タブ更新によるサーバーからの再読込を確認できない: {:?}",
                browser.responses
            );
            assert!(
                trace
                    .trial
                    .as_ref()
                    .unwrap()
                    .results
                    .iter()
                    .all(|r| r.observed == Observed::Pass),
                "{:?}",
                trace.trial.as_ref().unwrap().results
            );
            assert_eq!(result.assessment.verdict, Verdict::Satisfied);
        } else {
            assert!(trace.trial.as_ref().unwrap().fault_effective);
            assert!(!browser.completed);
            assert!(phase.database_reads.iter().all(|r| !r.performed));
            assert!(
                trace
                    .trial
                    .as_ref()
                    .unwrap()
                    .results
                    .iter()
                    .filter(|r| r.id.ends_with("-row"))
                    .all(|r| r.observed == Observed::NotObserved)
            );
            // HTTPの失敗を観測した場合は条件を満たさない。DBの読取不能は別に未観測として残す。
            assert_ne!(result.assessment.verdict, Verdict::Satisfied);
        }
    }
}

/// コンテナが標準エラーに書いた値も、ログの判定に入る（`docker logs`は対象の標準エラーを自身の標準エラーへ出す）。
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn container_log_checks_include_the_targets_standard_error() {
    if !docker_available() {
        return;
    }
    let (directory, root, commit) = fixture();
    let mut web = nginx("web", ServiceRole::App);
    web.command = vec![
        "sh".into(),
        "-c".into(),
        "echo EEL-STDERR-MARK >&2; exec nginx -g 'daemon off;'".into(),
    ];
    let mut absent = check(
        "absent",
        "標準エラーの値",
        CheckMethod::ContainerLog,
        Expectation::NotContains,
        "EEL-STDERR-MARK",
    );
    absent.target = Some("web".into());
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe(&commit, vec![web], TrialFault::Normal, vec![absent]),
        Condition {
            id: "web".into(),
            version: 1,
            text: "標準エラーのログを読む".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let outcome = trace.trial.expect("trial");
    assert_eq!(
        outcome.results[0].observed,
        Observed::Fail,
        "{}",
        outcome.results[0].detail
    );
    let service = &trace.containers.expect("containers").services[0];
    assert!(service.log_excerpt.contains("EEL-STDERR-MARK"));
    assert!(
        service.log_note.contains("最後まで読んだ"),
        "{}",
        service.log_note
    );
}

const POSTGRES: &str =
    "postgres:17-alpine@sha256:3540c0362c809df084ffac0ae69fe794515f9de92692f02178bcdce0ef0302ac";

fn postgres(engine: domaid::database::DatabaseEngine) -> ContainerSpec {
    let mut env = std::collections::BTreeMap::new();
    env.insert("POSTGRES_USER".into(), "clinic".into());
    env.insert("POSTGRES_PASSWORD".into(), "eel-pg-trial".into());
    env.insert("POSTGRES_DB".into(), "records".into());
    ContainerSpec {
        services: vec![Service {
            name: "db".into(),
            image: POSTGRES.into(),
            role: ServiceRole::Database,
            expose: 5432,
            env,
            volumes: vec![],
            web_build: None,
            start_after: vec![],
            files: vec![],
            aliases: vec![],
            engine,
            command: vec![],
            // このイメージは、初期化の間だけUNIXソケットで待ち受けるサーバーを動かし、止めてから本番のサーバーを起動する。
            // 接続先を指定しないと、初期化用のサーバーで準備できたと判定してしまう。TCPで待ち受けるのは本番のサーバーだけである。
            ready: ReadyCheck::Exec {
                args: [
                    "pg_isready",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "clinic",
                    "-d",
                    "records",
                ]
                .map(String::from)
                .to_vec(),
            },
            ready_timeout_ms: 60000,
        }],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    }
}

/// 対象アプリの代わりに、試験の側でSQLを実行する。基盤の読み出しとは別の経路。
fn psql(container: &str, sql: &str) {
    let output = Command::new("docker")
        .args([
            "exec",
            "--env",
            "PGPASSWORD=eel-pg-trial",
            container,
            "psql",
            "-U",
            "clinic",
            "-d",
            "records",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ])
        .output()
        .expect("docker exec");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn visit_probe(match_column: &str, match_value: Option<&str>) -> domaid::browser::DatabaseProbe {
    domaid::browser::DatabaseProbe {
        id: "visit".into(),
        service: "db".into(),
        database: "records".into(),
        table: "visit".into(),
        schema: None,
        match_column: match_column.into(),
        columns: vec!["reason".into(), "patient".into(), "note".into()],
        match_value: match_value.map(String::from),
        match_from: None,
        before_actions: false,
    }
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn postgres_rows_are_read_when_the_engine_is_declared() {
    use domaid::database::DatabaseEngine;
    if !docker_available() {
        return;
    }
    let mut session = Session::start("pg-read", &postgres(DatabaseEngine::Postgres)).unwrap();
    assert!(session.all_ready());
    let container = container_named("pg-read", "db");
    // 引用符と日本語を含む架空の値。SQLの文字列として解釈されないことも確かめる。
    let value = "eel-test-pg'; DROP TABLE visit;-- 行";
    psql(
        &container,
        "CREATE TABLE visit (id serial PRIMARY KEY, reason text, patient integer, note text)",
    );
    psql(
        &container,
        &format!("INSERT INTO visit (reason, patient) VALUES ($eel${value}$eel$, 7)"),
    );
    let read = session.read_database(&visit_probe("reason", None), value);
    assert!(read.performed, "{}", read.detail);
    assert_eq!(read.exit_code, Some(0), "{}", read.detail);
    // 列はタブ区切り、NULLはMariaDBと同じ表記で返る。
    assert_eq!(read.text, format!("{value}\t7\tNULL\n"));
    // 一致する行がない場合は、読取は成功で0行。
    let absent = session.read_database(&visit_probe("reason", None), "eel-test-absent");
    assert!(absent.performed);
    assert_eq!((absent.exit_code, absent.text.as_str()), (Some(0), ""));
    // 文字列でない列も、文字列として照合できる。検索値は呼び出し側（read_all）が決めて渡す。
    let by_number = session.read_database(&visit_probe("patient", None), "7");
    assert_eq!(by_number.exit_code, Some(0), "{}", by_number.detail);
    assert!(by_number.text.starts_with(value));
    // 前の読み出しの列の値で、別の表の行を絞る（外部キーでつながった行）。
    psql(
        &container,
        "CREATE TABLE contact (patient integer, name text); INSERT INTO contact VALUES (7, ''), (8, 'other')",
    );
    let contact = domaid::browser::DatabaseProbe {
        id: "contact".into(),
        table: "contact".into(),
        match_column: "patient".into(),
        columns: vec!["patient".into(), "name".into()],
        match_from: Some(domaid::browser::MatchFrom {
            read: "visit".into(),
            column: 1,
        }),
        ..visit_probe("patient", None)
    };
    let reads =
        domaid::browser::read_all([&visit_probe("reason", None), &contact], value, |q, v| {
            session.read_database(q, v)
        });
    assert_eq!(reads[1].exit_code, Some(0), "{}", reads[1].detail);
    assert_eq!(reads[1].text, "7\t\n");
    // public以外のスキーマの表は、スキーマを指定すると読める。指定しないと読取の失敗で、0行とは区別される。
    // スキーマの名前は、接続する利用者（clinic）と別にする。同じ名前のスキーマは、指定しなくても探す順に入る。
    psql(
        &container,
        "CREATE SCHEMA ward; CREATE TABLE ward.encounter (reason text, patient integer, note text)",
    );
    psql(
        &container,
        &format!("INSERT INTO ward.encounter (reason, patient) VALUES ($eel${value}$eel$, 9)"),
    );
    let mut other_schema = visit_probe("reason", None);
    other_schema.table = "encounter".into();
    let unqualified = session.read_database(&other_schema, value);
    assert!(unqualified.performed);
    assert_ne!(unqualified.exit_code, Some(0));
    assert!(unqualified.text.is_empty());
    other_schema.schema = Some("ward".into());
    let qualified = session.read_database(&other_schema, value);
    assert_eq!(qualified.exit_code, Some(0), "{}", qualified.detail);
    assert_eq!(qualified.text, format!("{value}\t9\tNULL\n"));
    // 存在しない表は読取の失敗で、0行とは区別される。
    let mut missing_table = visit_probe("reason", None);
    missing_table.table = "no_such_table".into();
    let failed = session.read_database(&missing_table, value);
    assert!(failed.performed);
    assert_ne!(failed.exit_code, Some(0));
    assert!(failed.text.is_empty());
    assert!(
        session
            .query_database()
            .is_some_and(|q| q.contains("応答は 1")),
        "{:?}",
        session.query_database()
    );
    // 故障の操作はDBの種類によらない。
    assert!(session.stop_database().unwrap());
    let stopped = session.read_database(&visit_probe("reason", None), value);
    assert!(!stopped.performed);
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_postgres_container_without_the_engine_setting_is_not_read_as_zero_rows() {
    use domaid::database::DatabaseEngine;
    if !docker_available() {
        return;
    }
    // 種類を指定しない設定はMariaDBとして読む。PostgreSQLのコンテナにはそのクライアントがない。
    let mut session = Session::start("pg-default", &postgres(DatabaseEngine::default())).unwrap();
    assert!(session.all_ready());
    let container = container_named("pg-default", "db");
    psql(
        &container,
        "CREATE TABLE visit (reason text, patient integer, note text)",
    );
    psql(
        &container,
        "INSERT INTO visit (reason) VALUES ('eel-test-pg')",
    );
    let read = session.read_database(&visit_probe("reason", None), "eel-test-pg");
    assert_ne!(read.exit_code, Some(0), "{}", read.detail);
    assert!(read.text.is_empty());
    assert!(read.detail.contains("行の不存在とは扱わない") || read.detail.contains("起動できない"));
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());

    // 読み出しに対応していない種類として宣言した場合は、照会そのものを行わない。
    let mut session = Session::start("pg-other", &postgres(DatabaseEngine::Other)).unwrap();
    let read = session.read_database(&visit_probe("reason", None), "eel-test-pg");
    assert!(!read.performed);
    assert_eq!(read.exit_code, None);
    assert!(read.detail.contains("対応していない"), "{}", read.detail);
    assert!(
        session
            .query_database()
            .is_some_and(|q| q.contains("対応していない"))
    );
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

fn tracked(slot: &str, value: &str) -> domaid::tracking::TrackedValue {
    domaid::tracking::TrackedValue {
        slot: slot.into(),
        value: value.into(),
        step: None,
        template: "{{test_value}}".into(),
    }
}

/// 探索の結果を、表・列・値の出所・含む行の数・等しい行の数の組にする。
fn found(scan: &domaid::tracking::DatabaseScan) -> Vec<(String, String, String, u64, u64)> {
    let mut hits: Vec<_> = scan
        .hits
        .iter()
        .map(|h| {
            (
                h.table.clone(),
                h.column.clone(),
                h.slot.clone(),
                h.rows,
                h.exact_rows,
            )
        })
        .collect();
    hits.sort();
    hits
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn postgres_scan_finds_where_a_value_went_without_being_told_the_schema() {
    use domaid::database::DatabaseEngine;
    if !docker_available() {
        return;
    }
    let mut session = Session::start("pg-scan", &postgres(DatabaseEngine::Postgres)).unwrap();
    assert!(session.all_ready());
    let container = container_named("pg-scan", "db");
    let values = [
        tracked("test_value", "EEL-TEST-SCAN-1"),
        tracked("note", "所見 EEL-TEST-SCAN-1-02"),
    ];
    psql(
        &container,
        "CREATE TABLE visit (id serial PRIMARY KEY, reason text, note varchar(200), amount integer);\
         CREATE TABLE audit (entry text);\
         CREATE TABLE empty_table (x text);\
         CREATE TABLE \"Odd Name\" (x text)",
    );
    // 操作の前の状態では、どこにも値がない。
    let before = session.scan_database(&values);
    assert!(before.performed, "{}", before.detail);
    assert!(before.hits.is_empty());
    assert_eq!(before.engine, DatabaseEngine::Postgres);
    assert_eq!(
        (before.service.as_str(), before.database.as_str()),
        ("db", "records")
    );
    assert!(before.tables_scanned >= 3 && before.columns_scanned >= 4);
    // 識別子に空白のある表は調べず、調べなかったことを残す。
    assert!(
        before.skipped.iter().any(|s| s.contains("Odd Name")),
        "{:?}",
        before.skipped
    );

    psql(
        &container,
        "INSERT INTO visit (reason, note, amount) VALUES ('EEL-TEST-SCAN-1', '所見 EEL-TEST-SCAN-1-02', 7);\
         INSERT INTO audit (entry) VALUES ('INSERT note=所見 EEL-TEST-SCAN-1-02 by clerk'), ('unrelated')",
    );
    let after = session.scan_database(&values);
    assert!(after.performed && !after.truncated, "{}", after.detail);
    assert_eq!(
        found(&after),
        [
            // 記録の中に値を含むだけの列は、等しい行が0件になる。
            ("audit".into(), "entry".into(), "note".into(), 1, 0),
            ("audit".into(), "entry".into(), "test_value".into(), 1, 0),
            ("visit".into(), "note".into(), "note".into(), 1, 1),
            ("visit".into(), "note".into(), "test_value".into(), 1, 0),
            ("visit".into(), "reason".into(), "test_value".into(), 1, 1),
        ]
    );
    assert_eq!(domaid::tracking::new_hits(Some(&before), &after).len(), 5);
    // DBを止めた後は探索を実行できず、値がなかったとは記録しない。
    assert!(session.stop_database().unwrap());
    let stopped = session.scan_database(&values);
    assert!(!stopped.performed && stopped.hits.is_empty());
    assert!(stopped.detail.contains("停止"), "{}", stopped.detail);
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn mariadb_scan_finds_where_a_value_went_without_being_told_the_schema() {
    if !docker_available() {
        return;
    }
    let mut env = std::collections::BTreeMap::new();
    env.insert("MYSQL_ROOT_PASSWORD".into(), "eel-root-trial".into());
    let spec = ContainerSpec {
        services: vec![Service {
            name: "db".into(),
            image: MARIADB.into(),
            role: ServiceRole::Database,
            expose: 3306,
            env,
            volumes: vec![],
            web_build: None,
            start_after: vec![],
            files: vec![],
            aliases: vec![],
            engine: Default::default(),
            command: vec![],
            ready: ReadyCheck::Exec {
                args: [
                    "/usr/local/bin/healthcheck.sh",
                    "--su-mysql",
                    "--connect",
                    "--innodb_initialized",
                ]
                .map(String::from)
                .to_vec(),
            },
            ready_timeout_ms: 120000,
        }],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    };
    let mut session = Session::start("maria-scan", &spec).unwrap();
    assert!(session.all_ready());
    let container = container_named("maria-scan", "db");
    let sql = |statement: &str| {
        let output = Command::new("docker")
            .args([
                "exec",
                "--env",
                "MYSQL_PWD=eel-root-trial",
                &container,
                "mariadb",
                "--user=root",
                "-e",
                statement,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    sql("CREATE DATABASE clinic CHARACTER SET utf8mb4; \
         CREATE TABLE clinic.visit (id INT AUTO_INCREMENT PRIMARY KEY, reason VARCHAR(200), note TEXT, amount INT); \
         CREATE TABLE clinic.audit (entry LONGTEXT); \
         CREATE TABLE clinic.legacy (memo VARCHAR(200)) CHARACTER SET latin1");
    let values = [
        tracked("test_value", "EEL-TEST-SCAN-1"),
        tracked("note", "所見 EEL-TEST-SCAN-1-02"),
    ];
    let before = session.scan_database(&values);
    assert!(before.performed, "{}", before.detail);
    assert!(before.hits.is_empty(), "{:?}", before.hits);
    sql(
        "INSERT INTO clinic.visit (reason, note, amount) VALUES ('EEL-TEST-SCAN-1', '所見 EEL-TEST-SCAN-1-02', 7); \
         INSERT INTO clinic.audit (entry) VALUES ('INSERT note=所見 EEL-TEST-SCAN-1-02 by clerk'); \
         INSERT INTO clinic.legacy (memo) VALUES ('EEL-TEST-SCAN-1')",
    );
    let after = session.scan_database(&values);
    assert!(after.performed && !after.truncated, "{}", after.detail);
    assert_eq!(
        found(&after),
        [
            ("audit".into(), "entry".into(), "note".into(), 1, 0),
            ("audit".into(), "entry".into(), "test_value".into(), 1, 0),
            // 文字コードが異なる表でも、英数字の値は見つかる。
            ("legacy".into(), "memo".into(), "test_value".into(), 1, 1),
            ("visit".into(), "note".into(), "note".into(), 1, 1),
            ("visit".into(), "note".into(), "test_value".into(), 1, 0),
            ("visit".into(), "reason".into(), "test_value".into(), 1, 1),
        ],
        "調べなかった表: {:?}",
        after.skipped
    );
    assert!(after.hits.iter().all(|h| h.schema == "clinic"));
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

/// 中継のない、MariaDBだけの構成。
fn mariadb_alone() -> ContainerSpec {
    let mut env = std::collections::BTreeMap::new();
    env.insert("MYSQL_ROOT_PASSWORD".into(), "eel-root-trial".into());
    ContainerSpec {
        services: vec![Service {
            name: "db".into(),
            image: MARIADB.into(),
            role: ServiceRole::Database,
            expose: 3306,
            env,
            volumes: vec![],
            web_build: None,
            start_after: vec![],
            files: vec![],
            aliases: vec![],
            engine: Default::default(),
            command: vec![],
            ready: ReadyCheck::Exec {
                args: [
                    "/usr/local/bin/healthcheck.sh",
                    "--su-mysql",
                    "--connect",
                    "--innodb_initialized",
                ]
                .map(String::from)
                .to_vec(),
            },
            ready_timeout_ms: 120000,
        }],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    }
}

/// コンテナの中で動いているプロセスの一覧。コンテナの中の道具に頼らず、ホストの側から見る。
fn processes_in(container: &str) -> String {
    let output = Command::new("docker")
        .args(["top", container, "-eo", "pid,args"])
        .output()
        .expect("docker top");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// 期限つきの探索を、遅い照会、施錠待ち、停止の求めの3つの場面で実行し、
/// 時間内に戻ること、調べた範囲と調べていない範囲を分けて記録すること、
/// コンテナの中のクライアントとDBの中の照会が残らないことを確かめる。
/// `leftover` は、探索の接続か、探索の文を実行中の接続が、DBに残っている数を返す。
fn scan_stops_in_time(
    session: &Session,
    container: &str,
    schema: &str,
    hold_lock: &mut dyn FnMut() -> std::process::Child,
    leftover: &dyn Fn() -> String,
) {
    use domaid::tracking::ScanStop;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let values = [tracked("test_value", "EEL-TEST-SCAN-9")];
    let no_stop = AtomicBool::new(false);
    let nothing_left = |scene: &str| {
        let clients = processes_in(container);
        assert!(
            !clients.contains("#session"),
            "{scene}: 探索のクライアントがコンテナに残っている\n{clients}"
        );
        assert_eq!(
            leftover().trim(),
            "0",
            "{scene}: 探索の照会がDBに残っている"
        );
    };
    let partial = |scene: &str, scan: &domaid::tracking::DatabaseScan, blocked: &str| {
        assert!(scan.truncated, "{scene}: {}", scan.detail);
        assert!(!scan.examined(schema, blocked), "{scene}: {}", scan.detail);
        assert!(!scan.examined(schema, "z_last"), "{scene}: {}", scan.detail);
        if scan.performed {
            // 止まる前に調べ終えた表の結果は残る。調べていない表は、値がなかった表として数えない。
            assert!(scan.examined(schema, "a_first"), "{scene}: {}", scan.detail);
            assert_eq!(
                found(scan),
                [("a_first".into(), "note".into(), "test_value".into(), 1, 1)],
                "{scene}"
            );
            assert!(scan.tables_scanned < scan.tables_listed, "{scene}");
            assert!(scan.detail.contains("値がなかったとは言えない"), "{scene}");
        } else {
            assert!(scan.hits.is_empty() && scan.stopped.is_some(), "{scene}");
        }
    };

    // 1. 遅い照会。結果を返すまで60秒かかる表が、列の一覧の途中にある。
    let started = Instant::now();
    let slow = session.scan_database_within(&values, Duration::from_secs(8), &no_stop);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(10), "遅い照会: {took:?}");
    assert!(slow.performed, "{}", slow.detail);
    partial("遅い照会", &slow, "m_slow");
    nothing_left("遅い照会");
    // 途中で止めた探索を操作の前の探索として使うと、調べていない表での出現は、新しい出現として扱われない。
    let mut later = slow.clone();
    later.hits.push(domaid::tracking::ScanHit {
        table: "z_last".into(),
        ..slow.hits[0].clone()
    });
    let added = domaid::tracking::new_hits(Some(&slow), &later);
    assert_eq!(added.len(), 1);
    assert!(added[0].baseline_unknown && added[0].table == "z_last");

    // 2. 停止の求め。遅い照会の実行中に求められたら、時間を待たずに戻り、実行中の接続を止める。
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let stopped = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(2500));
            stop.store(true, Ordering::SeqCst);
        });
        session.scan_database_within(&values, Duration::from_secs(60), &stop)
    });
    let took = started.elapsed();
    assert!(took < Duration::from_secs(8), "停止の求め: {took:?}");
    assert_eq!(
        stopped.stopped,
        Some(ScanStop::StopRequested),
        "{}",
        stopped.detail
    );
    assert!(
        stopped
            .cancel
            .as_deref()
            .is_some_and(|c| c.contains("残っていないことを確かめた")),
        "{:?}",
        stopped.cancel
    );
    partial("停止の求め", &stopped, "m_slow");
    nothing_left("停止の求め");

    // 3. 施錠待ち。別の接続が表を施錠している間は、その表の照会が進まない。
    let mut holder = hold_lock();
    std::thread::sleep(Duration::from_millis(1500));
    let started = Instant::now();
    let locked = session.scan_database_within(&values, Duration::from_secs(8), &no_stop);
    let took = started.elapsed();
    let _ = holder.kill();
    let _ = holder.wait();
    assert!(took < Duration::from_secs(10), "施錠待ち: {took:?}");
    partial("施錠待ち", &locked, "k_locked");
    nothing_left("施錠待ち");
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn mariadb_scan_returns_within_its_budget_and_leaves_no_query_behind() {
    if !docker_available() {
        return;
    }
    let mut session = Session::start("maria-budget", &mariadb_alone()).unwrap();
    assert!(session.all_ready());
    let container = container_named("maria-budget", "db");
    let run = |statement: &str| {
        let output = maria(&container, false, statement);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    run("CREATE DATABASE clinic CHARACTER SET utf8mb4; \
         CREATE TABLE clinic.a_first (note VARCHAR(200)); \
         CREATE TABLE clinic.k_locked (note VARCHAR(200)); \
         CREATE VIEW clinic.m_slow AS SELECT CAST(SLEEP(60) AS CHAR(20)) AS note; \
         CREATE TABLE clinic.z_last (note VARCHAR(200)); \
         INSERT INTO clinic.a_first VALUES ('EEL-TEST-SCAN-9'); \
         INSERT INTO clinic.z_last VALUES ('EEL-TEST-SCAN-9')");
    let mut hold = || {
        Command::new("docker")
            .args([
                "exec",
                "--env",
                "MYSQL_PWD=eel-root-trial",
                &container,
                "mariadb",
                "--user=root",
                "-e",
                "LOCK TABLES clinic.k_locked WRITE; SELECT SLEEP(40)",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("docker exec")
    };
    // 探索の文（どの表も CONVERT で比べる）を実行中か待っている接続。施錠している接続は数えない。
    let leftover = || {
        run("SELECT COUNT(*) FROM information_schema.processlist \
             WHERE id <> CONNECTION_ID() AND info LIKE '%CONVERT(0x%'")
    };
    scan_stops_in_time(&session, &container, "clinic", &mut hold, &leftover);
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn postgres_scan_returns_within_its_budget_and_leaves_no_query_behind() {
    use domaid::database::DatabaseEngine;
    if !docker_available() {
        return;
    }
    let mut session = Session::start("pg-budget", &postgres(DatabaseEngine::Postgres)).unwrap();
    assert!(session.all_ready());
    let container = container_named("pg-budget", "db");
    // このイメージは、初期化の後にサーバーを起動し直す。その間は接続できないので、接続できるまで待つ。
    for _ in 0..40 {
        let ready = Command::new("docker")
            .args(["exec", "--env", "PGPASSWORD=eel-pg-trial", &container])
            .args(["psql", "-U", "clinic", "-d", "records", "-c", "SELECT 1"])
            .output()
            .expect("docker exec");
        if ready.status.success() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    psql(
        &container,
        "CREATE TABLE a_first (note text); \
         CREATE TABLE k_locked (note text); \
         CREATE VIEW m_slow AS SELECT pg_sleep(60)::text AS note; \
         CREATE TABLE z_last (note text); \
         INSERT INTO a_first VALUES ('EEL-TEST-SCAN-9'); \
         INSERT INTO z_last VALUES ('EEL-TEST-SCAN-9')",
    );
    let client = |sql: &str| {
        let mut command = Command::new("docker");
        command.args([
            "exec",
            "--env",
            "PGPASSWORD=eel-pg-trial",
            &container,
            "psql",
            "-U",
            "clinic",
            "-d",
            "records",
            "--no-align",
            "--tuples-only",
            "-c",
            sql,
        ]);
        command
    };
    let mut hold = || {
        client("BEGIN; LOCK TABLE k_locked IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(40)")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("docker exec")
    };
    let leftover = || {
        let output =
            client("SELECT count(*) FROM pg_stat_activity WHERE application_name = 'domaid-scan'")
                .output()
                .expect("docker exec");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    scan_stops_in_time(&session, &container, "public", &mut hold, &leftover);
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

fn mariadb_with_relay(cut: Option<domaid::relay::CutPoint>) -> ContainerSpec {
    let mut env = std::collections::BTreeMap::new();
    env.insert("MYSQL_ROOT_PASSWORD".into(), "eel-root-trial".into());
    ContainerSpec {
        services: vec![Service {
            name: "db".into(),
            image: MARIADB.into(),
            role: ServiceRole::Database,
            expose: 3306,
            env,
            volumes: vec![],
            web_build: None,
            start_after: vec![],
            files: vec![],
            aliases: vec![],
            engine: Default::default(),
            command: vec![],
            ready: ReadyCheck::Exec {
                args: [
                    "/usr/local/bin/healthcheck.sh",
                    "--su-mysql",
                    "--connect",
                    "--innodb_initialized",
                ]
                .map(String::from)
                .to_vec(),
            },
            ready_timeout_ms: 120000,
        }],
        egress: Egress::Blocked,
        relay: Some(RelaySetting {
            service: "db".into(),
            protocol: domaid::relay::Protocol::Mysql,
            cut,
        }),
        mail: None,
        session_sample: None,
    }
}

/// DBのコンテナの中のクライアントでSQLを実行する。`through_relay` のときは、対象と同じ名前解決で中継を通る。
fn maria(container: &str, through_relay: bool, statement: &str) -> std::process::Output {
    let mut command = Command::new("docker");
    command.args([
        "exec",
        "--env",
        "MYSQL_PWD=eel-root-trial",
        container,
        "mariadb",
        "--user=root",
    ]);
    if through_relay {
        command.args(["--host=db", "--port=3306", "--protocol=tcp", "--skip-ssl"]);
    }
    command.args(["--batch", "--skip-column-names", "-e", statement]);
    command.output().expect("docker exec")
}

fn use_built_binary_as_relay() {
    // 試験の実行ファイルではなく、ビルドした基盤の実行ファイルを中継として動かす。
    // SAFETY: この試験ファイルの中で、同じ値を設定するだけである。
    unsafe { std::env::set_var("EEL_RELAY_BINARY", env!("CARGO_BIN_EXE_domaid")) };
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn relay_records_what_the_target_sent_to_the_database() {
    use domaid::relay::StatementClass;
    if !docker_available() {
        return;
    }
    use_built_binary_as_relay();
    let values = vec![domaid::relay::Tracked {
        slot: "note".into(),
        value: "EEL-TEST-RELAY-1".into(),
    }];
    let mut session =
        Session::start_tracking("relay-rec", &mariadb_with_relay(None), values, None).unwrap();
    assert!(session.all_ready());
    let container = container_named("relay-rec", "db");
    // 基盤が段階を知らせる前の文は、数えない。対象の起動時の初期化にあたる。
    let early = maria(&container, true, "CREATE DATABASE before_marking");
    assert!(
        early.status.success(),
        "{}",
        String::from_utf8_lossy(&early.stderr)
    );
    session.mark_relay_phase("action").unwrap();
    let output = maria(
        &container,
        true,
        "CREATE DATABASE clinic; \
         CREATE TABLE clinic.visit (id INT AUTO_INCREMENT PRIMARY KEY, note TEXT); \
         INSERT INTO clinic.visit (note) VALUES ('EEL-TEST-RELAY-1'); \
         BEGIN; INSERT INTO clinic.visit (note) VALUES ('second'); COMMIT; \
         SELECT COUNT(*) FROM clinic.visit",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "2");
    let phase = session.snapshot();
    assert!(
        phase.statements_note.contains("記録した"),
        "{}",
        phase.statements_note
    );
    // クライアントが自分で送る文もあるので、試験で送った文を種類と表で探す。
    let sent: Vec<_> = phase
        .statements
        .iter()
        .filter(|s| {
            s.table.as_deref() == Some("visit")
                || matches!(
                    s.class,
                    StatementClass::Begin | StatementClass::Commit | StatementClass::Ddl
                )
        })
        .collect();
    assert!(phase.statements.iter().all(|s| s.phase == "action"));
    // 読み出しは記録に残さず、種類ごとの数にだけ入る。
    assert!(
        phase
            .statements
            .iter()
            .all(|s| s.class != StatementClass::Select)
    );
    assert!(
        phase.statement_totals["select"] >= 1,
        "{:?}",
        phase.statement_totals
    );
    assert_eq!(
        phase.statement_totals["ddl"], 2,
        "段階を知らせる前の文は数えない"
    );
    assert_eq!(phase.statement_totals["insert"], 2);
    let view: Vec<_> = sent
        .iter()
        .map(|s| {
            (
                s.class,
                s.reply.as_deref(),
                s.in_transaction,
                s.commit_point,
                s.slots.len(),
            )
        })
        .collect();
    assert_eq!(
        view,
        [
            (StatementClass::Ddl, Some("ok"), Some(false), true, 0),
            (StatementClass::Ddl, Some("ok"), Some(false), true, 0),
            // 自動コミットの書き込みは、その応答で確定する。追跡する値を含む文には目印が付く。
            (StatementClass::Insert, Some("ok"), Some(false), true, 1),
            (StatementClass::Begin, Some("ok"), Some(true), false, 0),
            // トランザクションの中の書き込みは、COMMITの応答まで確定しない。
            (StatementClass::Insert, Some("ok"), Some(true), false, 0),
            (StatementClass::Commit, Some("ok"), Some(false), true, 0),
        ],
        "{:?}",
        phase.statements
    );
    // 同じ形の文は、値が違っても同じハッシュになり、回数で区別できる。
    let inserts: Vec<_> = sent
        .iter()
        .filter(|s| s.class == StatementClass::Insert)
        .collect();
    assert_eq!(inserts[0].shape, inserts[1].shape);
    assert_eq!((inserts[0].occurrence, inserts[1].occurrence), (1, 2));
    assert_eq!(
        inserts[0].shape,
        domaid::relay::shape("INSERT INTO clinic.visit (note) VALUES ('anything')")
    );
    // SQLの本文と値は、記録に残らない。
    let text = serde_json::to_string(&phase.statements).unwrap();
    assert!(!text.contains("EEL-TEST-RELAY-1") && !text.contains("second"));
    // 既存の接続の集計も、同じ中継の記録から作れる。
    assert!(
        phase
            .traffic
            .iter()
            .any(|t| t.to == "db" && t.connections >= 1),
        "{:?}",
        phase.traffic
    );
    assert!(
        !phase.traffic_note.contains("読み取れない行"),
        "{}",
        phase.traffic_note
    );
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
}

// spec: 007-R04
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn relay_cuts_at_the_chosen_point_and_the_database_state_depends_on_the_point() {
    use domaid::relay::{CutPhase, CutPoint};
    if !docker_available() {
        return;
    }
    use_built_binary_as_relay();
    let insert = "INSERT INTO clinic.visit (note) VALUES ('cut-here')";
    let shape = domaid::relay::shape(insert);
    // 時点ごとに、対象から見た結果と、DBに残った行の数を確かめる。
    for (label, phase, client_succeeds, rows) in [
        // DBへ送る前に切る。対象は失敗を受け取り、DBには残らない。
        ("before", CutPhase::BeforeForward, false, "0"),
        // DBへ送った後、応答を返す前に切る。対象は失敗を受け取るが、DBには残っている。
        ("no-reply", CutPhase::AfterForwardBeforeReply, false, "1"),
        // 応答を返した直後に切る。対象は成功を受け取り、DBにも残っている。
        ("after", CutPhase::AfterReply, true, "1"),
    ] {
        let trial = format!("relay-cut-{label}");
        let spec = mariadb_with_relay(Some(CutPoint {
            shape: shape.clone(),
            occurrence: 1,
            phase,
        }));
        let mut session = Session::start(&trial, &spec).unwrap();
        assert!(session.all_ready());
        let container = container_named(&trial, "db");
        // 準備は中継を通さない。中継が数える文に入らない。
        let setup = maria(
            &container,
            false,
            "CREATE DATABASE clinic; CREATE TABLE clinic.visit (id INT AUTO_INCREMENT PRIMARY KEY, note TEXT)",
        );
        assert!(
            setup.status.success(),
            "{}",
            String::from_utf8_lossy(&setup.stderr)
        );
        session.mark_relay_phase("action").unwrap();
        let output = maria(&container, true, insert);
        assert_eq!(
            output.status.success(),
            client_succeeds,
            "{label}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let count = maria(&container, false, "SELECT COUNT(*) FROM clinic.visit");
        assert_eq!(
            String::from_utf8_lossy(&count.stdout).trim(),
            rows,
            "{label}"
        );
        let recorded = session.snapshot();
        let cut: Vec<_> = recorded
            .statements
            .iter()
            .filter(|s| s.cut.is_some())
            .collect();
        assert_eq!(cut.len(), 1, "{label}: {:?}", recorded.statements);
        assert_eq!(cut[0].cut, Some(phase));
        assert_eq!(cut[0].table.as_deref(), Some("visit"));
        // DBへ送る前に切った文には、DBの応答がない。送った後に切った文では、中継はDBの成功の応答を見ている。
        assert_eq!(
            cut[0].reply.as_deref(),
            if phase == CutPhase::BeforeForward {
                None
            } else {
                Some("ok")
            },
            "{label}"
        );
        assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
    }
}

fn volume_present(name: &str) -> bool {
    Command::new("docker")
        .args(["volume", "inspect", name])
        .output()
        .is_ok_and(|output| output.status.success())
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn volumes_declared_by_the_image_are_removed_with_the_trial() {
    if !docker_available() {
        return;
    }
    // MariaDBのイメージは /var/lib/mysql をボリュームとして宣言している。設定では何も載せない。
    let mut session = Session::start("image-volume", &mariadb_alone()).unwrap();
    let phase = session.snapshot();
    assert!(phase.volumes.is_empty());
    assert_eq!(phase.image_volumes.len(), 1, "{:?}", phase.image_volumes);
    let volume = phase.image_volumes[0].clone();
    assert!(volume_present(&volume));
    assert_eq!(session.cleanup().unwrap(), Vec::<String>::new());
    assert!(!volume_present(&volume), "{volume} が残っている");
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn an_image_volume_that_remains_is_reported_after_cleanup() {
    if !docker_available() {
        return;
    }
    let mut session = Session::start("image-volume-held", &mariadb_alone()).unwrap();
    let phase = session.snapshot();
    let volume = phase.image_volumes[0].clone();
    // 別のコンテナが同じボリュームを載せていると、対象のコンテナを消してもボリュームは消えない。
    let holder = format!("eel-test-holder-{}", std::process::id());
    let created = Command::new("docker")
        .args(["create", "--name", &holder, "--volumes-from"])
        .arg(&phase.services[0].container)
        .arg(NGINX)
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let outcome = session.cleanup();
    let _ = Command::new("docker")
        .args(["rm", "-f", "-v", &holder])
        .output();
    let _ = Command::new("docker")
        .args(["volume", "rm", &volume])
        .output();
    let error = outcome.unwrap_err().to_string();
    assert!(error.contains(&format!("volume:{volume}")), "{error}");
    assert!(!volume_present(&volume), "試験の後始末で {volume} が残った");
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_service_that_never_becomes_ready_leaves_its_last_log_lines() {
    if !docker_available() {
        return;
    }
    // 起動の直後に標準エラーへ100行を書き、その後は標準出力へ書く。待ち受けは始めない。
    // 2つ目は、記録に読み込む上限（4MiB）を超える量を標準出力へ書く。
    let never_ready = |name: &str, script: &str| {
        let mut service = nginx(name, ServiceRole::Other);
        service.command = vec!["sh".into(), "-c".into(), script.into()];
        service.ready = ReadyCheck::Tcp;
        service.ready_timeout_ms = 8000;
        service
    };
    let early = "i=0; while [ $i -lt 100 ]; do echo EEL-EARLY-$i >&2; i=$((i+1)); done";
    for (name, script, complete) in [
        (
            "streams",
            format!("{early}; sleep 1; echo working; echo EEL-LAST-LINE; sleep 300"),
            true,
        ),
        (
            "large",
            format!(
                "{early}; head -c 5000000 /dev/zero | tr '\\000' x | fold -w 100; echo; echo EEL-LAST-LINE; sleep 300"
            ),
            false,
        ),
    ] {
        let spec = ContainerSpec {
            services: vec![never_ready(name, &script)],
            egress: Egress::Blocked,
            relay: None,
            mail: None,
            session_sample: None,
        };
        let mut session = Session::start("log-tail", &spec).unwrap();
        let phase = session.snapshot();
        session.cleanup().unwrap();
        let service = &phase.services[0];
        assert!(!service.ready, "{name}");
        assert_eq!(
            service.log_complete, complete,
            "{name}: {}",
            service.log_note
        );
        let shown: String = service.detail.chars().rev().take(300).collect();
        assert!(
            service.detail.contains("準備できなかった"),
            "{name}: {shown}"
        );
        assert!(service.detail.contains("EEL-LAST-LINE"), "{name}: {shown}");
        assert!(service.log_excerpt.contains("EEL-LAST-LINE"), "{name}");
        // 全文は、標準出力の後ろに標準エラーをつないだ形のまま残る。判定条件はこの全文を読む。
        assert!(service.log_text.contains("EEL-EARLY-99"), "{name}");
        if complete {
            assert!(service.log_text.contains("EEL-LAST-LINE"), "{name}");
            assert!(service.log_excerpt.contains("EEL-EARLY-99"), "{name}");
            assert!(!service.log_excerpt.contains("EEL-EARLY-0\n"), "{name}");
        } else {
            assert!(!service.log_excerpt.contains("EEL-EARLY"), "{name}");
        }
    }
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_service_starts_after_the_one_it_waits_for() {
    if !docker_available() {
        return;
    }
    // 入口のnginxは、起動するときに転送先の名前を解決する。転送先のコンテナがまだなければ、起動に失敗して終了する。
    let gateway = |start_after: &[&str]| {
        let mut service = nginx("gateway", ServiceRole::Other);
        service.command = vec![
            "sh".into(),
            "-c".into(),
            "printf '%s' 'events{} http{server{listen 80; location / {proxy_pass http://web;}}}' > /etc/nginx/nginx.conf && exec nginx -g 'daemon off;'"
                .into(),
        ];
        service.start_after = start_after.iter().map(|s| (*s).to_owned()).collect();
        service
    };
    let spec = |start_after: &[&str]| ContainerSpec {
        services: vec![gateway(start_after), nginx("web", ServiceRole::App)],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    };
    // 指定がなければ、役割の順で入口が先に起動し、準備の前に終了する。アプリは起動しない。
    let mut early = Session::start("order-early", &spec(&[])).unwrap();
    let phase = early.snapshot();
    early.cleanup().unwrap();
    assert_eq!(phase.services.len(), 1);
    assert_eq!(phase.services[0].name, "gateway");
    assert!(!phase.services[0].ready);
    assert!(
        phase.services[0]
            .detail
            .contains("host not found in upstream"),
        "{}",
        phase.services[0].detail
    );
    // アプリを待つ指定があれば、アプリの準備の後に入口が起動し、両方とも準備できる。
    let mut ordered = Session::start("order-after", &spec(&["web"])).unwrap();
    let ready = ordered.all_ready();
    let phase = ordered.snapshot();
    ordered.cleanup().unwrap();
    assert!(
        ready,
        "{:?}",
        phase
            .services
            .iter()
            .map(|s| (&s.name, &s.detail))
            .collect::<Vec<_>>()
    );
    let names: Vec<&str> = phase.services.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["web", "gateway"]);
}

fn http_get(port: u16, path: &str) -> String {
    let output = Command::new("curl")
        .args(["-sS", "--max-time", "10"])
        .arg(format!("http://127.0.0.1:{port}{path}"))
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn files_aliases_and_a_completed_service_work_together() {
    if !docker_available() {
        return;
    }
    // 固定したコミットの写しにあたるディレクトリ。入口の設定と、最初に配る文書を置く。
    let source = new_run_directory(&std::env::temp_dir().join("evidence-container-files"))
        .expect("dir")
        .0;
    fs::create_dir_all(source.join("gateway")).unwrap();
    fs::create_dir_all(source.join("seed")).unwrap();
    let config =
        "events{} http{server{listen 80; location / {proxy_pass http://web.example.test;}}}";
    fs::write(source.join("gateway/nginx.conf"), config).unwrap();
    fs::write(source.join("seed/message.txt"), "EEL-PLACED-FILE\n").unwrap();
    let shared = |path: &str| VolumeMount {
        name: "shared".into(),
        path: path.into(),
    };
    // 1回動いて終わるコンテナ。置かれたファイルを、共有するボリュームへ写して終了する。
    // 置き場所の親（/seed/in）はイメージにない。
    let mut init = nginx("init", ServiceRole::Other);
    init.expose = 0;
    init.ready = ReadyCheck::Completed;
    init.command = vec![
        "sh".into(),
        "-c".into(),
        "cp /seed/in/message.txt /shared/message.txt".into(),
    ];
    init.files = vec![FileMount {
        from: "seed/message.txt".into(),
        to: "/seed/in/message.txt".into(),
    }];
    init.volumes = vec![shared("/shared")];
    // アプリは、ドットを含む別名でも届く。
    let mut web = nginx("web", ServiceRole::App);
    web.volumes = vec![shared("/usr/share/nginx/html/shared")];
    web.aliases = vec!["web.example.test".into()];
    web.start_after = vec!["init".into()];
    // 入口は、置かれた設定で、別名のアプリへ転送する。
    let mut gateway = nginx("gateway", ServiceRole::Other);
    gateway.files = vec![FileMount {
        from: "gateway/nginx.conf".into(),
        to: "/etc/nginx/nginx.conf".into(),
    }];
    gateway.start_after = vec!["web".into()];
    for egress in [Egress::Blocked, Egress::Allowed] {
        let spec = ContainerSpec {
            services: vec![gateway.clone(), web.clone(), init.clone()],
            egress,
            relay: None,
            mail: None,
            session_sample: None,
        };
        let mut session =
            Session::start_tracking("files-aliases", &spec, vec![], Some(&source)).unwrap();
        let ports = session.ports();
        let through_gateway = ports
            .get("gateway")
            .map(|port| http_get(*port, "/shared/message.txt"))
            .unwrap_or_default();
        let phase = session.snapshot();
        session.cleanup().unwrap();
        let details: Vec<_> = phase
            .services
            .iter()
            .map(|s| (&s.name, &s.detail))
            .collect();
        assert!(
            phase.services.iter().all(|s| s.ready),
            "{egress:?}: {details:?}"
        );
        let names: Vec<&str> = phase.services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["init", "web", "gateway"], "{egress:?}");
        assert_eq!(
            through_gateway, "EEL-PLACED-FILE\n",
            "{egress:?}: {details:?}"
        );
        // 終了を待つコンテナには、公開したポートがない。
        assert!(!ports.contains_key("init") && phase.services[0].port == 0);
        assert!(phase.services[0].detail.contains("終了コード0"));
        // 置いたファイルは、出所・置き場所・大きさ・SHA-256を記録に残す。
        let placed = &phase.services[2].files;
        assert_eq!(placed.len(), 1);
        assert_eq!(
            (
                placed[0].from.as_str(),
                placed[0].to.as_str(),
                placed[0].bytes
            ),
            (
                "gateway/nginx.conf",
                "/etc/nginx/nginx.conf",
                config.len() as u64
            )
        );
        assert_eq!(placed[0].sha256.len(), 64);
        assert!(phase.services[1].files.is_empty());
    }
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_completed_service_that_fails_stops_the_start_and_leaves_its_log() {
    if !docker_available() {
        return;
    }
    let mut init = nginx("init", ServiceRole::Other);
    init.expose = 0;
    init.ready = ReadyCheck::Completed;
    init.command = vec![
        "sh".into(),
        "-c".into(),
        "echo EEL-INIT-FAILED >&2; exit 3".into(),
    ];
    let mut web = nginx("web", ServiceRole::App);
    web.start_after = vec!["init".into()];
    let spec = ContainerSpec {
        services: vec![web, init],
        egress: Egress::Blocked,
        relay: None,
        mail: None,
        session_sample: None,
    };
    let mut session = Session::start("completed-failed", &spec).unwrap();
    let ready = session.all_ready();
    let phase = session.snapshot();
    session.cleanup().unwrap();
    assert!(!ready);
    // 失敗したコンテナの後は起動しない。
    assert_eq!(phase.services.len(), 1);
    let detail = &phase.services[0].detail;
    assert!(
        detail.contains("終了コード 3") && detail.contains("EEL-INIT-FAILED"),
        "{detail}"
    );
}

/// 試行のラベルを持つコンテナ・ネットワーク・ボリュームを数える。
fn labeled_resources(trial: &str) -> Vec<String> {
    let filter = format!("label=eel.trial={trial}");
    let mut found = vec![];
    for args in [
        &["ps", "-aq", "--filter", &filter][..],
        &["network", "ls", "-q", "--filter", &filter][..],
        &["volume", "ls", "-q", "--filter", &filter][..],
    ] {
        let output = Command::new("docker").args(args).output().unwrap();
        assert!(output.status.success());
        found.extend(
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .map(|id| format!("{}:{id}", args[0])),
        );
    }
    found
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_signal_during_a_container_trial_removes_the_trial_resources() {
    if !docker_available() {
        return;
    }
    for (signal, code) in [("TERM", 143), ("INT", 130)] {
        let (directory, root, commit) = fixture();
        // 待ち受けを始めないコンテナ。実行器は、準備ができるのを待ち続ける。
        let name = format!("held{}", signal.to_lowercase());
        let mut web = nginx(&name, ServiceRole::App);
        web.command = vec!["sleep".into(), "600".into()];
        web.ready_timeout_ms = 120_000;
        web.volumes = vec![VolumeMount {
            name: "data".into(),
            path: "/data".into(),
        }];
        let mut recipe = recipe(
            &commit,
            vec![web],
            TrialFault::Normal,
            vec![
                check(
                    "status",
                    "受付",
                    CheckMethod::ExitCode,
                    Expectation::Zero,
                    "",
                ),
                check(
                    "welcome",
                    "応答",
                    CheckMethod::Stdout,
                    Expectation::Contains,
                    "Welcome to nginx",
                ),
            ],
        );
        // 外部への通信を止める構成にして、中継のコンテナと内部のネットワークも作らせる。
        recipe.containers.as_mut().unwrap().egress = Egress::Blocked;
        let mut child = support::spawn_case_execute(&directory.join("work"), &root, &recipe);
        // 対象のコンテナが動き始めるまで待ち、その試行のラベルを読む。
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let trial = loop {
            let output = Command::new("docker")
                .args([
                    "ps",
                    "--filter",
                    "label=eel.managed=1",
                    "--format",
                    "{{.Names}}\t{{.Label \"eel.trial\"}}",
                ])
                .output()
                .unwrap();
            let found = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(container, _)| container.contains(&format!("-{name}")))
                .map(|(_, trial)| trial.to_owned());
            if let Some(trial) = found {
                break trial;
            }
            // コンテナが起動する前に実行器が終わった場合は、その理由を出す。
            if child.try_wait().unwrap().is_some() || std::time::Instant::now() >= until {
                let (exit, stderr) = support::wait_within(child, std::time::Duration::from_secs(1));
                panic!("{signal}: 対象のコンテナが起動しなかった（終了コード {exit:?}）: {stderr}");
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        assert!(!labeled_resources(&trial).is_empty());
        support::send_signal(child.id(), signal);
        let (exit, stderr) = support::wait_within(child, std::time::Duration::from_secs(90));
        assert_eq!(exit, Some(code), "{signal}: {stderr}");
        assert!(
            stderr.contains(&format!("終了の合図（SIG{signal}）")) && stderr.contains("試行1件"),
            "{signal}: {stderr}"
        );
        assert!(stderr.contains("残った資源はない"), "{signal}: {stderr}");
        // 実行器が終わった時点で、その試行のコンテナ・ネットワーク・ボリュームは残っていない。
        assert_eq!(labeled_resources(&trial), Vec::<String>::new(), "{signal}");
    }
}

/// 試行のラベルが接頭辞で始まるコンテナ・ネットワーク・ボリュームを返す。
fn resources_with_trial_prefix(prefix: &str) -> Vec<String> {
    let mut found = vec![];
    for (args, key) in [
        (&["ps", "-a"][..], "ID"),
        (&["network", "ls"][..], "ID"),
        (&["volume", "ls"][..], "Name"),
    ] {
        let output = Command::new("docker")
            .args(args)
            .args(["--filter", "label=eel.managed=1", "--format"])
            .arg(format!("{{{{.{key}}}}}\t{{{{.Label \"eel.trial\"}}}}"))
            .output()
            .unwrap();
        assert!(output.status.success());
        found.extend(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .filter(|(_, trial)| trial.starts_with(prefix))
                .map(|(id, trial)| format!("{}:{id}（{trial}）", args[0])),
        );
    }
    found
}

#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn a_signal_while_containers_are_being_created_leaves_nothing() {
    if !docker_available() {
        return;
    }
    // 起動してから合図を送るまでの時間を変えて、ネットワーク・ボリューム・コンテナを作っている途中に合図が届くようにする。
    for delay_ms in [300u64, 600, 900, 1300, 1800, 2500] {
        let (directory, root, commit) = fixture();
        let mut web = nginx("creating", ServiceRole::App);
        web.command = vec!["sleep".into(), "600".into()];
        web.ready_timeout_ms = 120_000;
        web.volumes = vec![VolumeMount {
            name: "data".into(),
            path: "/data".into(),
        }];
        let mut recipe = recipe(
            &commit,
            vec![nginx("db", ServiceRole::Database), web],
            TrialFault::Normal,
            vec![
                check(
                    "status",
                    "受付",
                    CheckMethod::ExitCode,
                    Expectation::Zero,
                    "",
                ),
                check(
                    "welcome",
                    "応答",
                    CheckMethod::Stdout,
                    Expectation::Contains,
                    "Welcome to nginx",
                ),
            ],
        );
        recipe.containers.as_mut().unwrap().egress = Egress::Blocked;
        let work = directory.join("work");
        let child = support::spawn_case_execute(&work, &root, &recipe);
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        support::send_signal(child.id(), "TERM");
        let (exit, stderr) = support::wait_within(child, std::time::Duration::from_secs(90));
        assert_eq!(exit, Some(143), "{delay_ms}ms: {stderr}");
        assert!(
            stderr.contains("残った資源はない"),
            "{delay_ms}ms: {stderr}"
        );
        // 試行のラベルは、実行のディレクトリの名前から作られる。その実行の資源が残っていないことを、Dockerに尋ねて確かめる。
        let runs = work.join("case/runs");
        let names: Vec<String> = fs::read_dir(&runs)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        for name in names {
            let prefix: String = name
                .trim_start_matches("run-")
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '-'
                    }
                })
                .take(40)
                .collect();
            // 実行器が終わった後に、途中だった `docker` の呼び出しが資源を作ることがないかも見るため、少しの間くり返し確かめる。
            for _ in 0..15 {
                assert_eq!(
                    resources_with_trial_prefix(&format!("{prefix}-")),
                    Vec::<String>::new(),
                    "{delay_ms}ms: {stderr}"
                );
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
}

fn absent_in_web_log() -> TrialCheck {
    let mut absent = check(
        "absent",
        "ログの値",
        CheckMethod::ContainerLog,
        Expectation::NotContains,
        "EEL-NEVER",
    );
    absent.target = Some("web".into());
    absent
}

// spec: 007-V06
#[test]
fn a_cut_point_without_the_relay_cut_fault_is_rejected() {
    let mut with_cut = recipe(
        &"0".repeat(40),
        vec![nginx("web", ServiceRole::App)],
        TrialFault::Normal,
        vec![absent_in_web_log()],
    );
    assert!(validate_recipe(&with_cut).is_ok());
    with_cut.containers.as_mut().expect("コンテナ").relay = Some(RelaySetting {
        service: "web".into(),
        protocol: domaid::relay::Protocol::Mysql,
        cut: Some(domaid::relay::CutPoint {
            shape: domaid::relay::shape("INSERT INTO clinic.visit (note) VALUES ('x')"),
            occurrence: 1,
            phase: domaid::relay::CutPhase::BeforeForward,
        }),
    });
    let error = validate_recipe(&with_cut).unwrap_err().to_string();
    assert!(error.contains("それ以外の故障では指定しません"), "{error}");
}

// spec: 007-V03
#[test]
fn process_faults_are_rejected_for_http_trials() {
    let mut over_http = recipe(
        &"0".repeat(40),
        vec![nginx("web", ServiceRole::App)],
        TrialFault::ProcessKilled,
        vec![absent_in_web_log()],
    );
    over_http.trial.as_mut().expect("試験").interrupt_after_ms = Some(100);
    let error = validate_recipe(&over_http).unwrap_err().to_string();
    assert!(error.contains("HTTP・ブラウザーでない試行"), "{error}");
}

fn mail_sink(role: ServiceRole, expose: u16) -> Service {
    let mut sink = nginx("mail", role);
    sink.expose = expose;
    sink.env
        .insert("MP_UI_BIND_ADDR".into(), "127.0.0.1:8025".into());
    sink
}

fn mail_recipe(text: &str, expect: Expectation, sink: Option<Service>, named: &str) -> Recipe {
    let mut services = vec![nginx("web", ServiceRole::App)];
    services.extend(sink);
    let mut recipe = recipe(
        &"0".repeat(40),
        services,
        TrialFault::Normal,
        vec![check("mail", "通知", CheckMethod::SentMail, expect, text)],
    );
    recipe.trial.as_mut().expect("試験").checks[0].target = None;
    if !named.is_empty() {
        recipe.containers.as_mut().expect("コンテナ").mail = Some(domaid::mail_sink::MailSink {
            service: named.into(),
        });
    }
    recipe
}

// spec: 007-V10
#[test]
fn a_sent_mail_condition_must_have_a_known_form() {
    let sink = || Some(mail_sink(ServiceRole::Other, 1025));
    for (text, expect) in [
        ("count=1", Expectation::Equal),
        ("count=0", Expectation::NotEqual),
        ("to=taro@example.invalid", Expectation::Contains),
        ("header=Bcc", Expectation::NotContains),
        ("headers={{test_value}}", Expectation::NotContains),
        ("body={{test_value}}", Expectation::Contains),
    ] {
        validate_recipe(&mail_recipe(text, expect, sink(), "mail"))
            .unwrap_or_else(|e| panic!("{text}: {e}"));
    }
    for (text, expect) in [
        ("count=one", Expectation::Equal),
        ("count=", Expectation::Equal),
        ("count=1", Expectation::Contains),
        ("to=taro@example.invalid", Expectation::Equal),
        ("subject=x", Expectation::Contains),
        ("taro@example.invalid", Expectation::Contains),
        ("header=a b", Expectation::Contains),
        ("body=", Expectation::Contains),
        ("body=x", Expectation::Zero),
    ] {
        assert!(
            validate_recipe(&mail_recipe(text, expect, sink(), "mail")).is_err(),
            "{text} {expect:?}"
        );
    }
}

// spec: 007-V11
#[test]
fn a_sent_mail_condition_needs_a_mail_sink_that_can_be_read() {
    let ok = mail_recipe(
        "count=1",
        Expectation::Equal,
        Some(mail_sink(ServiceRole::Other, 1025)),
        "mail",
    );
    validate_recipe(&ok).unwrap();
    // mail の設定が無い。
    let none = mail_recipe(
        "count=1",
        Expectation::Equal,
        Some(mail_sink(ServiceRole::Other, 1025)),
        "",
    );
    let error = validate_recipe(&none).unwrap_err().to_string();
    assert!(error.contains("メールの受け口"), "{error}");
    // 無いコンテナ、アプリの役割のコンテナ、ホストへ公開しないコンテナ。
    let missing = mail_recipe("count=1", Expectation::Equal, None, "mail");
    assert!(validate_recipe(&missing).is_err());
    let app = mail_recipe("count=1", Expectation::Equal, None, "web");
    assert!(validate_recipe(&app).is_err());
    let mut hidden = mail_recipe(
        "count=1",
        Expectation::Equal,
        Some(mail_sink(ServiceRole::Other, 1025)),
        "mail",
    );
    {
        let sink = &mut hidden.containers.as_mut().unwrap().services[1];
        sink.expose = 0;
        sink.ready = ReadyCheck::Completed;
    }
    assert!(validate_recipe(&hidden).is_err());
    // API の待ち受けを、受け口のコンテナの中に絞っていない受け口。
    let mut open_api = mail_recipe(
        "count=1",
        Expectation::Equal,
        Some(mail_sink(ServiceRole::Other, 1025)),
        "mail",
    );
    open_api.containers.as_mut().unwrap().services[1]
        .env
        .clear();
    let error = validate_recipe(&open_api).unwrap_err().to_string();
    assert!(error.contains("MP_UI_BIND_ADDR"), "{error}");
}

const MAILPIT: &str =
    "axllent/mailpit:v1.27@sha256:e22dce5b36f93c77082e204a3942fb6b283b7896e057458400a4c88344c3df68";
const PYTHON: &str =
    "python:3.13-alpine@sha256:2dafa4c95926379dcc636436837cce19e084c7c42cf65f141e011529febca06e";

/// 架空の対象。POST を受けると、本文の名前を件名に入れた通知のメールを1通送る。
/// `STRIP_NEWLINES=1` のときは名前から改行を除く。`SEND_MAIL=0` のときは送らない。
const NOTIFY_APP: &str = r#"import os, smtplib
from http.server import BaseHTTPRequestHandler, HTTPServer

STRIP = os.environ.get("STRIP_NEWLINES") == "1"
SEND = os.environ.get("SEND_MAIL", "1") == "1"

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b"ok")

    def do_POST(self):
        name = self.rfile.read(int(self.headers.get("Content-Length", "0"))).decode()
        if STRIP:
            name = name.replace("\r", "").replace("\n", "")
        if SEND:
            message = (
                "From: notice@example.invalid\r\nTo: taro@example.invalid\r\n"
                f"Subject: changed by {name}\r\n\r\nYour setting was changed. EEL-BODY-MARK\r\n"
            )
            with smtplib.SMTP("mail", 1025, timeout=10) as smtp:
                smtp.sendmail("notice@example.invalid", ["taro@example.invalid"], message.encode())
        self.send_response(200); self.end_headers(); self.wfile.write(b"done")

HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#;

fn notify_trial(env: &[(&str, &str)]) -> (RunResult, ContainerPhase) {
    let (directory, root, _) = fixture();
    fs::write(root.join("notify.py"), NOTIFY_APP).unwrap();
    // 名前の後ろに、改行と Bcc のヘッダーを付けた入力。
    fs::write(
        root.join("input.txt"),
        "EEL-NAME\r\nBcc: evil@example.invalid",
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "notify"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let mut mail = nginx("mail", ServiceRole::Other);
    mail.image = MAILPIT.into();
    mail.expose = 1025;
    mail.ready = ReadyCheck::Tcp;
    mail.env
        .insert("MP_UI_BIND_ADDR".into(), "127.0.0.1:8025".into());
    mail.ready_timeout_ms = 60000;
    let mut app = nginx("app", ServiceRole::App);
    app.image = PYTHON.into();
    app.expose = 8080;
    app.command = vec!["python".into(), "/app/notify.py".into()];
    app.files = vec![FileMount {
        from: "notify.py".into(),
        to: "/app/notify.py".into(),
    }];
    app.env = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    app.start_after = vec!["mail".into()];
    app.ready_timeout_ms = 60000;
    let sent = |id: &str, expect, text: &str| {
        // 範囲は条件ごとに分ける（同じ範囲の条件が食い違うと、試行は「判定できない」になる）。
        let mut c = check(
            id,
            &format!("通知のメール（{id}）"),
            CheckMethod::SentMail,
            expect,
            text,
        );
        c.target = None;
        c
    };
    let mut recipe = recipe(
        &commit,
        vec![mail, app],
        TrialFault::Normal,
        vec![
            sent("one", Expectation::Equal, "count=1"),
            sent("to", Expectation::Contains, "to=taro@example.invalid"),
            sent("no-bcc", Expectation::NotContains, "header=bcc"),
            sent("body", Expectation::Contains, "body=EEL-BODY-MARK"),
        ],
    );
    recipe.containers.as_mut().unwrap().mail = Some(domaid::mail_sink::MailSink {
        service: "mail".into(),
    });
    recipe.http = Some(HttpOp {
        service: "app".into(),
        method: "POST".into(),
        path: "/notify".into(),
        body_file: Some("input.txt".into()),
        content_type: Some("text/plain".into()),
    });
    recipe.entrypoint = "/notify".into();
    recipe.timeout_ms = 60000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "設定を変えたとき、登録済みの宛先へ通知が1通届き、入力でヘッダーが増えない"
                .into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let phase = trace.containers.expect("containers");
    assert!(phase.leftovers.is_empty(), "{:?}", phase.leftovers);
    (result, phase)
}

// spec: 007-R10
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn sent_mail_is_read_from_the_mail_sink() {
    if !docker_available() {
        return;
    }
    // 改行を除く対象：通知が1通届き、ヘッダーは増えない。
    let (safe, phase) = notify_trial(&[("STRIP_NEWLINES", "1")]);
    let mail = phase.mail.expect("mail");
    assert!(mail.performed, "{}", mail.detail);
    assert_eq!(mail.count, Some(1));
    assert_eq!(mail.messages[0].recipients, vec!["taro@example.invalid"]);
    assert!(!mail.messages[0].header_names.contains(&"bcc".to_string()));
    assert_eq!(
        safe.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        safe.assessment.reason
    );
    // 記録に、本文と件名の値が無い。
    let recorded = serde_json::to_string(&mail).unwrap();
    assert!(!recorded.contains("Your setting") && !recorded.contains("EEL-NAME"));

    // 改行を除かない対象：入力で Bcc のヘッダーが増える。
    let (unsafe_run, phase) = notify_trial(&[]);
    let mail = phase.mail.expect("mail");
    assert_eq!(mail.count, Some(1));
    assert!(mail.messages[0].header_names.contains(&"bcc".to_string()));
    assert_eq!(
        unsafe_run.assessment.verdict,
        Verdict::NotSatisfied,
        "{} {:?}",
        unsafe_run.assessment.reason,
        mail
    );

    // 送らない対象：受け口は読めて0通。件数の条件を満たさないので「満たさない」。
    // 中身の条件は観測できなかった（満たしたことにはならない）。
    let (silent, phase) = notify_trial(&[("SEND_MAIL", "0")]);
    let mail = phase.mail.expect("mail");
    assert!(mail.performed && mail.count == Some(0));
    assert_eq!(silent.assessment.verdict, Verdict::NotSatisfied);
}

const TESTSSL: &str = "ghcr.io/testssl/testssl.sh:3.2@sha256:58f2a1aeca252dbc41b2cac0b04ddda1819ffcadbc60bc873f27b29eb61692dd";

/// 既存の TLS の検査の道具（testssl.sh）を、試験用ネットワークの中で1回動かし、その出力を判定条件にする。
/// `protocols` は、架空の対象（nginx）が受け付ける TLS の版。
fn tls_trial(protocols: &str) -> Option<(RunResult, ContainerPhase)> {
    let (directory, root, _) = fixture();
    // 試験の間だけ使う自己署名の証明書を、その場で作る（リポジトリには置かない）。
    let made = Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=web",
            "-keyout",
        ])
        .arg(root.join("key.pem"))
        .arg("-out")
        .arg(root.join("cert.pem"))
        .output();
    if !made.is_ok_and(|o| o.status.success()) {
        eprintln!("openssl が無いため、TLS の検査の試験を省略");
        return None;
    }
    fs::write(
        root.join("tls.conf"),
        format!(
            "server {{ listen 8443 ssl; ssl_certificate /tls/cert.pem; ssl_certificate_key /tls/key.pem; ssl_protocols {protocols}; location / {{ return 200 \"ok\"; }} }}\n"
        ),
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "tls"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let mount = |from: &str, to: &str| FileMount {
        from: from.into(),
        to: to.into(),
    };
    let mut secure = nginx("secure", ServiceRole::Other);
    secure.expose = 8443;
    secure.ready = ReadyCheck::Tcp;
    secure.files = vec![
        mount("cert.pem", "/tls/cert.pem"),
        mount("key.pem", "/tls/key.pem"),
        mount("tls.conf", "/etc/nginx/conf.d/tls.conf"),
    ];
    // 検査の道具。対象の準備ができてから1回動いて終わる。外部へは接続しない。
    let mut probe = nginx("tlsprobe", ServiceRole::Other);
    probe.image = TESTSSL.into();
    probe.expose = 0;
    probe.ready = ReadyCheck::Completed;
    probe.ready_timeout_ms = 180000;
    probe.start_after = vec!["secure".into()];
    probe.command = ["-p", "--quiet", "--color", "0", "secure:8443"]
        .map(String::from)
        .to_vec();
    let log = |id: &str, expect, text: &str| {
        let mut c = check(
            id,
            &format!("TLS の版（{id}）"),
            CheckMethod::ContainerLog,
            expect,
            text,
        );
        c.target = Some("tlsprobe".into());
        c
    };
    let mut recipe = recipe(
        &commit,
        vec![nginx("web", ServiceRole::App), secure, probe],
        TrialFault::Normal,
        vec![
            // 道具が動いて TLS1.3 を確かめたことと、TLS1.2 を受け付けないこと。
            log("tls13", Expectation::Contains, "TLS 1.3    offered"),
            log("no-tls12", Expectation::NotContains, "TLS 1.2    offered"),
        ],
    );
    recipe.timeout_ms = 60000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "TLS のプロトコルバージョンを TLS1.3 以上に限定する".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let phase = trace.containers.expect("containers");
    assert!(phase.leftovers.is_empty(), "{:?}", phase.leftovers);
    Some((result, phase))
}

// spec: 007-R13
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn an_existing_tls_tool_runs_inside_the_trial_network_and_its_output_is_judged() {
    if !docker_available() {
        return;
    }
    let Some((only13, _)) = tls_trial("TLSv1.3") else {
        return;
    };
    assert_eq!(
        only13.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        only13.assessment.reason
    );
    let (with12, _) = tls_trial("TLSv1.2 TLSv1.3").expect("openssl");
    assert_eq!(
        with12.assessment.verdict,
        Verdict::NotSatisfied,
        "{}",
        with12.assessment.reason
    );
}

fn sample_recipe(text: &str, expect: Expectation, sample: Option<SessionSampleSetting>) -> Recipe {
    let mut recipe = recipe(
        &"0".repeat(40),
        vec![nginx("web", ServiceRole::App)],
        TrialFault::Normal,
        vec![check(
            "sid",
            "セッションID",
            CheckMethod::SessionIdRandomness,
            expect,
            text,
        )],
    );
    recipe.trial.as_mut().expect("試験").checks[0].target = None;
    recipe.containers.as_mut().expect("コンテナ").session_sample = sample;
    recipe
}

type SessionSampleSetting = domaid::session_sample::SessionSample;

fn sample_setting(service: &str, cookie: &str, count: u32) -> SessionSampleSetting {
    SessionSampleSetting {
        request: HttpOp {
            service: service.into(),
            method: "POST".into(),
            path: "/login".into(),
            body_file: None,
            content_type: None,
        },
        cookie: cookie.into(),
        count,
    }
}

// spec: 007-V16
#[test]
fn a_session_id_condition_must_have_a_known_form() {
    let ok = || Some(sample_setting("web", "session", 1000));
    for text in ["collected>=1000", "duplicates=0", "entropy_bits>=64"] {
        validate_recipe(&sample_recipe(text, Expectation::Equal, ok()))
            .unwrap_or_else(|e| panic!("{text}: {e}"));
    }
    for (text, expect) in [
        ("entropy=64", Expectation::Equal),
        ("entropy_bits>=x", Expectation::Equal),
        ("duplicates>=0", Expectation::Equal),
        ("duplicates=", Expectation::Equal),
        ("duplicates=0", Expectation::Contains),
    ] {
        assert!(
            validate_recipe(&sample_recipe(text, expect, ok())).is_err(),
            "{text}"
        );
    }
}

// spec: 007-V17
#[test]
fn a_session_id_condition_needs_a_valid_sample_setting() {
    let error = validate_recipe(&sample_recipe("duplicates=0", Expectation::Equal, None))
        .unwrap_err()
        .to_string();
    assert!(error.contains("session_sample"), "{error}");
    for setting in [
        sample_setting("absent", "session", 1000),
        sample_setting("web", "session", 99),
        sample_setting("web", "session", 2001),
        sample_setting("web", "", 1000),
        sample_setting("web", "a b", 1000),
    ] {
        assert!(
            validate_recipe(&sample_recipe(
                "duplicates=0",
                Expectation::Equal,
                Some(setting.clone())
            ))
            .is_err(),
            "{setting:?}"
        );
    }
    // 本文ファイルが固定版の外を指す。
    let mut outside = sample_setting("web", "session", 1000);
    outside.request.body_file = Some("../../etc/passwd".into());
    assert!(
        validate_recipe(&sample_recipe(
            "duplicates=0",
            Expectation::Equal,
            Some(outside)
        ))
        .is_err()
    );
    // TLS の待ち受け。
    let mut tls = sample_recipe(
        "duplicates=0",
        Expectation::Equal,
        Some(sample_setting("web", "session", 1000)),
    );
    tls.containers.as_mut().unwrap().services[0].ready = ReadyCheck::Http {
        path: "/".into(),
        tls: true,
    };
    let error = validate_recipe(&tls).unwrap_err().to_string();
    assert!(error.contains("平文"), "{error}");
}

// spec: 007-D05
#[test]
fn container_settings_without_a_session_sample_keep_their_shape() {
    let recipe = sample_recipe("duplicates=0", Expectation::Equal, None);
    let saved = serde_json::to_string(recipe.containers.as_ref().unwrap()).unwrap();
    assert!(!saved.contains("session_sample"), "{saved}");
}

/// 架空の対象。POST /login のたびにセッションの Cookie を出す。`SEQUENTIAL=1` のときは連番、
/// それ以外は乱数（secrets）で作る。
const SESSION_APP: &str = r#"import os, secrets
from http.server import BaseHTTPRequestHandler, HTTPServer

SEQUENTIAL = os.environ.get("SEQUENTIAL") == "1"
counter = 0

class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b"ok")

    def do_POST(self):
        global counter
        counter += 1
        value = f"sess-{counter:06}" if SEQUENTIAL else secrets.token_hex(16)
        self.send_response(200)
        self.send_header("Set-Cookie", f"theme=eel-test; Path=/")
        self.send_header("Set-Cookie", f"session={value}; HttpOnly; Path=/")
        self.end_headers(); self.wfile.write(b"logged in")

HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#;

fn session_trial(sequential: bool) -> (RunResult, ContainerPhase) {
    let (directory, root, _) = fixture();
    fs::write(root.join("session.py"), SESSION_APP).unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "session"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let mut app = nginx("app", ServiceRole::App);
    app.image = PYTHON.into();
    app.expose = 8080;
    app.command = vec!["python".into(), "/app/session.py".into()];
    app.files = vec![FileMount {
        from: "session.py".into(),
        to: "/app/session.py".into(),
    }];
    if sequential {
        app.env.insert("SEQUENTIAL".into(), "1".into());
    }
    app.ready_timeout_ms = 60000;
    let stat = |id: &str, text: &str| {
        let mut c = check(
            id,
            &format!("セッションID（{id}）"),
            CheckMethod::SessionIdRandomness,
            Expectation::Equal,
            text,
        );
        c.target = None;
        c
    };
    let mut recipe = recipe(
        &commit,
        vec![app],
        TrialFault::Normal,
        vec![
            stat("collected", "collected>=1000"),
            stat("unique", "duplicates=0"),
            stat("entropy", "entropy_bits>=64"),
        ],
    );
    recipe.containers.as_mut().unwrap().session_sample =
        Some(sample_setting("app", "session", 1000));
    recipe.timeout_ms = 60000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "セッションIDを推測が困難なものにする".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let recorded = fs::read_to_string(result.directory.join("execution.json")).unwrap();
    let trace: ExecutionTrace = serde_json::from_str(&recorded).unwrap();
    let phase = trace.containers.expect("containers");
    assert!(phase.leftovers.is_empty(), "{:?}", phase.leftovers);
    // 記録に、連番の値が残らない。
    assert!(
        !recorded.contains("sess-000"),
        "セッションIDの値が記録に残っている"
    );
    (result, phase)
}

// spec: 007-R16
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn session_ids_are_sampled_and_judged_by_statistics() {
    if !docker_available() {
        return;
    }
    let (random, phase) = session_trial(false);
    let sample = phase.session_sample.expect("標本");
    assert_eq!(
        (sample.collected, sample.duplicates),
        (1000, 0),
        "{}",
        sample.detail
    );
    assert_eq!(
        random.assessment.verdict,
        Verdict::Satisfied,
        "{} {:?}",
        random.assessment.reason,
        sample
    );
    let (sequential, phase) = session_trial(true);
    let sample = phase.session_sample.expect("標本");
    assert!(sample.entropy_bits < 64.0, "{sample:?}");
    assert_eq!(sequential.assessment.verdict, Verdict::NotSatisfied);
}

const CURL: &str = "curlimages/curl:8.11.1@sha256:c1fe1679c34d9784c1b0d1e5f62ac0a79fca01fb6377cdd33e90473c6f9f9a69";

/// 既存の HTTP の道具（curl）を試験用ネットワークの中で1回動かし、クライアント証明書の無い接続と
/// ある接続の結果を出力させて、相互認証を判定条件にする。`verify_client` は架空の対象（nginx）の
/// `ssl_verify_client` の値（`on`・`optional`・`off`）。
fn mutual_tls_trial(verify_client: &str) -> Option<(RunResult, ContainerPhase)> {
    let (directory, root, _) = fixture();
    // 試験の間だけ使う、架空の認証局・対象の証明書・クライアントの証明書を、その場で作る（リポジトリには置かない）。
    let openssl = |args: &[&str]| {
        Command::new("openssl")
            .current_dir(&root)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let made = openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=eel-test-ca",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
    ]) && openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=secure",
        "-addext",
        "subjectAltName=DNS:secure",
        "-keyout",
        "key.pem",
        "-out",
        "cert.pem",
    ]) && openssl(&[
        "req",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=eel-test-client",
        "-keyout",
        "client.key",
        "-out",
        "client.csr",
    ]) && openssl(&[
        "x509",
        "-req",
        "-in",
        "client.csr",
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-days",
        "1",
        "-out",
        "client.pem",
    ]);
    if !made {
        eprintln!("openssl が無いため、相互認証の試験を省略");
        return None;
    }
    // 道具のコンテナは root でない利用者で動くので、架空の鍵を読めるようにする。
    for name in ["key.pem", "client.key"] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::write(
        root.join("tls.conf"),
        format!(
            "server {{ listen 8443 ssl; ssl_certificate /tls/cert.pem; ssl_certificate_key /tls/key.pem; ssl_protocols TLSv1.3; ssl_client_certificate /tls/ca.pem; ssl_verify_client {verify_client}; location / {{ return 200 \"ok\"; }} }}\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("probe.conf"),
        concat!(
            "silent\nlocation\ncacert = /probe/server.pem\noutput = /dev/null\n",
            "write-out = \"without-client-certificate status=%{http_code}\\n\"\n",
            "url = https://secure:8443/\nnext\n",
            "silent\nlocation\ncacert = /probe/server.pem\noutput = /dev/null\n",
            "cert = /probe/client.pem\nkey = /probe/client.key\n",
            "write-out = \"with-client-certificate status=%{http_code}\\n\"\n",
            "url = https://secure:8443/\n",
        ),
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "mtls"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let mount = |from: &str, to: &str| FileMount {
        from: from.into(),
        to: to.into(),
    };
    let mut secure = nginx("secure", ServiceRole::Other);
    secure.expose = 8443;
    secure.ready = ReadyCheck::Tcp;
    secure.files = vec![
        mount("ca.pem", "/tls/ca.pem"),
        mount("cert.pem", "/tls/cert.pem"),
        mount("key.pem", "/tls/key.pem"),
        mount("tls.conf", "/etc/nginx/conf.d/tls.conf"),
    ];
    // 道具。対象の証明書を確かめたうえで、証明書なし・ありの順に1回ずつ接続し、応答の状態を出力する。
    // 接続が TLS の段階で断られたときの状態は 000。リダイレクトは追う（ログインの画面への移動を受け付けとみなさないため）。
    let mut probe = nginx("mtlsprobe", ServiceRole::Other);
    probe.image = CURL.into();
    probe.expose = 0;
    probe.ready = ReadyCheck::Completed;
    probe.ready_timeout_ms = 60000;
    probe.start_after = vec!["secure".into()];
    probe.files = vec![
        mount("cert.pem", "/probe/server.pem"),
        mount("client.pem", "/probe/client.pem"),
        mount("client.key", "/probe/client.key"),
    ];
    // 引数の数には上限（16）があるので、道具の設定はファイルに書いて渡す（curl の `--config`）。
    probe.files.push(mount("probe.conf", "/probe/probe.conf"));
    probe.command = ["--config", "/probe/probe.conf"].map(String::from).to_vec();
    let log = |id: &str, expect, text: &str| {
        let mut c = check(
            id,
            &format!("相互認証（{id}）"),
            CheckMethod::ContainerLog,
            expect,
            text,
        );
        c.target = Some("mtlsprobe".into());
        c
    };
    let mut recipe = recipe(
        &commit,
        vec![nginx("web", ServiceRole::App), secure, probe],
        TrialFault::Normal,
        vec![
            // 道具が動き、正しい証明書どうしでは接続できたこと（道具が動かなかった試行を合格にしないため）。
            log(
                "with-cert",
                Expectation::Contains,
                "with-client-certificate status=200",
            ),
            // 証明書の無い接続が、TLS の段階でも HTTP の段階でも受け付けられないこと（2xx を返さない）。
            log(
                "without-cert",
                Expectation::NotContains,
                "without-client-certificate status=2",
            ),
        ],
    );
    recipe.timeout_ms = 60000;
    let result = execute(
        &root,
        &directory.join("runs"),
        recipe,
        Condition {
            id: "web".into(),
            version: 1,
            text: "正当な通信の相手であることを確認するための相互認証を行う".into(),
            origin: "試験".into(),
            kind: ConditionKind::Custom,
        },
        None,
    )
    .unwrap();
    let trace: ExecutionTrace =
        serde_json::from_str(&fs::read_to_string(result.directory.join("execution.json")).unwrap())
            .unwrap();
    let phase = trace.containers.expect("containers");
    assert!(phase.leftovers.is_empty(), "{:?}", phase.leftovers);
    Some((result, phase))
}

// spec: 007-R14
#[test]
#[ignore = "Dockerと固定イメージを使うため、手動・週次の統合試験で実行"]
fn mutual_tls_is_judged_by_connecting_with_and_without_a_client_certificate() {
    if !docker_available() {
        return;
    }
    let Some((required, _)) = mutual_tls_trial("on") else {
        return;
    };
    assert_eq!(
        required.assessment.verdict,
        Verdict::Satisfied,
        "{}",
        required.assessment.reason
    );
    // 証明書を求めるが無くても受け付ける対象と、求めない対象は「満たさない」。
    for mode in ["optional", "off"] {
        let (run, _) = mutual_tls_trial(mode).expect("openssl");
        assert_eq!(
            run.assessment.verdict,
            Verdict::NotSatisfied,
            "{mode}: {}",
            run.assessment.reason
        );
    }
}
