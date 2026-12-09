use std::io::{ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use datatab_core::ssh_refusal::CLUSTER_OR_SENTINEL;
use redis::Parser;

use super::*;

const HOST: &str = "127.0.0.1";
const DEADLINE: Duration = Duration::from_secs(2);

fn loopback_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind((HOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn cluster_slots_reply(node_host: &str, node_port: u16) -> Vec<u8> {
    format!(
        "*1\r\n*3\r\n:0\r\n:16383\r\n*2\r\n${}\r\n{}\r\n:{}\r\n",
        node_host.len(),
        node_host,
        node_port
    )
    .into_bytes()
}

#[derive(Clone)]
struct FakeRedisReplies {
    role: &'static [u8],
    info: &'static [u8],
    cluster_slots: Option<Vec<u8>>,
}

impl FakeRedisReplies {
    fn cluster() -> Self {
        Self {
            role: b"*3\r\n$6\r\nmaster\r\n:0\r\n*0\r\n",
            info: b"$19\r\ncluster_enabled:1\r\n\r\n",
            cluster_slots: None,
        }
    }

    fn cluster_with_slots(node_host: &str, node_port: u16) -> Self {
        Self {
            cluster_slots: Some(cluster_slots_reply(node_host, node_port)),
            ..Self::cluster()
        }
    }
}

fn serve_connection(mut stream: TcpStream, replies: FakeRedisReplies, stop: Arc<AtomicBool>) {
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    stream.set_write_timeout(Some(DEADLINE)).unwrap();
    let mut parser = Parser::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let value = match parser.parse_value(&mut stream) {
            Ok(value) => value,
            Err(error) if error.is_io_error() => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => panic!("invalid RESP command: {error}"),
        };
        let command: Vec<String> = redis::from_redis_value(&value).unwrap();
        let args: Vec<&str> = command.iter().map(String::as_str).collect();
        let reply = match args.as_slice() {
            ["AUTH", ..] | ["SELECT", _] | ["CLIENT", "SETINFO" | "SETNAME", ..] => {
                b"+OK\r\n".to_vec()
            }
            ["ROLE"] => replies.role.to_vec(),
            ["INFO", "cluster"] => replies.info.to_vec(),
            ["CLUSTER", "SLOTS"] => replies
                .cluster_slots
                .clone()
                .unwrap_or_else(|| b"-ERR unexpected command\r\n".to_vec()),
            ["PING"] => b"+PONG\r\n".to_vec(),
            _ => b"-ERR unexpected command\r\n".to_vec(),
        };
        if stream.write_all(&reply).is_err() {
            return;
        }
    }
}

struct FakeRedisServer {
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeRedisServer {
    fn start(listener: TcpListener, replies: FakeRedisReplies) -> Self {
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let deadline = Instant::now() + DEADLINE;
        let handle = {
            let connections = Arc::clone(&connections);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let mut handlers = Vec::new();
                while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            connections.fetch_add(1, Ordering::SeqCst);
                            let replies = replies.clone();
                            let stop = Arc::clone(&stop);
                            handlers.push(thread::spawn(move || {
                                serve_connection(stream, replies, stop)
                            }));
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("loopback accept failed: {error}"),
                    }
                }
                for handler in handlers {
                    if handler.join().is_err() {
                        panic!("fake Redis connection handler panicked");
                    }
                }
            })
        };
        Self {
            connections,
            stop,
            handle: Some(handle),
        }
    }

    fn connection_count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            panic!("fake Redis server panicked");
        }
    }
}

fn fields_profile(port: u16, topology: Option<&str>) -> ConnectionProfile {
    fields_profile_with_ssh(port, topology, SshMode::SavedAccess)
}

#[derive(Clone, Copy)]
enum SshMode {
    Inline,
    SavedAccess,
    SavedConfig,
    Off,
}

fn sample_tunnel() -> SshTunnelConfig {
    SshTunnelConfig {
        host: "ssh.invalid".into(),
        port: 22,
        user: "sample-ssh-user".into(),
        auth_method: Default::default(),
        ssh_config_host: Some(String::new()),
    }
}

