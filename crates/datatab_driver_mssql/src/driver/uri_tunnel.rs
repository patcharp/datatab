use std::collections::HashMap;
use std::net::Ipv6Addr;

use connection_string::{AdoNetString, JdbcString};
use datatab_core::ssh_refusal::{BAD_HOST, NAMED_INSTANCE, NO_HOST, SEVERAL_HOSTS, UNREADABLE_URI};
use datatab_core::{AccessKind, Connection, ConnectionProfile, DbConfig, DbError, SshTunnelConfig};
use tiberius::error::Error;
use tiberius::{AuthMethod, Config, EncryptionLevel};

use super::{
    EstablishedMssqlSession, ado_sets_application_name, build_mssql_connection,
    establish_mssql_session, inject_password_into_mssql_uri, parse_mssql_url, split_mssql_uri,
};

const LOOPBACK: &str = "127.0.0.1";
const INSTANCE_KEYS: [&str; 3] = ["instance", "instancename", "instance_name"];

enum UriForm {
    Url,
    Ado,
    Jdbc,
}

pub(super) fn has_saved_ssh(profile: &ConnectionProfile) -> bool {
    matches!(profile.access_kind, Some(AccessKind::Ssh { .. }))
        || matches!(
            profile.config,
            DbConfig::SqlServer {
                ssh_tunnel_profile_id: Some(_),
                ..
            }
        )
}

pub(super) fn parse_direct(uri: &str) -> Result<Config, Error> {
    parse_config(uri).map(|(config, _)| config)
}

pub(super) fn is_url(uri: &str) -> bool {
    uri.starts_with("sqlserver://") || uri.starts_with("mssql://")
}

pub(super) const CERTIFICATE_CONFLICT: &str = "Conflicting SQL Server certificate settings";

pub(super) fn is_certificate_conflict(error: &Error) -> bool {
    matches!(error, Error::Conversion(message) if message.as_ref() == CERTIFICATE_CONFLICT)
}

fn parse_config(uri: &str) -> Result<(Config, UriForm), Error> {
    // ADO is permissive enough to accept some SQL Server URLs as key-value pairs.
    if is_url(uri) {
        return parse_mssql_url(uri).map(|config| (config, UriForm::Url));
    }

    // Preserve the 0.12.3 order and fall back when either ADO parsing or ADO
    // configuration fails. Conflicting trust settings are terminal.
    if let Ok(properties) = uri.parse::<AdoNetString>() {
        let mut config = Config::new();
        let result = check_certificate_options(&properties)
            .and_then(|()| configure_ado_server(&mut config, &properties))
            .and_then(|()| configure_string_options(config, &properties));
        match result {
            Ok(config) => return Ok((with_application_name(config, uri), UriForm::Ado)),
            Err(error) if is_certificate_conflict(&error) => return Err(error),
            Err(_) => {}
        }
    }

    let jdbc = uri
        .parse::<JdbcString>()
        .map_err(|_| Error::Conversion("Invalid SQL Server connection string".into()))?;
    let mut config = Config::new();
    if let Some(host) = jdbc.server_name() {
        config.host(host);
    }
    if let Some(port) = jdbc.port() {
        config.port(port);
    }
    if let Some(instance) = jdbc.instance_name() {
        config.instance_name(instance);
    }
    check_certificate_options(jdbc.properties())?;
    let config = configure_string_options(config, jdbc.properties())?;
    Ok((with_application_name(config, uri), UriForm::Jdbc))
}

fn with_application_name(mut config: Config, uri: &str) -> Config {
    if !ado_sets_application_name(uri) {
        config.application_name(datatab_core::client_identity());
    }
    config
}

fn configure_ado_server(config: &mut Config, properties: &AdoNetString) -> Result<(), Error> {
    let Some(server) = ado_server(properties) else {
        return Ok(());
    };
    let mut fields = server.splitn(3, ',');
    let host_and_instance = fields.next().unwrap_or_default();
    let port = fields.next();
    if fields.next().is_some() {
        return Err(Error::Conversion("Server value faulty.".into()));
    }

    let mut location = host_and_instance.split('\\');
    config.host(
        location
            .next()
            .unwrap_or_default()
            .replace("(local)", "localhost"),
    );
    if let Some(port) = port {
        config.port(port.parse()?);
    }
    if let Some(instance) = location.next() {
        config.instance_name(instance);
    }
    Ok(())
}

