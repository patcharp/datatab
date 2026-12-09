use crate::PostgresDriver;
use datatab_core::{ConnectionProfile, DbConfig, DbDriver, DbError};

/// A self-signed EC certificate (P-256) that rustls accepts as a root CA
/// and, with [`TEST_CLIENT_KEY_PEM`], as a client identity. It never
/// completes a handshake in these tests.
const TEST_CA_PEM: &str = "-----BEGIN CERTIFICATE-----\nMIIBhzCCAS2gAwIBAgIUfDqUB953evSPLrRZKIAd1X3MCjYwCgYIKoZIzj0EAwIw\nGTEXMBUGA1UEAwwOREJGbHV4IFRlc3QgQ0EwHhcNMjYwNzE0MDA1MjIyWhcNMzYw\nNzExMDA1MjIyWjAZMRcwFQYDVQQDDA5EQkZsdXggVGVzdCBDQTBZMBMGByqGSM49\nAgEGCCqGSM49AwEHA0IABOFT5ZRd/rfnrUqTlNwrr9re7uketQQVH75KLhtCI+20\nw/mw4zpxD6qN0stYTUGGgBIlEHLqiCst1FRYEW/SCcGjUzBRMB0GA1UdDgQWBBRE\nfkCdgdaJ5XNuMH8foiUchEXQSzAfBgNVHSMEGDAWgBREfkCdgdaJ5XNuMH8foiUc\nhEXQSzAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0gAMEUCIQD7tjjn6DCZ\nns9mSa35tCapkZPLQOL3lwhXI/9yZDr7WQIgejmcfurHGyGi88nkFtU3kvppcPU6\niDUm/dkd5PZo3ck=\n-----END CERTIFICATE-----\n";

const TEST_CLIENT_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgZmGGhghb5mjXoMRq\nSIgHgMKHiGoK1t5+k0wO/C8gYC6hRANCAAThU+WUXf63561Kk5TcK6/a3u7pHrUE\nFR++Si4bQiPttMP5sOM6cQ+qjdLLWE1BhoASJRBy6ogrLdRUWBFv0gnB\n-----END PRIVATE KEY-----\n";

/// A temp directory removed on drop, so a failing assertion still cleans up.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let path = std::env::temp_dir().join(format!(
            "datatab_pg_tls_{label}_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("create scratch dir");
        Self(path)
    }

    fn write(&self, name: &str, contents: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, contents).expect("write scratch file");
        path.to_string_lossy().into_owned()
    }

    fn missing(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("failed to remove {}: {error}", self.0.display());
        }
    }
}

fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    listener.local_addr().expect("bound address").port()
}

fn form_profile(
    ssl_mode: &str,
    root: Option<String>,
    cert: Option<String>,
    key: Option<String>,
) -> ConnectionProfile {
    ConnectionProfile::new(
        "tls",
        DbConfig::Postgres {
            use_uri: false,
            uri: None,
            host: "127.0.0.1".to_string(),
            port: closed_port(),
            user: "testuser".to_string(),
            database: "testdb".to_string(),
            ssl_mode: Some(ssl_mode.to_string()),
            ssl_root_cert_path: root,
            ssl_client_cert_path: cert,
            ssl_client_key_path: key,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        },
    )
}

fn uri_profile(uri: String) -> ConnectionProfile {
    ConnectionProfile::new(
        "tls-uri",
        DbConfig::Postgres {
            use_uri: true,
            uri: Some(uri),
            host: String::new(),
            port: 5432,
            user: String::new(),
            database: String::new(),
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        },
    )
}

fn connect_error(profile: &ConnectionProfile) -> String {
    match PostgresDriver::new().connect(profile) {
        Ok(_) => panic!("nothing listens on the port, connect must fail"),
        Err(DbError::ConnectionFailed(formatted)) => formatted.to_display_string(),
        Err(other) => panic!("expected ConnectionFailed, got {other:?}"),
    }
}

