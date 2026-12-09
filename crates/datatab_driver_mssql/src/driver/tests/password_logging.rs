use std::cell::RefCell;
use std::sync::Once;

use super::super::*;

thread_local! {
    static URI_LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct UriLogger;

impl log::Log for UriLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target() == "datatab_driver_mssql::driver"
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            URI_LOGS.with_borrow_mut(|logs| logs.push(record.args().to_string()));
        }
    }

    fn flush(&self) {}
}

fn start_uri_log_capture() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&UriLogger).expect("install URI test logger");
        log::set_max_level(log::LevelFilter::Info);
    });
    URI_LOGS.with_borrow_mut(Vec::clear);
}

fn uri_error_message(error: DbError) -> String {
    match error {
        DbError::ConnectionFailed(formatted) => formatted.message,
        other => panic!("unexpected connection error: {other}"),
    }
}

#[test]
fn uri_logs_and_errors_hide_non_url_connection_strings() {
    let cases: &[(&str, bool, &[&str])] = &[
        ("Server=h;Pass{word}=secret", true, &["secret"]),
        ("Server=h;Password=*** secret", true, &["secret"]),
        ("jdbc:sqlserver://h:1433;p{w}d=secret", true, &["secret"]),
        ("Server=h;Pass\nword=secret", true, &["secret"]),
        (
            "jdbc:sqlserver://h:1433;password=***&secret",
            true,
            &["secret"],
        ),
        (
            "Server=h;User Id=u;Password='fake-secret;a=b';",
            true,
            &["fake-secret", "a=b"],
        ),
        (
            "jdbc:sqlserver://h:1433;user=u;password={fake-secret;a=b}",
            true,
            &["fake-secret", "a=b"],
        ),
        (
            "Server=h;Password='fake-secret;part=tail",
            false,
            &["fake-secret", "part=tail"],
        ),
        (
            "jdbc:sqlserver://h:1433;password={fake-secret;part=tail",
            false,
            &["fake-secret", "part=tail"],
        ),
        ("jdbc:sqlserver://h:1433;password=é", false, &["é"]),
        ("SQLSERVER://u:fake-secret@h/db", false, &["fake-secret"]),
        (" sqlserver://u:fake-secret@h/db", false, &["fake-secret"]),
    ];
    let driver = MssqlDriver::new();
    for &(uri, parses, fragments) in cases {
        assert_eq!(uri_tunnel::parse_direct(uri).is_ok(), parses, "{uri:?}");
        start_uri_log_capture();
        let (error, expected) = if parses {
            log_mssql_uri_connecting(uri);
            let error = tiberius::error::Error::Conversion("simulated connection failure".into());
            (
                format_mssql_uri_error(&error, uri),
                "Connection error with URI connection string: Conversion error: simulated connection failure",
            )
        } else {
            let error = match driver.connect_with_uri(uri, None) {
                Err(error) => error,
                Ok(_) => panic!("malformed connection string must fail"),
            };
            (error, "Invalid SQL Server connection string")
        };
        let message = uri_error_message(error);
        for fragment in fragments {
            assert!(!message.contains(fragment), "{message}");
        }
        assert_eq!(message, expected);
        URI_LOGS.with_borrow(|logs| {
            assert_eq!(logs.len(), 2, "{logs:?}");
            for fragment in fragments {
                assert!(logs.iter().all(|line| !line.contains(fragment)), "{logs:?}");
            }
            assert_eq!(
                logs[0],
                "Connecting to SQL Server via URI connection string"
            );
            assert_eq!(
                logs[1],
                format!("SQL Server URI connection failed: {expected}")
            );
        });
    }
}

#[test]
fn uri_errors_keep_the_masked_url_and_failure_details() {
    for scheme in ["sqlserver", "mssql"] {
        let uri = format!("{scheme}://u:fake-secret@h/db");
        assert!(uri_tunnel::parse_direct(&uri).is_ok());
        start_uri_log_capture();
        log_mssql_uri_connecting(&uri);
        let error = tiberius::error::Error::Conversion("simulated connection failure".into());
        let message = uri_error_message(format_mssql_uri_error(&error, &uri));
        let expected = format!(
            "Connection error with URI {scheme}://u:***@h/db: Conversion error: simulated connection failure"
        );
        assert_eq!(message, expected);
        URI_LOGS.with_borrow(|logs| {
            assert_eq!(logs.len(), 2, "{logs:?}");
            assert_eq!(
                logs[0],
                format!("Connecting to SQL Server via URI {scheme}://u:***@h/db")
            );
            assert_eq!(
                logs[1],
                format!("SQL Server URI connection failed: {expected}")
            );
        });
    }
}

#[test]
fn uri_parse_failures_mask_sql_server_userinfo_across_url_delimiters() {
    let driver = MssqlDriver::new();
    for delimiter in [' ', '/', '?', '#'] {
        let uri = format!("sqlserver://u:fake{delimiter}secret@h:bad/db");
        assert!(uri_tunnel::parse_direct(&uri).is_err());
        start_uri_log_capture();
        let error = match driver.connect_with_uri(&uri, None) {
            Err(error) => error,
            Ok(_) => panic!("malformed URI must fail"),
        };
        let message = uri_error_message(error);
        assert!(message.contains("sqlserver://u:***@h:bad/db"), "{message}");
        URI_LOGS.with_borrow(|logs| {
            assert_eq!(logs.len(), 2, "{logs:?}");
            assert!(logs.iter().all(|line| !line.contains("secret")), "{logs:?}");
        });
    }
}

#[test]
fn uri_parse_failures_mask_overlapping_password_ranges() {
    let driver = MssqlDriver::new();
    for uri in [
        "sqlserver://h:1433;password=left-secret/right-secret@third-secret:bad/db",
        "mssql://h:bad?password=left-secret@right-secret:bad/db",
    ] {
        assert!(uri_tunnel::parse_direct(uri).is_err());
        start_uri_log_capture();
        let error = match driver.connect_with_uri(uri, None) {
            Err(error) => error,
            Ok(_) => panic!("malformed URI must fail"),
        };
        let message = uri_error_message(error);
        assert!(!message.contains("-secret"), "{message}");
        assert!(message.contains("[connection string hidden]"), "{message}");
        URI_LOGS.with_borrow(|logs| {
            assert_eq!(logs.len(), 2, "{logs:?}");
            assert!(
                logs.iter().all(|line| !line.contains("-secret")),
                "{logs:?}"
            );
        });
    }
}

#[test]
fn driver_source_omits_password_metadata() {
    let source = include_str!("../../driver.rs");

    let forbidden_markers = ["password_fingerprint", "password_bytes"]
        .into_iter()
        .filter(|marker| source.contains(marker))
        .collect::<Vec<_>>();

    assert!(
        forbidden_markers.is_empty(),
        "SQL Server driver source contains password logging markers: {forbidden_markers:?}"
    );
}