fn property<'a>(properties: &'a HashMap<String, String>, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| properties.get(*name).map(String::as_str))
}

fn string_authentication(properties: &HashMap<String, String>) -> AuthMethod {
    // The enabled Tiberius features use SQL auth even with IntegratedSecurity set.
    let user = property(properties, &["uid", "username", "user", "user id"]).unwrap_or_default();
    let password = property(properties, &["password", "pwd"]).unwrap_or_default();
    AuthMethod::sql_server(user, password)
}

fn configure_string_options(
    mut config: Config,
    properties: &HashMap<String, String>,
) -> Result<Config, Error> {
    config.authentication(string_authentication(properties));
    if let Some(database) = property(properties, &["database", "initial catalog", "databasename"]) {
        config.database(database);
    }
    if let Some(name) = property(properties, &["application name", "applicationname"]) {
        config.application_name(name);
    }
    if let Some(trust) = properties.get("trustservercertificate")
        && parse_string_bool(trust)?
    {
        config.trust_cert();
    }
    if let Some(ca) = properties.get("trustservercertificateca") {
        config.trust_cert_ca(ca);
    }
    config.encryption(match property(properties, &["encrypt"]) {
        Some("DANGER_PLAINTEXT") => EncryptionLevel::NotSupported,
        Some(value) if parse_string_bool(value)? => EncryptionLevel::Required,
        _ => EncryptionLevel::Off,
    });
    config.readonly(property(properties, &["applicationintent"]) == Some("ReadOnly"));
    Ok(config)
}

fn parse_string_bool(value: &str) -> Result<bool, Error> {
    match value.trim().to_lowercase().as_str() {
        "true" | "yes" => Ok(true),
        "false" | "no" => Ok(false),
        _ => Err(Error::Conversion(
            "Connection string: Not a valid boolean".into(),
        )),
    }
}

fn check_certificate_options(properties: &HashMap<String, String>) -> Result<(), Error> {
    if properties.contains_key("trustservercertificateca")
        && properties
            .get("trustservercertificate")
            .is_some_and(|value| matches!(parse_string_bool(value), Ok(true)))
    {
        return Err(Error::Conversion(CERTIFICATE_CONFLICT.into()));
    }
    Ok(())
}

struct Destination {
    host: String,
    port: u16,
}

pub(super) fn validate(uri: &str) -> Result<(), DbError> {
    prepare(uri, None).map(|_| ())
}

fn prepare(uri: &str, password: Option<&str>) -> Result<Option<(Config, Destination)>, DbError> {
    let uri = inject_password_into_mssql_uri(uri, password);
    match parse_config(&uri) {
        Ok((config, form)) => return Ok(Some((config, destination(&uri, form)?))),
        Err(error) if is_certificate_conflict(&error) => {
            return Err(DbError::InvalidProfile(CERTIFICATE_CONFLICT.into()));
        }
        Err(_) => {}
    }

    // Tiberius rejects an ADO host list as a malformed port. The connection-string
    // parser can still identify the unsupported destination for profile validation.
    if let Ok(properties) = uri.parse::<AdoNetString>()
        && ado_server(&properties).is_some_and(ado_has_host_list)
    {
        return Err(DbError::InvalidProfile(SEVERAL_HOSTS.into()));
    }
    Ok(None)
}

