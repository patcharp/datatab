use std::io::{ErrorKind, Read};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use datatab_core::ssh_refusal::TUNNEL_NOT_OPENED;
use datatab_core::{DbDriver, SshTunnelConfig};
use uuid::Uuid;

use super::*;
use crate::driver::{DEFAULT_URI_CONNECT_TIMEOUT, RedshiftDriver};

const MULTI_HOST_WITH_TLS: &str =
    "postgresql://sample-user:sample-pass@db.invalid,peer.invalid/appdb?sslmode=verify-full";
const INVALID_URI_INPUT: &str =
    "postgres://sample-user:sample-pass@db.invalid/appdb?unknown_option=value";

#[derive(Clone, Copy)]
enum SavedSsh {
    AccessKind,
    Config,
}

impl SavedSsh {
    fn set_on(self, profile: &mut ConnectionProfile) {
        let id = Uuid::new_v4();
        match self {
            Self::AccessKind => {
                profile.access_kind = Some(AccessKind::Ssh {
                    ssh_tunnel_profile_id: id,
                });
            }
            Self::Config => {
                let DbConfig::Redshift {
                    ssh_tunnel_profile_id,
                    ..
                } = &mut profile.config
                else {
                    panic!("expected Redshift config");
                };
                *ssh_tunnel_profile_id = Some(id);
            }
        }
    }
}

fn uri_profile(uri_value: &str) -> ConnectionProfile {
    let mut config = DbConfig::default_redshift();
    let DbConfig::Redshift { use_uri, uri, .. } = &mut config else {
        panic!("expected Redshift config");
    };
    *use_uri = true;
    *uri = Some(uri_value.into());
    ConnectionProfile::new("Redshift URI test", config)
}

fn set_inline_ssh(profile: &mut ConnectionProfile) {
    let DbConfig::Redshift { ssh_tunnel, .. } = &mut profile.config else {
        panic!("expected Redshift config");
    };
    *ssh_tunnel = Some(SshTunnelConfig {
        host: "ssh.invalid".into(),
        port: 22,
        user: "ssh-test".into(),
        auth_method: Default::default(),
        // Alias validation fails before DNS or SSH, keeping the test local.
        ssh_config_host: Some(String::new()),
    });
}

