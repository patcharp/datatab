use super::{TEST_CA_PEM, TEST_CLIENT_KEY_PEM, write_temp_file};
use crate::connection::{RedshiftSslMode, RedshiftTlsCerts, TlsVerification};
use crate::tls_adapter::{build_client_config, load_root_certificates};
use datatab_core::DbError;

fn missing_ca() -> RedshiftTlsCerts {
    RedshiftTlsCerts {
        root_cert_path: Some(
            std::env::temp_dir()
                .join("datatab_redshift_tls_missing_ca_does_not_exist")
                .to_string_lossy()
                .into_owned(),
        ),
        ..Default::default()
    }
}

fn load(contents: &[u8]) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>, DbError> {
    let path = write_temp_file("connector_ca", contents);
    let result = load_root_certificates(&path.to_string_lossy());
    if let Err(error) = std::fs::remove_file(&path) {
        panic!("failed to remove fixture: {error}");
    }
    result
}

#[test]
fn require_ignores_a_missing_root_certificate() {
    for mode in [RedshiftSslMode::Require, RedshiftSslMode::Prefer] {
        let result = build_client_config(mode.tls_verification(), &missing_ca(), false);

        assert!(
            result.is_ok(),
            "{mode:?} must ignore a missing root CA: {result:?}"
        );
    }
}

#[test]
fn verify_modes_report_a_missing_root_certificate() {
    let certs = missing_ca();

    for mode in [RedshiftSslMode::VerifyCa, RedshiftSslMode::VerifyFull] {
        let result = build_client_config(mode.tls_verification(), &certs, false);
        let Err(DbError::ConnectionFailed(error)) = result else {
            panic!("{mode:?} must report a missing root CA");
        };
        let message = error.to_string();
        assert!(message.contains("Failed to read TLS root certificate"));
        assert!(
            message.contains(
                certs
                    .root_cert_path
                    .as_deref()
                    .expect("the fixture names a path")
            )
        );
    }
}

