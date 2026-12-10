use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=DOMAID_SOURCE_REVISION");
    println!("cargo:rerun-if-env-changed=MUGIURUSHI_SOURCE_REVISION");
    // 旧名（2026-12 に domaid へ改名）は読み替えない。設定が無視されたまま記録されるのを防ぐため止める。
    if env::var_os("MUGIURUSHI_SOURCE_REVISION").is_some() {
        panic!(
            "MUGIURUSHI_SOURCE_REVISION は DOMAID_SOURCE_REVISION に変わりました。新しい名前で設定してください。"
        );
    }
    let revision = env::var("DOMAID_SOURCE_REVISION")
        .ok()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unrecorded".into());
    println!("cargo:rustc-env=SOURCE_REVISION={revision}");
}
