use std::io::ErrorKind;
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use datatab_core::ssh_refusal::TUNNEL_NOT_OPENED;
use datatab_core::{DbDriver, DbKind};

use super::*;

const SOCKET_URI: &str =
    "mysql://sample-user:sample-pass@db.invalid/appdb?socket=%2Ftmp%2Fmysql.sock";
const MULTI_HOST_URI: &str = "mysql://sample-user:sample-pass@db.invalid,peer.invalid/appdb";
const MULTI_HOST_OVERRIDE_URI: &str =
    "mysql://sample-user:sample-pass@db.invalid/appdb?host=db.invalid,peer.invalid";
const EMPTY_HOST_URI: &str = "mysql://sample-user:sample-pass@db.invalid/appdb?host=";
const INVALID_HOST_URI: &str = "mysql://db.invalid/appdb?host=sample-user@peer.invalid";
const UNKNOWN_PARAMETER_URI: &str =
    "mysql://sample-user:sample-pass@db.invalid/appdb?unknown=sample-pass";
const MISSING_HOST_URI: &str = "mysql:///appdb?user=sample-user&password=sample-pass";

#[derive(Clone, Copy)]
enum SavedSsh {
    AccessKind,
    Config,
}

impl SavedSsh {
    fn set_on(self, profile: &mut ConnectionProfile) {
        let id = profile.id;
        match self {
            Self::AccessKind => {
                profile.access_kind = Some(AccessKind::Ssh {
                    ssh_tunnel_profile_id: id,
                });
            }
            Self::Config => {
                let DbConfig::MySQL {
                    ssh_tunnel_profile_id,
                    ..
                } = &mut profile.config
                else {
                    panic!("expected MySQL config");
                };
                *ssh_tunnel_profile_id = Some(id);
            }
        }
    }
}

fn uri_profile(uri_value: &str) -> ConnectionProfile {
    let mut config = DbConfig::default_mysql();
    let DbConfig::MySQL { use_uri, uri, .. } = &mut config else {
        panic!("expected MySQL config");
    };
    *use_uri = true;
    *uri = Some(uri_value.into());
    ConnectionProfile::new("MySQL URI test", config)
}

fn set_inline_ssh(profile: &mut ConnectionProfile) {
    let DbConfig::MySQL { ssh_tunnel, .. } = &mut profile.config else {
        panic!("expected MySQL config");
    };
    *ssh_tunnel = Some(SshTunnelConfig {
        host: "ssh.invalid".into(),
        port: 22,
        user: "ssh-test".into(),
        auth_method: Default::default(),
        // An empty alias fails validation before any SSH traffic.
        ssh_config_host: Some(String::new()),
    });
}

fn accepts_before_deadline(listener: TcpListener) -> bool {
    listener.set_nonblocking(true).unwrap();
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
fn uri_inline_ssh_never_dials_uri_host() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut profile = uri_profile(&format!("mysql://sample-user@127.0.0.1:{port}/appdb"));
    set_inline_ssh(&mut profile);
    let accepted = thread::spawn(move || accepts_before_deadline(listener));

    let result = MysqlDriver::new(DbKind::MySQL).connect_with_secrets(&profile, None, None);

    assert!(
        !accepted.join().unwrap(),
        "URI host received a direct connection"
    );
    assert!(result.is_err());
}

#[test]
fn uri_without_ssh_still_dials_uri_host() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let profile = uri_profile(&format!("mysql://sample-user@127.0.0.1:{port}/appdb"));
    let accepted = thread::spawn(move || accepts_before_deadline(listener));

    let result = MysqlDriver::new(DbKind::MySQL).connect_with_secrets(&profile, None, None);

    assert!(accepted.join().unwrap());
    assert!(result.is_err());
}

#[test]
fn uri_tunnel_rewrite_preserves_options_and_escaped_password() {
    let uri = "mysql://sample-user@db.invalid:3307/appdb?compress=fast\
        &tcp_connect_timeout_ms=150&tcp_keepalive_time_ms=750&prefer_socket=true";
    let password = "sample@:/?#%";
    let original = parse(uri, Some(password)).unwrap();
    assert!(original.get_prefer_socket());
    // Model an existing socket option to verify the rewrite clears it defensively.
    let original = OptsBuilder::from_opts(original)
        .socket(Some("/tmp/mysql.sock"))
        .into();
    let rewritten = point_at_tunnel(original, 32101);

    assert_eq!(rewritten.get_ip_or_hostname(), LOOPBACK);
    assert_eq!(rewritten.get_tcp_port(), 32101);
    assert_eq!(rewritten.get_user(), Some("sample-user"));
    assert!(rewritten.get_pass() == Some(password));
    assert_eq!(
        initial_database_from_opts(&rewritten).as_deref(),
        Some("appdb")
    );
    assert_eq!(rewritten.get_compress(), Some(mysql::Compression::fast()));
    assert_eq!(
        rewritten.get_tcp_connect_timeout(),
        Some(Duration::from_millis(150))
    );
    assert_eq!(rewritten.get_tcp_keepalive_time_ms(), Some(750));
    assert_eq!(
        rewritten
            .get_connect_attrs()
            .unwrap()
            .get("program_name")
            .map(String::as_str),
        Some(datatab_core::client_identity())
    );
    assert!(!rewritten.get_prefer_socket());
    assert!(rewritten.get_socket().is_none());
}

