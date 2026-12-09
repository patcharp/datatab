use datatab_core::{
    ConnectionErrorFormatter, DbError, ErrorLocation, ErrorPosition, FormattedError,
    QueryErrorFormatter,
};

/// Formats `postgres::Error` values raised by the Redshift wire client into
/// structured, human-readable messages.
///
/// Mirrors `datatab_driver_postgres::PostgresErrorFormatter` (same underlying
/// wire client and SQLSTATE conventions), with messaging adapted to Redshift's
/// managed-cluster deployment model (VPC reachability, security groups)
/// instead of a self-hosted server.
pub struct RedshiftErrorFormatter;

impl RedshiftErrorFormatter {
    fn format_redshift_error(e: &postgres::Error) -> FormattedError {
        if let Some(db_error) = e.as_db_error() {
            let mut formatted = FormattedError::new(db_error.message());

            if let Some(detail) = db_error.detail() {
                formatted = formatted.with_detail(detail);
            }

            if let Some(hint) = db_error.hint() {
                formatted = formatted.with_hint(hint);
            }

            formatted = formatted.with_code(db_error.code().code());

            if let Some(position) = Self::statement_position(db_error.position()) {
                formatted = formatted.with_position(position);
            }

            let has_location = db_error.table().is_some()
                || db_error.column().is_some()
                || db_error.constraint().is_some()
                || db_error.schema().is_some();

            if has_location {
                let mut location = ErrorLocation::new();

                if let Some(schema) = db_error.schema() {
                    location = location.with_schema(schema);
                }
                if let Some(table) = db_error.table() {
                    location = location.with_table(table);
                }
                if let Some(column) = db_error.column() {
                    location = location.with_column(column);
                }
                if let Some(constraint) = db_error.constraint() {
                    location = location.with_constraint(constraint);
                }

                formatted = formatted.with_location(location);
            }

            formatted
        } else {
            FormattedError::new(Self::flatten_error(e))
        }
    }

    /// The server's error position, when it points into the statement the user
    /// submitted.
    ///
    /// Redshift reports it the way PostgreSQL does: the first character of the
    /// statement is 1, and `ErrorPosition::from_one_based_character` is the one
    /// place that removes the leading one. An `Internal` position indexes a
    /// query the server generated, which the editor never holds, so it is left
    /// out rather than applied to the user's text.
    fn statement_position(
        position: Option<&postgres::error::ErrorPosition>,
    ) -> Option<ErrorPosition> {
        match position? {
            postgres::error::ErrorPosition::Original(one_based) => {
                Some(ErrorPosition::from_one_based_character(*one_based))
            }
            postgres::error::ErrorPosition::Internal { .. } => None,
        }
    }

    /// Flattens a `postgres::Error` into text the user-facing formatters can
    /// match on. tokio-postgres' `Display` names only the error kind — a
    /// server-rejected startup formats as just "db error" — so the server's
    /// message (via `as_db_error`) or the underlying cause chain has to be
    /// appended explicitly.
    ///
    /// Verbatim copy of `PostgresErrorFormatter::flatten_error` — `datatab_core`
    /// cannot own it because it does not depend on `postgres`; keep the two
    /// in sync.
    fn flatten_error(error: &postgres::Error) -> String {
        use std::error::Error as _;

        if let Some(db_error) = error.as_db_error() {
            let mut text = format!(
                "{}: {} (SQLSTATE {})",
                db_error.severity(),
                db_error.message(),
                db_error.code().code()
            );
            if let Some(detail) = db_error.detail() {
                text.push_str("\nDETAIL: ");
                text.push_str(detail);
            }
            if let Some(hint) = db_error.hint() {
                text.push_str("\nHINT: ");
                text.push_str(hint);
            }
            return text;
        }

        let mut text = error.to_string();
        let mut cause = error.source();
        while let Some(source) = cause {
            text.push_str(": ");
            text.push_str(&source.to_string());
            cause = source.source();
        }
        text
    }

    fn format_connection_message(source: &str, host: &str, port: u16) -> String {
        if source.contains("timed out") {
            format!(
                "Connection to {host}:{port} timed out. Check that the cluster endpoint is reachable and the port is open."
            )
        } else if source.contains("Connection refused") {
            format!(
                "Connection refused at {host}:{port}. Verify the Redshift cluster is available and reachable from this network (VPC security group / public accessibility)."
            )
        } else if source.contains("password authentication failed") {
            "Authentication failed. Check your username and password.".to_string()
        } else if source.contains("does not exist") {
            format!("Database or user does not exist: {source}")
        } else if source.contains("no pg_hba.conf entry") {
            format!(
                "The cluster rejected the connection from this host. Check the cluster's security group inbound rules for {host}."
            )
        } else if source.contains("error connecting to server")
            || source.contains("could not connect")
        {
            format!(
                "Could not connect to {host}:{port}. The cluster may be unreachable, behind a firewall, or requires an SSH tunnel."
            )
        } else if source.contains("Name or service not known")
            || source.contains("nodename nor servname")
        {
            format!("Could not resolve cluster hostname: {host}")
        } else {
            format!("Connection error: {source}")
        }
    }
}

