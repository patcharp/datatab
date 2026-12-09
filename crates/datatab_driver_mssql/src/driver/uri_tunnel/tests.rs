use std::io::ErrorKind;
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use datatab_core::DbDriver;
use datatab_core::ssh_refusal::TUNNEL_NOT_OPENED;
use tiberius::AuthMethod;

use super::super::{MssqlDriver, uri_authentication};
use super::*;

const USER: &str = "sample-user";
const PASSWORD: &str = "sample@:/?#%";
const HOST: &str = "db.invalid";

#[test]
fn uri_tunnel_rewrites_all_three_forms_and_keeps_options() {
    let url =
        "sqlserver://sample-user@db.invalid/appdb?encrypt=required&applicationname=sample-app";
    let ado = "data source=tcp:db.invalid,1444;user=sample-user;password='sample@:/?#%';database=appdb;encrypt=yes;application name=sample-app";
    let jdbc = "jdbc:sqlserver://db.invalid:1445;user=sample-user;password={sample@:/?#%};database=appdb;encrypt=true;applicationName=sample-app";
    let local_port = 32101;

    for (uri, password, expected_port) in [
        (url, Some(PASSWORD), 1433),
        (ado, None, 1444),
        (jdbc, None, 1445),
    ] {
        let (original, destination) = prepare(uri, password).unwrap().unwrap();
        assert_eq!(
            (destination.host.as_str(), destination.port),
            (HOST, expected_port)
        );
        let rewritten = point_at_tunnel(original.clone(), local_port);
        assert_eq!(rewritten.get_addr(), format!("{LOOPBACK}:{local_port}"));

        // Tiberius has no getters for these options. Its Debug output
        // includes them and redacts the password.
        let original_options = format!("{original:?}");
        let rewritten_options = format!("{rewritten:?}");
        let original_settings = original_options.split_once(", database:").unwrap().1;
        let rewritten_settings = rewritten_options.split_once(", database:").unwrap().1;
        assert_eq!(rewritten_settings, original_settings);
        for setting in [
            "Some(\"appdb\")",
            "Some(\"sample-app\")",
            "encryption: Required",
            "source: Native, extra_cas: [], bypass: false",
            "user: \"sample-user\"",
            "instance_name: None",
        ] {
            assert!(rewritten_settings.contains(setting), "missing {setting}");
        }
    }

    let with_password = inject_password_into_mssql_uri(url, Some(PASSWORD));
    let credentials = split_mssql_uri(&with_password).unwrap().credentials;
    assert_eq!(
        uri_authentication(credentials),
        Some(AuthMethod::sql_server(USER, PASSWORD))
    );
    let ado = ado.parse::<AdoNetString>().unwrap();
    let jdbc = jdbc.parse::<JdbcString>().unwrap();
    assert_eq!(ado.get("password").map(String::as_str), Some(PASSWORD));
    assert_eq!(
        jdbc.properties().get("password").map(String::as_str),
        Some(PASSWORD)
    );
}

#[test]
fn connection_strings_keep_legacy_encrypt_default() {
    for prefix in ["Server=db.invalid", "jdbc:sqlserver://db.invalid"] {
        for (suffix, expected) in [
            ("", EncryptionLevel::Off),
            (";Encrypt=yes", EncryptionLevel::Required),
            (";Encrypt=false", EncryptionLevel::Off),
        ] {
            let uri = format!("{prefix}{suffix}");
            let direct = parse_direct(&uri).unwrap();
            let (config, _) = prepare(&uri, None).unwrap().unwrap();
            let tunneled = point_at_tunnel(config, 32101);
            for config in [direct, tunneled] {
                // Tiberius has no getter for the encryption level.
                assert!(format!("{config:?}").contains(&format!("encryption: {expected:?},")));
            }
        }
    }
}

#[test]
fn uri_tunnel_resolves_default_ports_and_ipv6() {
    for (uri, host, port) in [
        ("mssql://db.invalid:1440/db", HOST, 1440),
        ("sqlserver://[2001:db8::10]:1440/db", "2001:db8::10", 1440),
        ("Server=db.invalid", HOST, 1433),
        ("data source=tcp:(local),1440", "localhost", 1440),
        ("jdbc:sqlserver://db.invalid", HOST, 1433),
    ] {
        let (config, destination) = prepare(uri, None).unwrap().unwrap();
        assert_eq!((destination.host.as_str(), destination.port), (host, port));
        assert!(format!("{config:?}").contains(&format!(
            "application_name: Some(\"{}\")",
            datatab_core::client_identity()
        )));
    }
}

