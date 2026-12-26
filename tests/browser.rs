use domaid::{
    browser::{BrowserSpec, DatabaseRead, ResponseRecord, evaluate, query, validate},
    container::{ContainerPhase, ContainerSpec},
    trial::{CheckMethod, Expectation, Observed, TrialCheck},
};
use serde_json::json;

fn spec() -> BrowserSpec {
    serde_json::from_value(json!({
        "service":"web","tls":false,"start_path":"/","expected_version":"151.0.7922.34",
        "preparation":[{"id":"username","action":"fill","target":{"locator":{"by":"label","text":"利用者"}},"value":{"source":"secret","key":"username"}}],
        "actions":[{"id":"message","action":"read_text","target":{"locator":{"by":"role","role":"heading","name":"完了"}}}],
        "responses":[{"id":"save","method":"POST","path":"/save","contains":"saved"}],
        "database":[{"id":"row","service":"db","database":"trial","table":"patient","match_column":"name","columns":["name"]}]
    })).unwrap()
}
fn containers() -> ContainerSpec {
    serde_json::from_value(json!({"services":(["web","db"].map(|name| json!({"name":name,"image":format!("example@sha256:{}","a".repeat(64)),"role":if name=="db"{"database"}else{"app"},"expose":80,"env":{},"volumes":[],"command":[],"ready":"tcp","ready_timeout_ms":1000})))})).unwrap()
}
fn phase() -> ContainerPhase {
    serde_json::from_value(json!({"engine":"test","network":"test","volumes":[],"services":[],"leftovers":[],"database_query":null,"http":null,"detail":"合成の記録",
        "browser":{"schema_version":1,"run_id":"test","version":"151.0.7922.34","prepared":true,"completed":false,"steps":[{"id":"message","phase":"action","completed":true,"text":"完了","screenshot":null,"detail":"合成"}],"responses":[],"blocked_requests":0,"detail":"合成"},
        "database_reads":[]
    })).unwrap()
}
fn check(method: CheckMethod, expect: Expectation, target: &str) -> TrialCheck {
    TrialCheck {
        id: "test".into(),
        scope: "保存".into(),
        method,
        expect,
        text: Some("test".into()),
        target: Some(target.into()),
        relation: None,
    }
}
#[test]
fn validates_declarative_steps_and_rejects_remote_navigation_and_sql_identifiers() {
    let original = spec();
    let containers = containers();
    validate(&original, &containers).unwrap();
    let mut invalid = original.clone();
    invalid.start_path = "https://example.invalid/".into();
    assert!(validate(&invalid, &containers).is_err());
    invalid = original.clone();
    invalid.actions[0].id = "username".into();
    assert!(validate(&invalid, &containers).is_err());
    invalid = original.clone();
    invalid.database[0].table = "patient`; DROP TABLE patient;--".into();
    assert!(validate(&invalid, &containers).is_err());
    let sql = query(
        Default::default(),
        &original.database[0],
        "x'; DELETE FROM patient; --",
    );
    assert!(!sql.contains("DELETE"));
    assert!(sql.contains("CONVERT(0x"));
}
#[test]
fn schema_is_accepted_only_for_postgres_and_keeps_the_saved_form_without_it() {
    let original = spec();
    let mut mariadb = containers();
    // 指定しない設定の保存形は変わらない。
    assert!(
        !serde_json::to_string(&original.database[0])
            .unwrap()
            .contains("schema")
    );
    let mut with_schema = original.clone();
    with_schema.database[0].schema = Some("clinic".into());
    // MariaDBでは `database` がスキーマにあたるので、指定を拒否する。
    let error = validate(&with_schema, &mariadb).unwrap_err().to_string();
    assert!(error.contains("PostgreSQL"), "{error}");
    mariadb.services[1].engine = domaid::database::DatabaseEngine::Postgres;
    let postgres = mariadb;
    validate(&with_schema, &postgres).unwrap();
    let sql = query(
        domaid::database::DatabaseEngine::Postgres,
        &with_schema.database[0],
        "x",
    );
    assert!(sql.contains("FROM \"clinic\".\"patient\""), "{sql}");
    with_schema.database[0].schema = Some("clinic\".\"x".into());
    assert!(validate(&with_schema, &postgres).is_err());
    // 保存した形から読み直せる。
    with_schema.database[0].schema = Some("clinic".into());
    let saved = serde_json::to_string(&with_schema).unwrap();
    let read: BrowserSpec = serde_json::from_str(&saved).unwrap();
    assert_eq!(read.database[0].schema.as_deref(), Some("clinic"));
}
#[test]
fn response_wait_requires_a_click_and_registered_watch() {
    let mut value = serde_json::to_value(spec()).unwrap();
    value["actions"][0] = json!({"id":"send","action":"click","target":{"locator":{"by":"css","selector":"#send"}},"wait_response":"save"});
    let valid: BrowserSpec = serde_json::from_value(value.clone()).unwrap();
    validate(&valid, &containers()).unwrap();
    value["actions"][0]["wait_response"] = json!("unknown");
    let invalid: BrowserSpec = serde_json::from_value(value.clone()).unwrap();
    assert!(validate(&invalid, &containers()).is_err());
    value["actions"][0] = json!({"id":"show","action":"read_text","target":{"locator":{"by":"css","selector":"#message"}},"wait_response":"save"});
    let invalid: BrowserSpec = serde_json::from_value(value).unwrap();
    assert!(validate(&invalid, &containers()).is_err());
}

#[test]
fn absent_and_failed_reads_do_not_pass_negative_expectations() {
    let mut p = phase();
    for method in [
        CheckMethod::BrowserText,
        CheckMethod::BrowserResponse,
        CheckMethod::DatabaseRows,
    ] {
        assert_eq!(
            evaluate(
                &check(method, Expectation::NotContains, "missing"),
                Some(&p),
                "test"
            )
            .0,
            Observed::NotObserved
        );
    }
    p.database_reads.push(DatabaseRead {
        id: "row".into(),
        performed: true,
        exit_code: Some(1),
        text: "".into(),
        detail: "読取失敗".into(),
    });
    assert_eq!(
        evaluate(
            &check(CheckMethod::DatabaseRows, Expectation::NotContains, "row"),
            Some(&p),
            "test"
        )
        .0,
        Observed::NotObserved
    );
    p.database_reads[0].exit_code = Some(0);
    assert_eq!(
        evaluate(
            &check(CheckMethod::DatabaseRows, Expectation::NotContains, "row"),
            Some(&p),
            "test"
        )
        .0,
        Observed::Pass
    );
}

#[test]
fn database_relation_distinguishes_matches_mismatches_and_missing_observations() {
    let relation: TrialCheck = serde_json::from_value(json!({
        "id":"identity", "scope":"患者との対応", "method":"database_relation", "expect":"equal",
        "relation":{"left":"patient", "left_column":1, "right":"soap", "right_column":1}
    }))
    .unwrap();
    let mut p = phase();
    let read = |id: &str, text: &str| DatabaseRead {
        id: id.into(),
        performed: true,
        exit_code: Some(0),
        text: text.into(),
        detail: String::new(),
    };
    p.database_reads = vec![read("patient", "patient\t42\n"), read("soap", "soap\t42\n")];
    assert_eq!(evaluate(&relation, Some(&p), "").0, Observed::Pass);
    p.database_reads[1].text = "soap\t43\n".into();
    assert_eq!(evaluate(&relation, Some(&p), "").0, Observed::Fail);
    p.database_reads[1].text.clear();
    assert_eq!(evaluate(&relation, Some(&p), "").0, Observed::Fail);
    p.database_reads[1].exit_code = Some(1);
    assert_eq!(evaluate(&relation, Some(&p), "").0, Observed::NotObserved);
    p.database_reads[1].exit_code = Some(0);
    for text in ["soap\tNULL\n", "soap\t42\nsoap\t42\n", "soap\n"] {
        p.database_reads[1].text = text.into();
        assert_eq!(evaluate(&relation, Some(&p), "").0, Observed::NotObserved);
    }
}
#[test]
fn display_does_not_establish_database_success_and_mixed_http_responses_are_unknown() {
    let mut p = phase();
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserText, Expectation::Contains, "message"),
            Some(&p),
            "完了"
        )
        .0,
        Observed::Pass
    );
    assert_eq!(
        evaluate(
            &check(CheckMethod::DatabaseRows, Expectation::Contains, "row"),
            Some(&p),
            "完了"
        )
        .0,
        Observed::NotObserved
    );
    let browser = p.browser.as_mut().unwrap();
    browser.responses = vec![
        ResponseRecord {
            payload_sha256: None,
            headers: None,
            headers_truncated: vec![],
            watch: "save".into(),
            method: "POST".into(),
            path: "/save".into(),
            status: 200,
            body_match: Some(true),
            request_step: Some("message".into()),
        },
        ResponseRecord {
            payload_sha256: None,
            headers: None,
            headers_truncated: vec![],
            watch: "save".into(),
            method: "POST".into(),
            path: "/save".into(),
            status: 500,
            body_match: None,
            request_step: Some("message".into()),
        },
    ];
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserResponse, Expectation::Contains, "save"),
            Some(&p),
            "status=200"
        )
        .0,
        Observed::NotObserved
    );
    p.browser.as_mut().unwrap().responses.truncate(1);
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserResponse, Expectation::Contains, "save"),
            Some(&p),
            "status=200"
        )
        .0,
        Observed::Pass
    );
    p.browser.as_mut().unwrap().response_limit = true;
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserResponse, Expectation::Contains, "save"),
            Some(&p),
            "status=200"
        )
        .0,
        Observed::NotObserved
    );
    p.browser.as_mut().unwrap().response_limit = false;
    p.browser.as_mut().unwrap().responses[0].request_step = Some("username".into());
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserResponse, Expectation::Contains, "save"),
            Some(&p),
            "status=200"
        )
        .0,
        Observed::NotObserved
    );
}