#[test]
fn form_missing_root_certificate_is_reported_by_path() {
    let scratch = Scratch::new("form_root");
    let root = scratch.missing("ca.pem");

    let message = connect_error(&form_profile("verify-full", Some(root.clone()), None, None));

    assert!(
        message.contains("TLS root certificate") && message.contains(&root),
        "error should name the root certificate file: {message}"
    );
}

#[test]
fn form_missing_client_key_is_reported_by_path() {
    let scratch = Scratch::new("form_key");
    let cert = scratch.write("client.pem", TEST_CA_PEM);
    let key = scratch.missing("client.key");

    let message = connect_error(&form_profile(
        "require",
        None,
        Some(cert),
        Some(key.clone()),
    ));

    assert!(
        message.contains("TLS client key") && message.contains(&key),
        "error should name the client key file: {message}"
    );
}

#[test]
fn form_invalid_root_certificate_is_reported_by_path() {
    let scratch = Scratch::new("form_garbage");
    let root = scratch.write("ca.pem", "not a certificate");

    let message = connect_error(&form_profile("verify-ca", Some(root.clone()), None, None));

    assert!(
        message.contains("Invalid TLS root certificate") && message.contains(&root),
        "error should name the invalid file: {message}"
    );
}

#[test]
fn form_root_certificate_bundle_adds_every_pem_block() {
    let scratch = Scratch::new("form_bundle");
    let root = scratch.write("ca.pem", &format!("{TEST_CA_PEM}{TEST_CA_PEM}"));

    let certs = super::load_root_certificates(&root).expect("bundle should parse");
    assert_eq!(
        certs.len(),
        2,
        "both PEM blocks must be added to the trust store"
    );

    let message = connect_error(&form_profile("verify-full", Some(root), None, None));
    assert!(
        message.contains("Connection refused"),
        "a CA bundle should build the connector and fail only on the socket: {message}"
    );
}

#[test]
fn form_root_certificate_bundle_with_a_malformed_block_is_rejected() {
    let scratch = Scratch::new("form_bundle_bad");
    let root = scratch.write(
        "ca.pem",
        &format!("{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----\n"),
    );

    let message = connect_error(&form_profile("verify-full", Some(root.clone()), None, None));

    assert!(
        message.contains("Invalid TLS root certificate") && message.contains(&root),
        "one malformed block must reject the whole bundle: {message}"
    );
}

#[test]
fn form_empty_root_certificate_file_is_rejected() {
    let scratch = Scratch::new("form_bundle_empty");
    let root = scratch.write("ca.pem", "");

    let message = connect_error(&form_profile("verify-ca", Some(root.clone()), None, None));

    assert!(
        message.contains("Invalid TLS root certificate") && message.contains(&root),
        "an empty bundle must be rejected naming the file: {message}"
    );
}

#[test]
fn form_valid_certificates_reach_the_network() {
    let scratch = Scratch::new("form_valid");
    let root = scratch.write("ca.pem", TEST_CA_PEM);
    let cert = scratch.write("client.pem", TEST_CA_PEM);
    let key = scratch.write("client.key", TEST_CLIENT_KEY_PEM);

    let message = connect_error(&form_profile(
        "verify-full",
        Some(root),
        Some(cert),
        Some(key),
    ));

    assert!(
        message.contains("Connection refused"),
        "valid certificates should build the connector and fail only on the socket: {message}"
    );
}

#[test]
fn form_modes_without_chain_validation_ignore_a_stale_root_certificate() {
    let scratch = Scratch::new("form_stale_root");
    let root = scratch.missing("ca.pem");

    for mode in ["require", "prefer"] {
        let message = connect_error(&form_profile(mode, Some(root.clone()), None, None));
        assert!(
            !message.contains(&root) && message.contains("Connection refused"),
            "{mode} must not load the root certificate: {message}"
        );
    }
}