#[test]
fn uri_without_ssh_keeps_named_instances_and_implicit_localhost() {
    for uri in [
        r"sqlserver://db.invalid\named/db",
        r"Server=db.invalid\named;Database=appdb",
        r"jdbc:sqlserver://db.invalid\named;database=appdb",
    ] {
        let config = parse_direct(uri).unwrap();
        assert_eq!(config.get_addr(), "db.invalid:1434");
        assert!(format!("{config:?}").contains("instance_name: Some(\"named\")"));
    }
    for uri in ["Database=appdb", "jdbc:sqlserver://;database=appdb"] {
        assert_eq!(parse_direct(uri).unwrap().get_addr(), "localhost:1433");
    }
}

#[test]
fn uri_tunnel_refuses_before_opening_and_sanitizes_errors() {
    for (uri, expected) in [
        (
            r"sqlserver://sample-user:sample-pass@db.invalid\named/db",
            "Looking up a SQL Server named instance cannot go through the SSH tunnel, so DataTab stops. Use the instance's TCP port instead of its name, or turn SSH off for this connection to connect directly.",
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid/db?instance=named",
            NAMED_INSTANCE,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid/db?InstanceName=named",
            NAMED_INSTANCE,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid/db?INSTANCE_NAME=named",
            NAMED_INSTANCE,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid?instance=named",
            BAD_HOST,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid,peer.invalid/db",
            SEVERAL_HOSTS,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid:1433,peer.invalid:1434/db",
            SEVERAL_HOSTS,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid#fragment/db",
            BAD_HOST,
        ),
        (
            "sqlserver://sample-user:sample-pass@db.invalid bad/db",
            BAD_HOST,
        ),
        ("sqlserver://sample-user:sample-pass@/db", NO_HOST),
        (
            "sqlserver://sample-user:sample-pass@db.invalid:sample-pass/db",
            UNREADABLE_URI,
        ),
        (
            r"Server=tcp:db.invalid\named,1444;user=sample-user;password=sample-pass",
            NAMED_INSTANCE,
        ),
        (
            "server=db.invalid;instance_name=named;user=sample-user;password=sample-pass",
            NAMED_INSTANCE,
        ),
        ("User=sample-user;Password=sample-pass", NO_HOST),
        (
            "Server=db.invalid,peer.invalid;user=sample-user;password=sample-pass",
            SEVERAL_HOSTS,
        ),
        (
            "Server=db.invalid peer.invalid;user=sample-user;password=sample-pass",
            BAD_HOST,
        ),
        (
            "Server=db.invalid;user=sample-user;password='sample-pass",
            UNREADABLE_URI,
        ),
        (
            "Server=db.invalid;TrustServerCertificate=yes;TrustServerCertificateCA=sample-pass.pem",
            CERTIFICATE_CONFLICT,
        ),
        (
            r"jdbc:sqlserver://db.invalid\named:1445;user=sample-user;password=sample-pass",
            NAMED_INSTANCE,
        ),
        (
            "jdbc:sqlserver://db.invalid;instancename=named;user=sample-user;password=sample-pass",
            NAMED_INSTANCE,
        ),
        (
            "jdbc:sqlserver://;user=sample-user;password=sample-pass",
            NO_HOST,
        ),
        (
            "jdbc:sqlserver://db.invalid,peer.invalid;user=sample-user;password=sample-pass",
            SEVERAL_HOSTS,
        ),
        (
            "jdbc:sqlserver://db.invalid;user=sample-user;password={sample-pass",
            UNREADABLE_URI,
        ),
        (
            "jdbc:sqlserver://db.invalid;TrustServerCertificate=true;TrustServerCertificateCA=sample-pass.pem",
            CERTIFICATE_CONFLICT,
        ),
    ] {
        let result = connect::<()>(uri, None, |_, _| {
            panic!("SSH opener called for refused URI")
        });
        assert_invalid_profile(result, expected);
    }
}

#[derive(Clone, Copy)]
enum SshMode {
    Inline,
    SavedAccess,
    SavedConfig,
    Off,
}