#[test]
fn validates_the_pinned_openemr_recipe_without_running_it() {
    let recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openemr-browser/recipe.json"
    ))
    .unwrap();
    domaid::execution::validate_recipe(&recipe).unwrap();
    assert_eq!(recipe.browser.as_ref().unwrap().database.len(), 2);
}

#[test]
fn validates_the_pinned_openmrs_recipe_without_running_it() {
    let recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openmrs-browser/register-recipe.json"
    ))
    .unwrap();
    domaid::execution::validate_recipe(&recipe).unwrap();
    let services = &recipe.containers.as_ref().unwrap().services;
    assert_eq!(services.len(), 4);
    // 初回の起動でDBのスキーマを作るバックエンドは、5分では準備できない。
    let backend = services.iter().find(|s| s.name == "backend").unwrap();
    assert!(backend.ready_timeout_ms > 300_000);
    assert!(backend.ready_timeout_ms <= domaid::container::MAX_READY_MS);
}

#[test]
fn validates_the_pinned_openelis_recipe_without_running_it() {
    let recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openelis-browser/register-recipe.json"
    ))
    .unwrap();
    domaid::execution::validate_recipe(&recipe).unwrap();
    let services = &recipe.containers.as_ref().unwrap().services;
    assert_eq!(services.len(), 5);
    // 入口は、アプリの準備ができてから起動する。表は public 以外のスキーマにある。
    let proxy = services.iter().find(|s| s.name == "proxy").unwrap();
    assert!(proxy.start_after.iter().any(|name| name == "oe"));
    // 配布物の設定ファイル、ホスト名、1回動いて終わるコンテナを、そのまま使う。
    assert_eq!(proxy.files[0].from, "configs/nginx/nginx.conf");
    let oe = services.iter().find(|s| s.name == "oe").unwrap();
    assert_eq!(oe.aliases, ["oe.openelis.org"]);
    assert_eq!(oe.files[0].to, "/run/secrets/common.properties");
    let certs = services.iter().find(|s| s.name == "certs").unwrap();
    assert_eq!(certs.ready, domaid::container::ReadyCheck::Completed);
    let probe = &recipe.browser.as_ref().unwrap().database[0];
    assert_eq!(probe.schema.as_deref(), Some("clinlims"));
}

#[test]
fn validates_the_recipe_made_from_recorded_operations_on_openelis() {
    let recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openelis-browser/recorded-recipe.json"
    ))
    .unwrap();
    domaid::execution::validate_recipe(&recipe).unwrap();
    let browser = recipe.browser.as_ref().unwrap();
    let provenance = browser.provenance.as_ref().unwrap();
    // 手で書いた手順は、結果を読む1つだけ。ほかの手順と、待つ応答の観測先には、記録の出所が付いている。
    let steps: Vec<_> = browser.preparation.iter().chain(&browser.actions).collect();
    let handwritten: Vec<_> = steps
        .iter()
        .filter(|s| !provenance.steps.contains_key(&s.id))
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(handwritten, ["search-result"]);
    assert_eq!(steps.len(), 16);
    assert!(
        browser
            .responses
            .iter()
            .all(|w| provenance.responses.contains_key(&w.id))
    );
    assert_eq!(recipe.trial.as_ref().unwrap().checks.len(), 1);
}

#[test]
fn relation_requires_existing_distinct_probes_and_columns() {
    let mut recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openemr-browser/soap-recipe.json"
    ))
    .unwrap();
    domaid::execution::validate_recipe(&recipe).unwrap();
    let check = recipe
        .trial
        .as_mut()
        .unwrap()
        .checks
        .iter_mut()
        .find(|c| c.method == CheckMethod::DatabaseRelation)
        .unwrap();
    check.relation.as_mut().unwrap().right_column = 100;
    assert!(domaid::execution::validate_recipe(&recipe).is_err());
}

#[test]
fn relation_can_compare_recorded_before_and_after_values() {
    let mut check: TrialCheck = serde_json::from_value(json!({
        "id":"unchanged", "scope":"既存の記録", "method":"database_relation", "expect":"equal",
        "relation":{"left":"b", "left_column":0, "left_before":true, "right":"b", "right_column":0}
    }))
    .unwrap();
    let mut p = phase();
    let read = |text: &str| DatabaseRead {
        id: "b".into(),
        performed: true,
        exit_code: Some(0),
        text: text.into(),
        detail: String::new(),
    };
    p.database_reads_before.push(read("old\n"));
    p.database_reads.push(read("old\n"));
    assert_eq!(evaluate(&check, Some(&p), "").0, Observed::Pass);
    p.database_reads[0].text = "new\n".into();
    assert_eq!(evaluate(&check, Some(&p), "").0, Observed::Fail);
    check.expect = Expectation::NotEqual;
    assert_eq!(evaluate(&check, Some(&p), "").0, Observed::Pass);
    p.database_reads_before.clear();
    assert_eq!(evaluate(&check, Some(&p), "").0, Observed::NotObserved);
}

#[test]
fn dismissal_is_preparation_only_and_validates_both_targets() {
    let dismissal = json!({
        "id":"dismiss-notice", "action":"dismiss",
        "target":{"locator":{"by":"css","selector":"#notice button"}},
        "content":{"locator":{"by":"css","selector":"#notice"}}
    });
    let mut valid = spec();
    valid
        .preparation
        .push(serde_json::from_value(dismissal.clone()).unwrap());
    validate(&valid, &containers()).unwrap();

    let mut action_only = spec();
    action_only
        .actions
        .push(serde_json::from_value(dismissal.clone()).unwrap());
    assert!(validate(&action_only, &containers()).is_err());

    let mut invalid = dismissal;
    invalid["content"]["locator"]["selector"] = json!("");
    let mut bad = spec();
    bad.preparation
        .push(serde_json::from_value(invalid).unwrap());
    assert!(validate(&bad, &containers()).is_err());
}

#[test]
fn unknown_response_body_never_passes_negative_body_check_and_expressions_are_validated() {
    let mut p = phase();
    p.browser.as_mut().unwrap().responses.push(ResponseRecord {
        payload_sha256: None,
        headers: None,
        headers_truncated: vec![],
        watch: "save".into(),
        method: "POST".into(),
        path: "/save".into(),
        status: 200,
        body_match: None,
        request_step: Some("message".into()),
    });
    assert_eq!(
        evaluate(
            &check(
                CheckMethod::BrowserResponse,
                Expectation::NotContains,
                "save"
            ),
            Some(&p),
            "body_match=true"
        )
        .0,
        Observed::NotObserved
    );
    let mut recipe: domaid::execution::Recipe = serde_json::from_str(include_str!(
        "../examples/medical/openemr-browser/recipe.json"
    ))
    .unwrap();
    recipe.trial.as_mut().unwrap().checks[1].text = Some("false".into());
    assert!(domaid::execution::validate_recipe(&recipe).is_err());
}