#[test]
fn uri_tunnel_destination_comes_from_parsed_options() {
    for (uri, host, port) in [
        ("mysql://db.invalid/appdb", "db.invalid", 3306),
        ("mysql://[2001:db8::1]:3307/appdb", "2001:db8::1", 3307),
        (
            "mysql://db.invalid:3307/appdb?host=peer.invalid&port=3408",
            "peer.invalid",
            3408,
        ),
    ] {
        let opts = parse(uri, None).unwrap();
        assert_eq!(tunnel_target(&opts).unwrap(), (host.to_owned(), port));
    }
}

#[test]
fn uri_tunnel_catalog_query_and_kill_options_use_loopback_ports() {
    let mut ports = [32101, 32102].into_iter();
    let [catalog, query] = open_tunnels(
        "mysql://db.invalid:3307/appdb?prefer_socket=true",
        None,
        |host, port| {
            assert_eq!((host, port), ("db.invalid", 3307));
            let local_port = ports.next().expect("only two tunnels are needed");
            Ok((local_port, ()))
        },
    )
    .unwrap();
    assert!(ports.next().is_none());
    // The query options are also passed to the cancellation handle as kill_opts.
    for (opts, port) in [(&catalog.opts, 32101), (&query.opts, 32102)] {
        assert_eq!(opts.get_ip_or_hostname(), LOOPBACK);
        assert_eq!(opts.get_tcp_port(), port);
        assert!(!opts.get_prefer_socket());
        assert!(opts.get_socket().is_none());
    }
}

fn assert_invalid_profile(error: DbError, expected: &str) {
    let DbError::InvalidProfile(message) = error else {
        panic!("expected an invalid profile error");
    };
    assert_eq!(message, expected);
    for detail in [
        "mysql://",
        "sample-user",
        "sample-pass",
        "db.invalid",
        "peer.invalid",
    ] {
        assert!(!message.contains(detail));
    }
}

#[test]
fn uri_tunnel_refuses_unsupported_options_before_opening() {
    for (uri, expected) in [
        (SOCKET_URI, LOCAL_SOCKET),
        (
            MULTI_HOST_URI,
            "The other hosts or ports in this URI cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Name one host and one port, or turn SSH off for this connection to connect directly. A later version will support this.",
        ),
        (MULTI_HOST_OVERRIDE_URI, SEVERAL_HOSTS),
        (EMPTY_HOST_URI, NO_HOST),
        (INVALID_HOST_URI, BAD_HOST),
        (UNKNOWN_PARAMETER_URI, UNREADABLE_URI),
        (MISSING_HOST_URI, UNREADABLE_URI),
        (
            "mysql://sample-user@db.invalid/appdb?port=sample-pass",
            UNREADABLE_URI,
        ),
    ] {
        let result = connect::<()>(uri, Some("sample-pass"), |_, _| {
            panic!("unexpected tunnel open")
        });
        assert_invalid_profile(result.err().expect("expected tunnel refusal"), expected);
    }
}

#[test]
fn validate_profile_checks_uri_shape_with_inline_and_saved_ssh() {
    let driver = MysqlDriver::new(DbKind::MySQL);
    for (uri, expected) in [
        (SOCKET_URI, LOCAL_SOCKET),
        (MULTI_HOST_URI, SEVERAL_HOSTS),
        (MULTI_HOST_OVERRIDE_URI, SEVERAL_HOSTS),
        (EMPTY_HOST_URI, NO_HOST),
        (INVALID_HOST_URI, BAD_HOST),
    ] {
        let profile = uri_profile(uri);
        assert!(driver.validate_profile(&profile).is_ok());

        let mut inline = profile.clone();
        set_inline_ssh(&mut inline);
        assert_invalid_profile(driver.validate_profile(&inline).unwrap_err(), expected);

        for saved_ssh in [SavedSsh::AccessKind, SavedSsh::Config] {
            let mut saved = profile.clone();
            saved_ssh.set_on(&mut saved);
            assert_invalid_profile(driver.validate_profile(&saved).unwrap_err(), expected);
        }
    }
    for uri in [UNKNOWN_PARAMETER_URI, MISSING_HOST_URI] {
        let mut inline = uri_profile(uri);
        set_inline_ssh(&mut inline);
        assert!(driver.validate_profile(&inline).is_ok());
        for saved_ssh in [SavedSsh::AccessKind, SavedSsh::Config] {
            let mut saved = uri_profile(uri);
            saved_ssh.set_on(&mut saved);
            assert!(driver.validate_profile(&saved).is_ok());
        }
    }
}

#[test]
fn uri_with_unredirected_saved_tunnel_is_refused_without_dialling() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = thread::spawn(move || accepts_before_deadline(listener));
    let driver = MysqlDriver::new(DbKind::MySQL);
    let mut results = Vec::new();
    for saved_ssh in [SavedSsh::AccessKind, SavedSsh::Config] {
        let mut profile = uri_profile(&format!(
            "mysql://sample-user:sample-pass@127.0.0.1:{port}/appdb"
        ));
        saved_ssh.set_on(&mut profile);
        results.push(driver.connect_with_secrets(&profile, None, None));
    }

    assert!(!accepted.join().unwrap());
    for result in results {
        assert_invalid_profile(
            result.err().expect("expected saved tunnel refusal"),
            TUNNEL_NOT_OPENED,
        );
    }
}

#[test]
fn uri_tunnel_dials_the_listener_returned_by_the_opener() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let local_port = listener.local_addr().unwrap().port();
    let accepted = thread::spawn(move || accepts_before_deadline(listener));

    let result = connect(
        "mysql://sample-user:sample-pass@db.invalid/appdb",
        None,
        |host, port| {
            assert_eq!((host, port), ("db.invalid", 3306));
            Ok((local_port, ()))
        },
    );

    assert!(accepted.join().unwrap());
    assert!(result.is_err(), "the listener sends no MySQL greeting");
}