fn fields_profile_with_ssh(
    port: u16,
    topology: Option<&str>,
    ssh_mode: SshMode,
) -> ConnectionProfile {
    let mut profile = ConnectionProfile::new(
        "redis-ssh-topology",
        DbConfig::Redis {
            use_uri: false,
            uri: None,
            host: HOST.into(),
            port,
            user: None,
            database: Some(0),
            tls: false,
            ssl_mode: Some("off".into()),
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
            topology: topology.map(str::to_string),
            sentinel_master_name: topology.map(|_| "sample-service".to_string()),
            additional_nodes: None,
        },
    );
    let DbConfig::Redis {
        ssh_tunnel,
        ssh_tunnel_profile_id,
        ..
    } = &mut profile.config
    else {
        panic!("expected Redis config");
    };
    match ssh_mode {
        SshMode::Inline => *ssh_tunnel = Some(sample_tunnel()),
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

fn assert_listener_untouched(listener: &TcpListener) {
    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        match listener.accept() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Ok(_) => panic!("listener received a connection"),
            Err(error) => panic!("loopback accept failed: {error}"),
        }
    }
}

fn assert_invalid_profile<T>(result: Result<T, DbError>, expected: &str) {
    match result {
        Err(DbError::InvalidProfile(message)) => assert_eq!(message, expected),
        Err(error) => panic!("unexpected error type: {error}"),
        Ok(_) => panic!("expected a profile refusal"),
    }
}

fn assert_not_supported<T>(result: Result<T, DbError>, expected: &str) {
    match result {
        Err(error) => assert_eq!(error.to_string(), expected),
        Ok(_) => panic!("expected a probe refusal"),
    }
}

#[test]
fn saved_tunnel_autodetected_cluster_never_dials_advertised_node() {
    let (probe_listener, probe_port) = loopback_listener();
    let (node_listener, node_port) = loopback_listener();
    let node_server = FakeRedisServer::start(node_listener, FakeRedisReplies::cluster());
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies::cluster_with_slots(HOST, node_port),
    );
    let profile = fields_profile(probe_port, None);

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    let node_connections = node_server.connection_count();
    probe_server.stop();
    node_server.stop();
    assert_eq!(
        node_connections, 0,
        "cluster node listener received a connection"
    );
    assert_invalid_profile(result, CLUSTER_OR_SENTINEL);
}

#[test]
fn saved_tunnel_configured_cluster_never_dials_advertised_node() {
    let (probe_listener, probe_port) = loopback_listener();
    let (node_listener, node_port) = loopback_listener();
    let node_server = FakeRedisServer::start(node_listener, FakeRedisReplies::cluster());
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies::cluster_with_slots(HOST, node_port),
    );
    let profile = fields_profile(probe_port, Some("cluster"));

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    let node_connections = node_server.connection_count();
    let probe_connections = probe_server.connection_count();
    probe_server.stop();
    node_server.stop();
    assert_eq!(
        node_connections, 0,
        "cluster node listener received a connection"
    );
    assert_eq!(
        probe_connections, 0,
        "configured cluster reached the tunnel"
    );
    assert_invalid_profile(result, CLUSTER_OR_SENTINEL);
}

#[test]
fn configured_cluster_and_sentinel_refused_before_any_connection_with_ssh() {
    let driver = RedisDriver::new();
    for ssh_mode in [SshMode::Inline, SshMode::SavedAccess, SshMode::SavedConfig] {
        for topology in ["cluster", "sentinel"] {
            let (listener, port) = loopback_listener();
            let profile = fields_profile_with_ssh(port, Some(topology), ssh_mode);
            assert_invalid_profile(driver.validate_profile(&profile), CLUSTER_OR_SENTINEL);
            assert_invalid_profile(
                driver.connect_with_secrets(&profile, None, None),
                CLUSTER_OR_SENTINEL,
            );
            assert_listener_untouched(&listener);
        }
    }
}

#[test]
fn configured_cluster_and_sentinel_accepted_by_validation_with_ssh_off() {
    let driver = RedisDriver::new();
    for topology in ["cluster", "sentinel"] {
        let profile = fields_profile_with_ssh(1, Some(topology), SshMode::Off);
        driver.validate_profile(&profile).unwrap();
    }
}

#[test]
fn sentinel_tls_diagnostic_keeps_priority_over_ssh_refusal() {
    let driver = RedisDriver::new();
    for ssh_mode in [SshMode::Inline, SshMode::SavedAccess, SshMode::SavedConfig] {
        let mut profile = fields_profile_with_ssh(1, Some("sentinel"), ssh_mode);
        if let DbConfig::Redis { ssl_mode, .. } = &mut profile.config {
            *ssl_mode = Some("on".into());
        }
        assert_invalid_profile(
            driver.validate_profile(&profile),
            "Redis Sentinel TLS requires Direct access",
        );
    }
}