#[test]
fn missing_pixels_or_payload_hashes_do_not_satisfy_negative_expectations() {
    let mut p = phase();
    assert_eq!(
        evaluate(
            &check(
                CheckMethod::BrowserCanvas,
                Expectation::NotContains,
                "message"
            ),
            Some(&p),
            "variation=true"
        )
        .0,
        Observed::NotObserved
    );
    p.browser.as_mut().unwrap().steps[0].canvas=Some(serde_json::from_value(json!({"width":64,"height":64,"levels":1,"non_black_pixels":0,"rgba_sha256":"synthetic","variation":false})).unwrap());
    assert_eq!(
        evaluate(
            &check(CheckMethod::BrowserCanvas, Expectation::Contains, "message"),
            Some(&p),
            "variation=true"
        )
        .0,
        Observed::Fail
    );
    p.http_reads.push(serde_json::from_value(json!({"id":"direct","performed":true,"status":503,"content_type":"text/html","bytes":null,"sha256":null,"detail":"frame未読"})).unwrap());
    assert_eq!(
        evaluate(
            &check(CheckMethod::ServerHttp, Expectation::Contains, "direct"),
            Some(&p),
            "status=200"
        )
        .0,
        Observed::Fail
    );
    assert_eq!(
        evaluate(
            &check(CheckMethod::ServerHttp, Expectation::NotContains, "direct"),
            Some(&p),
            "sha256=missing"
        )
        .0,
        Observed::NotObserved
    );
    p.browser.as_mut().unwrap().responses.push(ResponseRecord {
        watch: "save".into(),
        method: "POST".into(),
        path: "/save".into(),
        status: 503,
        body_match: None,
        request_step: Some("message".into()),
        payload_sha256: None,
        headers: None,
        headers_truncated: vec![],
    });
    assert_eq!(
        evaluate(
            &check(
                CheckMethod::BrowserResponse,
                Expectation::NotContains,
                "save"
            ),
            Some(&p),
            "sha256=missing"
        )
        .0,
        Observed::NotObserved
    );
}

#[test]
fn rejection_requires_the_declared_action_response_and_a_complete_record() {
    use domaid::browser::{RejectionWatch, rejection_observed};
    let mut s = spec();
    s.rejection = Some(RejectionWatch {
        watch: "save".into(),
        status: 503,
    });
    let mut p = phase();
    let report = p.browser.as_mut().unwrap();
    assert!(!rejection_observed(&s, report));
    report.responses.push(ResponseRecord {
        watch: "save".into(),
        method: "POST".into(),
        path: "/save".into(),
        status: 503,
        body_match: None,
        request_step: Some("message".into()),
        payload_sha256: None,
        headers: None,
        headers_truncated: vec![],
    });
    assert!(rejection_observed(&s, report));
    report.responses[0].request_step = Some("username".into());
    assert!(!rejection_observed(&s, report));
    report.responses[0].request_step = Some("message".into());
    report.response_limit = true;
    assert!(!rejection_observed(&s, report));
}

fn with_browser(edit: impl FnOnce(&mut serde_json::Value)) -> ContainerPhase {
    let mut value = serde_json::to_value(phase()).unwrap();
    edit(&mut value["browser"]);
    serde_json::from_value(value).unwrap()
}

#[test]
fn an_attribute_is_judged_only_when_the_element_was_read() {
    use CheckMethod::BrowserAttribute as Attribute;
    let observe = |p: &ContainerPhase, expect, text: &str| {
        evaluate(&check(Attribute, expect, "kind"), Some(p), text).0
    };
    let read = |attribute: serde_json::Value| {
        with_browser(|b| {
            b["steps"] = json!([{"id":"kind","phase":"action","completed":true,"text":null,
                "screenshot":null,"detail":"合成","attribute":attribute}]);
        })
    };
    let password = read(json!({"present":true,"value":"password"}));
    assert_eq!(
        observe(&password, Expectation::Equal, "password"),
        Observed::Pass
    );
    assert_eq!(
        observe(&password, Expectation::Equal, "pass"),
        Observed::Fail
    );
    assert_eq!(
        observe(&password, Expectation::Contains, "pass"),
        Observed::Pass
    );
    assert_eq!(
        observe(&password, Expectation::NotEqual, "text"),
        Observed::Pass
    );
    assert_eq!(
        observe(&password, Expectation::NotContains, "word"),
        Observed::Fail
    );

    // 要素はあるが属性がない場合は、観測した結果として扱う。
    let absent = read(json!({"present":false,"value":null}));
    assert_eq!(observe(&absent, Expectation::Equal, "off"), Observed::Fail);
    assert_eq!(
        observe(&absent, Expectation::Contains, "off"),
        Observed::Fail
    );
    assert_eq!(
        observe(&absent, Expectation::NotEqual, "on"),
        Observed::Pass
    );
    assert_eq!(
        observe(&absent, Expectation::NotContains, "on"),
        Observed::Pass
    );

    // 手順が未完了、準備の段階の手順、属性を読んでいない手順は、否定の条件も満たさない。
    let incomplete = with_browser(|b| {
        b["steps"] = json!([{"id":"kind","phase":"action","completed":false,"text":null,
            "screenshot":null,"detail":"合成"}]);
    });
    let preparation = with_browser(|b| {
        b["steps"] = json!([{"id":"kind","phase":"preparation","completed":true,"text":null,
            "screenshot":null,"detail":"合成","attribute":{"present":true,"value":"password"}}]);
    });
    let unread = with_browser(|b| {
        b["steps"] = json!([{"id":"kind","phase":"action","completed":true,"text":"x",
            "screenshot":null,"detail":"合成"}]);
    });
    for p in [&incomplete, &preparation, &unread] {
        assert_eq!(
            observe(p, Expectation::NotEqual, "on"),
            Observed::NotObserved
        );
        assert_eq!(
            observe(p, Expectation::Equal, "password"),
            Observed::NotObserved
        );
    }
    assert_eq!(
        evaluate(
            &check(Attribute, Expectation::Equal, "kind"),
            None,
            "password"
        )
        .0,
        Observed::NotObserved
    );
}

