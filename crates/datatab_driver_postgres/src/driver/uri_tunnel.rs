use datatab_core::ssh_refusal::{LOCAL_SOCKET, NO_HOST, SEVERAL_HOSTS, UNREADABLE_URI};
use datatab_core::{AccessKind, ConnectionProfile, DbConfig, DbError};
use postgres::{Client, Config, NoTls, config::Host};

use super::{
    CancelTls, NoticeBuffer, PgSslMode, format_pg_error, is_tls_negotiation_failure,
    parse_pg_config, prepare_pg_uri, server_notice,
};
use crate::tls::adapter::MakeRustlsConnect;
use crate::tls::{PgTlsFiles, build_client_config};

const LOOPBACK: &str = "127.0.0.1";

pub(super) fn has_saved_ssh(profile: &ConnectionProfile) -> bool {
    matches!(profile.access_kind, Some(AccessKind::Ssh { .. }))
        || matches!(
            profile.config,
            DbConfig::Postgres {
                ssh_tunnel_profile_id: Some(_),
                ..
            }
        )
}

pub(super) fn validate(uri: &str) -> Result<(), DbError> {
    // Stored values may only become readable after resolution.
    if let Ok((uri, ssl_mode, _)) = prepare_pg_uri(uri, None)
        && let Ok(config) = parse_pg_config(&uri, ssl_mode)
    {
        tunnel_target(&config)?;
    }
    Ok(())
}

fn tunnel_target(config: &Config) -> Result<(String, u16), DbError> {
    let hosts = config.get_hosts();
    let hostaddrs = config.get_hostaddrs();
    let ports = config.get_ports();
    if hosts.len() > 1 || hostaddrs.len() > 1 || ports.len() > 1 {
        return Err(DbError::InvalidProfile(SEVERAL_HOSTS.into()));
    }
    let host = match hosts.first() {
        Some(Host::Tcp(host)) if host.is_empty() => {
            return Err(DbError::InvalidProfile(NO_HOST.into()));
        }
        Some(Host::Tcp(host)) if !host.starts_with('/') => Some(host),
        Some(_) => return Err(DbError::InvalidProfile(LOCAL_SOCKET.into())),
        None => None,
    };
    let target = if let Some(address) = hostaddrs.first() {
        address.to_string()
    } else {
        host.cloned()
            .ok_or_else(|| DbError::InvalidProfile(NO_HOST.into()))?
    };
    Ok((target, ports.first().copied().unwrap_or(5432)))
}

fn point_at_tunnel(original: &Config, local_port: u16) -> Config {
    // Address setters append. Start fresh so every dial, including cancellation,
    // uses the tunnel and TLS checks the same name as in Fields mode.
    let mut config = Config::new();
    config
        .host(LOOPBACK)
        .port(local_port)
        .ssl_mode(original.get_ssl_mode())
        .ssl_negotiation(original.get_ssl_negotiation())
        .keepalives(original.get_keepalives())
        .keepalives_idle(original.get_keepalives_idle())
        .target_session_attrs(original.get_target_session_attrs())
        .channel_binding(original.get_channel_binding())
        .load_balance_hosts(original.get_load_balance_hosts());
    if let Some(user) = original.get_user() {
        config.user(user);
    }
    if let Some(password) = original.get_password() {
        config.password(password);
    }
    if let Some(database) = original.get_dbname() {
        config.dbname(database);
    }
    if let Some(options) = original.get_options() {
        config.options(options);
    }
    if let Some(application_name) = original.get_application_name() {
        config.application_name(application_name);
    }
    if let Some(timeout) = original.get_connect_timeout() {
        config.connect_timeout(*timeout);
    }
    if let Some(timeout) = original.get_tcp_user_timeout() {
        config.tcp_user_timeout(*timeout);
    }
    if let Some(interval) = original.get_keepalives_interval() {
        config.keepalives_interval(interval);
    }
    if let Some(retries) = original.get_keepalives_retries() {
        config.keepalives_retries(retries);
    }
    config
}

pub(super) fn connect<T>(
    uri: &str,
    password: Option<&str>,
    notices: &NoticeBuffer,
    open_tunnel: impl FnOnce(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<(Client, CancelTls, T), DbError> {
    let (uri, ssl_mode, tls_files) = prepare_pg_uri(uri, password)?;
    let config = parse_pg_config(&uri, ssl_mode)
        .map_err(|_| DbError::InvalidProfile(UNREADABLE_URI.into()))?;
    let (remote_host, remote_port) = tunnel_target(&config)?;
    let (local_port, tunnel) = open_tunnel(&remote_host, remote_port)?;
    let mut config = point_at_tunnel(&config, local_port);
    let notices = notices.clone();
    config.notice_callback(move |notice| notices.push(server_notice(&notice)));
    let (client, cancel_tls) = connect_local(&config, local_port, ssl_mode, &tls_files)?;
    Ok((client, cancel_tls, tunnel))
}

fn connect_local(
    config: &Config,
    local_port: u16,
    ssl_mode: PgSslMode,
    tls_files: &PgTlsFiles,
) -> Result<(Client, CancelTls), DbError> {
    let format_error = |error: postgres::Error| format_pg_error(&error, LOOPBACK, local_port);
    if ssl_mode == PgSslMode::Disable {
        return config
            .connect(NoTls)
            .map(|client| (client, CancelTls::Plain))
            .map_err(format_error);
    }

    let direct = config.get_ssl_negotiation() == postgres::config::SslNegotiation::Direct;
    let tls = MakeRustlsConnect::new(build_client_config(
        ssl_mode.tls_verification(),
        tls_files,
        direct,
    )?);
    match config.connect(tls.clone()) {
        Ok(client) => Ok((client, CancelTls::Tls(tls))),
        Err(error) if ssl_mode == PgSslMode::Prefer && is_tls_negotiation_failure(&error) => {
            log::info!("[SSL] TLS negotiation failed, retrying without TLS (prefer)");
            config
                .connect(NoTls)
                .map(|client| (client, CancelTls::Plain))
                .map_err(format_error)
        }
        Err(error) => Err(format_error(error)),
    }
}

#[cfg(test)]
mod tests;
