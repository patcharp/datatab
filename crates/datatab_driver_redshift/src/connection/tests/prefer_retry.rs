use super::super::{RedshiftSslMode, should_retry_without_tls};
use std::io::{Error, ErrorKind};

#[test]
fn prefer_does_not_retry_an_io_reset_before_the_ssl_reply() {
    let error = Error::new(
        ErrorKind::ConnectionReset,
        "connection reset before the SSL negotiation response",
    );

    assert!(
        !should_retry_without_tls(RedshiftSslMode::Prefer, &error),
        "an I/O reset before the SSL response must not retry the login in clear text"
    );
}

#[test]
fn prefer_does_not_retry_an_error_without_a_source() {
    let error = Error::other("plain I/O failure");

    assert!(!should_retry_without_tls(RedshiftSslMode::Prefer, &error));
}

#[test]
fn only_prefer_retries_an_error_with_a_rustls_source() {
    let rustls_error = rustls::Error::General("handshake failed".to_string());
    let error = Error::new(ErrorKind::InvalidData, rustls_error);

    assert!(should_retry_without_tls(RedshiftSslMode::Prefer, &error));
    for mode in [
        RedshiftSslMode::Disable,
        RedshiftSslMode::Require,
        RedshiftSslMode::VerifyCa,
        RedshiftSslMode::VerifyFull,
    ] {
        assert!(
            !should_retry_without_tls(mode, &error),
            "{mode:?} must not retry in clear text"
        );
    }
}