#[test]
fn a_header_is_judged_only_from_recorded_action_responses() {
    use CheckMethod::BrowserHeader as Header;
    let observe = |p: &ContainerPhase, expect, text: &str| {
        evaluate(&check(Header, expect, "save"), Some(p), text).0
    };
    let response = |headers: serde_json::Value| {
        json!({"watch":"save","method":"POST","path":"/save","status":200,"body_match":null,
            "request_step":"message","payload_sha256":null,"headers":headers})
    };
    let stored = with_browser(|b| {
        b["responses"] = json!([response(json!({"cache-control":"no-store, private"}))]);
    });
    assert_eq!(
        observe(&stored, Expectation::Contains, "Cache-Control: no-store"),
        Observed::Pass
    );
    assert_eq!(
        observe(&stored, Expectation::Contains, "cache-control: public"),
        Observed::Fail
    );
    assert_eq!(
        observe(&stored, Expectation::NotContains, "cache-control: public"),
        Observed::Pass
    );
    // 値を書かない条件は、ヘッダーの有無を確かめる。
    assert_eq!(
        observe(&stored, Expectation::Contains, "cache-control:"),
        Observed::Pass
    );
    assert_eq!(
        observe(&stored, Expectation::Contains, "x-frame-options:"),
        Observed::Fail
    );
    assert_eq!(
        observe(&stored, Expectation::NotContains, "x-frame-options:"),
        Observed::Pass
    );

    // 上限で後半を切り捨てたヘッダーは、記録した部分に条件の文字がなくても「含まない」と判定しない。
    // 切り捨てた部分に、禁止したい文字があるかもしれない。記録した部分にあれば「含む」と判定できる。
    let cut = with_browser(|b| {
        let mut r = response(json!({
            "content-security-policy":"default-src 'self'; script-src 'self'",
            "cache-control":"no-store"
        }));
        r["headers_truncated"] = json!(["content-security-policy"]);
        b["responses"] = json!([r]);
    });
    for expect in [Expectation::NotContains, Expectation::Contains] {
        assert_eq!(
            observe(&cut, expect, "content-security-policy: unsafe-inline"),
            Observed::NotObserved
        );
    }
    assert_eq!(
        observe(
            &cut,
            Expectation::Contains,
            "content-security-policy: script-src"
        ),
        Observed::Pass
    );
    assert_eq!(
        observe(
            &cut,
            Expectation::NotContains,
            "content-security-policy: script-src"
        ),
        Observed::Fail
    );
    // 切り捨てていない別のヘッダーの判定は変わらない。
    assert_eq!(
        observe(&cut, Expectation::NotContains, "cache-control: public"),
        Observed::Pass
    );
    // 切り捨ての印がない記録の保存形は変わらない。
    let plain: ResponseRecord =
        serde_json::from_value(response(json!({"cache-control":"no-store"}))).unwrap();
    assert!(
        !serde_json::to_string(&plain)
            .unwrap()
            .contains("headers_truncated")
    );

    // ヘッダーを記録していない変更前の記録、応答のない記録、上限に達した記録は判定しない。
    let old = with_browser(|b| {
        let mut r = response(json!({}));
        r.as_object_mut().unwrap().remove("headers");
        b["responses"] = json!([r]);
    });
    let none = phase();
    let limited = with_browser(|b| {
        b["responses"] = json!([response(json!({"cache-control":"no-store"}))]);
        b["response_limit"] = json!(true);
    });
    let preparation = with_browser(|b| {
        let mut r = response(json!({"cache-control":"no-store"}));
        r["request_step"] = json!("username");
        b["responses"] = json!([r]);
    });
    for p in [&old, &none, &limited, &preparation] {
        assert_eq!(
            observe(p, Expectation::NotContains, "x-frame-options:"),
            Observed::NotObserved
        );
        assert_eq!(
            observe(p, Expectation::Contains, "cache-control: no-store"),
            Observed::NotObserved
        );
    }
    // 同じ観測先の応答で結果が分かれる場合と、記録の対象にしていない名前は判定しない。
    let mixed = with_browser(|b| {
        b["responses"] = json!([
            response(json!({"cache-control":"no-store"})),
            response(json!({"cache-control":"public"}))
        ]);
    });
    assert_eq!(
        observe(&mixed, Expectation::Contains, "cache-control: no-store"),
        Observed::NotObserved
    );
    assert_eq!(
        observe(&stored, Expectation::NotContains, "authorization: x"),
        Observed::NotObserved
    );
}

#[test]
fn attribute_and_header_checks_must_name_a_matching_step_or_watch() {
    let recipe = |actions: serde_json::Value, check: serde_json::Value| {
        let mut browser = serde_json::to_value(spec()).unwrap();
        browser["actions"] = actions;
        let value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":"normal","storage":null,"readback":null,"checks":[check]},
            "containers":serde_json::to_value(containers()).unwrap(),
            "browser":browser
        });
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let read = json!([{"id":"kind","action":"read_attribute","name":"type",
        "target":{"locator":{"by":"label","text":"暗証"}}}]);
    let attribute = |expect: &str, target: &str, text: serde_json::Value| json!({"id":"k","scope":"入力欄","method":"browser_attribute","expect":expect,"target":target,"text":text});
    recipe(read.clone(), attribute("equal", "kind", json!("password"))).unwrap();
    recipe(
        read.clone(),
        attribute("not_contains", "kind", json!("text")),
    )
    .unwrap();
    // 読む手順がない、文がない、属性の名前が不正。
    assert!(recipe(read.clone(), attribute("equal", "other", json!("password"))).is_err());
    assert!(recipe(read.clone(), attribute("equal", "kind", json!(null))).is_err());
    assert!(recipe(read.clone(), attribute("zero", "kind", json!("password"))).is_err());
    let bad_name = json!([{"id":"kind","action":"read_attribute","name":"on click",
        "target":{"locator":{"by":"label","text":"暗証"}}}]);
    assert!(recipe(bad_name, attribute("equal", "kind", json!("password"))).is_err());

    let header = |target: &str, text: &str, expect: &str| json!({"id":"h","scope":"応答","method":"browser_header","expect":expect,"target":target,"text":text});
    recipe(
        read.clone(),
        header("save", "Cache-Control: no-store", "contains"),
    )
    .unwrap();
    recipe(
        read.clone(),
        header("save", "x-frame-options:", "not_contains"),
    )
    .unwrap();
    // 宣言していない観測先、記録の対象にしていない名前、名前のない文、等値の指定。
    assert!(
        recipe(
            read.clone(),
            header("other", "cache-control: no-store", "contains")
        )
        .is_err()
    );
    assert!(recipe(read.clone(), header("save", "authorization: x", "contains")).is_err());
    assert!(recipe(read.clone(), header("save", "no-store", "contains")).is_err());
    assert!(recipe(read, header("save", "cache-control: no-store", "equal")).is_err());
}

#[test]
fn records_saved_before_screens_and_exchanges_still_load_and_keep_their_shape() {
    // 変更前の形の記録。新しい項目を持たない。
    let before = json!({"schema_version":1,"run_id":"test","version":"151.0.7922.34","prepared":true,
        "completed":true,"steps":[{"id":"message","phase":"action","completed":true,"text":"完了",
        "screenshot":null,"detail":"合成"}],
        "responses":[{"watch":"save","method":"POST","path":"/save","status":200,"body_match":true,
        "request_step":"message","payload_sha256":null}],
        "blocked_requests":0,"response_limit":false,"detail":"合成"});
    let report: domaid::browser::BrowserReport = serde_json::from_value(before).unwrap();
    assert!(report.screens.is_empty() && report.screens_note.is_empty());
    assert!(report.exchanges.is_empty() && !report.exchange_limit);
    assert!(report.responses[0].headers.is_none() && report.steps[0].attribute.is_none());
    let saved = serde_json::to_value(&report).unwrap();
    for key in ["screens", "screens_note", "exchanges", "exchange_limit"] {
        assert!(saved.get(key).is_none(), "{key}");
    }
    assert!(saved["responses"][0].get("headers").is_none());
    assert!(saved["steps"][0].get("attribute").is_none());
    // 新しい操作を使わないレシピの保存形も変わらない。
    let browser = serde_json::to_string(&spec()).unwrap();
    assert!(!browser.contains("read_attribute"));
}

#[test]
fn the_relay_cut_fault_and_the_cut_point_must_be_declared_together() {
    let recipe = |fault: &str, relay: serde_json::Value| {
        let mut containers = serde_json::to_value(containers()).unwrap();
        containers["relay"] = relay;
        let value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":fault,"storage":null,"readback":null,"checks":[
                {"id":"shown","scope":"表示","method":"browser_text","expect":"contains","target":"message","text":"完了"}]},
            "containers":containers,
            "browser":serde_json::to_value(spec()).unwrap()
        });
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let record_only = json!({"service":"db","protocol":"mysql"});
    let with_cut = json!({"service":"db","protocol":"mysql",
        "cut":{"shape":"0123456789abcdef","occurrence":1,"phase":"before_forward"}});
    // 記録だけの中継は、どの故障とも組み合わせられる。
    recipe("normal", record_only.clone()).unwrap();
    recipe("database_stopped", record_only.clone()).unwrap();
    recipe("relay_cut", with_cut.clone()).unwrap();
    // 切る時点のない切断の故障と、切断の故障ではない試験での切る時点は、どちらも拒否する。
    assert!(recipe("relay_cut", record_only).is_err());
    assert!(recipe("normal", with_cut.clone()).is_err());
    assert!(recipe("database_stopped", with_cut).is_err());
}

