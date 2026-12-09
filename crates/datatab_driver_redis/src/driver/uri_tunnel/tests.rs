use std::io::{ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use datatab_core::DbDriver;
use datatab_core::ssh_refusal::TUNNEL_NOT_OPENED;
use datatab_core::values::ValueRef;
use redis::{Parser, ProtocolVersion};

use super::*;
use crate::driver::RedisDriver;

const HOST: &str = "db.invalid";
const URI_WITH_AUTH: &str = "redis://sample-user:sample%40%3A%2F%3F%23%25@db.invalid/4";
const DECODED_PASSWORD: &str = "sample@:/?#%";
const DEADLINE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
enum SshMode {
    Inline,
    SavedAccess,
    SavedConfig,
    Off,
}

fn uri_profile(uri_value: &str, topology_value: &str, ssh_mode: SshMode) -> ConnectionProfile {
    let mut profile = ConnectionProfile::new("Redis URI test", DbConfig::default_redis());
    let DbConfig::Redis {
        use_uri,
        uri,
        ssh_tunnel,
        ssh_tunnel_profile_id,
        topology,
        sentinel_master_name,
        ..
    } = &mut profile.config
    else {
        panic!("expected Redis config");
    };
    *use_uri = true;
    *uri = Some(uri_value.into());
    *topology = Some(topology_value.into());
    *sentinel_master_name = Some("sample-service".into());

    match ssh_mode {
        SshMode::Inline => {
            *ssh_tunnel = Some(SshTunnelConfig {
                host: "ssh.invalid".into(),
                port: 22,
                user: "sample-ssh-user".into(),
                auth_method: Default::default(),
                ssh_config_host: Some(String::new()),
            });
        }
        SshMode::SavedAccess => {
            profile.access_kind = Some(AccessKind::Ssh {
                ssh_tunnel_profile_id: profile.id,
            });
        }
        SshMode::SavedConfig => *ssh_tunnel_profile_id = Some(profile.id),
        SshMode::Off => {}
    }
    profile
}

fn uri_params(uri: &str, topology: ConfiguredTopology) -> UriConnectParams<'_> {
    UriConnectParams {
        uri,
        user: Some("sample-profile-user"),
        password: Some("sample-profile-password"),
        database: Some(7),
        topology,
        sentinel_master_name: None,
        additional_nodes: &[],
    }
}

fn assert_invalid_profile<T>(result: Result<T, DbError>, expected: &str) {
    match result {
        Err(DbError::InvalidProfile(message)) => assert_eq!(message, expected),
        Err(error) => panic!("unexpected error type: {error}"),
        Ok(_) => panic!("expected a profile refusal"),
    }
}