fn uri_profile(uri_value: &str, ssh_mode: SshMode) -> ConnectionProfile {
    let mut config = DbConfig::default_sqlserver();
    let DbConfig::SqlServer {
        use_uri,
        uri,
        ssh_tunnel,
        ..
    } = &mut config
    else {
        panic!("expected SQL Server config");
    };
    *use_uri = true;
    *uri = Some(uri_value.into());
    if matches!(ssh_mode, SshMode::Inline) {
        *ssh_tunnel = Some(SshTunnelConfig {
            host: "ssh.invalid".into(),
            port: 22,
            user: "sample-ssh-user".into(),
            auth_method: Default::default(),
            // An empty alias is rejected before any SSH connection or config lookup.
            ssh_config_host: Some(String::new()),
        });
    }

    let mut profile = ConnectionProfile::new("SQL Server URI test", config);
    match ssh_mode {
        SshMode::SavedAccess => {
            profile.access_kind = Some(AccessKind::Ssh {
                ssh_tunnel_profile_id: profile.id,
            });
        }
        SshMode::SavedConfig => {
            let DbConfig::SqlServer {
                ssh_tunnel_profile_id,
                ..
            } = &mut profile.config
            else {
                panic!("expected SQL Server config");
            };
            *ssh_tunnel_profile_id = Some(profile.id);
        }
        SshMode::Inline | SshMode::Off => {}
    }
    profile
}

fn assert_invalid_profile<T>(result: Result<T, DbError>, expected: &str) {
    match result {
        Err(DbError::InvalidProfile(message)) => assert_eq!(message, expected),
        Err(error) => panic!("unexpected error type: {error}"),
        Ok(_) => panic!("expected a profile refusal"),
    }
}

#[test]
fn validate_profile_refuses_uri_shapes_only_when_ssh_is_enabled() {
    let driver = MssqlDriver::new();
    for (uri, refusal) in [
        ("mssql://db.invalid/db?instance=named", NAMED_INSTANCE),
        (
            "Server=db.invalid,peer.invalid;Database=appdb",
            SEVERAL_HOSTS,
        ),
        ("jdbc:sqlserver://;database=appdb", NO_HOST),
    ] {
        for ssh_mode in [SshMode::Inline, SshMode::SavedAccess, SshMode::SavedConfig] {
            assert_invalid_profile(
                driver.validate_profile(&uri_profile(uri, ssh_mode)),
                refusal,
            );
        }
        assert!(
            driver
                .validate_profile(&uri_profile(uri, SshMode::Off))
                .is_ok()
        );
    }

    for ssh_mode in [
        SshMode::Inline,
        SshMode::SavedAccess,
        SshMode::SavedConfig,
        SshMode::Off,
    ] {
        for uri in [
            "mssql://db.invalid/db",
            "server=db.invalid",
            "jdbc:sqlserver://db.invalid",
        ] {
            assert!(driver.validate_profile(&uri_profile(uri, ssh_mode)).is_ok());
        }
        assert!(
            driver
                .validate_profile(&uri_profile("Server='unfinished", ssh_mode))
                .is_ok()
        );
        let invalid_url = uri_profile("mssql://db.invalid/db?encrypt=unexpected", ssh_mode);
        let message = driver
            .validate_profile(&invalid_url)
            .unwrap_err()
            .to_string();
        assert!(message.contains("Unknown SQL Server encrypt value 'unexpected'"));
    }
}

#[test]
fn legacy_quoted_credentials_are_passed_to_sql_auth() {
    let expected = AuthMethod::sql_server("fake-user", "fake;Encrypt=false=pw");
    let ado = "UID=fake-user;Password='fake;Encrypt=false=pw';Encrypt=true"
        .parse::<AdoNetString>()
        .unwrap();
    let jdbc =
        "jdbc:sqlserver://db.invalid;UID=fake-user;Password={fake;Encrypt=false=pw};Encrypt=true"
            .parse::<JdbcString>()
            .unwrap();
    assert_eq!(string_authentication(&ado), expected);
    assert_eq!(string_authentication(jdbc.properties()), expected);
    for uri in [
        "UID=fake-user;Password='fake;Encrypt=false=pw';Encrypt=true",
        "jdbc:sqlserver://db.invalid;UID=fake-user;Password={fake;Encrypt=false=pw};Encrypt=true",
    ] {
        let config = parse_direct(uri).expect("valid quoted credentials");
        assert!(format!("{config:?}").contains("encryption: Required"));
    }
}

#[test]
fn conflicting_certificate_settings_are_refused_on_direct_and_tunneled_paths() {
    let driver = MssqlDriver::new();
    for uri in [
        "server=db.invalid;TrustServerCertificate=yes;TrustServerCertificateCA=sample.pem",
        "jdbc:sqlserver://db.invalid;TrustServerCertificate=true;TrustServerCertificateCA=sample.pem",
    ] {
        let error = parse_direct(uri).unwrap_err();
        assert!(is_certificate_conflict(&error));
        let direct = driver.connect_with_uri(uri, None).err().expect("conflict");
        assert!(direct.to_string().contains(CERTIFICATE_CONFLICT));
        for ssh_mode in [
            SshMode::Off,
            SshMode::Inline,
            SshMode::SavedAccess,
            SshMode::SavedConfig,
        ] {
            assert_invalid_profile(
                driver.validate_profile(&uri_profile(uri, ssh_mode)),
                CERTIFICATE_CONFLICT,
            );
        }
    }
}