#[test]
fn validates_the_openelis_recipes_for_concerns_from_the_code() {
    // コードから出た懸念（#230）を確かめるレシピ。起動の設定は患者登録のレシピと同じものを使う。
    let read = |text: &str| -> domaid::execution::Recipe {
        let recipe = serde_json::from_str(text).unwrap();
        domaid::execution::validate_recipe(&recipe).unwrap();
        recipe
    };
    let duplicate = read(include_str!(
        "../examples/medical/openelis-browser/duplicate-national-id-recipe.json"
    ));
    let browser = duplicate.browser.as_ref().unwrap();
    // 配布物の初期データは国民識別番号の重複を許すので、準備で禁止に変えてから、既存の患者を登録する。
    let ids: Vec<_> = browser.preparation.iter().map(|s| s.id.as_str()).collect();
    let forbid = ids.iter().position(|id| *id == "config-is-false").unwrap();
    let existing = ids.iter().position(|id| *id == "existing-save").unwrap();
    assert!(forbid < existing);
    // 操作は、同じ番号で別の氏名の患者を登録するだけ。拒否の応答に既存の患者の姓があるかを見る。
    assert!(
        browser
            .actions
            .iter()
            .all(|s| s.id.starts_with("duplicate-"))
    );
    let watch = browser
        .responses
        .iter()
        .find(|w| w.id == "duplicate-save")
        .unwrap();
    assert_eq!(watch.contains.as_deref(), Some("Yamada"));

    let access = read(include_str!(
        "../examples/medical/openelis-browser/national-id-access-log-recipe.json"
    ));
    let contact = read(include_str!(
        "../examples/medical/openelis-browser/empty-emergency-contact-recipe.json"
    ));
    // 患者の行の id から連絡先の行を読み、連絡先の行が無いことを確かめる。
    let reads = &contact.browser.as_ref().unwrap().database;
    assert_eq!(
        reads[1]
            .match_from
            .as_ref()
            .map(|f| (f.read.as_str(), f.column)),
        Some(("patient", 0))
    );
    let checks = &contact.trial.as_ref().unwrap().checks;
    assert!(
        checks.iter().any(|c| c.target.as_deref() == Some("contact")
            && c.expect == domaid::trial::Expectation::Zero)
    );

    let browser = access.browser.as_ref().unwrap();
    // 重複確認の要求は、番号の欄からマウスが離れたときに送られる。欄を押してから次の欄を押す。
    let ids: Vec<_> = browser.actions.iter().map(|s| s.id.as_str()).collect();
    let point = ids
        .iter()
        .position(|id| *id == "patient-point-national-id")
        .unwrap();
    assert_eq!(ids[point + 1], "patient-leave-national-id");
    assert_eq!(
        browser.actions[point + 1].wait_response.as_deref(),
        Some("number-check")
    );
}

fn chained_spec() -> BrowserSpec {
    let mut spec = spec();
    spec.database.push(
        serde_json::from_value(json!({"id":"contact","service":"db","database":"trial","table":"contact",
            "match_column":"patient_id","columns":["patient_id","person_id"],"match_from":{"read":"row","column":0}}))
        .unwrap(),
    );
    spec
}

#[test]
fn a_chained_read_must_name_an_earlier_read_and_one_of_its_columns() {
    let containers = containers();
    let chained = chained_spec();
    validate(&chained, &containers).unwrap();
    // 指定しない読み出しの保存形は変わらない。
    assert!(
        !serde_json::to_string(&chained.database[0])
            .unwrap()
            .contains("match_from")
    );
    let reject = |edit: &dyn Fn(&mut BrowserSpec)| {
        let mut spec = chained.clone();
        edit(&mut spec);
        validate(&spec, &containers).unwrap_err().to_string()
    };
    // 参照先が無い・後ろにある・自分自身（循環）・列の位置が範囲外は受け付けない。
    reject(&|s| s.database[1].match_from.as_mut().unwrap().read = "nothing".into());
    reject(&|s| s.database.swap(0, 1));
    reject(&|s| s.database[1].match_from.as_mut().unwrap().read = "contact".into());
    let error = reject(&|s| s.database[1].match_from.as_mut().unwrap().column = 1);
    assert!(error.contains("match_from"), "{error}");
    // 試験値の置き換えとは同時に指定できない。
    reject(&|s| s.database[1].match_value = Some("{{test_value}}".into()));
    // 操作の前に読む場合は、参照先も操作の前に読むものに限る。
    reject(&|s| s.database[1].before_actions = true);
    let mut both = chained.clone();
    both.database[0].before_actions = true;
    both.database[1].before_actions = true;
    validate(&both, &containers).unwrap();
}

#[test]
fn a_chained_read_uses_the_single_row_it_refers_to_and_otherwise_does_not_read() {
    let spec = chained_spec();
    let read = |rows: &str| {
        let mut asked = vec![];
        let reads = domaid::browser::read_all(&spec.database, "EEL-1", |q, value| {
            asked.push((q.id.clone(), value.to_owned()));
            DatabaseRead {
                id: q.id.clone(),
                performed: true,
                exit_code: Some(0),
                text: if q.id == "row" {
                    rows.into()
                } else {
                    "12\t22\n".into()
                },
                detail: String::new(),
            }
        });
        (asked, reads)
    };
    // 参照先の1行の列の値を検索値にする。参照先そのものは試験値で読む。
    let (asked, reads) = read("12\n");
    assert_eq!(
        asked,
        [
            ("row".into(), "EEL-1".into()),
            ("contact".into(), "12".into())
        ]
    );
    assert!(reads[1].performed);
    // 参照先が0行・2行以上・空の値なら、読まずに理由を残す。行が無いこととは扱わない。
    // 値が空文字列の1列だけの行（"\n"）も1行と数え、列が空なので読まない。
    for rows in ["", "12\n13\n", "\tx\n", "NULL\n", "\n"] {
        let (asked, reads) = read(rows);
        assert_eq!(asked.len(), 1, "{rows:?}");
        assert!(!reads[1].performed, "{rows:?}");
        assert!(reads[1].detail.contains("参照先"), "{}", reads[1].detail);
    }
}

#[test]
fn row_count_checks_need_a_successful_read() {
    let zero: TrialCheck = serde_json::from_value(
        json!({"id":"none","scope":"空の連絡先","method":"database_rows","expect":"zero","target":"contact"}),
    )
    .unwrap();
    let nonzero = TrialCheck {
        expect: Expectation::Nonzero,
        ..zero.clone()
    };
    let mut p = phase();
    // 読んでいない（参照先が1行でなかった場合を含む）なら、0行とは判定しない。
    assert_eq!(evaluate(&zero, Some(&p), "").0, Observed::NotObserved);
    p.database_reads.push(DatabaseRead {
        id: "contact".into(),
        performed: false,
        exit_code: None,
        text: String::new(),
        detail: "参照先の行が1行ではない".into(),
    });
    assert_eq!(evaluate(&zero, Some(&p), "").0, Observed::NotObserved);
    p.database_reads[0].performed = true;
    p.database_reads[0].exit_code = Some(0);
    assert_eq!(evaluate(&zero, Some(&p), "").0, Observed::Pass);
    assert_eq!(evaluate(&nonzero, Some(&p), "").0, Observed::Fail);
    p.database_reads[0].text = "12\t22\n".into();
    let (observed, detail) = evaluate(&zero, Some(&p), "");
    assert_eq!(observed, Observed::Fail);
    assert!(detail.contains("1行"), "{detail}");
    assert_eq!(evaluate(&nonzero, Some(&p), "").0, Observed::Pass);
    // 読み出す列が1列で値が空文字列の行は、空の行として返る。行が無いことと区別する。
    p.database_reads[0].text = "\n".into();
    assert_eq!(evaluate(&zero, Some(&p), "").0, Observed::Fail);
    assert_eq!(evaluate(&nonzero, Some(&p), "").0, Observed::Pass);
}

fn cookie_steps(steps: serde_json::Value) -> ContainerPhase {
    with_browser(|b| b["steps"] = steps)
}

fn cookie_step(
    id: &str,
    phase: &str,
    completed: bool,
    cookie: serde_json::Value,
) -> serde_json::Value {
    json!({"id":id,"phase":phase,"completed":completed,"text":null,"screenshot":null,
        "detail":"合成","cookie":cookie})
}

fn cookie_change(p: &ContainerPhase, expect: Expectation) -> Observed {
    evaluate(
        &check(CheckMethod::BrowserCookieChange, expect, "before"),
        Some(p),
        "after",
    )
    .0
}

// spec: 007-B09
#[test]
fn a_cookie_that_changed_between_two_steps_is_not_equal() {
    let changed = cookie_steps(json!([
        cookie_step(
            "before",
            "action",
            true,
            json!({"present":true,"tag":"0123456789abcdef"})
        ),
        cookie_step(
            "after",
            "action",
            true,
            json!({"present":true,"tag":"fedcba9876543210"})
        ),
    ]));
    assert_eq!(
        cookie_change(&changed, Expectation::NotEqual),
        Observed::Pass
    );
    assert_eq!(cookie_change(&changed, Expectation::Equal), Observed::Fail);
}