#[test]
fn verify_modes_load_a_valid_root_certificate() {
    let path = write_temp_file("connector_ca", TEST_CA_PEM.as_bytes());
    let certs = RedshiftTlsCerts {
        root_cert_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let results = [RedshiftSslMode::VerifyCa, RedshiftSslMode::VerifyFull]
        .map(|mode| build_client_config(mode.tls_verification(), &certs, false));
    std::fs::remove_file(&path).expect("remove root CA fixture");

    for result in results {
        assert!(result.is_ok(), "valid root CA must load: {result:?}");
    }
}

#[test]
fn a_bundle_loads_every_certificate() {
    let bundle = format!("{TEST_CA_PEM}{TEST_CA_PEM}");
    let certificates = load(bundle.as_bytes()).expect("a two-certificate bundle should load");

    assert_eq!(certificates.len(), 2, "every certificate must be loaded");
}

#[test]
fn a_cr_only_bundle_loads_every_certificate() {
    let bundle = format!("{TEST_CA_PEM}{TEST_CA_PEM}").replace('\n', "\r");
    let certificates = load(bundle.as_bytes()).expect("a CR-only bundle should load");

    assert_eq!(certificates.len(), 2, "every certificate must be loaded");
}

#[test]
fn a_cr_only_single_certificate_loads() {
    let certificate = TEST_CA_PEM.replace('\n', "\r");
    let certificates = load(certificate.as_bytes()).expect("a CR-only certificate should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_trusted_certificate_only_file_is_rejected() {
    let trusted = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN TRUSTED CERTIFICATE")
        .replace("END CERTIFICATE", "END TRUSTED CERTIFICATE");

    let Err(DbError::ConnectionFailed(error)) = load(trusted.as_bytes()) else {
        panic!("a file with only a TRUSTED CERTIFICATE block has no certificate");
    };
    assert!(error.to_string().contains("no PEM certificates found"));
}

#[test]
fn a_trusted_certificate_beside_a_normal_one_is_skipped() {
    let trusted = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN TRUSTED CERTIFICATE")
        .replace("END CERTIFICATE", "END TRUSTED CERTIFICATE");
    let bundle = format!("{trusted}{TEST_CA_PEM}");

    let certificates = load(bundle.as_bytes()).expect("the normal certificate should load");

    assert_eq!(certificates.len(), 1, "the trusted block must be skipped");
}

#[test]
fn a_combined_certificate_and_private_key_bundle_loads_the_certificate() {
    for bundle in [
        format!("{TEST_CA_PEM}{TEST_CLIENT_KEY_PEM}"),
        format!("{TEST_CLIENT_KEY_PEM}{TEST_CA_PEM}"),
    ] {
        let certificates = load(bundle.as_bytes()).expect("a certificate beside a key should load");
        assert_eq!(certificates.len(), 1, "the private key must be skipped");
    }
}

#[test]
fn rfc7468_banners_comments_crlf_and_trailing_whitespace_load() {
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

    let certificates = load(bundle.as_bytes()).expect("banners and CRLF should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_certificate_without_a_final_newline_loads() {
    let certificate = TEST_CA_PEM.trim_end_matches('\n');
    let certificates = load(certificate.as_bytes()).expect("a last END line without a newline");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn the_old_x509_certificate_label_loads() {
    let old_label = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN X509 CERTIFICATE")
        .replace("END CERTIFICATE", "END X509 CERTIFICATE");
    let certificates = load(old_label.as_bytes()).expect("the old label should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn an_empty_file_is_rejected() {
    let Err(DbError::ConnectionFailed(error)) = load(b"") else {
        panic!("an empty file has no certificate");
    };
    assert!(error.to_string().contains("no PEM certificates found"));
}

#[test]
fn a_text_only_file_is_rejected() {
    let Err(DbError::ConnectionFailed(error)) = load(b"not a certificate at all") else {
        panic!("a text file has no certificate");
    };
    assert!(error.to_string().contains("no PEM certificates found"));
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
        let Err(DbError::ConnectionFailed(error)) = load(broken.as_bytes()) else {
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
fn load_errors_never_hold_file_contents() {
    let broken = format!(
        "{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nFILESECRETBYTES\n-----END CERTIFICATE-----\n"
    );
    let Err(DbError::ConnectionFailed(error)) = load(broken.as_bytes()) else {
        panic!("the second block must fail");
    };

    assert!(!error.to_string().contains("FILESECRETBYTES"));
}

#[test]
fn the_verify_flags_still_mean_what_they_meant() {
    assert_eq!(
        RedshiftSslMode::VerifyCa.tls_verification(),
        TlsVerification {
            chain: true,
            hostname: false,
        }
    );
    assert_eq!(
        RedshiftSslMode::VerifyFull.tls_verification(),
        TlsVerification {
            chain: true,
            hostname: true,
        }
    );
}

#[test]
fn a_malformed_private_key_block_is_skipped() {
    let bundle =
        format!("{TEST_CA_PEM}-----BEGIN RSA PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n");

    let certificates = load(bundle.as_bytes()).expect("the certificate should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn a_begin_marker_without_closing_hyphens_is_rejected() {
    let Err(DbError::ConnectionFailed(error)) =
        load(b"-----BEGIN CERTIFICATE\nMIIB\n-----END CERTIFICATE-----\n")
    else {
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
    let bundle = TEST_CA_PEM.replace("-----END CERTIFICATE-----", "  -----END CERTIFICATE-----");

    let certificates = load(bundle.as_bytes()).expect("the indented END should load");

    assert_eq!(certificates.len(), 1);
}

#[test]
fn pinned_dns_names_reject_short_wildcards_and_handle_trailing_dots() {
    assert!(!crate::tls_adapter::dns_name_matches("*.com", "evil.com"));
    assert!(!crate::tls_adapter::dns_name_matches("*.a", "evil.a"));
    assert!(!crate::tls_adapter::dns_name_matches("*.com.", "a.com."));
    assert!(crate::tls_adapter::dns_name_matches(
        "db.example.com",
        "db.example.com."
    ));
    assert!(crate::tls_adapter::dns_name_matches(
        "*.example.com",
        "db.example.com."
    ));
    assert!(!crate::tls_adapter::dns_name_matches(
        "localhost",
        "localhost\0.evil.com"
    ));
    assert!(!crate::tls_adapter::dns_name_matches(
        "localhost\0.evil.com",
        "localhost"
    ));
}

#[test]
#[ignore = "requires the openssl command"]
fn a_root_certificate_with_trailing_der_bytes_is_rejected() {
    let pem_path = write_temp_file("trailing_der_ca", TEST_CA_PEM.as_bytes());
    let der_path = pem_path.with_extension("der");
    let b64_path = pem_path.with_extension("b64");

    let status = std::process::Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&pem_path)
        .args(["-outform", "DER", "-out"])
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
    let root = write_temp_file(
        "trailing_ca",
        format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n").as_bytes(),
    );

    let result = load_root_certificates(&root.to_string_lossy());

    for path in [&pem_path, &der_path, &b64_path, &root] {
        if let Err(error) = std::fs::remove_file(path) {
            eprintln!("failed to remove {}: {error}", path.display());
        }
    }
    assert!(
        matches!(result, Err(DbError::ConnectionFailed(_))),
        "trailing DER bytes must reject the certificate: {result:?}"
    );
}

#[test]
fn a_client_certificate_with_the_old_x509_label_loads() {
    let old_label = TEST_CA_PEM
        .replace("BEGIN CERTIFICATE", "BEGIN X509 CERTIFICATE")
        .replace("END CERTIFICATE", "END X509 CERTIFICATE");
    let cert_path = write_temp_file("client_x509_label", old_label.as_bytes());
    let key_path = write_temp_file("client_x509_key", TEST_CLIENT_KEY_PEM.as_bytes());
    let certs = RedshiftTlsCerts {
        root_cert_path: None,
        client_cert_path: Some(cert_path.to_string_lossy().into_owned()),
        client_key_path: Some(key_path.to_string_lossy().into_owned()),
    };

    let identity =
        crate::tls_adapter::load_client_identity(&certs).expect("the old label should load");
    for path in [&cert_path, &key_path] {
        if let Err(error) = std::fs::remove_file(path) {
            eprintln!("failed to remove {}: {error}", path.display());
        }
    }

    assert!(identity.is_some());
}

#[test]
fn a_client_certificate_without_a_certificate_block_is_rejected() {
    let cert_path = write_temp_file("client_no_cert", TEST_CLIENT_KEY_PEM.as_bytes());
    let key_path = write_temp_file("client_no_cert_key", TEST_CLIENT_KEY_PEM.as_bytes());
    let certs = RedshiftTlsCerts {
        root_cert_path: None,
        client_cert_path: Some(cert_path.to_string_lossy().into_owned()),
        client_key_path: Some(key_path.to_string_lossy().into_owned()),
    };

    let result = crate::tls_adapter::load_client_identity(&certs);

    for path in [&cert_path, &key_path] {
        if let Err(error) = std::fs::remove_file(path) {
            eprintln!("failed to remove {}: {error}", path.display());
        }
    }
    let Err(DbError::ConnectionFailed(error)) = result else {
        panic!("a file without a certificate must be rejected");
    };
    assert!(
        error.to_string().contains("no PEM certificates found"),
        "{error}"
    );
}

#[test]
fn a_client_certificate_with_a_broken_block_is_rejected() {
    let broken =
        format!("{TEST_CA_PEM}-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----\n");
    let cert_path = write_temp_file("client_broken_cert", broken.as_bytes());
    let key_path = write_temp_file("client_broken_key", TEST_CLIENT_KEY_PEM.as_bytes());
    let certs = RedshiftTlsCerts {
        root_cert_path: None,
        client_cert_path: Some(cert_path.to_string_lossy().into_owned()),
        client_key_path: Some(key_path.to_string_lossy().into_owned()),
    };

    let result = crate::tls_adapter::load_client_identity(&certs);

    for path in [&cert_path, &key_path] {
        if let Err(error) = std::fs::remove_file(path) {
            eprintln!("failed to remove {}: {error}", path.display());
        }
    }
    let Err(DbError::ConnectionFailed(error)) = result else {
        panic!("a broken certificate block must be rejected");
    };
    assert!(
        error.to_string().contains("malformed PEM certificate"),
        "{error}"
    );
}
