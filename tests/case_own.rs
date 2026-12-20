//! No.516 事例の持ち主を付ける（`domaid case own`）の結合の試験。保存先は本物の PostgreSQL。
use domaid::workspace;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("domaid-case-own-{}", random_text(8)));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    bytes
}

fn random_text(n: usize) -> String {
    random_bytes::<32>()[..n]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn domaid(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_domaid"))
        .args(args)
        .output()
        .unwrap()
}

/// `case init` で持ち主の空の事例を作り、その事例IDを返す。
fn new_case(dir: &Dir, name: &str) -> (PathBuf, String) {
    let path = dir.0.join(name);
    let output = domaid(&[
        "case",
        "init",
        path.to_str().unwrap(),
        "--title",
        "持ち主の試験",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let file: Value = serde_json::from_slice(&fs::read(path.join("case.json")).unwrap()).unwrap();
    let id = file["case_id"].as_str().unwrap().to_ascii_lowercase();
    (path, id)
}

/// ログインしたことのある利用者を作り、番号を返す。
fn user(login: &str) -> i64 {
    let id = random_bytes::<6>()
        .iter()
        .fold(0_i64, |n, b| n * 256 + i64::from(*b))
        % 900_000_000_000
        + 100_000_000_000;
    let sha: [u8; 32] = random_bytes::<32>();
    workspace::accounts::sign_in(id, login, &sha, &random_text(24), 14).unwrap();
    id
}

fn login() -> String {
    format!("own-{}", random_text(6))
}

fn own(path: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["case", "own", path.to_str().unwrap()];
    args.extend_from_slice(extra);
    domaid(&args)
}

fn owner(id: &str) -> Option<i64> {
    workspace::accounts::owner(id).unwrap()
}

// spec: 516-N01
#[test]
fn an_ownerless_case_gets_its_owner() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let (_, y_id) = new_case(&dir, "y");
    let name = login();
    let id = user(&name);
    let output = own(&x, &["--github-user", &name]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut printed: Value = serde_json::from_slice(&output.stdout).unwrap();
    let last_login = printed
        .as_object_mut()
        .unwrap()
        .remove("last_login_at")
        .unwrap();
    let last_login = last_login.as_str().unwrap();
    assert!(
        last_login.len() == 20 && last_login.ends_with('Z'),
        "{last_login}"
    );
    assert_eq!(
        printed,
        json!({"case_id": x_id, "github_id": id, "github_login": name, "changed": true})
    );
    assert_eq!(owner(&x_id), Some(id));
    assert_eq!(owner(&y_id), None);
}

// spec: 516-N02
#[test]
fn owning_again_changes_nothing() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let name = login();
    let id = user(&name);
    assert!(own(&x, &["--github-user", &name]).status.success());
    let output = own(&x, &["--github-user", &name]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["changed"], false);
    assert_eq!(owner(&x_id), Some(id));
}

// spec: 516-N03
#[test]
fn the_name_is_matched_without_case() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let name = login();
    let id = user(&name);
    let output = own(&x, &["--github-user", &name.to_ascii_uppercase()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // 出力の名前は、入力でなく保存先にある名前。
    let printed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["github_login"], name);
    assert_eq!(owner(&x_id), Some(id));
}

// spec: 516-V01
#[test]
fn bad_arguments_change_nothing() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let name = login();
    user(&name);
    for (extra, reason) in [
        (vec![], "--github-user"),
        (vec!["--github-user", "-bad"], "GitHub のユーザー名で"),
        (
            vec!["--github-user", name.as_str(), "--force", "yes"],
            "--force",
        ),
    ] {
        let output = own(&x, &extra);
        assert!(!output.status.success(), "{extra:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
    }
    let empty = dir.0.join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(!own(&empty, &["--github-user", &name]).status.success());
    assert_eq!(owner(&x_id), None);
}

// spec: 516-A01
#[test]
fn another_users_case_is_not_taken() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let a = login();
    let a_id = user(&a);
    let b = login();
    user(&b);
    assert!(own(&x, &["--github-user", &a]).status.success());
    let output = own(&x, &["--github-user", &b]);
    assert!(!output.status.success());
    assert_eq!(owner(&x_id), Some(a_id));
}

// spec: 516-E01
#[test]
fn an_unknown_user_must_log_in_first() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let output = own(&x, &["--github-user", &login()]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("ログイン"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(owner(&x_id), None);
}

// spec: 516-E02
#[test]
fn two_users_with_the_same_name_are_not_guessed() {
    let dir = Dir::new();
    let (x, x_id) = new_case(&dir, "x");
    let name = login();
    let first = user(&name);
    let second = user(&name);
    let output = own(&x, &["--github-user", &name]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&first.to_string()), "{stderr}");
    assert!(stderr.contains(&second.to_string()), "{stderr}");
    assert_eq!(owner(&x_id), None);
}