#[test]
fn prefer_with_missing_client_key_fails_before_any_connection_attempt() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("addr").port();
    let scratch = Scratch::new("prefer_missing");
    let cert = scratch.write("client.pem", TEST_CA_PEM);
    let key = scratch.missing("client.key");

    let mut profile = form_profile("prefer", None, Some(cert), Some(key.clone()));
    if let DbConfig::Postgres { port: target, .. } = &mut profile.config {
        *target = port;
    }

    let message = connect_error(&profile);
    assert!(message.contains(&key), "{message}");
    assert!(
        listener.accept().is_err(),
        "no TCP connection must be attempted"
    );
}

#[test]
fn form_disable_ignores_certificate_paths() {
    let scratch = Scratch::new("form_disable");
    let root = scratch.missing("ca.pem");

    let message = connect_error(&form_profile("disable", Some(root), None, None));

    assert!(message.contains("Connection refused"), "{message}");
}

#[test]
fn uri_sslrootcert_is_accepted_and_configures_the_connector() {
    let scratch = Scratch::new("uri_root");
    let root = scratch.missing("ca.pem");
    let uri = format!(
        "postgresql://user@127.0.0.1:{}/db?sslmode=verify-full&sslrootcert={root}",
        closed_port()
    );

    let message = connect_error(&uri_profile(uri));

    assert!(
        !message.contains("unknown option"),
        "sslrootcert must not reach the wire parser: {message}"
    );
    assert!(
        message.contains("TLS root certificate") && message.contains(&root),
        "error should name the root certificate file: {message}"
    );
}

#[test]
fn uri_valid_certificates_reach_the_network() {
    let scratch = Scratch::new("uri_valid");
    let root = scratch.write("ca.pem", TEST_CA_PEM);
    let cert = scratch.write("client.pem", TEST_CA_PEM);
    let key = scratch.write("client.key", TEST_CLIENT_KEY_PEM);
    let uri = format!(
        "postgresql://user@127.0.0.1:{}/db?sslmode=verify-full&sslrootcert={root}&sslcert={cert}&sslkey={key}",
        closed_port()
    );

    let message = connect_error(&uri_profile(uri));

    assert!(!message.contains("unknown option"), "{message}");
    assert!(message.contains("Connection refused"), "{message}");
}

#[test]
fn uri_sslcert_without_sslkey_is_rejected() {
    let scratch = Scratch::new("uri_pair");
    let cert = scratch.write("client.pem", TEST_CA_PEM);
    let uri = format!(
        "postgresql://user@127.0.0.1:{}/db?sslmode=require&sslcert={cert}",
        closed_port()
    );

    let message = connect_error(&uri_profile(uri));

    assert!(
        message.contains("without a matching private key"),
        "{message}"
    );
}

#[test]
fn take_uri_tls_files_strips_the_libpq_parameters_and_keeps_the_rest() {
    let (uri, files) = super::take_uri_tls_files(
        "postgresql://user@host/db?sslmode=verify-full&sslrootcert=/path/ca.pem&sslcert=/path/client%20cert.pem&sslkey=/path/client.key&application_name=x",
    );

    assert_eq!(
        uri,
        "postgresql://user@host/db?sslmode=verify-full&application_name=x"
    );
    assert_eq!(
        files,
        super::PgTlsFiles {
            root_cert_path: Some("/path/ca.pem".to_string()),
            client_cert_path: Some("/path/client cert.pem".to_string()),
            client_key_path: Some("/path/client.key".to_string()),
        }
    );
}

#[test]
fn take_uri_tls_files_drops_an_empty_query_and_blank_values() {
    let (uri, files) = super::take_uri_tls_files("postgresql://user@host/db?sslrootcert=");

    assert_eq!(uri, "postgresql://user@host/db");
    assert_eq!(files, super::PgTlsFiles::default());
}

#[test]
fn take_uri_tls_files_leaves_a_uri_without_query_unchanged() {
    let (uri, files) = super::take_uri_tls_files("postgresql://user@host/db");

    assert_eq!(uri, "postgresql://user@host/db");
    assert_eq!(files, super::PgTlsFiles::default());
}