// spec: 007-B10
#[test]
fn a_cookie_that_stayed_the_same_between_two_steps_is_equal() {
    let same = cookie_steps(json!([
        cookie_step(
            "before",
            "action",
            true,
            json!({"present":true,"tag":"0123456789abcdef"})
        ),
        cookie_step(
            "after",
            "action",
            true,
            json!({"present":true,"tag":"0123456789abcdef"})
        ),
    ]));
    assert_eq!(cookie_change(&same, Expectation::NotEqual), Observed::Fail);
    assert_eq!(cookie_change(&same, Expectation::Equal), Observed::Pass);
}

// spec: 007-B11
#[test]
fn a_missing_cookie_or_an_unfinished_step_is_not_observed() {
    let present = json!({"present":true,"tag":"0123456789abcdef"});
    let other = json!({"present":true,"tag":"fedcba9876543210"});
    let absent = json!({"present":false,"tag":null});
    for steps in [
        // どちらかの時点で Cookie が無い。
        json!([
            cookie_step("before", "action", true, absent.clone()),
            cookie_step("after", "action", true, other.clone())
        ]),
        json!([
            cookie_step("before", "action", true, present.clone()),
            cookie_step("after", "action", true, absent)
        ]),
        // どちらかの手順が未完了。
        json!([
            cookie_step("before", "action", true, present.clone()),
            cookie_step("after", "action", false, json!(null))
        ]),
        // 準備の段階の手順。
        json!([
            cookie_step("before", "preparation", true, present.clone()),
            cookie_step("after", "action", true, other.clone())
        ]),
        // 手順の記録が無い。
        json!([cookie_step("before", "action", true, present)]),
    ] {
        let p = cookie_steps(steps);
        for expect in [Expectation::NotEqual, Expectation::Equal] {
            assert_eq!(cookie_change(&p, expect), Observed::NotObserved);
        }
    }
}

// spec: 007-V08
#[test]
fn a_cookie_change_check_must_name_two_reads_of_the_same_cookie() {
    let recipe = |actions: serde_json::Value, check: serde_json::Value| {
        let mut browser = serde_json::to_value(spec()).unwrap();
        browser["actions"] = actions;
        let value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":"normal","storage":null,"readback":null,"checks":[check]},
            "containers":serde_json::to_value(containers()).unwrap(),
            "browser":browser
        });
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let read = |id: &str, name: &str| json!({"id":id,"action":"read_cookie","name":name});
    let text =
        json!({"id":"kind","action":"read_text","target":{"locator":{"by":"label","text":"暗証"}}});
    let two = json!([read("before", "SESSION"), read("after", "SESSION"), text]);
    let change = |expect: &str, target: serde_json::Value, text: serde_json::Value| json!({"id":"s","scope":"セッション","method":"browser_cookie_change","expect":expect,"target":target,"text":text});
    recipe(
        two.clone(),
        change("not_equal", json!("before"), json!("after")),
    )
    .unwrap();
    recipe(
        two.clone(),
        change("equal", json!("before"), json!("after")),
    )
    .unwrap();
    // read_cookie でない手順、無い手順、同じ手順2つ、手順の指定なし。
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!("before"), json!("kind"))
        )
        .is_err()
    );
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!("kind"), json!("after"))
        )
        .is_err()
    );
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!("before"), json!("other"))
        )
        .is_err()
    );
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!("before"), json!("before"))
        )
        .is_err()
    );
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!(null), json!("after"))
        )
        .is_err()
    );
    assert!(
        recipe(
            two.clone(),
            change("not_equal", json!("before"), json!(null))
        )
        .is_err()
    );
    // 比べる以外の期待。
    assert!(
        recipe(
            two.clone(),
            change("contains", json!("before"), json!("after"))
        )
        .is_err()
    );
    assert!(recipe(two, change("zero", json!("before"), json!("after"))).is_err());
    // 名前の違う Cookie の2つ。
    let mixed = json!([read("before", "SESSION"), read("after", "OTHER")]);
    assert!(recipe(mixed, change("not_equal", json!("before"), json!("after"))).is_err());
    // Cookie の名前に使えない文字、空の名前。
    for name in ["a b", "a=b", "a;b", "", "名前"] {
        let bad = json!([read("before", name), read("after", name)]);
        assert!(
            recipe(bad, change("not_equal", json!("before"), json!("after"))).is_err(),
            "{name:?}"
        );
    }
}

// spec: 007-V09
#[test]
fn a_cookie_read_with_a_malformed_tag_is_rejected() {
    let steps = |cookie: serde_json::Value| -> Vec<domaid::browser::StepRecord> {
        serde_json::from_value(json!([cookie_step("before", "action", true, cookie)])).unwrap()
    };
    let validate = |cookie| domaid::browser::validate_steps(&steps(cookie));
    validate(json!({"present":true,"tag":"0123456789abcdef"})).unwrap();
    validate(json!({"present":false,"tag":null})).unwrap();
    // 16桁の16進でない目印、Cookie が無いのに目印がある、あるのに目印が無い。
    assert!(validate(json!({"present":true,"tag":"0123456789ABCDEF"})).is_err());
    assert!(validate(json!({"present":true,"tag":"0123"})).is_err());
    assert!(validate(json!({"present":true,"tag":"session-value-xyz"})).is_err());
    assert!(validate(json!({"present":false,"tag":"0123456789abcdef"})).is_err());
    assert!(validate(json!({"present":true,"tag":null})).is_err());
}

// spec: 007-D01
#[test]
fn recipes_and_records_without_cookie_reads_keep_their_shape() {
    let before = json!({"id":"message","phase":"action","completed":true,"text":"完了",
        "screenshot":null,"detail":"合成"});
    let step: domaid::browser::StepRecord = serde_json::from_value(before).unwrap();
    assert!(step.cookie.is_none());
    assert!(serde_json::to_value(&step).unwrap().get("cookie").is_none());
    assert!(
        !serde_json::to_string(&spec())
            .unwrap()
            .contains("read_cookie")
    );
    // 値そのものを持つ項目は、記録の形に無い。
    let with_value = json!({"id":"before","phase":"action","completed":true,"text":null,
        "screenshot":null,"detail":"合成","cookie":{"present":true,"tag":"0123456789abcdef","value":"x"}});
    assert!(serde_json::from_value::<domaid::browser::StepRecord>(with_value).is_err());
}

// spec: 007-B12
#[test]
fn a_sent_mail_check_is_judged_from_the_recorded_read() {
    let mut p = phase();
    let mut count = check(CheckMethod::SentMail, Expectation::Equal, "");
    count.target = None;
    // 受け口を読んでいない試行。
    assert_eq!(
        evaluate(&count, Some(&p), "count=1").0,
        Observed::NotObserved
    );
    p.mail = Some(domaid::mail_sink::MailRead {
        performed: true,
        count: Some(1),
        truncated: false,
        messages: vec![domaid::mail_sink::MailMessage {
            recipients: vec!["taro@example.invalid".into()],
            ..Default::default()
        }],
        detail: "合成".into(),
    });
    assert_eq!(evaluate(&count, Some(&p), "count=1").0, Observed::Pass);
    assert_eq!(evaluate(&count, Some(&p), "count=2").0, Observed::Fail);
    let mut to = check(CheckMethod::SentMail, Expectation::Contains, "");
    to.target = None;
    assert_eq!(
        evaluate(&to, Some(&p), "to=taro@example.invalid").0,
        Observed::Pass
    );
}

fn exchange(step: &str, parameters: &[&str], cookies: &[&str]) -> serde_json::Value {
    json!({"step":step,"method":"GET","path":"/next","status":200,"resource":"document",
        "headers":{},"cookies":[],"url_parameters":parameters,"cookies_in_url":cookies})
}

fn with_exchanges(observed: bool, limit: bool, exchanges: serde_json::Value) -> ContainerPhase {
    with_browser(|b| {
        b["steps"] = json!([{"id":"go","phase":"action","completed":true,"text":null,
            "screenshot":null,"detail":"合成"}]);
        b["exchanges"] = exchanges;
        b["exchange_limit"] = json!(limit);
        b["url_observed"] = json!(observed);
    })
}

fn url_check(p: Option<&ContainerPhase>, expect: Expectation, text: &str) -> Observed {
    let mut c = check(CheckMethod::HttpExchange, expect, "");
    c.target = None;
    evaluate(&c, p, text).0
}