fn accept_before_deadline(listener: &TcpListener) -> Option<TcpStream> {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match listener.accept() {
            Ok((stream, _)) => return Some(stream),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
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
    let mut profile = uri_profile(&format!(
        "postgresql://test-user@127.0.0.1:{port}/testdb?sslmode=disable&connect_timeout=1"
    ));
    set_inline_ssh(&mut profile);
    let accepted = thread::spawn(move || accept_before_deadline(&listener).is_some());

    let result = RedshiftDriver::new().connect_with_secrets(&profile, None, None);

    assert!(
        !accepted.join().unwrap(),
        "URI host received a direct connection"
    );
    assert!(result.is_err());
}

#[test]
fn uri_tunnel_preserves_options_and_injected_password() {
    let uri = "redshift://sample-user@db.invalid:5433/appdb?options=-c%20statement_timeout%3D5000\
        &application_name=sample-app&sslmode=verify-full&sslnegotiation=direct&connect_timeout=3\
        &tcp_user_timeout=4&keepalives=0&keepalives_idle=5&keepalives_interval=6&keepalives_retries=7\
        &target_session_attrs=read-only&channel_binding=require&load_balance_hosts=random";
    let password = "sample@:/?#%";
    let (original, ssl_mode) = parse(uri, Some(password)).unwrap();
    assert_eq!(ssl_mode, RedshiftSslMode::VerifyFull);
    assert_eq!(
        tunnel_target(&original).unwrap(),
        ("db.invalid".into(), 5433)
    );

    let rebuilt = point_at_tunnel(&original, 31415);
    let mut expected: Config = "host=127.0.0.1 port=31415 user=sample-user dbname=appdb \
        options='-c statement_timeout=5000' application_name=sample-app sslmode=require \
        sslnegotiation=direct connect_timeout=3 tcp_user_timeout=4 keepalives=0 keepalives_idle=5 \
        keepalives_interval=6 keepalives_retries=7 target_session_attrs=read-only \
        channel_binding=require load_balance_hosts=random"
        .parse()
        .unwrap();
    expected.password(password);
    assert_eq!(format!("{rebuilt:?}"), format!("{expected:?}"));
    assert_eq!(
        rebuilt.get_ssl_negotiation(),
        expected.get_ssl_negotiation()
    );
    assert!(rebuilt.get_password() == Some(password.as_bytes()));
}

#[test]
fn uri_tunnel_preserves_defaults_for_each_url_scheme() {
    for uri in [
        "redshift://sample-user@db.invalid/appdb",
        "postgres://sample-user@db.invalid/appdb",
        "postgresql://sample-user@db.invalid/appdb",
    ] {
        let (config, ssl_mode) = parse(uri, None).unwrap();
        assert_eq!(ssl_mode, RedshiftSslMode::Prefer);
        assert_eq!(tunnel_target(&config).unwrap(), ("db.invalid".into(), 5432));
        let rebuilt = point_at_tunnel(&config, 31415);
        assert_eq!(
            rebuilt.get_connect_timeout(),
            Some(&DEFAULT_URI_CONNECT_TIMEOUT)
        );
        assert_eq!(
            rebuilt.get_application_name(),
            Some(datatab_core::client_identity())
        );
    }
}

#[test]
fn uri_tunnel_preserves_escaped_keyword_passwords() {
    for uri in [
        r"host=db.invalid user=sample-user password='sample @:/?#%\'\\' sslmode=disable",
        r"host=db.invalid user=sample-user password=sample\ @:/?#%\'\\ sslmode=disable",
    ] {
        let (config, ssl_mode) = parse(uri, None).unwrap();
        assert_eq!(ssl_mode, RedshiftSslMode::Disable);
        let rebuilt = point_at_tunnel(&config, 31415);
        assert!(rebuilt.get_password() == Some(b"sample @:/?#%'\\"));
    }
}

#[test]
fn uri_tunnel_uses_hostaddr_as_the_remote_destination() {
    for uri in [
        "postgres://sample-user@db.invalid/appdb?hostaddr=192.0.2.10",
        "host=db.invalid hostaddr=192.0.2.10 user=sample-user dbname=appdb",
        "hostaddr=192.0.2.10 user=sample-user dbname=appdb",
    ] {
        let (config, _) = parse(uri, None).unwrap();
        assert_eq!(tunnel_target(&config).unwrap(), ("192.0.2.10".into(), 5432));
        let rebuilt = point_at_tunnel(&config, 31415);
        assert_eq!(rebuilt.get_hosts(), &[Host::Tcp(LOOPBACK.into())]);
        assert_eq!(rebuilt.get_ports(), &[31415]);
        assert!(rebuilt.get_hostaddrs().is_empty());
    }
}

fn assert_invalid_profile(error: DbError, expected: &str) {
    let DbError::InvalidProfile(message) = error else {
        panic!("expected an invalid profile error");
    };
    assert_eq!(message, expected);
    assert_no_uri_details(&message);
}

fn assert_no_uri_details(message: &str) {
    for sensitive in [
        "redshift://",
        "postgres://",
        "postgresql://",
        "sample-user",
        "sample-pass",
        "db.invalid",
    ] {
        assert!(!message.contains(sensitive));
    }
}

#[test]
fn uri_tunnel_refuses_unsupported_addresses_before_opening() {
    for (uri, expected) in [
        (
            "postgres://sample-user:sample-pass@db.invalid,peer.invalid/appdb",
            "The other hosts or ports in this URI cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Name one host and one port, or turn SSH off for this connection to connect directly. A later version will support this.",
        ),
        (
            "postgres://sample-user:sample-pass@db.invalid/appdb?host=peer.invalid",
            SEVERAL_HOSTS,
        ),
        (
            "host=db.invalid,peer.invalid user=sample-user password=sample-pass",
            SEVERAL_HOSTS,
        ),
        (
            "host=db.invalid hostaddr=192.0.2.10,192.0.2.11 user=sample-user password=sample-pass",
            SEVERAL_HOSTS,
        ),
        (
            "host=db.invalid port=5432,5433 user=sample-user password=sample-pass",
            SEVERAL_HOSTS,
        ),
        (
            "postgres://sample-user:sample-pass@%2Ftmp%2Fdb.invalid/appdb",
            LOCAL_SOCKET,
        ),
        ("postgres://sample-user:sample-pass@/appdb", NO_HOST),
        (
            "host='' hostaddr=192.0.2.10 user=sample-user password=sample-pass",
            NO_HOST,
        ),
        (MULTI_HOST_WITH_TLS, SEVERAL_HOSTS),
        (INVALID_URI_INPUT, UNREADABLE_URI),
    ] {
        let Err(error) = connect::<()>(uri, None, &RedshiftTlsCerts::default(), |_, _| {
            panic!("a refused URI must not open a tunnel")
        }) else {
            panic!("expected URI refusal");
        };
        assert_invalid_profile(error, expected);
    }
}

#[test]
fn uri_validate_profile_refuses_multi_host_with_inline_or_saved_ssh() {
    let driver = RedshiftDriver::new();
    let direct = uri_profile(MULTI_HOST_WITH_TLS);
    assert!(driver.validate_profile(&direct).is_ok());

    let mut inline = direct.clone();
    set_inline_ssh(&mut inline);
    assert_invalid_profile(driver.validate_profile(&inline).unwrap_err(), SEVERAL_HOSTS);

    for saved_ssh in [SavedSsh::AccessKind, SavedSsh::Config] {
        let mut saved = direct.clone();
        saved_ssh.set_on(&mut saved);
        assert_invalid_profile(driver.validate_profile(&saved).unwrap_err(), SEVERAL_HOSTS);
    }

    let mut unreadable = uri_profile(INVALID_URI_INPUT);
    set_inline_ssh(&mut unreadable);
    assert!(driver.validate_profile(&unreadable).is_ok());
}

#[test]
fn uri_saved_ssh_without_redirection_never_dials_uri_host() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let uri = format!(
        "postgres://sample-user:sample-pass@127.0.0.1:{port}/appdb?sslmode=disable&connect_timeout=1"
    );
    let accepted = thread::spawn(move || accept_before_deadline(&listener).is_some());
    let results = [SavedSsh::AccessKind, SavedSsh::Config].map(|saved_ssh| {
        let mut profile = uri_profile(&uri);
        saved_ssh.set_on(&mut profile);
        RedshiftDriver::new().connect_with_secrets(&profile, None, None)
    });

    assert!(
        !accepted.join().unwrap(),
        "URI host received a direct connection"
    );
    for result in results {
        let Err(error) = result else {
            panic!("expected saved SSH refusal");
        };
        assert_invalid_profile(error, TUNNEL_NOT_OPENED);
    }
}