#[test]
fn take_uri_tls_files_last_occurrence_wins_and_keeps_unrelated_keys() {
    let (uri, files) = super::take_uri_tls_files(
        "postgresql://h/d?sslrootcert=/a&x=1&sslrootcert=%2Fb%2Fc.pem&flag&sslrootcertx=/z&sslkey=a+b",
    );

    assert_eq!(uri, "postgresql://h/d?x=1&flag&sslrootcertx=/z");
    assert_eq!(files.root_cert_path.as_deref(), Some("/b/c.pem"));
    assert_eq!(files.client_key_path.as_deref(), Some("a+b"));
}

#[test]
fn ca_file_with_cr_only_line_endings_loads_every_certificate() {
    let scratch = Scratch::new("cr_only");
    let bundle = format!("{TEST_CA_PEM}{TEST_CA_PEM}").replace('\n', "\r");
    let root = scratch.write("ca.pem", &bundle);

    let certs = super::load_root_certificates(&root).expect("a CR-only bundle should load");
    assert_eq!(
        certs.len(),
        2,
        "both certificates must reach the trust store"
    );
}

#[test]
fn a_bundle_loads_every_certificate() {
    let scratch = Scratch::new("bundle_two");
    let root = scratch.write("ca.pem", &format!("{TEST_CA_PEM}{TEST_CA_PEM}"));

    let certificates = super::load_root_certificates(&root).expect("bundle should parse");

    assert_eq!(certificates.len(), 2);
}

#[test]
fn a_trusted_certificate_only_file_is_rejected() {
    let scratch = Scratch::new("trusted_only");
    let trusted = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN TRUSTED CERTIFICATE")
        .replace("END CERTIFICATE", "END TRUSTED CERTIFICATE");
    let root = scratch.write("ca.pem", &trusted);

    let Err(DbError::ConnectionFailed(error)) = super::load_root_certificates(&root) else {
        panic!("a file with only a TRUSTED CERTIFICATE block has no certificate");
    };
    assert!(error.to_string().contains("no PEM certificates found"));
}