impl QueryErrorFormatter for RedshiftErrorFormatter {
    fn format_query_error(&self, error: &(dyn std::error::Error + 'static)) -> FormattedError {
        match error.downcast_ref::<postgres::Error>() {
            Some(pg_error) => Self::format_redshift_error(pg_error),
            None => FormattedError::new(error.to_string()),
        }
    }
}

impl ConnectionErrorFormatter for RedshiftErrorFormatter {
    fn format_connection_error(
        &self,
        error: &(dyn std::error::Error + 'static),
        host: &str,
        port: u16,
    ) -> FormattedError {
        if let Some(message) = tls_error_message(error, &format!("{host}:{port}")) {
            return FormattedError::new(message);
        }

        let source = error
            .downcast_ref::<postgres::Error>()
            .map(Self::flatten_error)
            .unwrap_or_else(|| error.to_string());
        let message = Self::format_connection_message(&source, host, port);
        FormattedError::new(message)
    }

    fn format_uri_error(
        &self,
        error: &(dyn std::error::Error + 'static),
        sanitized_uri: &str,
    ) -> FormattedError {
        if let Some(message) = tls_error_message(error, sanitized_uri) {
            return FormattedError::new(message);
        }

        let source = error
            .downcast_ref::<postgres::Error>()
            .map(Self::flatten_error)
            .unwrap_or_else(|| error.to_string());

        let message = if source.contains("password authentication failed") {
            "Authentication failed. Check your username and password in the URI.".to_string()
        } else if source.contains("does not exist") {
            format!("Database or user does not exist: {source}")
        } else if source.contains("invalid connection string") {
            format!("Invalid connection URI format: {sanitized_uri}")
        } else {
            format!("Connection error with URI {sanitized_uri}: {source}")
        };

        FormattedError::new(message)
    }
}

/// Turns a rustls handshake or certificate error into plain words. The target
/// is `host:port` for a form or SSH connection and the sanitized URI for a URI
/// connection; no certificate contents or key material are ever included.
fn tls_error_message(error: &(dyn std::error::Error + 'static), target: &str) -> Option<String> {
    let mut pending: Vec<&(dyn std::error::Error + 'static)> = vec![error];
    let mut seen = 0;
    while let Some(source) = pending.pop() {
        seen += 1;
        if seen > 32 {
            break;
        }
        if let Some(rustls) = source.downcast_ref::<rustls::Error>() {
            return Some(describe_rustls_error(rustls, target));
        }
        if let Some(io_error) = source.downcast_ref::<std::io::Error>()
            && let Some(inner) = io_error.get_ref()
        {
            pending.push(inner);
        }
        if let Some(next) = source.source() {
            pending.push(next);
        }
    }
    None
}

pub(crate) fn describe_rustls_error(error: &rustls::Error, target: &str) -> String {
    use rustls::{AlertDescription, CertificateError, InvalidMessage, PeerIncompatible};

    match error {
        rustls::Error::PeerIncompatible(
            PeerIncompatible::ServerDoesNotSupportTls12Or13
            | PeerIncompatible::Tls12NotOffered
            | PeerIncompatible::Tls12NotOfferedOrEnabled,
        )
        | rustls::Error::AlertReceived(AlertDescription::ProtocolVersion)
        | rustls::Error::InvalidMessage(InvalidMessage::UnknownProtocolVersion) => format!(
            "TLS handshake with {target} failed: the server only offers TLS 1.0 or TLS 1.1, which DataTab no longer accepts. Upgrade the server to TLS 1.2 or TLS 1.3."
        ),
        rustls::Error::InvalidCertificate(
            CertificateError::UnsupportedSignatureAlgorithmContext {
                signature_algorithm_id,
                ..
            },
        ) if is_sha1_oid(signature_algorithm_id) => format!(
            "TLS certificate verification failed for {target}: the server's certificate is signed with SHA-1, which is no longer trusted. Replace it with a SHA-256 (or stronger) certificate."
        ),
        rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer) => format!(
            "TLS certificate verification failed for {target}: the server's certificate is not signed by a trusted CA. Set the root CA certificate file, or choose sslmode=require if you do not intend to verify the CA."
        ),
        rustls::Error::InvalidCertificate(CertificateError::NotValidForName) => format!(
            "TLS hostname verification failed for {target}: the server's certificate does not match the host. Connect using a name on the certificate, or use sslmode=verify-ca."
        ),
        rustls::Error::InvalidCertificate(CertificateError::NotValidForNameContext {
            presented,
            ..
        }) if presented.is_empty() => format!(
            "TLS hostname verification failed for {target}: the server's certificate has no Subject Alternative Name (SAN) entry. Reissue the certificate with a SAN, or use sslmode=verify-ca."
        ),
        rustls::Error::InvalidCertificate(CertificateError::NotValidForNameContext { .. }) => {
            format!(
                "TLS hostname verification failed for {target}: the server's certificate does not match the host. Connect using a name on the certificate, or use sslmode=verify-ca."
            )
        }
        rustls::Error::InvalidCertificate(
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. },
        ) => format!(
            "TLS certificate verification failed for {target}: the server's certificate has expired or is not yet valid."
        ),
        rustls::Error::InvalidCertificate(CertificateError::Other(other))
            if format!("{other:?}").contains("CaUsedAsEndEntity") =>
        {
            format!(
                "TLS certificate verification failed for {target}: the server presented a CA certificate (CA:TRUE) instead of a server leaf certificate."
            )
        }
        _ => format!("TLS handshake with {target} failed: {error}"),
    }
}

/// The bare and DER-wrapped forms of the SHA-1 signature OIDs webpki can
/// report: sha1WithRSA, ecdsa-with-SHA1, dsa-with-SHA1 and the obsolete
/// 1.3.14.3.2.29.
fn is_sha1_oid(oid: &[u8]) -> bool {
    let oid = oid
        .strip_prefix(&[0x06])
        .and_then(|rest| {
            let (length, body) = rest.split_first()?;
            let (oid_body, trailing) = body.split_at_checked(usize::from(*length))?;
            (trailing.is_empty() || trailing == [0x05, 0x00]).then_some(oid_body)
        })
        .unwrap_or(oid);

    matches!(
        oid,
        [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x05]
            | [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x01]
            | [0x2a, 0x86, 0x48, 0xce, 0x38, 0x04, 0x03]
            | [0x2b, 0x0e, 0x03, 0x02, 0x1d]
    )
}

pub(crate) static REDSHIFT_ERROR_FORMATTER: RedshiftErrorFormatter = RedshiftErrorFormatter;

pub(crate) fn format_redshift_connection_error(
    e: &postgres::Error,
    host: &str,
    port: u16,
) -> DbError {
    let formatted = REDSHIFT_ERROR_FORMATTER.format_connection_error(e, host, port);
    log::error!("Redshift connection failed: {}", formatted.message);
    formatted.into_connection_error()
}

pub(crate) fn format_redshift_query_error(e: &postgres::Error) -> DbError {
    let formatted = RedshiftErrorFormatter::format_redshift_error(e);
    log::error!("Redshift query failed: {}", formatted.to_display_string());
    formatted.into_query_error()
}

pub(crate) fn format_redshift_uri_error(e: &postgres::Error, uri: &str) -> DbError {
    let sanitized = crate::driver::sanitize_connection_string(uri);
    let formatted = REDSHIFT_ERROR_FORMATTER.format_uri_error(e, &sanitized);
    log::error!("Redshift URI connection failed: {}", formatted.message);
    formatted.into_connection_error()
}

#[cfg(test)]
mod tests {
    use super::{RedshiftErrorFormatter, format_redshift_connection_error};
    use datatab_core::{DbError, QueryErrorFormatter};

    #[test]
    fn connection_refused_maps_to_a_clear_message() {
        let message = RedshiftErrorFormatter::format_connection_message(
            "Connection refused",
            "cluster.example.com",
            5439,
        );
        assert!(message.contains("cluster.example.com:5439"));
        assert!(message.contains("Redshift cluster"));
    }

    #[test]
    fn timed_out_maps_to_a_clear_message() {
        let message = RedshiftErrorFormatter::format_connection_message(
            "timed out",
            "cluster.example.com",
            5439,
        );
        assert!(message.contains("timed out"));
        assert!(message.contains("cluster.example.com:5439"));
    }

    #[test]
    fn password_auth_failure_maps_to_a_clear_message() {
        let message = RedshiftErrorFormatter::format_connection_message(
            "password authentication failed for user \"awsuser\"",
            "cluster.example.com",
            5439,
        );
        assert_eq!(
            message,
            "Authentication failed. Check your username and password."
        );
    }

    #[test]
    fn unrecognized_source_falls_back_to_a_generic_but_non_empty_message() {
        let message =
            RedshiftErrorFormatter::format_connection_message("some odd io failure", "host", 5439);
        assert_eq!(message, "Connection error: some odd io failure");
        assert!(!message.is_empty());
    }

    #[test]
    fn flattened_server_text_routes_to_the_does_not_exist_branch() {
        let message = RedshiftErrorFormatter::format_connection_message(
            "FATAL: database \"dev\" does not exist (SQLSTATE 3D000)",
            "cluster.example.com",
            5439,
        );

        assert!(message.starts_with("Database or user does not exist:"));
        assert!(message.contains("FATAL: database \"dev\" does not exist"));
        assert!(message.contains("3D000"));
    }

    /// A genuine `postgres::Error` (client-side statement-timeout kind) with no
    /// `DbError` cause: confirms `format_query_error` falls back to the plain
    /// `Display` message rather than a raw `{:?}` Debug dump.
    #[test]
    fn query_error_without_db_cause_uses_display_not_debug() {
        let formatter = RedshiftErrorFormatter;
        let error = postgres::Error::__private_api_timeout();

        let formatted = formatter.format_query_error(&error);

        assert_eq!(formatted.message, error.to_string());
        assert!(!formatted.message.contains("ErrorInner"));
        assert!(!formatted.message.contains("Kind::"));
    }

    #[test]
    fn connection_error_helper_wraps_into_connection_failed_db_error() {
        let error = postgres::Error::__private_api_timeout();
        let db_error = format_redshift_connection_error(&error, "cluster.example.com", 5439);
        assert!(matches!(db_error, DbError::ConnectionFailed(_)));
    }

    /// Redshift counts the statement's first character as 1, like PostgreSQL,
    /// so a `position` of 5 must become offset 4.
    #[test]
    fn a_cluster_position_becomes_a_zero_based_character_offset() {
        let position = RedshiftErrorFormatter::statement_position(Some(
            &postgres::error::ErrorPosition::Original(5),
        ))
        .expect("an original position is the statement's own");

        assert_eq!(position.character_offset, Some(4));
        assert_eq!(position.resolve_character_offset("SELEC * FROM t"), Some(4));
    }

    /// A position of an internally generated query indexes text the editor
    /// never holds, so it must not move the cursor in the user's statement.
    #[test]
    fn a_position_in_an_internal_query_is_left_out() {
        let internal = postgres::error::ErrorPosition::Internal {
            position: 2,
            query: "SELECT internal()".to_string(),
        };

        assert_eq!(
            RedshiftErrorFormatter::statement_position(Some(&internal)),
            None
        );
        assert_eq!(RedshiftErrorFormatter::statement_position(None), None);
    }
}

#[cfg(test)]
mod tls_error_tests {
    use super::{describe_rustls_error, is_sha1_oid};
    use rustls::{CertificateError, PeerIncompatible};

    const SHA1_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x05];

    #[test]
    fn a_tls_10_or_11_server_is_described_in_plain_words() {
        let error =
            rustls::Error::PeerIncompatible(PeerIncompatible::ServerDoesNotSupportTls12Or13);

        let message = describe_rustls_error(&error, "cluster.example.com:5439");

        assert!(message.contains("only offers TLS 1.0 or TLS 1.1"));
        assert!(message.contains("Upgrade the server to TLS 1.2 or TLS 1.3"));
    }

    #[test]
    fn a_sha1_certificate_is_described_in_plain_words() {
        let error = rustls::Error::InvalidCertificate(
            CertificateError::UnsupportedSignatureAlgorithmContext {
                signature_algorithm_id: SHA1_WITH_RSA.to_vec(),
                supported_algorithms: Vec::new(),
            },
        );

        let message = describe_rustls_error(&error, "cluster.example.com:5439");

        assert!(message.contains("signed with SHA-1"));
        assert!(message.contains("Replace it with a SHA-256"));
    }

    #[test]
    fn the_sha1_oid_is_recognised_bare_and_der_wrapped() {
        assert!(is_sha1_oid(SHA1_WITH_RSA));

        let mut wrapped = vec![0x06, SHA1_WITH_RSA.len() as u8];
        wrapped.extend_from_slice(SHA1_WITH_RSA);
        assert!(is_sha1_oid(&wrapped));
    }

    #[test]
    fn an_unknown_issuer_names_the_root_ca_file_and_require() {
        let message = describe_rustls_error(
            &CertificateError::UnknownIssuer.into(),
            "cluster.example.com:5439",
        );

        assert!(message.contains("not signed by a trusted CA"));
        assert!(message.contains("root CA certificate file"));
        assert!(message.contains("sslmode=require"));
    }
}
