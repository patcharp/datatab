use super::super::{describe_rustls_error, is_sha1_oid};
use rustls::pki_types::ServerName;
use rustls::{CertificateError, PeerIncompatible};

const SHA1_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x05];

fn unsupported_signature(oid: Vec<u8>) -> rustls::Error {
    rustls::Error::InvalidCertificate(CertificateError::UnsupportedSignatureAlgorithmContext {
        signature_algorithm_id: oid,
        supported_algorithms: Vec::new(),
    })
}

#[test]
fn a_tls_10_or_11_server_is_described_in_plain_words() {
    let error = rustls::Error::PeerIncompatible(PeerIncompatible::ServerDoesNotSupportTls12Or13);

    let message = describe_rustls_error(&error, "db.example.com:5432");

    assert!(message.contains("only offers TLS 1.0 or TLS 1.1"));
    assert!(message.contains("Upgrade the server to TLS 1.2 or TLS 1.3"));
    assert!(message.contains("db.example.com:5432"));
}

#[test]
fn a_sha1_certificate_is_described_in_plain_words() {
    let message = describe_rustls_error(
        &unsupported_signature(SHA1_WITH_RSA.to_vec()),
        "db.example.com:5432",
    );

    assert!(message.contains("signed with SHA-1"));
    assert!(message.contains("Replace it with a SHA-256"));
}

#[test]
fn the_sha1_oid_is_recognised_bare_and_der_wrapped() {
    assert!(is_sha1_oid(SHA1_WITH_RSA));

    let mut wrapped = vec![0x06, SHA1_WITH_RSA.len() as u8];
    wrapped.extend_from_slice(SHA1_WITH_RSA);
    assert!(is_sha1_oid(&wrapped));

    assert!(!is_sha1_oid(&[
        0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b
    ]));
}

#[test]
fn an_unknown_issuer_names_the_root_ca_file_and_require() {
    let message = describe_rustls_error(
        &CertificateError::UnknownIssuer.into(),
        "db.example.com:5432",
    );

    assert!(message.contains("not signed by a trusted CA"));
    assert!(message.contains("root CA certificate file"));
    assert!(message.contains("sslmode=require"));
}

#[test]
fn a_missing_san_is_named_as_such() {
    let error = rustls::Error::InvalidCertificate(CertificateError::NotValidForNameContext {
        expected: ServerName::try_from("localhost".to_string()).expect("server name"),
        presented: Vec::new(),
    });

    let message = describe_rustls_error(&error, "db.example.com:5432");

    assert!(message.contains("no Subject Alternative Name"));
    assert!(message.contains("sslmode=verify-ca"));
}

#[test]
fn an_expired_certificate_is_named_as_such() {
    let message = describe_rustls_error(&CertificateError::Expired.into(), "db.example.com:5432");

    assert!(message.contains("expired or is not yet valid"));
}