fn loopback_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind((SSH_TUNNEL_LOCAL_HOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn accept_before_deadline(listener: &TcpListener) -> Option<TcpStream> {
    let deadline = Instant::now() + DEADLINE;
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
fn uri_tunnel_setup_failure_leaves_uri_listener_untouched() {
    let (listener, port) = loopback_listener();
    let accepted = thread::spawn(move || accept_before_deadline(&listener).is_some());
    let uri = format!("redis://127.0.0.1:{port}/0");
    let profile = uri_profile(&uri, "standalone", SshMode::Inline);
    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    assert!(
        !accepted.join().unwrap(),
        "URI listener received a connection"
    );
    let error = result.err().expect("expected SSH tunnel setup to fail");
    assert!(
        matches!(&error, DbError::ConnectionFailed(details) if details.message.contains("SSH config host alias is empty")),
        "expected SSH setup error, got {error}"
    );
}

#[test]
fn uri_tunnel_rewrites_only_the_address() {
    for (scheme, fragment, expected_insecure) in [
        ("redis", "", None),
        ("rediss", "", Some(false)),
        ("rediss", "#insecure", Some(true)),
    ] {
        let uri = format!(
            "{scheme}://sample-user:sample%40%3A%2F%3F%23%25@{HOST}:6380/4?protocol=resp3{fragment}"
        );
        let (info, port, ()) = forward(&uri, ConfiguredTopology::Standalone, |host, port| {
            assert_eq!((host, port), (HOST, 6380));
            Ok((12345, ()))
        })
        .unwrap();
        assert_eq!(port, 12345);
        match info.addr {
            ConnectionAddr::Tcp(host, port) => {
                assert_eq!((host.as_str(), port), (SSH_TUNNEL_LOCAL_HOST, 12345));
                assert_eq!(expected_insecure, None);
            }
            ConnectionAddr::TcpTls {
                host,
                port,
                insecure,
                tls_params,
            } => {
                assert_eq!((host.as_str(), port), (SSH_TUNNEL_LOCAL_HOST, 12345));
                assert_eq!(Some(insecure), expected_insecure);
                assert!(tls_params.is_none(), "URI uses default TLS settings");
            }
            ConnectionAddr::Unix(_) => panic!("expected a TCP address"),
        }
        assert_eq!(info.redis.db, 4);
        assert_eq!(info.redis.username.as_deref(), Some("sample-user"));
        assert_eq!(info.redis.password.as_deref(), Some(DECODED_PASSWORD));
        assert_eq!(info.redis.protocol, ProtocolVersion::RESP3);
    }
}

#[test]
fn uri_tunnel_supports_default_ports_and_ipv6() {
    for (uri, host, port) in [
        ("redis://db.invalid", HOST, 6379),
        ("rediss://[2001:db8::1]", "2001:db8::1", 6379),
        ("redis://[::1]:6380", "::1", 6380),
    ] {
        assert!(
            forward(
                uri,
                ConfiguredTopology::Standalone,
                |target, target_port| {
                    assert_eq!((target, target_port), (host, port));
                    Ok((12345, ()))
                }
            )
            .is_ok()
        );
    }
}

#[test]
fn uri_tunnel_uses_the_parsed_host_with_surrounding_whitespace() {
    for uri in [
        " \tredis://db.invalid:6380/0\r\n",
        "redis://db.\tinvalid:6380/0",
    ] {
        let (info, _, ()) = forward(uri, ConfiguredTopology::Standalone, |host, port| {
            assert_eq!((host, port), (HOST, 6380));
            Ok((12345, ()))
        })
        .unwrap();
        assert_eq!(
            info.addr,
            ConnectionAddr::Tcp(SSH_TUNNEL_LOCAL_HOST.into(), 12345)
        );
    }
}

const UNSUPPORTED_URIS: [(&str, &str); 7] = [
    (
        "redis+unix:///tmp/sample.sock?user=sample-user&pass=sample-pass",
        LOCAL_SOCKET,
    ),
    ("unix:///tmp/sample.sock", LOCAL_SOCKET),
    ("redis:///0", NO_HOST),
    (
        "redis://sample-user:sample-pass@db.invalid,other.invalid/0",
        SEVERAL_HOSTS,
    ),
    ("rediss://db.invalid%2Cother.invalid/0", SEVERAL_HOSTS),
    ("redis://db.invalid%20other.invalid/0", BAD_HOST),
    ("redis://db.invalid%2Fother.invalid/0", BAD_HOST),
];

const UNREADABLE_URIS: [&str; 4] = [
    "",
    "${redis_uri}",
    "redis://sample-user:sample-pass@db.invalid/not-a-database",
    "sample-user:sample-pass@db.invalid",
];

#[test]
fn uri_tunnel_refusals_precede_opening_and_omit_uri_details() {
    for (uri, expected) in UNSUPPORTED_URIS {
        let result = connect::<()>(uri_params(uri, ConfiguredTopology::Standalone), |_, _| {
            panic!("refused URI reached the tunnel opener")
        });
        assert_invalid_profile(result, expected);
    }
    for uri in UNREADABLE_URIS {
        let result = connect::<()>(uri_params(uri, ConfiguredTopology::Standalone), |_, _| {
            panic!("unreadable URI reached the tunnel opener")
        });
        assert_invalid_profile(result, UNREADABLE_URI);
    }
    for topology in [ConfiguredTopology::Cluster, ConfiguredTopology::Sentinel] {
        let result = connect::<()>(uri_params(URI_WITH_AUTH, topology), |_, _| {
            panic!("refused topology reached the tunnel opener")
        });
        assert_invalid_profile(
            result,
            "The other nodes of a Redis Cluster or Sentinel cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Connect to a standalone server, or turn SSH off for this connection to connect directly. A later version will support this.",
        );
    }
}

#[test]
fn validate_profile_defers_unresolved_uri_with_saved_ssh() {
    let driver = RedisDriver::new();
    for ssh_mode in [SshMode::SavedAccess, SshMode::SavedConfig] {
        for uri_value in std::iter::once(None).chain(UNREADABLE_URIS.map(Some)) {
            for topology in ["standalone", "cluster", "sentinel"] {
                let mut profile = uri_profile("", topology, ssh_mode);
                let DbConfig::Redis { uri, .. } = &mut profile.config else {
                    panic!("expected Redis config");
                };
                *uri = uri_value.map(str::to_owned);
                profile
                    .value_refs
                    .insert("uri".into(), ValueRef::literal("redis://db.invalid/0"));
                let result = driver.validate_profile(&profile);
                if topology == "standalone" {
                    result.unwrap();
                } else {
                    assert_invalid_profile(result, CLUSTER_OR_SENTINEL);
                }
            }
        }
    }
}

#[test]
fn validate_profile_checks_uri_and_topology_for_inline_and_saved_ssh() {
    let driver = RedisDriver::new();
    for ssh_mode in [SshMode::Inline, SshMode::SavedAccess, SshMode::SavedConfig] {
        for (uri, expected) in UNSUPPORTED_URIS {
            assert_invalid_profile(
                driver.validate_profile(&uri_profile(uri, "standalone", ssh_mode)),
                expected,
            );
        }
        for topology in ["cluster", "sentinel"] {
            assert_invalid_profile(
                driver.validate_profile(&uri_profile(URI_WITH_AUTH, topology, ssh_mode)),
                CLUSTER_OR_SENTINEL,
            );
        }
        assert!(
            driver
                .validate_profile(&uri_profile(URI_WITH_AUTH, "standalone", ssh_mode))
                .is_ok()
        );
    }

    for (uri, topology) in [
        ("redis+unix:///tmp/sample.sock", "standalone"),
        (URI_WITH_AUTH, "cluster"),
        (URI_WITH_AUTH, "sentinel"),
    ] {
        assert!(
            driver
                .validate_profile(&uri_profile(uri, topology, SshMode::Off))
                .is_ok()
        );
    }
}

#[test]
fn uri_tunnel_refuses_unredirected_saved_ssh_without_dialling() {
    let (listener, port) = loopback_listener();
    let accepted = thread::spawn(move || accept_before_deadline(&listener).is_some());
    let uri = format!("redis://127.0.0.1:{port}/0");
    for ssh_mode in [SshMode::SavedAccess, SshMode::SavedConfig] {
        let profile = uri_profile(&uri, "standalone", ssh_mode);
        let result = RedisDriver::new().connect_with_secrets(&profile, None, None);
        assert_invalid_profile(result, TUNNEL_NOT_OPENED);
    }
    assert!(
        !accepted.join().unwrap(),
        "URI listener received a connection"
    );
}

struct ProbeReplies {
    role: &'static [u8],
    info: &'static [u8],
}

impl ProbeReplies {
    fn standalone() -> Self {
        Self {
            role: b"*3\r\n$6\r\nmaster\r\n:0\r\n*0\r\n",
            info: b"$19\r\ncluster_enabled:0\r\n\r\n",
        }
    }
}

fn serve_redis(listener: TcpListener, replies: ProbeReplies) -> Vec<Vec<String>> {
    let mut stream =
        accept_before_deadline(&listener).expect("tunnel listener received no connection");
    stream.set_read_timeout(Some(DEADLINE)).unwrap();
    stream.set_write_timeout(Some(DEADLINE)).unwrap();
    let mut commands = Vec::new();
    let mut parser = Parser::new();
    for _ in 0..16 {
        let value = match parser.parse_value(&mut stream) {
            Ok(value) => value,
            Err(error) if error.is_io_error() => break,
            Err(error) => panic!("invalid RESP command: {error}"),
        };
        let command: Vec<String> = redis::from_redis_value(&value).unwrap();
        let args: Vec<&str> = command.iter().map(String::as_str).collect();
        let reply: &[u8] = match args.as_slice() {
            ["AUTH", ..] | ["SELECT", _] | ["CLIENT", "SETINFO" | "SETNAME", ..] => b"+OK\r\n",
            ["ROLE"] => replies.role,
            ["INFO", "cluster"] => replies.info,
            ["PING"] => b"+PONG\r\n",
            _ => b"-ERR unexpected command\r\n",
        };
        commands.push(command);
        stream.write_all(reply).unwrap();
    }
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock),
        "Redis opened a second connection"
    );
    commands
}

fn command_args(commands: &[Vec<String>]) -> Vec<Vec<&str>> {
    commands
        .iter()
        .filter(|command| !command.starts_with(&["CLIENT".into(), "SETINFO".into()]))
        .map(|command| command.iter().map(String::as_str).collect())
        .collect()
}

fn connect_to_fake_redis(
    uri: &str,
    replies: ProbeReplies,
) -> (Result<(), DbError>, Vec<Vec<String>>) {
    let (listener, local_port) = loopback_listener();
    let server = thread::spawn(move || serve_redis(listener, replies));
    let result = connect(
        uri_params(uri, ConfiguredTopology::Standalone),
        |host, port| {
            assert_eq!((host, port), (HOST, 6379));
            Ok((local_port, ()))
        },
    )
    .map(drop);
    (result, server.join().unwrap())
}

#[test]
fn uri_tunnel_connects_standalone_through_loopback() {
    for (uri, handshake) in [
        (
            URI_WITH_AUTH,
            vec![
                vec!["AUTH", "sample-user", DECODED_PASSWORD],
                vec!["SELECT", "4"],
            ],
        ),
        (
            "redis://db.invalid",
            vec![vec![
                "AUTH",
                "sample-profile-user",
                "sample-profile-password",
            ]],
        ),
    ] {
        let (result, commands) = connect_to_fake_redis(uri, ProbeReplies::standalone());
        result.unwrap();
        let mut expected = handshake;
        expected.extend([
            vec!["ROLE"],
            vec!["INFO", "cluster"],
            vec!["SELECT", "7"],
            vec!["CLIENT", "SETNAME", datatab_core::client_identity()],
            vec!["PING"],
        ]);
        assert_eq!(command_args(&commands), expected);
    }
}

#[test]
fn uri_tunnel_aborts_after_detecting_cluster_without_discovery() {
    let (result, commands) = connect_to_fake_redis(
        URI_WITH_AUTH,
        ProbeReplies {
            info: b"$19\r\ncluster_enabled:1\r\n\r\n",
            ..ProbeReplies::standalone()
        },
    );
    assert_invalid_profile(result, CLUSTER_OR_SENTINEL);
    assert_eq!(
        command_args(&commands),
        [
            vec!["AUTH", "sample-user", DECODED_PASSWORD],
            vec!["SELECT", "4"],
            vec!["ROLE"],
            vec!["INFO", "cluster"]
        ]
    );
}

#[test]
fn uri_tunnel_preserves_fields_error_and_refuses_detected_sentinel() {
    let (result, commands) = connect_to_fake_redis(
        "redis://db.invalid",
        ProbeReplies {
            role: b"*2\r\n$8\r\nsentinel\r\n*0\r\n",
            ..ProbeReplies::standalone()
        },
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        unsupported_ssh_topology().to_string()
    );
    assert_eq!(command_args(&commands).last().unwrap(), &["ROLE"]);

    let (result, _) = connect_to_fake_redis(
        URI_WITH_AUTH,
        ProbeReplies {
            info: b"-ERR sample server rejected INFO\r\n",
            ..ProbeReplies::standalone()
        },
    );
    let message = result.unwrap_err().to_string();
    assert!(message.contains("sample server rejected INFO"), "{message}");
    for omitted in ["redis://", "sample-user", DECODED_PASSWORD, HOST] {
        assert!(!message.contains(omitted), "{message}");
    }
}