fn destination(uri: &str, form: UriForm) -> Result<Destination, DbError> {
    let unreadable = |_| DbError::InvalidProfile(UNREADABLE_URI.into());
    match form {
        UriForm::Url => {
            let parsed = split_mssql_uri(uri).map_err(unreadable)?;
            let has_instance = parsed.instance_from_host.is_some()
                || parsed.params.split('&').any(|pair| {
                    pair.split_once('=').is_some_and(|(key, _)| {
                        INSTANCE_KEYS
                            .iter()
                            .any(|name| key.eq_ignore_ascii_case(name))
                    })
                });
            tcp_destination(parsed.host, parsed.explicit_port, has_instance)
        }
        UriForm::Ado => {
            let properties = uri
                .parse::<AdoNetString>()
                .map_err(|_| DbError::InvalidProfile(UNREADABLE_URI.into()))?;
            let server = ado_server(&properties).unwrap_or_default();
            let (host, port) = match server.split_once(',') {
                Some((host, port)) => (host, port.parse().ok()),
                None => (server, None),
            };
            let has_instance = host.contains('\\') || has_instance_property(&properties);
            tcp_destination(&host.replace("(local)", "localhost"), port, has_instance)
        }
        UriForm::Jdbc => {
            let jdbc = uri
                .parse::<JdbcString>()
                .map_err(|_| DbError::InvalidProfile(UNREADABLE_URI.into()))?;
            let has_instance =
                jdbc.instance_name().is_some() || has_instance_property(jdbc.properties());
            tcp_destination(
                jdbc.server_name().unwrap_or_default(),
                jdbc.port(),
                has_instance,
            )
        }
    }
}

fn ado_server(properties: &AdoNetString) -> Option<&str> {
    let server = properties
        .get("server")
        .or_else(|| properties.get("data source"))?;
    Some(server.strip_prefix("tcp:").unwrap_or(server))
}

fn ado_has_host_list(server: &str) -> bool {
    server.split_once(',').is_some_and(|(_, rest)| {
        rest.contains(',') || (!rest.is_empty() && !rest.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

fn has_instance_property(properties: &HashMap<String, String>) -> bool {
    INSTANCE_KEYS
        .iter()
        .any(|key| properties.contains_key(*key))
}

fn tcp_destination(
    host: &str,
    port: Option<u16>,
    has_instance: bool,
) -> Result<Destination, DbError> {
    if has_instance {
        return Err(DbError::InvalidProfile(NAMED_INSTANCE.into()));
    }
    if host.is_empty() {
        return Err(DbError::InvalidProfile(NO_HOST.into()));
    }
    if host.contains(',') {
        return Err(DbError::InvalidProfile(SEVERAL_HOSTS.into()));
    }

    let unbracketed = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let host = if unbracketed.parse::<Ipv6Addr>().is_ok() {
        unbracketed
    } else if host
        .chars()
        .all(|character| character.is_alphanumeric() || matches!(character, '.' | '-' | '_'))
    {
        if host == "." { "localhost" } else { host }
    } else {
        return Err(DbError::InvalidProfile(BAD_HOST.into()));
    };

    Ok(Destination {
        host: host.into(),
        port: port.unwrap_or(1433),
    })
}

fn point_at_tunnel(mut config: Config, local_port: u16) -> Config {
    config.host(LOOPBACK);
    config.port(local_port);
    config
}

fn connect<T>(
    uri: &str,
    password: Option<&str>,
    open_tunnel: impl FnOnce(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<(EstablishedMssqlSession, T), DbError> {
    let (config, destination) =
        prepare(uri, password)?.ok_or_else(|| DbError::InvalidProfile(UNREADABLE_URI.into()))?;
    let (local_port, tunnel) = open_tunnel(&destination.host, destination.port)?;
    let config = point_at_tunnel(config, local_port);
    let session = establish_mssql_session(config, LOOPBACK, local_port)?;
    Ok((session, tunnel))
}

pub(super) fn connect_via_ssh(
    uri: &str,
    password: Option<&str>,
    tunnel_config: &SshTunnelConfig,
    ssh_secret: Option<&str>,
) -> Result<Box<dyn Connection>, DbError> {
    let (session, tunnel) = connect(uri, password, |host, port| {
        let opened = datatab_ssh::open_tunnel(tunnel_config, ssh_secret, host, port)?;
        Ok((opened.tunnel.local_port(), opened.tunnel))
    })?;
    let database = session.database.clone();
    Ok(Box::new(build_mssql_connection(
        session,
        database,
        Some(tunnel),
    )))
}

#[cfg(test)]
mod tests;
