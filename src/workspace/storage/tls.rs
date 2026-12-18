//! PostgreSQL への接続の TLS。暗号化するかは接続先の URL の `sslmode` が決める。
//!
//! - `sslmode=disable`：暗号化しない
//! - `sslmode=prefer`（省略時）：サーバーが TLS に対応していれば使い、対応していなければ暗号化せずにつなぐ
//! - `sslmode=require`：TLS でつなげなければ止まる
//!
//! TLS を使うときは、必ずサーバーの証明書と名前を検証する（libpq の `require` は検証しないが、
//! domaid は `verify-full` と同じ扱いにする。検証しない TLS は盗聴は防げても成りすましを防げないため）。
//! 検証に使う認証局は、`DOMAID_DATABASE_CA_FILE` に PEM のファイルを指定すればそれだけを、
//! 指定しなければ OS の信頼する認証局（ureq と同じ rustls-platform-verifier）を使う。
use rustls::{ClientConfig, RootCertStore, crypto::ring};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, OnceLock},
};
use tokio_postgres_rustls_improved::MakeRustlsConnect;

/// 接続先の認証局を限る PEM ファイル（マネージドの PostgreSQL が独自の認証局を使う場合）。
pub const DATABASE_CA_FILE: &str = "DOMAID_DATABASE_CA_FILE";

fn tls_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("PostgreSQL への TLS の設定を作れません: {error}"))
}

fn build(ca_file: Option<&str>) -> io::Result<ClientConfig> {
    let builder = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(tls_error)?;
    let Some(path) = ca_file else {
        return Ok(builder
            .with_platform_verifier()
            .map_err(tls_error)?
            .with_no_client_auth());
    };
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(path).map_err(|error| {
        tls_error(format!(
            "{DATABASE_CA_FILE} の {path} を読めません（{error}）"
        ))
    })? {
        let certificate = certificate.map_err(|error| {
            tls_error(format!(
                "{DATABASE_CA_FILE} の {path} に読めない証明書があります（{error}）"
            ))
        })?;
        roots.add(certificate).map_err(tls_error)?;
    }
    if roots.is_empty() {
        return Err(tls_error(format!(
            "{DATABASE_CA_FILE} の {path} に証明書がありません"
        )));
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// 指定された認証局のファイル（`DOMAID_DATABASE_CA_FILE`）。
pub(super) fn ca_file() -> Option<String> {
    std::env::var(DATABASE_CA_FILE)
        .ok()
        .filter(|path| !path.trim().is_empty())
}

/// 接続に渡す TLS の設定。設定は認証局のファイルごとに一度だけ作る（OS の認証局の読み込みを毎回しない）。
pub(super) fn connector(ca_file: Option<String>) -> io::Result<MakeRustlsConnect> {
    static CONFIGS: OnceLock<Mutex<HashMap<Option<String>, ClientConfig>>> = OnceLock::new();
    let mut configs = CONFIGS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| io::Error::other("lock poisoned"))?;
    let config = match configs.get(&ca_file) {
        Some(config) => config.clone(),
        None => {
            let config = build(ca_file.as_deref())?;
            configs.insert(ca_file, config.clone());
            config
        }
    };
    Ok(MakeRustlsConnect::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_empty_ca_file_is_rejected_with_its_name() {
        let missing = build(Some("/nonexistent/domaid-ca.pem")).unwrap_err();
        assert!(missing.to_string().contains(DATABASE_CA_FILE), "{missing}");
        let path = std::env::temp_dir().join(format!("domaid-empty-ca-{}.pem", std::process::id()));
        std::fs::write(&path, "証明書ではない文字列\n").unwrap();
        let empty = build(path.to_str()).unwrap_err();
        assert!(empty.to_string().contains("証明書がありません"), "{empty}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_platform_verifier_is_used_without_a_ca_file() {
        build(None).unwrap();
    }
}