// spec: 007-B16
#[test]
fn a_cookie_value_in_a_url_is_found_among_the_exchanges() {
    let leaked = with_exchanges(
        true,
        false,
        json!([
            exchange("go", &[], &[]),
            exchange("go", &["next"], &["SESSION"])
        ]),
    );
    let text = "cookie_in_url=SESSION";
    assert_eq!(
        url_check(Some(&leaked), Expectation::Contains, text),
        Observed::Pass
    );
    assert_eq!(
        url_check(Some(&leaked), Expectation::NotContains, text),
        Observed::Fail
    );
    let clean = with_exchanges(true, false, json!([exchange("go", &["next"], &["theme"])]));
    assert_eq!(
        url_check(Some(&clean), Expectation::Contains, text),
        Observed::Fail
    );
    assert_eq!(
        url_check(Some(&clean), Expectation::NotContains, text),
        Observed::Pass
    );
}

// spec: 007-B17
#[test]
fn a_url_parameter_name_is_found_among_the_exchanges() {
    let p = with_exchanges(true, false, json!([exchange("go", &["page", "sid"], &[])]));
    assert_eq!(
        url_check(Some(&p), Expectation::Contains, "url_parameter=sid"),
        Observed::Pass
    );
    assert_eq!(
        url_check(Some(&p), Expectation::NotContains, "url_parameter=sid"),
        Observed::Fail
    );
    assert_eq!(
        url_check(Some(&p), Expectation::NotContains, "url_parameter=token"),
        Observed::Pass
    );
    // 名前は、大文字と小文字を区別して比べる。
    assert_eq!(
        url_check(Some(&p), Expectation::Contains, "url_parameter=SID"),
        Observed::Fail
    );
}

// spec: 007-B18
#[test]
fn urls_that_were_not_recorded_or_were_cut_off_are_not_observed() {
    let text = "cookie_in_url=SESSION";
    let unrecorded = with_exchanges(false, false, json!([exchange("go", &[], &[])]));
    let none = with_exchanges(true, false, json!([]));
    let cut = with_exchanges(true, true, json!([exchange("go", &[], &[])]));
    for p in [Some(&unrecorded), Some(&none), Some(&cut), None] {
        for expect in [Expectation::NotContains, Expectation::Contains] {
            assert_eq!(url_check(p, expect, text), Observed::NotObserved);
        }
    }
    // 1件のやり取りで、URL の名前の一部を記録に入れなかった。
    let mut names_cut = exchange("go", &["page"], &[]);
    names_cut["url_names_truncated"] = json!(true);
    let names_cut = with_exchanges(true, false, json!([names_cut]));
    for text in [text, "url_parameter=sid"] {
        assert_eq!(
            url_check(Some(&names_cut), Expectation::NotContains, text),
            Observed::NotObserved
        );
    }
    assert_eq!(
        url_check(
            Some(&names_cut),
            Expectation::Contains,
            "url_parameter=page"
        ),
        Observed::Pass
    );
    // 上限で切れていても、見つかったものは判定できる。
    let cut_found = with_exchanges(true, true, json!([exchange("go", &[], &["SESSION"])]));
    assert_eq!(
        url_check(Some(&cut_found), Expectation::Contains, text),
        Observed::Pass
    );
    assert_eq!(
        url_check(Some(&cut_found), Expectation::NotContains, text),
        Observed::Fail
    );
}

// spec: 007-V12
#[test]
fn a_url_condition_must_have_a_known_form() {
    let recipe = |with_browser: bool, check: serde_json::Value| {
        let mut value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":"normal","storage":null,"readback":null,"checks":[check]},
            "containers":serde_json::to_value(containers()).unwrap(),
            "browser":serde_json::to_value(spec()).unwrap()
        });
        if !with_browser {
            value["browser"] = json!(null);
            value["runtime"] = json!("http");
            value["http"] = json!({"service":"web","method":"GET","path":"/"});
        }
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let url = |expect: &str, text: serde_json::Value, target: serde_json::Value| json!({"id":"u","scope":"URL","method":"http_exchange","expect":expect,"text":text,"target":target});
    recipe(
        true,
        url("not_contains", json!("cookie_in_url=SESSION"), json!(null)),
    )
    .unwrap();
    recipe(
        true,
        url("contains", json!("url_parameter=sid"), json!(null)),
    )
    .unwrap();
    recipe(
        true,
        url(
            "not_contains",
            json!("cookie_in_url=__Host-session"),
            json!(null),
        ),
    )
    .unwrap();
    for (expect, text, target) in [
        ("not_contains", json!("cookie=SESSION"), json!(null)),
        ("not_contains", json!("cookie_in_url="), json!(null)),
        ("not_contains", json!("cookie_in_url=a b"), json!(null)),
        ("not_contains", json!("url_parameter=a=b"), json!(null)),
        ("not_contains", json!("SESSION"), json!(null)),
        ("not_contains", json!(null), json!(null)),
        ("equal", json!("cookie_in_url=SESSION"), json!(null)),
        ("zero", json!("cookie_in_url=SESSION"), json!(null)),
        ("not_contains", json!("cookie_in_url=SESSION"), json!("go")),
    ] {
        assert!(
            recipe(true, url(expect, text.clone(), target)).is_err(),
            "{expect} {text}"
        );
    }
    // ブラウザの設定が無い試行。
    assert!(
        recipe(
            false,
            url("not_contains", json!("cookie_in_url=SESSION"), json!(null))
        )
        .is_err()
    );
}

// spec: 007-V13
#[test]
fn url_names_beyond_the_limits_are_rejected() {
    let actions: std::collections::BTreeSet<&str> = ["go"].into();
    let validate = |parameters: Vec<String>, cookies: Vec<String>| {
        let record: domaid::screen::ExchangeRecord = serde_json::from_value(json!({
            "step":"go","method":"GET","path":"/next","status":200,"resource":"document",
            "headers":{},"cookies":[],"url_parameters":parameters,"cookies_in_url":cookies}))
        .unwrap();
        domaid::screen::validate_exchanges(&[record], &actions)
    };
    validate(vec!["sid".into(); 1], vec!["SESSION".into()]).unwrap();
    assert!(validate((0..65).map(|i| format!("p{i}")).collect(), vec![]).is_err());
    assert!(validate(vec!["x".repeat(129)], vec![]).is_err());
    assert!(validate(vec![], (0..33).map(|i| format!("c{i}")).collect()).is_err());
    assert!(validate(vec![], vec!["x".repeat(129)]).is_err());
}

// spec: 007-D02
#[test]
fn exchanges_recorded_before_url_names_keep_their_shape() {
    let before = json!({"step":"go","method":"GET","path":"/next","status":200,
        "resource":"document","headers":{},"cookies":[]});
    let record: domaid::screen::ExchangeRecord = serde_json::from_value(before).unwrap();
    assert!(record.url_parameters.is_empty() && record.cookies_in_url.is_empty());
    let saved = serde_json::to_value(&record).unwrap();
    assert!(saved.get("url_parameters").is_none() && saved.get("cookies_in_url").is_none());
    let report = serde_json::to_value(phase().browser.unwrap()).unwrap();
    assert!(report.get("url_observed").is_none());
}

fn with_screens(screens: serde_json::Value) -> ContainerPhase {
    with_browser(|b| {
        b["steps"] = json!([{"id":"form","phase":"action","completed":true,"text":null,
            "screenshot":null,"detail":"合成"}]);
        b["screens"] = screens;
    })
}

fn screen(
    step: &str,
    phase: &str,
    fields: serde_json::Value,
    truncated: bool,
) -> serde_json::Value {
    let mut value = json!({"step":step,"phase":phase,"sha256":"0".repeat(64),"fields":fields});
    if truncated {
        value["fields_truncated"] = json!(true);
    }
    value
}

fn field_check(p: Option<&ContainerPhase>, expect: Expectation, text: &str) -> Observed {
    evaluate(&check(CheckMethod::ScreenField, expect, "form"), p, text).0
}