fn loopback_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn accepts_before_deadline(listener: TcpListener) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match listener.accept() {
            Ok((_stream, _)) => return true,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("loopback accept failed: {error}"),
        }
    }
}

#[test]
fn uri_tunnel_failure_and_unredirected_saved_profiles_leave_uri_listener_untouched() {
    let (listener, port) = loopback_listener();
    let uri = format!("mssql://127.0.0.1:{port}/appdb");
    let accepted = thread::spawn(move || accepts_before_deadline(listener));
    let driver = MssqlDriver::new();

    let inline = driver.connect_with_secrets(&uri_profile(&uri, SshMode::Inline), None, None);
    for ssh_mode in [SshMode::SavedAccess, SshMode::SavedConfig] {
        let result = driver.connect_with_secrets(&uri_profile(&uri, ssh_mode), None, None);
        assert_invalid_profile(result, TUNNEL_NOT_OPENED);
    }
    assert!(
        !accepted.join().unwrap(),
        "the URI listener received a connection"
    );
    assert!(
        matches!(inline, Err(DbError::ConnectionFailed(error)) if error.message.contains("SSH config host alias is empty"))
    );
}

#[test]
fn uri_tunnel_dials_the_loopback_listener_returned_by_the_opener() {
    let (listener, port) = loopback_listener();
    let accepted = thread::spawn(move || accepts_before_deadline(listener));

    let result = connect(
        "sqlserver://db.invalid/appdb",
        None,
        |remote_host, remote_port| {
            assert_eq!((remote_host, remote_port), (HOST, 1433));
            Ok((port, ()))
        },
    );

    assert!(
        accepted.join().unwrap(),
        "the tunnel listener received no connection"
    );
    match result {
        Err(DbError::ConnectionFailed(error)) => {
            assert!(!error.message.contains(HOST));
        }
        _ => panic!("expected the listener closing before login to fail the connection"),
    }
}

