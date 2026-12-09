use std::net::Ipv6Addr;
use std::sync::{Arc, Mutex};

use datatab_core::ssh_refusal::{
    BAD_HOST, CLUSTER_OR_SENTINEL, LOCAL_SOCKET, NO_HOST, SEVERAL_HOSTS, UNREADABLE_URI,
};
use datatab_core::{AccessKind, Connection, ConnectionProfile, DbConfig, DbError, SshTunnelConfig};
use redis::{ConnectionAddr, ConnectionInfo, IntoConnectionInfo};

use super::{
    ConfiguredTopology, RedisConnection, RedisTransport, SSH_TUNNEL_LOCAL_HOST, TopologyProbe,
    UriConnectParams, authenticate, detect_topology, format_redis_error, select_db,
    set_client_name,
};

pub(super) fn has_saved_ssh(profile: &ConnectionProfile) -> bool {
    matches!(profile.access_kind, Some(AccessKind::Ssh { .. }))
        || matches!(
            profile.config,
            DbConfig::Redis {
                ssh_tunnel_profile_id: Some(_),
                ..
            }
        )
}

pub(super) fn unsupported_ssh_topology() -> DbError {
    DbError::InvalidProfile(CLUSTER_OR_SENTINEL.into())
}

fn parse(uri: &str, topology: ConfiguredTopology) -> Result<Option<ConnectionInfo>, DbError> {
    if topology != ConfiguredTopology::Standalone {
        return Err(unsupported_ssh_topology());
    }
    let Some(url) = redis::parse_redis_url(uri) else {
        return Ok(None);
    };
    if matches!(url.scheme(), "unix" | "redis+unix") {
        return Err(DbError::InvalidProfile(LOCAL_SOCKET.into()));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(DbError::InvalidProfile(NO_HOST.into()));
    }
    Ok(url.into_connection_info().ok())
}

fn tunnel_destination(addr: &mut ConnectionAddr) -> Result<(&mut String, &mut u16), DbError> {
    let (host, port) = match addr {
        ConnectionAddr::Tcp(host, port) | ConnectionAddr::TcpTls { host, port, .. } => (host, port),
        ConnectionAddr::Unix(_) => return Err(DbError::InvalidProfile(LOCAL_SOCKET.into())),
    };

    let decoded =
        urlencoding::decode(host).map_err(|_| DbError::InvalidProfile(BAD_HOST.into()))?;
    if decoded.contains(',') {
        return Err(DbError::InvalidProfile(SEVERAL_HOSTS.into()));
    }
    if decoded.contains(['/', '\\', '@', '?', '#', '[', ']'])
        || (decoded.contains(':') && decoded.parse::<Ipv6Addr>().is_err())
        || decoded
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(DbError::InvalidProfile(BAD_HOST.into()));
    }
    Ok((host, port))
}

pub(super) fn validate(uri: &str, topology: ConfiguredTopology) -> Result<(), DbError> {
    // A stored URI may only become readable after value references are resolved.
    if let Some(mut info) = parse(uri, topology)? {
        tunnel_destination(&mut info.addr)?;
    }
    Ok(())
}

fn forward<T>(
    uri: &str,
    topology: ConfiguredTopology,
    open_tunnel: impl FnOnce(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<(ConnectionInfo, u16, T), DbError> {
    let mut info =
        parse(uri, topology)?.ok_or_else(|| DbError::InvalidProfile(UNREADABLE_URI.into()))?;
    let (host, port) = tunnel_destination(&mut info.addr)?;
    let (local_port, tunnel) = open_tunnel(host, *port)?;
    *host = SSH_TUNNEL_LOCAL_HOST.into();
    *port = local_port;
    Ok((info, local_port, tunnel))
}

fn connect<T>(
    params: UriConnectParams<'_>,
    open_tunnel: impl FnOnce(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<(redis::Connection, T), DbError> {
    let (info, local_port, tunnel) = forward(params.uri, params.topology, open_tunnel)?;
    let has_credentials = info.redis.username.is_some() || info.redis.password.is_some();
    let format_error = |error| format_redis_error(&error, SSH_TUNNEL_LOCAL_HOST, local_port);
    let client = redis::Client::open(info).map_err(format_error)?;
    let mut connection = client.get_connection().map_err(format_error)?;

    if !has_credentials {
        authenticate(&mut connection, params.user, params.password).map_err(format_error)?;
    }
    match detect_topology(&mut connection).map_err(format_error)? {
        TopologyProbe::Standalone => {}
        TopologyProbe::Cluster => return Err(unsupported_ssh_topology()),
        TopologyProbe::SentinelService => return Err(unsupported_ssh_topology()),
    }

    if let Some(database) = params.database {
        select_db(&mut connection, database).map_err(format_error)?;
    }
    set_client_name(&mut connection);
    redis::cmd("PING")
        .query::<String>(&mut connection)
        .map_err(format_error)?;
    Ok((connection, tunnel))
}

pub(super) fn connect_uri_via_ssh(
    params: UriConnectParams<'_>,
    tunnel_config: &SshTunnelConfig,
    ssh_secret: Option<&str>,
) -> Result<Box<dyn Connection>, DbError> {
    let database = params.database;
    let (connection, tunnel) = connect(params, |host, port| {
        let opened = datatab_ssh::open_tunnel(tunnel_config, ssh_secret, host, port)?;
        Ok((opened.tunnel.local_port(), opened.tunnel))
    })?;
    Ok(Box::new(RedisConnection {
        connection: Arc::new(Mutex::new(RedisTransport::Standalone(Arc::new(
            Mutex::new(connection),
        )))),
        active_database: Mutex::new(database),
        _ssh_tunnel: Some(tunnel),
    }))
}

#[cfg(test)]
mod tests;