#[test]
fn uri_tunnel_sends_startup_packet_to_the_local_port() {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let local_port = listener.local_addr().unwrap().port();
    let startup = thread::spawn(move || {
        let mut stream = accept_before_deadline(&listener).expect("expected a tunneled dial");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let length = u32::from_be_bytes(length) as usize;
        assert!((8..=1024).contains(&length));
        let mut packet = vec![0; length - 4];
        stream.read_exact(&mut packet).unwrap();
        packet
    });

    let result = connect(
        "postgresql://sample-user:sample-pass@db.invalid:5433/appdb?sslmode=disable&connect_timeout=1",
        None,
        &RedshiftTlsCerts::default(),
        |host, port| {
            assert_eq!((host, port), ("db.invalid", 5433));
            Ok((local_port, ()))
        },
    );

    let packet = startup.join().unwrap();
    let fields: Vec<_> = packet[4..].split(|&byte| byte == 0).collect();
    assert!(
        fields
            .windows(2)
            .any(|pair| pair == [b"user".as_slice(), b"sample-user"])
    );
    assert!(
        fields
            .windows(2)
            .any(|pair| pair == [b"database".as_slice(), b"appdb"])
    );
    let Err(DbError::ConnectionFailed(error)) = result else {
        panic!("expected connection failure after the listener closed");
    };
    assert_no_uri_details(&error.message);
}