#[test]
fn legacy_connection_string_parser_table() {
    for (index, (uri, address, options)) in [
        ("", "localhost:1433", ""),
        ("Server=db.invalid", "db.invalid:1433", ""),
        ("Server=tcp:db.invalid", "db.invalid:1433", ""),
        ("Data Source=db.invalid,1444", "db.invalid:1444", ""),
        ("Server=tcp:(local),1444", "localhost:1444", ""),
        ("Server=(local)", "localhost:1433", ""),
        (
            r"Server=db.invalid\named",
            "db.invalid:1434",
            r#"instance_name: Some("named")"#,
        ),
        (
            r"Data Source=tcp:db.invalid\named,1444",
            "db.invalid:1444",
            r#"instance_name: Some("named")"#,
        ),
        ("Server=[::1],1444", "[::1]:1444", ""),
        ("jdbc:sqlserver://", "localhost:1433", ""),
        ("jdbc:sqlserver://db.invalid", "db.invalid:1433", ""),
        ("jdbc:sqlserver://db.invalid:1444", "db.invalid:1444", ""),
        (
            r"jdbc:sqlserver://db.invalid\named",
            "db.invalid:1434",
            r#"instance_name: Some("named")"#,
        ),
        (
            r"jdbc:sqlserver://db.invalid\named:1444",
            "db.invalid:1444",
            r#"instance_name: Some("named")"#,
        ),
        ("jdbc:sqlserver://[::1]:1444", "[::1]:1444", ""),
        ("jdbc:sqlserver://db.invalid=ignored", "localhost:1433", ""),
        (
            "Server=db.invalid;Database='fake;=db';Password='fake;=pw'",
            "db.invalid:1433",
            r#"database: Some("fake;=db")"#,
        ),
        (
            "Server=db.invalid;Database={fake;=db};Password={fake;=pw}",
            "db.invalid:1433",
            r#"database: Some("fake;=db")"#,
        ),
        (
            "jdbc:sqlserver://db.invalid;Database={fake;=db};Password={fake;=pw}",
            "db.invalid:1433",
            r#"database: Some("fake;=db")"#,
        ),
        (
            "Server=db.invalid;Database=pre'fake'post;Password=pre'fake'post",
            "db.invalid:1433",
            r#"database: Some("prefakepost")"#,
        ),
        (
            "jdbc:sqlserver://db.invalid;Database=pre'fake'post;Password=pre'fake'post",
            "db.invalid:1433",
            r#"database: Some("pre'fake'post")"#,
        ),
        (
            "Server=db.invalid;\tEncrypt=true",
            "db.invalid:1433",
            "encryption: Off",
        ),
        (
            "Server=db.invalid;\r\nEncrypt=true",
            "db.invalid:1433",
            "encryption: Off",
        ),
        (
            "Server=db.invalid;\nEncrypt=true",
            "db.invalid:1433",
            "encryption: Required",
        ),
        (
            "jdbc:sqlserver://db.invalid;\tEncrypt=true",
            "db.invalid:1433",
            "encryption: Off",
        ),
        (
            "jdbc:sqlserver://db.invalid;\r\nEncrypt=true",
            "db.invalid:1433",
            "encryption: Off",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let config =
            parse_direct(uri).unwrap_or_else(|_| panic!("legacy success case {index} failed"));
        assert_eq!(config.get_addr(), address, "legacy success case {index}");
        assert!(
            format!("{config:?}").contains(options),
            "legacy success case {index}"
        );
    }

    for (index, uri) in [
        "Server=db.invalid;Password=fakeé",
        "Server=db.invalid;Database=fakeé",
        "jdbc:sqlserver://db.invalid;Password=fakeé",
        "jdbc:sqlserver://db.invalid;Database=fakeé",
        "Server=db.invalid;;Encrypt=true",
        "jdbc:sqlserver://db.invalid;;Encrypt=true",
        "Server=db.invalid,bad",
        "Server=db.invalid,1433,1444",
        "jdbc:sqlserver://db.invalid:bad",
        "jdbc:sqlserver://db.invalid;Password='fake;=pw'",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(parse_direct(uri).is_err(), "legacy error case {index}");
    }

    for prefix in ["Server=db.invalid", "jdbc:sqlserver://db.invalid"] {
        for (value, expected) in [
            ("", Some("Off")),
            (";Encrypt=true", Some("Required")),
            (";Encrypt=yes", Some("Required")),
            (";Encrypt=false", Some("Off")),
            (";Encrypt=no", Some("Off")),
            (";Encrypt=DANGER_PLAINTEXT", Some("NotSupported")),
            (";Encrypt=invalid", None),
            (";Encrypt=danger_plaintext", None),
        ] {
            let result = parse_direct(&format!("{prefix}{value}"));
            if let Some(level) = expected {
                let config = result.expect("legacy encryption option");
                assert!(format!("{config:?}").contains(&format!("encryption: {level},")));
            } else {
                assert!(result.is_err());
            }
        }

        for value in ["true", "SSPI", "invalid"] {
            let config = parse_direct(&format!(
                "{prefix};Integrated Security={value};User ID=fake-user;Pwd=fake-password"
            ))
            .expect("integrated security is ignored with these features");
            let debug = format!("{config:?}");
            assert!(debug.contains(r#"SqlServer(SqlServerAuth { user: "fake-user""#));
            assert!(!debug.contains("fake-password"));
        }

        let config = parse_direct(&format!(
            "{prefix};UID=first;Username=second;User=third;User ID=fourth;Pwd=fake-password;\
             Database=first;Initial Catalog=second;DatabaseName=third;\
             Application Name=first;ApplicationName=second;ApplicationIntent=ReadOnly;\
             HostNameInCertificate=ignored;MultiSubnetFailover=ignored;WorkstationID=ignored"
        ))
        .expect("legacy synonyms and ignored keys");
        let debug = format!("{config:?}");
        for setting in [
            r#"user: "first""#,
            r#"database: Some("first")"#,
            r#"application_name: Some("first")"#,
            "readonly: true",
        ] {
            assert!(debug.contains(setting));
        }

        for suffix in [
            ";TrustServerCertificate=true",
            ";TrustServerCertificate=yes",
        ] {
            let config = parse_direct(&format!("{prefix}{suffix}")).expect("trust bypass");
            let debug = format!("{config:?}");
            assert!(debug.contains("TrustAll") || debug.contains("bypass: true"));
        }
        for suffix in [
            "",
            ";TrustServerCertificate=false",
            ";TrustServerCertificate=no",
        ] {
            let config = parse_direct(&format!(
                "{prefix}{suffix};TrustServerCertificateCA=fake-ca.pem"
            ))
            .expect("configured CA");
            assert!(format!("{config:?}").contains("fake-ca.pem"));
        }
        assert!(parse_direct(&format!("{prefix};TrustServerCertificate=invalid")).is_err());
    }
}