// spec: 007-B19
#[test]
fn a_field_of_a_kind_and_name_is_found_on_the_screen() {
    let fields = json!([{"input_type":"hidden","name":"to"},{"input_type":"password","name":"pin"},{"name":"memo"}]);
    let p = with_screens(json!([screen("form", "action", fields, false)]));
    for (text, there) in [
        ("type=hidden", true),
        ("name=to", true),
        ("type=hidden name=to", true),
        ("name=to type=hidden", true),
        ("type=HIDDEN", true),
        ("name=memo", true),
        ("type=email", false),
        ("name=To", false),
        // 種類と名前が、別々の入力欄にある。
        ("type=password name=to", false),
        ("type=hidden name=pin", false),
    ] {
        let (yes, no) = if there {
            (Observed::Pass, Observed::Fail)
        } else {
            (Observed::Fail, Observed::Pass)
        };
        assert_eq!(
            field_check(Some(&p), Expectation::Contains, text),
            yes,
            "{text}"
        );
        assert_eq!(
            field_check(Some(&p), Expectation::NotContains, text),
            no,
            "{text}"
        );
    }
}

// spec: 007-B19
#[test]
fn a_screen_with_the_same_content_reads_the_fields_of_the_earlier_screen() {
    let first = screen(
        "open",
        "preparation",
        json!([{"input_type":"hidden","name":"to"}]),
        false,
    );
    let same = json!({"step":"form","phase":"action","sha256":"0".repeat(64),"fields_same_as":"preparation:open"});
    let p = with_screens(json!([first, same]));
    assert_eq!(
        field_check(Some(&p), Expectation::Contains, "type=hidden name=to"),
        Observed::Pass
    );
    assert_eq!(
        field_check(Some(&p), Expectation::NotContains, "type=password"),
        Observed::Pass
    );
    // 指す先の参照が無い記録は、観測できなかった。
    let dangling = with_screens(
        json!([{"step":"form","phase":"action","sha256":"0".repeat(64),"fields_same_as":"action:gone"}]),
    );
    assert_eq!(
        field_check(Some(&dangling), Expectation::NotContains, "type=password"),
        Observed::NotObserved
    );
}

// spec: 007-B20
#[test]
fn a_screen_that_was_not_recorded_or_was_cut_off_is_not_observed() {
    let hidden = json!([{"input_type":"hidden","name":"to"}]);
    let other_step = with_screens(json!([screen("other", "action", hidden.clone(), false)]));
    let before = with_screens(json!([{"step":"form","phase":"action","sha256":"0".repeat(64)}]));
    let preparation = with_screens(json!([screen(
        "form",
        "preparation",
        hidden.clone(),
        false
    )]));
    let cut = with_screens(json!([screen("form", "action", hidden, true)]));
    for (p, text) in [
        (Some(&other_step), "type=hidden"),
        (Some(&before), "type=hidden"),
        (Some(&preparation), "type=hidden"),
        (Some(&cut), "type=password"),
        (None, "type=hidden"),
    ] {
        for expect in [Expectation::NotContains, Expectation::Contains] {
            assert_eq!(
                field_check(p, expect, text),
                Observed::NotObserved,
                "{text}"
            );
        }
    }
    // 上限で切れていても、見つかったものは判定できる。
    assert_eq!(
        field_check(Some(&cut), Expectation::Contains, "type=hidden"),
        Observed::Pass
    );
    assert_eq!(
        field_check(Some(&cut), Expectation::NotContains, "type=hidden"),
        Observed::Fail
    );
}

// spec: 007-V14
#[test]
fn a_field_condition_must_have_a_known_form_and_name_an_action_step() {
    let recipe = |with_browser: bool, check: serde_json::Value| {
        let mut browser = serde_json::to_value(spec()).unwrap();
        browser["actions"] = json!([{"id":"form","action":"goto","path":"/form"}]);
        let mut value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":"normal","storage":null,"readback":null,"checks":[check]},
            "containers":serde_json::to_value(containers()).unwrap(),
            "browser":browser
        });
        if !with_browser {
            value["browser"] = json!(null);
            value["runtime"] = json!("http");
            value["http"] = json!({"service":"web","method":"GET","path":"/"});
        }
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let field = |expect: &str, text: serde_json::Value, target: serde_json::Value| json!({"id":"f","scope":"画面","method":"screen_field","expect":expect,"text":text,"target":target});
    recipe(
        true,
        field("not_contains", json!("type=hidden name=to"), json!("form")),
    )
    .unwrap();
    recipe(
        true,
        field("contains", json!("type=password"), json!("form")),
    )
    .unwrap();
    recipe(
        true,
        field("not_contains", json!("name=user[email]"), json!("form")),
    )
    .unwrap();
    for (expect, text, target) in [
        ("not_contains", json!("hidden"), json!("form")),
        ("not_contains", json!("kind=hidden"), json!("form")),
        ("not_contains", json!("type="), json!("form")),
        (
            "not_contains",
            json!("type=hidden type=text"),
            json!("form"),
        ),
        (
            "not_contains",
            json!("type=hidden name=to extra=1"),
            json!("form"),
        ),
        ("not_contains", json!(null), json!("form")),
        ("equal", json!("type=hidden"), json!("form")),
        ("not_contains", json!("type=hidden"), json!(null)),
        ("not_contains", json!("type=hidden"), json!("other")),
    ] {
        assert!(
            recipe(true, field(expect, text.clone(), target)).is_err(),
            "{expect} {text}"
        );
    }
    assert!(
        recipe(
            false,
            field("not_contains", json!("type=hidden"), json!("form"))
        )
        .is_err()
    );
}

// spec: 007-D03
#[test]
fn screen_references_recorded_before_fields_keep_their_shape() {
    let before = json!({"step":"form","phase":"action","sha256":"0".repeat(64)});
    let reference: domaid::screen::ScreenRef = serde_json::from_value(before.clone()).unwrap();
    assert!(reference.fields.is_none() && !reference.fields_truncated);
    assert_eq!(serde_json::to_value(&reference).unwrap(), before);
}

// spec: 007-V15
#[test]
fn waits_must_be_bounded_and_shorter_than_the_time_limit() {
    let recipe = |preparation: serde_json::Value, actions: serde_json::Value| {
        let mut browser = serde_json::to_value(spec()).unwrap();
        browser["preparation"] = preparation;
        browser["actions"] = actions;
        let value = json!({
            "schema_version":1,"check_id":"c",
            "source":{"repository":"example/app","commit":"a".repeat(40),"path":"app.py","line":1,"end_line":1},
            "runtime":"browser","entrypoint":"/","args":[],"input":{},
            "criterion":{"assertion":"eel.trial","subject":"c"},"timeout_ms":5000,
            "trial":{"schema_version":1,"fault":"normal","storage":null,"readback":null,
                "checks":[{"id":"s","scope":"画面","method":"browser_text","expect":"contains","target":"again","text":"ログイン"}]},
            "containers":serde_json::to_value(containers()).unwrap(),
            "browser":browser
        });
        serde_json::from_value::<domaid::execution::Recipe>(value)
            .map_err(std::io::Error::other)
            .and_then(|r| domaid::execution::validate_recipe(&r))
    };
    let wait = |id: &str, ms: u64| json!({"id":id,"action":"wait","ms":ms});
    let read = json!({"id":"again","action":"read_text","target":{"locator":{"by":"label","text":"暗証"}}});
    let none = json!([]);
    recipe(none.clone(), json!([wait("idle", 4999), read])).unwrap();
    recipe(
        json!([wait("first", 1000)]),
        json!([wait("idle", 3999), read]),
    )
    .unwrap();
    // 0、上限（2分）を超える時間。
    assert!(recipe(none.clone(), json!([wait("idle", 0), read])).is_err());
    assert!(recipe(none.clone(), json!([wait("idle", 120_001), read])).is_err());
    // 合計が試行の待機上限と同じ・超える。準備の手順の分も数える。
    let error = recipe(none.clone(), json!([wait("idle", 5000), read]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("待つ時間の合計"), "{error}");
    assert!(recipe(none, json!([wait("a", 3000), wait("b", 3000), read])).is_err());
    assert!(
        recipe(
            json!([wait("first", 2500)]),
            json!([wait("idle", 2500), read])
        )
        .is_err()
    );
}

// spec: 007-D04
#[test]
fn recipes_without_waits_keep_their_shape() {
    assert!(!serde_json::to_string(&spec()).unwrap().contains("wait\""));
    let step: domaid::browser::Step =
        serde_json::from_value(json!({"id":"idle","action":"wait","ms":5000})).unwrap();
    assert_eq!(
        serde_json::to_value(&step).unwrap(),
        json!({"id":"idle","action":"wait","ms":5000})
    );
}