#[test]
fn saved_tunnel_autodetected_sentinel_is_refused() {
    let (probe_listener, probe_port) = loopback_listener();
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies {
            role: b"*2\r\n$8\r\nsentinel\r\n*0\r\n",
            ..FakeRedisReplies::cluster()
        },
    );
    let profile = fields_profile(probe_port, None);

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    probe_server.stop();
    assert_invalid_profile(result, CLUSTER_OR_SENTINEL);
}

#[test]
fn untunneled_autodetected_cluster_still_connects() {
    let (probe_listener, probe_port) = loopback_listener();
    let (node_listener, node_port) = loopback_listener();
    let node_server = FakeRedisServer::start(node_listener, FakeRedisReplies::cluster());
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies::cluster_with_slots(HOST, node_port),
    );
    let profile = fields_profile_with_ssh(probe_port, None, SshMode::Off);

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    let node_connections = node_server.connection_count();
    probe_server.stop();
    node_server.stop();
    result.unwrap();
    assert!(
        node_connections > 0,
        "untunneled cluster client did not dial the advertised node"
    );
}

#[test]
fn untunneled_autodetected_sentinel_keeps_its_probe_message() {
    let (probe_listener, probe_port) = loopback_listener();
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies {
            role: b"*2\r\n$8\r\nsentinel\r\n*0\r\n",
            ..FakeRedisReplies::cluster()
        },
    );
    let profile = fields_profile_with_ssh(probe_port, None, SshMode::Off);

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    probe_server.stop();
    assert_not_supported(result, &unconfigured_sentinel_topology().to_string());
}

#[test]
fn standalone_through_saved_tunnel_still_connects() {
    let (probe_listener, probe_port) = loopback_listener();
    let probe_server = FakeRedisServer::start(
        probe_listener,
        FakeRedisReplies {
            info: b"$19\r\ncluster_enabled:0\r\n\r\n",
            ..FakeRedisReplies::cluster()
        },
    );
    let profile = fields_profile(probe_port, None);

    let result = RedisDriver::new().connect_with_secrets(&profile, None, None);

    let probe_connections = probe_server.connection_count();
    probe_server.stop();
    result.unwrap();
    assert_eq!(probe_connections, 1, "standalone probe connection count");
}

#[test]
fn uri_mode_probe_messages_are_unchanged_without_a_tunnel() {
    let (sentinel_listener, sentinel_port) = loopback_listener();
    let sentinel_server = FakeRedisServer::start(
        sentinel_listener,
        FakeRedisReplies {
            role: b"*2\r\n$8\r\nsentinel\r\n*0\r\n",
            ..FakeRedisReplies::cluster()
        },
    );
    let sentinel_uri = format!("redis://{HOST}:{sentinel_port}/0");
    let sentinel_result = RedisDriver::new().connect_with_uri(UriConnectParams {
        uri: &sentinel_uri,
        user: None,
        password: None,
        database: None,
        topology: ConfiguredTopology::Standalone,
        sentinel_master_name: None,
        additional_nodes: &[],
    });
    sentinel_server.stop();
    assert_not_supported(
        sentinel_result,
        &unconfigured_sentinel_topology().to_string(),
    );

    let (cluster_listener, cluster_port) = loopback_listener();
    let (node_listener, node_port) = loopback_listener();
    let node_server = FakeRedisServer::start(node_listener, FakeRedisReplies::cluster());
    let cluster_server = FakeRedisServer::start(
        cluster_listener,
        FakeRedisReplies::cluster_with_slots(HOST, node_port),
    );
    let cluster_uri = format!("redis://{HOST}:{cluster_port}/0");
    let cluster_result = RedisDriver::new().connect_with_uri(UriConnectParams {
        uri: &cluster_uri,
        user: None,
        password: None,
        database: None,
        topology: ConfiguredTopology::Standalone,
        sentinel_master_name: None,
        additional_nodes: &[],
    });
    let node_connections = node_server.connection_count();
    cluster_server.stop();
    node_server.stop();
    cluster_result.unwrap();
    assert!(
        node_connections > 0,
        "untunneled URI cluster client did not dial the advertised node"
    );
}
