use std::net::Ipv6Addr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use datatab_core::ssh_refusal::{BAD_HOST, LOCAL_SOCKET, NO_HOST, SEVERAL_HOSTS, UNREADABLE_URI};
use datatab_core::{AccessKind, Connection, ConnectionProfile, DbConfig, DbError, SshTunnelConfig};
use mysql::prelude::Queryable;
use mysql::{Conn, Opts, OptsBuilder};

use super::{
    MysqlConnection, MysqlDriver, MysqlErrorFormatter, QueryConnState, format_mysql_error,
    initial_database_from_opts, parse_uri_opts,
};

const LOOPBACK: &str = "127.0.0.1";

pub(super) fn has_saved_ssh(profile: &ConnectionProfile) -> bool {
    matches!(profile.access_kind, Some(AccessKind::Ssh { .. }))
        || matches!(
            profile.config,
            DbConfig::MySQL {
                ssh_tunnel_profile_id: Some(_),
                ..
            }
        )
}

fn parse(uri: &str, password: Option<&str>) -> Result<Opts, DbError> {
    parse_uri_opts(uri, password).map_err(|_| DbError::InvalidProfile(UNREADABLE_URI.into()))
}

pub(super) fn validate(uri: &str) -> Result<(), DbError> {
    // A stored URI may only become readable after resolution.
    if let Ok(opts) = parse(uri, None) {
        tunnel_target(&opts)?;
    }
    Ok(())
}

fn tunnel_target(opts: &Opts) -> Result<(String, u16), DbError> {
    if opts.get_socket().is_some() {
        return Err(DbError::InvalidProfile(LOCAL_SOCKET.into()));
    }
    let host = opts.get_ip_or_hostname();
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .filter(|host| host.parse::<Ipv6Addr>().is_ok())
        .unwrap_or(&host);
    if host.is_empty() {
        return Err(DbError::InvalidProfile(NO_HOST.into()));
    }
    if host.contains(',') {
        return Err(DbError::InvalidProfile(SEVERAL_HOSTS.into()));
    }
    // The host override can contain raw URL delimiters when hostname parsing fails.
    // Reject those before passing the destination to SSH diagnostics.
    if host.contains(['/', '\\', '@', '?', '#', '[', ']'])
        || host
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(DbError::InvalidProfile(BAD_HOST.into()));
    }
    Ok((host.to_owned(), opts.get_tcp_port()))
}

fn point_at_tunnel(opts: Opts, local_port: u16) -> Opts {
    // With prefer_socket enabled, MySQL can reconnect to a local socket
    // advertised by the server after a successful loopback TCP connection.
    OptsBuilder::from_opts(opts)
        .ip_or_hostname(Some(LOOPBACK))
        .tcp_port(local_port)
        .prefer_socket(false)
        .socket(None::<String>)
        .into()
}

struct TunnelEndpoint<T> {
    opts: Opts,
    tunnel: T,
}

impl<T> TunnelEndpoint<T> {
    fn connect(&self) -> Result<Conn, DbError> {
        Conn::new(self.opts.clone())
            .map_err(|error| format_mysql_error(&error, LOOPBACK, self.opts.get_tcp_port()))
    }
}

fn open_tunnels<T>(
    uri: &str,
    password: Option<&str>,
    mut open_tunnel: impl FnMut(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<[TunnelEndpoint<T>; 2], DbError> {
    let opts = parse(uri, password)?;
    let (host, port) = tunnel_target(&opts)?;
    let mut open = |opts| -> Result<TunnelEndpoint<T>, DbError> {
        let (local_port, tunnel) = open_tunnel(&host, port)?;
        Ok(TunnelEndpoint {
            opts: point_at_tunnel(opts, local_port),
            tunnel,
        })
    };
    Ok([open(opts.clone())?, open(opts)?])
}

struct ConnectedTunnels<T> {
    catalog: Conn,
    query: Conn,
    catalog_tunnel: T,
    query_tunnel: T,
    kill_opts: Opts,
}

fn connect<T>(
    uri: &str,
    password: Option<&str>,
    open_tunnel: impl FnMut(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<ConnectedTunnels<T>, DbError> {
    let [catalog, query] = open_tunnels(uri, password, open_tunnel)?;
    Ok(ConnectedTunnels {
        catalog: catalog.connect()?,
        query: query.connect()?,
        catalog_tunnel: catalog.tunnel,
        query_tunnel: query.tunnel,
        kill_opts: query.opts,
    })
}

impl MysqlDriver {
    pub(super) fn connect_uri_via_ssh(
        &self,
        uri: &str,
        password: Option<&str>,
        tunnel_config: &SshTunnelConfig,
        ssh_secret: Option<&str>,
    ) -> Result<Box<dyn Connection>, DbError> {
        let ConnectedTunnels {
            catalog,
            mut query,
            catalog_tunnel,
            query_tunnel,
            kill_opts,
        } = connect(uri, password, |host, port| {
            let opened = datatab_ssh::open_tunnel(tunnel_config, ssh_secret, host, port)?;
            Ok((opened.tunnel.local_port(), opened.tunnel))
        })?;
        let query_connection_id = query
            .query_first("SELECT CONNECTION_ID()")
            .map_err(|error| MysqlErrorFormatter::format_mysql_error(&error).into_query_error())?
            .unwrap_or(0);

        Ok(Box::new(MysqlConnection {
            catalog_conn: Arc::new(Mutex::new(catalog)),
            query_conn: Mutex::new(QueryConnState {
                conn: query,
                current_database: initial_database_from_opts(&kill_opts),
                table_locks_possible: false,
            }),
            ssh_catalog_tunnel: Some(Arc::new(Mutex::new(catalog_tunnel))),
            ssh_query_tunnel: Some(Arc::new(Mutex::new(query_tunnel))),
            query_connection_id,
            kill_opts,
            cancelled: Arc::new(AtomicBool::new(false)),
            kind: self.kind,
        }))
    }
}

#[cfg(test)]
mod tests;