#[test]
fn a_trusted_certificate_beside_a_normal_one_is_skipped() {
    let scratch = Scratch::new("trusted_beside");
    let trusted = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN TRUSTED CERTIFICATE")
        .replace("END CERTIFICATE", "END TRUSTED CERTIFICATE");
    let root = scratch.write("ca.pem", &format!("{trusted}{TEST_CA_PEM}"));

    let certificates = super::load_root_certificates(&root).expect("the normal certificate loads");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_combined_certificate_and_private_key_bundle_loads_the_certificate() {
    for bundle in [
        format!("{TEST_CA_PEM}{TEST_CLIENT_KEY_PEM}"),
        format!("{TEST_CLIENT_KEY_PEM}{TEST_CA_PEM}"),
    ] {
        let scratch = Scratch::new("combined");
        let root = scratch.write("ca.pem", &bundle);

        let certificates = super::load_root_certificates(&root).expect("certificate beside a key");

        assert_eq!(certificates.len(), 1);
    }
}

#[test]
fn rfc7468_banners_comments_crlf_and_trailing_whitespace_load() {
    let scratch = Scratch::new("banners");
    let crlf = TEST_CA_PEM
        .replace('\n', "\r\n")
        .replace(
            "-----BEGIN CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----  \t\r\n",
        )
        .replace(
            "-----END CERTIFICATE-----",
            "-----END CERTIFICATE----- # end of the bundle",
        );
    let bundle = format!(
        "\u{feff}Bag Attributes\r\n    localKeyID: 01\r\n\
         # The next CA signs the cluster\r\n{crlf}"
    );
    let root = scratch.write("ca.pem", &bundle);

    let certificates = super::load_root_certificates(&root).expect("banners and CRLF load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_certificate_without_a_final_newline_loads() {
    let scratch = Scratch::new("no_final_newline");
    let root = scratch.write("ca.pem", TEST_CA_PEM.trim_end_matches('\n'));

    let certificates = super::load_root_certificates(&root).expect("last END without newline");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn the_old_x509_certificate_label_loads() {
    let scratch = Scratch::new("old_label");
    let old_label = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN X509 CERTIFICATE")
        .replace("END CERTIFICATE", "END X509 CERTIFICATE");
    let root = scratch.write("ca.pem", &old_label);

    let certificates = super::load_root_certificates(&root).expect("the old label loads");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_broken_certificate_block_is_rejected() {
    for broken in [
        format!("{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----\n"),
        format!(
            "{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nMIIBhzCCAS2gAwIBAgIUfDqUB953evSPLrRZKIAd\n"
        ),
        format!(
            "{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nMIIBhzCCAS2gAwIBAgIU\n-----END RSA PRIVATE KEY-----\n"
        ),
    ] {
        let scratch = Scratch::new("broken");
        let root = scratch.write("ca.pem", &broken);

        let Err(DbError::ConnectionFailed(error)) = super::load_root_certificates(&root) else {
            panic!("a broken certificate block must reject the file");
        };
        assert!(error.to_string().contains("Invalid TLS root certificate"));
        assert!(
            error
                .to_string()
                .contains("malformed PEM or X.509 certificate")
        );
    }
}

#[test]
fn a_malformed_private_key_block_is_skipped() {
    let scratch = Scratch::new("bad_key_block");
    let bundle =
        format!("{TEST_CA_PEM}-----BEGIN RSA PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n");
    let root = scratch.write("ca.pem", &bundle);

    let certificates = super::load_root_certificates(&root).expect("the certificate should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_begin_marker_without_closing_hyphens_is_rejected() {
    let scratch = Scratch::new("bad_begin");
    let root = scratch.write(
        "ca.pem",
        "-----BEGIN CERTIFICATE\nMIIB\n-----END CERTIFICATE-----\n",
    );

    let Err(DbError::ConnectionFailed(error)) = super::load_root_certificates(&root) else {
        panic!("a malformed BEGIN line must reject the file");
    };
    assert!(
        error
            .to_string()
            .contains("malformed PEM or X.509 certificate")
    );
}

#[test]
fn an_indented_end_marker_loads() {
    let scratch = Scratch::new("indented_end");
    let bundle = TEST_CA_PEM.replace("-----END CERTIFICATE-----", "  -----END CERTIFICATE-----");
    let root = scratch.write("ca.pem", &bundle);

    let certificates = super::load_root_certificates(&root).expect("the indented END should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn tls13_rejects_rsa_pkcs1_and_sha1_schemes() {
    use rustls::SignatureScheme;

    for scheme in [
        SignatureScheme::RSA_PKCS1_SHA1,
        SignatureScheme::RSA_PKCS1_SHA256,
        SignatureScheme::RSA_PKCS1_SHA384,
        SignatureScheme::RSA_PKCS1_SHA512,
    ] {
        assert!(!super::tls13_scheme_allowed(scheme), "{scheme:?}");
    }
    for scheme in [
        SignatureScheme::RSA_PSS_SHA256,
        SignatureScheme::RSA_PSS_SHA384,
        SignatureScheme::RSA_PSS_SHA512,
        SignatureScheme::ECDSA_NISTP256_SHA256,
        SignatureScheme::ED25519,
    ] {
        assert!(super::tls13_scheme_allowed(scheme), "{scheme:?}");
    }
}

#[test]
fn pinned_dns_names_reject_short_wildcards_and_handle_trailing_dots() {
    assert!(!super::dns_name_matches("*.com", "evil.com"));
    assert!(!super::dns_name_matches("*.a", "evil.a"));
    assert!(!super::dns_name_matches("*.com.", "a.com."));
    assert!(super::dns_name_matches("db.example.com", "db.example.com."));
    assert!(super::dns_name_matches("*.example.com", "db.example.com."));
    assert!(!super::dns_name_matches(
        "localhost",
        "localhost\0.evil.com"
    ));
    assert!(!super::dns_name_matches(
        "localhost\0.evil.com",
        "localhost"
    ));
}

#[test]
#[ignore = "requires the openssl command"]
fn a_root_certificate_with_trailing_der_bytes_is_rejected() {
    let scratch = Scratch::new("trailing_der");
    let pem_path = scratch.write("ca.pem", TEST_CA_PEM);
    let der_path = scratch.0.join("ca.der");
    let b64_path = scratch.0.join("ca.b64");

    let status = std::process::Command::new("openssl")
        .args(["x509", "-in", &pem_path, "-outform", "DER", "-out"])
        .arg(&der_path)
        .status()
        .expect("run openssl x509");
    assert!(status.success());
    {
        use std::io::Write;
        let mut der = std::fs::OpenOptions::new()
            .append(true)
            .open(&der_path)
            .expect("open DER file");
        der.write_all(&[0]).expect("append a trailing byte");
    }
    let status = std::process::Command::new("openssl")
        .args(["base64", "-in"])
        .arg(&der_path)
        .arg("-out")
        .arg(&b64_path)
        .status()
        .expect("run openssl base64");
    assert!(status.success());
    let body = std::fs::read_to_string(&b64_path).expect("read base64 body");
    let root = scratch.write(
        "trailing.pem",
        &format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n"),
    );

    let result = super::load_root_certificates(&root);

    assert!(
        matches!(result, Err(DbError::ConnectionFailed(_))),
        "trailing DER bytes must reject the certificate: {result:?}"
    );
}

#[test]
fn a_public_key_with_unused_bits_is_refused() {
    use std::borrow::Cow;
    use x509_parser::asn1_rs::{BitString, Oid};
    use x509_parser::x509::{AlgorithmIdentifier, SubjectPublicKeyInfo};

    let oid = Oid::from(&[1, 2, 840, 113549, 1, 1, 1]).expect("rsaEncryption OID");
    let spki = SubjectPublicKeyInfo {
        algorithm: AlgorithmIdentifier::new(oid, None),
        subject_public_key: BitString {
            unused_bits: 1,
            data: Cow::Borrowed(&[0x01]),
        },
        raw: &[],
    };

    assert!(super::pinned_public_key(&spki).is_none());
}

#[test]
fn a_client_certificate_with_the_old_x509_label_loads() {
    let scratch = Scratch::new("client_x509_label");
    let old_label = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN X509 CERTIFICATE")
        .replace("END CERTIFICATE", "END X509 CERTIFICATE");
    let cert_path = scratch.write("client.pem", &old_label);
    let key_path = scratch.write("client.key", TEST_CLIENT_KEY_PEM);
    let files = super::PgTlsFiles {
        client_cert_path: Some(cert_path),
        client_key_path: Some(key_path),
        ..Default::default()
    };

    let identity = super::load_client_identity(&files).expect("the old label should load");

    assert!(identity.is_some());
}

#[test]
fn a_client_certificate_without_a_certificate_block_is_rejected() {
    let scratch = Scratch::new("client_no_cert");
    let cert_path = scratch.write("client.pem", TEST_CLIENT_KEY_PEM);
    let key_path = scratch.write("client.key", TEST_CLIENT_KEY_PEM);
    let files = super::PgTlsFiles {
        client_cert_path: Some(cert_path),
        client_key_path: Some(key_path),
        ..Default::default()
    };

    let Err(DbError::ConnectionFailed(error)) = super::load_client_identity(&files) else {
        panic!("a file without a certificate must be rejected");
    };

    assert!(
        error.to_string().contains("no PEM certificates found"),
        "{error}"
    );
}

#[test]
fn a_client_certificate_with_a_broken_block_is_rejected() {
    let scratch = Scratch::new("client_broken_cert");
    let broken =
        format!("{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----\n");
    let cert_path = scratch.write("client.pem", &broken);
    let key_path = scratch.write("client.key", TEST_CLIENT_KEY_PEM);
    let files = super::PgTlsFiles {
        client_cert_path: Some(cert_path),
        client_key_path: Some(key_path),
        ..Default::default()
    };

    let Err(DbError::ConnectionFailed(error)) = super::load_client_identity(&files) else {
        panic!("a broken certificate block must be rejected");
    };

    assert!(
        error.to_string().contains("malformed PEM certificate"),
        "{error}"
    );
}
