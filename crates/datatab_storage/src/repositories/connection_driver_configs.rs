//! Repository for driver-specific connection configs in datatab.db.
//!
//! This module provides CRUD operations for the cfg_connection_driver_configs table,
//! which stores typed native columns for DbConfig variants instead of JSON.

use log::info;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use datatab_core::{DbConfig, DbKind, SshAuthMethod, SshTunnelConfig};

use crate::bootstrap::OwnedConnection;
use crate::error::StorageError;

const CLICKHOUSE_INSECURE_HTTP_PASSWORD_KEY: &str = "allow_insecure_http_password";
/// Datacenter name, kept in the external values column the other kinds write
/// their extras to, so the table needs no migration for this driver.
const CASSANDRA_DATACENTER_KEY: &str = "datacenter";

/// DTO for connection driver config (native columns for DbConfig).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionDriverConfigDto {
    pub id: String,
    pub profile_id: String,
    pub config_key: String,
    // Relational DB common fields
    pub use_uri: bool,
    pub uri: Option<String>,
    pub host: Option<String>,
    pub port: Option<i32>,
    pub user: Option<String>,
    pub database_name: Option<String>,
    pub ssl_mode: String,
    pub ssl_ca: Option<String>,
    pub ssl_cert: Option<String>,
    pub ssl_key: Option<String>,
    pub password_secret_ref: Option<String>,
    pub connect_timeout_secs: Option<i32>,
    // SSH tunnel inline config
    pub ssh_tunnel_host: Option<String>,
    pub ssh_tunnel_port: Option<i32>,
    pub ssh_tunnel_user: Option<String>,
    pub ssh_tunnel_auth_method: String,
    pub ssh_tunnel_key_path: Option<String>,
    pub ssh_tunnel_passphrase_secret_ref: Option<String>,
    pub ssh_tunnel_password_secret_ref: Option<String>,
    /// Alias of a host in the user's SSH config the inline tunnel references;
    /// `None` means the manual host, port and user fields are the source.
    #[serde(default)]
    pub ssh_config_host: Option<String>,
    // SQLite-specific
    pub sqlite_path: Option<String>,
    pub sqlite_connection_id: Option<String>,
    // MongoDB-specific
    pub mongo_auth_database: Option<String>,
    // Redis-specific
    pub redis_tls: bool,
    pub redis_database: Option<i32>,
    // Columns of the removed AWS drivers (#311), with `s3_access_key_id` and
    // `s3_path_style` below. No config reads or sets them. They stay in the
    // DTO so the SQL column lists and the row indices do not move, and so
    // `s3_path_style` (`NOT NULL`) is still bound on every write.
    pub dynamo_region: Option<String>,
    pub dynamo_profile: Option<String>,
    pub dynamo_endpoint: Option<String>,
    pub dynamo_table: Option<String>,
    // External
    pub external_kind: Option<String>,
    pub external_values_json: Option<String>,
    // SQL Server-specific
    pub mssql_instance: Option<String>,
    pub mssql_trust_server_certificate: bool,
    pub s3_access_key_id: Option<String>,
    pub s3_path_style: bool,
    // Redis topology fields
    pub redis_topology: Option<String>,
    pub redis_sentinel_master_name: Option<String>,
    pub redis_additional_nodes: Option<String>,
    #[serde(default)]
    pub clickhouse_ssl_mode: Option<String>,
}

impl ConnectionDriverConfigDto {
    /// Creates a new empty driver config for a profile.
    pub fn new(profile_id: String, config_key: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            profile_id,
            config_key,
            use_uri: false,
            uri: None,
            host: None,
            port: None,
            user: None,
            database_name: None,
            ssl_mode: "prefer".to_string(),
            ssl_ca: None,
            ssl_cert: None,
            ssl_key: None,
            password_secret_ref: None,
            connect_timeout_secs: None,
            ssh_tunnel_host: None,
            ssh_tunnel_port: None,
            ssh_tunnel_user: None,
            ssh_tunnel_auth_method: "private_key".to_string(),
            ssh_tunnel_key_path: None,
            ssh_tunnel_passphrase_secret_ref: None,
            ssh_tunnel_password_secret_ref: None,
            ssh_config_host: None,
            sqlite_path: None,
            sqlite_connection_id: None,
            mongo_auth_database: None,
            redis_tls: false,
            redis_database: None,
            dynamo_region: None,
            dynamo_profile: None,
            dynamo_endpoint: None,
            dynamo_table: None,
            external_kind: None,
            external_values_json: None,
            mssql_instance: None,
            mssql_trust_server_certificate: true,
            s3_access_key_id: None,
            s3_path_style: false,
            redis_topology: None,
            redis_sentinel_master_name: None,
            redis_additional_nodes: None,
            clickhouse_ssl_mode: None,
        }
    }

    /// Converts a DbConfig to this DTO.
    pub fn from_db_config(profile_id: String, config: &DbConfig) -> Self {
        let mut dto = Self::new(profile_id, db_kind_to_str(config.kind()));

        match config {
            DbConfig::Postgres {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = Some(user.clone());
                dto.database_name = Some(database.clone());
                dto.ssl_mode = ssl_mode_to_str(ssl_mode);
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::MySQL {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = Some(user.clone());
                dto.database_name = database.clone();
                dto.ssl_mode = ssl_mode_to_str(ssl_mode);
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::MongoDB {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                auth_database,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = user.clone();
                dto.database_name = database.clone();
                dto.mongo_auth_database = auth_database.clone();
                dto.ssl_mode = ssl_mode.clone().unwrap_or_default();
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::Redis {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                tls,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                topology,
                sentinel_master_name,
                additional_nodes,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = user.clone();
                dto.database_name = database.map(|d| d.to_string());
                // `redis_tls` is preserved for back-compat with the column schema; the
                // canonical source of TLS info is now `ssl_mode`.
                dto.redis_tls = *tls;
                dto.redis_database = database.map(|d| d as i32);
                dto.ssl_mode = ssl_mode.clone().unwrap_or_default();
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                dto.redis_topology = topology.clone();
                dto.redis_sentinel_master_name = sentinel_master_name.clone();
                dto.redis_additional_nodes = additional_nodes.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::SQLite {
                path,
                connection_id,
            } => {
                dto.sqlite_path = Some(path.to_string_lossy().to_string());
                dto.sqlite_connection_id = connection_id.clone();
            }
            DbConfig::InfluxDB {
                version,
                url,
                org,
                default_bucket,
                retention_policy,
                user,
                request_timeout_seconds,
            } => {
                // No dedicated InfluxDB columns exist yet; serialize to the generic JSON field.
                // The field is stored as `default_bucket`; the `bucket_or_database` key is
                // kept as a read alias only (handled in `to_db_config` below).
                let values = serde_json::json!({
                    "version": version,
                    "url": url,
                    "org": org,
                    "default_bucket": default_bucket,
                    "retention_policy": retention_policy,
                    "user": user,
                    "request_timeout_seconds": request_timeout_seconds,
                });
                dto.external_values_json = Some(values.to_string());
            }
            DbConfig::SqlServer {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                instance,
                ssl_mode,
                trust_server_certificate,
                ssl_root_cert_path,
                ssh_tunnel,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = Some(user.clone());
                dto.database_name = database.clone();
                dto.mssql_instance = instance.clone();
                dto.ssl_mode = ssl_mode.clone().unwrap_or_default();
                dto.mssql_trust_server_certificate = *trust_server_certificate;
                dto.ssl_ca = ssl_root_cert_path.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::Redshift {
                use_uri,
                uri,
                host,
                port,
                user,
                database,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                ..
            } => {
                dto.use_uri = *use_uri;
                dto.uri = uri.clone();
                dto.host = Some(host.clone());
                dto.port = Some(*port as i32);
                dto.user = Some(user.clone());
                dto.database_name = Some(database.clone());
                dto.ssl_mode = ssl_mode_to_str(ssl_mode);
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            // The insecure-HTTP opt-in rides in the external values column,
            // the way DuckDB keeps its extras, so ClickHouse needs no schema
            // migration. It is written only when on, so existing rows match.
            DbConfig::ClickHouse {
                url,
                user,
                database,
                request_timeout_seconds,
                allow_insecure_http_password,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
            } => {
                dto.clickhouse_ssl_mode = ssl_mode.clone();
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                dto.uri = Some(url.clone());
                dto.user = Some(user.clone());
                dto.database_name = Some(database.clone());
                dto.connect_timeout_secs = persist_timeout_seconds(*request_timeout_seconds);
                if *allow_insecure_http_password {
                    dto.external_values_json = Some(
                        serde_json::json!({ CLICKHOUSE_INSECURE_HTTP_PASSWORD_KEY: true })
                            .to_string(),
                    );
                }
            }
            DbConfig::Turso { url } => {
                dto.uri = Some(url.clone());
            }
            // The DuckLake fields and init SQL ride in the external values
            // column, so DuckDB needs no schema migration.
            DbConfig::DuckDB {
                path,
                ducklake_catalog,
                ducklake_data_path,
                init_sql,
            } => {
                dto.sqlite_path = Some(path.to_string_lossy().to_string());
                let extras: std::collections::HashMap<&str, &String> = [
                    ("ducklake_catalog", ducklake_catalog.as_ref()),
                    ("ducklake_data_path", ducklake_data_path.as_ref()),
                    ("init_sql", init_sql.as_ref()),
                ]
                .into_iter()
                .filter_map(|(key, value)| value.map(|value| (key, value)))
                .collect();
                dto.external_values_json = Some(serde_json::to_string(&extras).unwrap_or_default());
            }
            // The datacenter name rides in the external values column, which
            // already carries the other kinds' extras, so no migration is due.
            DbConfig::Cassandra {
                contact_points,
                port,
                datacenter,
                keyspace,
                user,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ssh_tunnel,
                ..
            } => {
                dto.host = Some(contact_points.clone());
                dto.port = Some(*port as i32);
                dto.user = Some(user.clone());
                dto.database_name = Some(keyspace.clone());
                dto.ssl_mode = ssl_mode_to_str(ssl_mode);
                dto.ssl_ca = ssl_root_cert_path.clone();
                dto.ssl_cert = ssl_client_cert_path.clone();
                dto.ssl_key = ssl_client_key_path.clone();
                if !datacenter.is_empty() {
                    dto.external_values_json = Some(
                        serde_json::json!({ CASSANDRA_DATACENTER_KEY: datacenter }).to_string(),
                    );
                }
                if let Some(tunnel) = ssh_tunnel {
                    fill_ssh_tunnel_fields(&mut dto, tunnel);
                }
            }
            DbConfig::External { kind, values } => {
                dto.external_kind = Some(db_kind_to_str(*kind));
                dto.external_values_json = Some(serde_json::to_string(values).unwrap_or_default());
            }
        }

        dto
    }

    /// Converts this DTO back to a DbConfig.
    pub fn to_db_config(&self) -> Option<DbConfig> {
        let kind = str_to_db_kind(&self.config_key)?;

        // `external_kind` is written only for `DbConfig::External`; the config
        // key then holds the driver's declared kind, which must not select a
        // built-in config.
        if let Some(external_kind) = self.external_kind.as_deref() {
            let values = self
                .external_values_json
                .as_deref()
                .and_then(|json| serde_json::from_str(json).ok())
                .unwrap_or_default();
            return Some(DbConfig::External {
                kind: str_to_db_kind(external_kind).unwrap_or(kind),
                values,
            });
        }

        match kind {
            DbKind::Postgres => {
                let ssh_tunnel = build_ssh_tunnel(self);

                Some(DbConfig::Postgres {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(5432) as u16,
                    user: self.user.clone().unwrap_or_default(),
                    database: self.database_name.clone().unwrap_or_default(),
                    ssl_mode: str_to_ssl_mode_opt(&self.ssl_mode),
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
            DbKind::MySQL | DbKind::MariaDB => {
                let ssh_tunnel = build_ssh_tunnel(self);

                Some(DbConfig::MySQL {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(3306) as u16,
                    user: self.user.clone().unwrap_or_default(),
                    database: self
                        .database_name
                        .clone()
                        .filter(|database| !database.is_empty()),
                    ssl_mode: str_to_ssl_mode_opt(&self.ssl_mode),
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
            DbKind::MongoDB => {
                let ssh_tunnel = build_ssh_tunnel(self);

                Some(DbConfig::MongoDB {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(27017) as u16,
                    user: self.user.clone(),
                    database: self.database_name.clone(),
                    auth_database: self.mongo_auth_database.clone(),
                    ssl_mode: str_to_ssl_mode_opt(&self.ssl_mode),
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
            DbKind::Redis => {
                let ssh_tunnel = build_ssh_tunnel(self);

                // Prefer the new `ssl_mode` column; migrate `redis_tls` only when the
                // SSL mode is empty (legacy rows).
                let ssl_mode = if self.ssl_mode.is_empty() {
                    Some(if self.redis_tls {
                        "on".to_string()
                    } else {
                        "off".to_string()
                    })
                } else {
                    str_to_ssl_mode_opt(&self.ssl_mode)
                };

                Some(DbConfig::Redis {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(6379) as u16,
                    user: self.user.clone(),
                    database: self.redis_database.map(|d| d as u32),
                    tls: self.redis_tls,
                    ssl_mode,
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                    topology: self.redis_topology.clone(),
                    sentinel_master_name: self.redis_sentinel_master_name.clone(),
                    additional_nodes: self.redis_additional_nodes.clone(),
                })
            }
            DbKind::SQLite => Some(DbConfig::SQLite {
                path: std::path::PathBuf::from(self.sqlite_path.clone().unwrap_or_default()),
                connection_id: self.sqlite_connection_id.clone(),
            }),
            // `str_to_db_kind` never returns a reserved wire slot.
            DbKind::ReservedDynamoDb
            | DbKind::ReservedCloudWatchLogs
            | DbKind::ReservedS3
            | DbKind::ReservedAwsSecrets => None,
            DbKind::InfluxDB => {
                let json: serde_json::Value = self
                    .external_values_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();

                let version = json
                    .get("version")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();

                Some(DbConfig::InfluxDB {
                    version,
                    url: json
                        .get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("http://localhost:8086")
                        .to_string(),
                    org: json.get("org").and_then(|v| v.as_str()).map(String::from),
                    // Read `default_bucket` first; fall back to the old `bucket_or_database`
                    // key for profiles saved before this field was renamed.
                    default_bucket: json
                        .get("default_bucket")
                        .and_then(|v| v.as_str())
                        .or_else(|| json.get("bucket_or_database").and_then(|v| v.as_str()))
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                    retention_policy: json
                        .get("retention_policy")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    user: json.get("user").and_then(|v| v.as_str()).map(String::from),
                    request_timeout_seconds: json
                        .get("request_timeout_seconds")
                        .and_then(|v| v.as_u64()),
                })
            }
            DbKind::SqlServer => {
                let ssh_tunnel = build_ssh_tunnel(self);

                Some(DbConfig::SqlServer {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(1433) as u16,
                    user: self.user.clone().unwrap_or_default(),
                    database: self
                        .database_name
                        .clone()
                        .filter(|database| !database.is_empty()),
                    instance: self
                        .mssql_instance
                        .clone()
                        .filter(|instance| !instance.is_empty()),
                    ssl_mode: if self.ssl_mode.is_empty() {
                        Some("on".to_string())
                    } else {
                        Some(self.ssl_mode.clone())
                    },
                    trust_server_certificate: self.mssql_trust_server_certificate,
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
            DbKind::Redshift => {
                let ssh_tunnel = build_ssh_tunnel(self);

                Some(DbConfig::Redshift {
                    use_uri: self.use_uri,
                    uri: self.uri.clone(),
                    host: self.host.clone().unwrap_or_default(),
                    port: self.port.unwrap_or(5439) as u16,
                    user: self.user.clone().unwrap_or_default(),
                    database: self.database_name.clone().unwrap_or_default(),
                    ssl_mode: str_to_ssl_mode_opt(&self.ssl_mode),
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
            DbKind::ClickHouse => Some(DbConfig::ClickHouse {
                url: self
                    .uri
                    .clone()
                    .unwrap_or_else(|| "http://localhost:8123".to_string()),
                user: self.user.clone().unwrap_or_else(|| "default".to_string()),
                database: self
                    .database_name
                    .clone()
                    .unwrap_or_else(|| "default".to_string()),
                request_timeout_seconds: self
                    .connect_timeout_secs
                    .and_then(|timeout| u64::try_from(timeout).ok()),
                allow_insecure_http_password: self
                    .external_values_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                    .and_then(|values| values.get(CLICKHOUSE_INSECURE_HTTP_PASSWORD_KEY)?.as_bool())
                    .unwrap_or(false),
                ssl_mode: self.clickhouse_ssl_mode.clone(),
                ssl_root_cert_path: self.ssl_ca.clone(),
                ssl_client_cert_path: self.ssl_cert.clone(),
                ssl_client_key_path: self.ssl_key.clone(),
            }),
            DbKind::Turso => Some(DbConfig::Turso {
                url: self.uri.clone().unwrap_or_default(),
            }),
            DbKind::DuckDB => {
                let mut extras: std::collections::HashMap<String, String> = self
                    .external_values_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str(json).ok())
                    .unwrap_or_default();
                Some(DbConfig::DuckDB {
                    path: self.sqlite_path.clone().unwrap_or_default().into(),
                    ducklake_catalog: extras.remove("ducklake_catalog"),
                    ducklake_data_path: extras.remove("ducklake_data_path"),
                    init_sql: extras.remove("init_sql"),
                })
            }
            DbKind::Cassandra => {
                let ssh_tunnel = build_ssh_tunnel(self);
                let datacenter = self
                    .external_values_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                    .and_then(|values| {
                        values
                            .get(CASSANDRA_DATACENTER_KEY)?
                            .as_str()
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                Some(DbConfig::Cassandra {
                    contact_points: self
                        .host
                        .clone()
                        .filter(|hosts| !hosts.is_empty())
                        .unwrap_or_else(|| "localhost".to_string()),
                    port: self
                        .port
                        .and_then(|port| u16::try_from(port).ok())
                        .unwrap_or(9042),
                    datacenter,
                    keyspace: self.database_name.clone().unwrap_or_default(),
                    user: self.user.clone().unwrap_or_default(),
                    ssl_mode: str_to_ssl_mode_opt(&self.ssl_mode),
                    ssl_root_cert_path: self.ssl_ca.clone(),
                    ssl_client_cert_path: self.ssl_cert.clone(),
                    ssl_client_key_path: self.ssl_key.clone(),
                    ssh_tunnel,
                    ssh_tunnel_profile_id: None,
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Private helpers for DbConfig <-> DTO conversion
// ---------------------------------------------------------------------------

fn db_kind_to_str(kind: DbKind) -> String {
    match kind {
        DbKind::Postgres => "Postgres",
        DbKind::SQLite => "SQLite",
        DbKind::MySQL => "MySQL",
        DbKind::MariaDB => "MariaDB",
        DbKind::MongoDB => "MongoDB",
        DbKind::Redis => "Redis",
        DbKind::InfluxDB => "InfluxDB",
        DbKind::SqlServer => "SqlServer",
        DbKind::Redshift => "Redshift",
        DbKind::ClickHouse => "ClickHouse",
        DbKind::Turso => "Turso",
        DbKind::DuckDB => "DuckDB",
        DbKind::Cassandra => "Cassandra",
        // A reserved wire slot has no stored name. `str_to_db_kind` does not
        // parse this one, and the app refuses to save such a profile.
        DbKind::ReservedDynamoDb
        | DbKind::ReservedCloudWatchLogs
        | DbKind::ReservedS3
        | DbKind::ReservedAwsSecrets => "Reserved",
    }
    .to_string()
}

fn str_to_db_kind(s: &str) -> Option<DbKind> {
    match s {
        "Postgres" => Some(DbKind::Postgres),
        "SQLite" => Some(DbKind::SQLite),
        "MySQL" => Some(DbKind::MySQL),
        "MariaDB" => Some(DbKind::MariaDB),
        "MongoDB" => Some(DbKind::MongoDB),
        "Redis" => Some(DbKind::Redis),
        "InfluxDB" => Some(DbKind::InfluxDB),
        "SqlServer" => Some(DbKind::SqlServer),
        "Redshift" => Some(DbKind::Redshift),
        "ClickHouse" => Some(DbKind::ClickHouse),
        "Turso" => Some(DbKind::Turso),
        "DuckDB" => Some(DbKind::DuckDB),
        "Cassandra" => Some(DbKind::Cassandra),
        // The names of the removed AWS drivers ("DynamoDB", "CloudWatchLogs",
        // "S3", "AwsSecrets") are unknown like any other string.
        _ => None,
    }
}

/// The persistence column is a signed 32-bit integer; larger timeouts retain
/// the maximum representable value instead of being silently stored as absent.
fn persist_timeout_seconds(timeout: Option<u64>) -> Option<i32> {
    timeout.map(|timeout| timeout.min(i32::MAX as u64) as i32)
}

/// Converts an `Option<String>` ssl_mode to the string stored in the DTO column.
///
/// When the mode is absent, falls back to `"prefer"` (Postgres default).
/// Normalises legacy PascalCase enum names (e.g. `"Prefer"` → `"prefer"`) so that
/// any value that slipped through the old format is stored in the canonical id format.
fn ssl_mode_to_str(mode: &Option<String>) -> String {
    let id = mode.as_deref().unwrap_or("prefer");

    match id {
        "Disable" => "disable",
        "Allow" => "allow",
        "Prefer" => "prefer",
        "Require" => "require",
        "VerifyCa" => "verify-ca",
        "VerifyFull" => "verify-full",
        other => other,
    }
    .to_string()
}

/// Reconstructs an `Option<String>` ssl_mode from the DTO column.
///
/// Accepts both the new id format and legacy PascalCase names, normalising to the
/// canonical id string. Returns `None` when the stored string is empty.
fn str_to_ssl_mode_opt(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }

    let normalised = match s {
        "Disable" => "disable",
        "Allow" => "allow",
        "Prefer" => "prefer",
        "Require" => "require",
        "VerifyCa" => "verify-ca",
        "VerifyFull" => "verify-full",
        other => other,
    };

    Some(normalised.to_string())
}

fn ssh_auth_method_to_str(method: &SshAuthMethod) -> String {
    match method {
        SshAuthMethod::PrivateKey { .. } => "private_key".to_string(),
        SshAuthMethod::Password => "password".to_string(),
    }
}

fn str_to_ssh_auth_method(s: &str) -> SshAuthMethod {
    match s {
        "password" => SshAuthMethod::Password,
        _ => SshAuthMethod::PrivateKey { key_path: None },
    }
}

fn fill_ssh_tunnel_fields(dto: &mut ConnectionDriverConfigDto, tunnel: &SshTunnelConfig) {
    dto.ssh_config_host = tunnel.ssh_config_host.clone();
    dto.ssh_tunnel_host = Some(tunnel.host.clone());
    dto.ssh_tunnel_port = Some(tunnel.port as i32);
    dto.ssh_tunnel_user = Some(tunnel.user.clone());
    dto.ssh_tunnel_auth_method = ssh_auth_method_to_str(&tunnel.auth_method);
    if let SshAuthMethod::PrivateKey { key_path } = &tunnel.auth_method {
        dto.ssh_tunnel_key_path = key_path.as_ref().map(|p| p.to_string_lossy().to_string());
    }
}

fn build_ssh_tunnel(dto: &ConnectionDriverConfigDto) -> Option<SshTunnelConfig> {
    if dto.ssh_tunnel_host.is_some() {
        let auth_method = match str_to_ssh_auth_method(&dto.ssh_tunnel_auth_method) {
            SshAuthMethod::PrivateKey { .. } => SshAuthMethod::PrivateKey {
                key_path: dto
                    .ssh_tunnel_key_path
                    .as_deref()
                    .filter(|path| !path.is_empty())
                    .map(std::path::PathBuf::from),
            },
            SshAuthMethod::Password => SshAuthMethod::Password,
        };
        Some(SshTunnelConfig {
            host: dto.ssh_tunnel_host.clone()?,
            port: dto.ssh_tunnel_port? as u16,
            user: dto.ssh_tunnel_user.clone()?,
            auth_method,
            ssh_config_host: dto.ssh_config_host.clone(),
        })
    } else {
        None
    }
}

/// Repository for managing connection driver configs with native columns.
pub struct ConnectionDriverConfigsRepository {
    conn: OwnedConnection,
}

impl ConnectionDriverConfigsRepository {
    /// Creates a new repository instance.
    pub fn new(conn: OwnedConnection) -> Self {
        Self { conn }
    }

    /// Borrows the underlying connection.
    fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Gets the driver config for a connection profile.
    pub fn get_for_profile(
        &self,
        profile_id: &str,
    ) -> Result<Option<ConnectionDriverConfigDto>, StorageError> {
        let mut stmt = self
            .conn()
            .prepare(
                r#"
                SELECT
                    id, profile_id, config_key,
                    use_uri, uri, host, port, user, database_name,
                    ssl_mode, ssl_ca, ssl_cert, ssl_key, password_secret_ref, connect_timeout_secs,
                    ssh_tunnel_host, ssh_tunnel_port, ssh_tunnel_user, ssh_tunnel_auth_method,
                    ssh_tunnel_key_path, ssh_tunnel_passphrase_secret_ref, ssh_tunnel_password_secret_ref,
                    sqlite_path, sqlite_connection_id,
                    mongo_auth_database,
                    redis_tls, redis_database,
                    dynamo_region, dynamo_profile, dynamo_endpoint, dynamo_table,
                    external_kind, external_values_json,
                    mssql_instance, mssql_trust_server_certificate,
                    s3_access_key_id, s3_path_style,
                    redis_topology, redis_sentinel_master_name, redis_additional_nodes,
                    ssh_config_host, clickhouse_ssl_mode
                FROM cfg_connection_driver_configs
                WHERE profile_id = ?1
                "#,
            )
            .map_err(|source| StorageError::Sqlite {
                path: "datatab.db".into(),
                source,
            })?;

        let result = stmt.query_row([profile_id], |row| {
            Ok(ConnectionDriverConfigDto {
                id: row.get(0)?,
                profile_id: row.get(1)?,
                config_key: row.get(2)?,
                use_uri: row.get::<_, i32>(3)? != 0,
                uri: row.get(4)?,
                host: row.get(5)?,
                port: row.get(6)?,
                user: row.get(7)?,
                database_name: row.get(8)?,
                ssl_mode: row.get(9)?,
                ssl_ca: row.get(10)?,
                ssl_cert: row.get(11)?,
                ssl_key: row.get(12)?,
                password_secret_ref: row.get(13)?,
                connect_timeout_secs: row.get(14)?,
                ssh_tunnel_host: row.get(15)?,
                ssh_tunnel_port: row.get(16)?,
                ssh_tunnel_user: row.get(17)?,
                ssh_tunnel_auth_method: row.get(18)?,
                ssh_tunnel_key_path: row.get(19)?,
                ssh_tunnel_passphrase_secret_ref: row.get(20)?,
                ssh_tunnel_password_secret_ref: row.get(21)?,
                sqlite_path: row.get(22)?,
                sqlite_connection_id: row.get(23)?,
                mongo_auth_database: row.get(24)?,
                redis_tls: row.get::<_, i32>(25)? != 0,
                redis_database: row.get(26)?,
                dynamo_region: row.get(27)?,
                dynamo_profile: row.get(28)?,
                dynamo_endpoint: row.get(29)?,
                dynamo_table: row.get(30)?,
                external_kind: row.get(31)?,
                external_values_json: row.get(32)?,
                mssql_instance: row.get(33)?,
                mssql_trust_server_certificate: row.get::<_, i32>(34)? != 0,
                s3_access_key_id: row.get(35)?,
                s3_path_style: row.get::<_, i32>(36)? != 0,
                redis_topology: row.get(37)?,
                redis_sentinel_master_name: row.get(38)?,
                redis_additional_nodes: row.get(39)?,
                ssh_config_host: row.get(40)?,
                clickhouse_ssl_mode: row.get(41)?,
            })
        });

        match result {
            Ok(dto) => Ok(Some(dto)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StorageError::Sqlite {
                path: "datatab.db".into(),
                source: e,
            }),
        }
    }

    /// Inserts a new driver config.
    pub fn insert(&self, config: &ConnectionDriverConfigDto) -> Result<(), StorageError> {
        self.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_driver_configs (
                    id, profile_id, config_key,
                    use_uri, uri, host, port, user, database_name,
                    ssl_mode, ssl_ca, ssl_cert, ssl_key, password_secret_ref, connect_timeout_secs,
                    ssh_tunnel_host, ssh_tunnel_port, ssh_tunnel_user, ssh_tunnel_auth_method,
                    ssh_tunnel_key_path, ssh_tunnel_passphrase_secret_ref, ssh_tunnel_password_secret_ref,
                    sqlite_path, sqlite_connection_id,
                    mongo_auth_database,
                    redis_tls, redis_database,
                    dynamo_region, dynamo_profile, dynamo_endpoint, dynamo_table,
                    external_kind, external_values_json,
                    mssql_instance, mssql_trust_server_certificate,
                    s3_access_key_id, s3_path_style,
                    redis_topology, redis_sentinel_master_name, redis_additional_nodes,
                    ssh_config_host, clickhouse_ssl_mode
                ) VALUES (
                    ?1, ?2, ?3,
                    ?4, ?5, ?6, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22,
                    ?23, ?24,
                    ?25,
                    ?26, ?27,
                    ?28, ?29, ?30, ?31,
                    ?32, ?33,
                    ?34, ?35,
                    ?36, ?37,
                    ?38, ?39, ?40,
                    ?41, ?42
                )
                "#,
                params![
                    config.id,
                    config.profile_id,
                    config.config_key,
                    config.use_uri as i32,
                    config.uri,
                    config.host,
                    config.port,
                    config.user,
                    config.database_name,
                    config.ssl_mode,
                    config.ssl_ca,
                    config.ssl_cert,
                    config.ssl_key,
                    config.password_secret_ref,
                    config.connect_timeout_secs,
                    config.ssh_tunnel_host,
                    config.ssh_tunnel_port,
                    config.ssh_tunnel_user,
                    config.ssh_tunnel_auth_method,
                    config.ssh_tunnel_key_path,
                    config.ssh_tunnel_passphrase_secret_ref,
                    config.ssh_tunnel_password_secret_ref,
                    config.sqlite_path,
                    config.sqlite_connection_id,
                    config.mongo_auth_database,
                    config.redis_tls as i32,
                    config.redis_database,
                    config.dynamo_region,
                    config.dynamo_profile,
                    config.dynamo_endpoint,
                    config.dynamo_table,
                    config.external_kind,
                    config.external_values_json,
                    config.mssql_instance,
                    config.mssql_trust_server_certificate as i32,
                    config.s3_access_key_id,
                    config.s3_path_style as i32,
                    config.redis_topology,
                    config.redis_sentinel_master_name,
                    config.redis_additional_nodes,
                    config.ssh_config_host,
                    config.clickhouse_ssl_mode,
                ],
            )
            .map_err(|source| StorageError::Sqlite {
                path: "datatab.db".into(),
                source,
            })?;

        Ok(())
    }

    /// Upserts a driver config (insert or update by profile_id).
    pub fn upsert(&self, config: &ConnectionDriverConfigDto) -> Result<(), StorageError> {
        self.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_driver_configs (
                    id, profile_id, config_key,
                    use_uri, uri, host, port, user, database_name,
                    ssl_mode, ssl_ca, ssl_cert, ssl_key, password_secret_ref, connect_timeout_secs,
                    ssh_tunnel_host, ssh_tunnel_port, ssh_tunnel_user, ssh_tunnel_auth_method,
                    ssh_tunnel_key_path, ssh_tunnel_passphrase_secret_ref, ssh_tunnel_password_secret_ref,
                    sqlite_path, sqlite_connection_id,
                    mongo_auth_database,
                    redis_tls, redis_database,
                    dynamo_region, dynamo_profile, dynamo_endpoint, dynamo_table,
                    external_kind, external_values_json,
                    mssql_instance, mssql_trust_server_certificate,
                    s3_access_key_id, s3_path_style,
                    redis_topology, redis_sentinel_master_name, redis_additional_nodes,
                    ssh_config_host, clickhouse_ssl_mode
                ) VALUES (
                    ?1, ?2, ?3,
                    ?4, ?5, ?6, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19,
                    ?20, ?21, ?22,
                    ?23, ?24,
                    ?25,
                    ?26, ?27,
                    ?28, ?29, ?30, ?31,
                    ?32, ?33,
                    ?34, ?35,
                    ?36, ?37,
                    ?38, ?39, ?40,
                    ?41, ?42
                )
                ON CONFLICT(profile_id) DO UPDATE SET
                    config_key = excluded.config_key,
                    use_uri = excluded.use_uri,
                    uri = excluded.uri,
                    host = excluded.host,
                    port = excluded.port,
                    user = excluded.user,
                    database_name = excluded.database_name,
                    ssl_mode = excluded.ssl_mode,
                    ssl_ca = excluded.ssl_ca,
                    ssl_cert = excluded.ssl_cert,
                    ssl_key = excluded.ssl_key,
                    password_secret_ref = excluded.password_secret_ref,
                    connect_timeout_secs = excluded.connect_timeout_secs,
                    ssh_tunnel_host = excluded.ssh_tunnel_host,
                    ssh_tunnel_port = excluded.ssh_tunnel_port,
                    ssh_tunnel_user = excluded.ssh_tunnel_user,
                    ssh_tunnel_auth_method = excluded.ssh_tunnel_auth_method,
                    ssh_tunnel_key_path = excluded.ssh_tunnel_key_path,
                    ssh_tunnel_passphrase_secret_ref = excluded.ssh_tunnel_passphrase_secret_ref,
                    ssh_tunnel_password_secret_ref = excluded.ssh_tunnel_password_secret_ref,
                    sqlite_path = excluded.sqlite_path,
                    sqlite_connection_id = excluded.sqlite_connection_id,
                    mongo_auth_database = excluded.mongo_auth_database,
                    redis_tls = excluded.redis_tls,
                    redis_database = excluded.redis_database,
                    dynamo_region = excluded.dynamo_region,
                    dynamo_profile = excluded.dynamo_profile,
                    dynamo_endpoint = excluded.dynamo_endpoint,
                    dynamo_table = excluded.dynamo_table,
                    external_kind = excluded.external_kind,
                    external_values_json = excluded.external_values_json,
                    mssql_instance = excluded.mssql_instance,
                    mssql_trust_server_certificate = excluded.mssql_trust_server_certificate,
                    s3_access_key_id = excluded.s3_access_key_id,
                    s3_path_style = excluded.s3_path_style,
                    redis_topology = excluded.redis_topology,
                    redis_sentinel_master_name = excluded.redis_sentinel_master_name,
                    redis_additional_nodes = excluded.redis_additional_nodes,
                    ssh_config_host = excluded.ssh_config_host,
                    clickhouse_ssl_mode = excluded.clickhouse_ssl_mode
                "#,
                params![
                    config.id,
                    config.profile_id,
                    config.config_key,
                    config.use_uri as i32,
                    config.uri,
                    config.host,
                    config.port,
                    config.user,
                    config.database_name,
                    config.ssl_mode,
                    config.ssl_ca,
                    config.ssl_cert,
                    config.ssl_key,
                    config.password_secret_ref,
                    config.connect_timeout_secs,
                    config.ssh_tunnel_host,
                    config.ssh_tunnel_port,
                    config.ssh_tunnel_user,
                    config.ssh_tunnel_auth_method,
                    config.ssh_tunnel_key_path,
                    config.ssh_tunnel_passphrase_secret_ref,
                    config.ssh_tunnel_password_secret_ref,
                    config.sqlite_path,
                    config.sqlite_connection_id,
                    config.mongo_auth_database,
                    config.redis_tls as i32,
                    config.redis_database,
                    config.dynamo_region,
                    config.dynamo_profile,
                    config.dynamo_endpoint,
                    config.dynamo_table,
                    config.external_kind,
                    config.external_values_json,
                    config.mssql_instance,
                    config.mssql_trust_server_certificate as i32,
                    config.s3_access_key_id,
                    config.s3_path_style as i32,
                    config.redis_topology,
                    config.redis_sentinel_master_name,
                    config.redis_additional_nodes,
                    config.ssh_config_host,
                    config.clickhouse_ssl_mode,
                ],
            )
            .map_err(|source| StorageError::Sqlite {
                path: "datatab.db".into(),
                source,
            })?;

        info!(
            "Upserted connection driver config for profile: {}",
            config.profile_id
        );
        Ok(())
    }

    /// Deletes the driver config for a connection profile.
    pub fn delete_for_profile(&self, profile_id: &str) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "DELETE FROM cfg_connection_driver_configs WHERE profile_id = ?1",
                [profile_id],
            )
            .map_err(|source| StorageError::Sqlite {
                path: "datatab.db".into(),
                source,
            })?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageRuntime;

    type WriteConfig = fn(
        &ConnectionDriverConfigsRepository,
        &ConnectionDriverConfigDto,
    ) -> Result<(), StorageError>;

    fn temp_repo() -> (tempfile::TempDir, ConnectionDriverConfigsRepository) {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let runtime =
            StorageRuntime::for_path(temp_dir.path().join("datatab.db")).expect("runtime");
        let repo = ConnectionDriverConfigsRepository::new(runtime.datatab_db());

        (temp_dir, repo)
    }

    #[test]
    fn inline_ssh_tunnel_key_path_roundtrips_through_repository() {
        use std::path::PathBuf;

        let (_temp_dir, repo) = temp_repo();
        for (auth_method, stored_path, expected) in [
            (
                SshAuthMethod::PrivateKey {
                    key_path: Some(PathBuf::from("/example/identity")),
                },
                Some("/example/identity"),
                SshAuthMethod::PrivateKey {
                    key_path: Some(PathBuf::from("/example/identity")),
                },
            ),
            (
                SshAuthMethod::PrivateKey { key_path: None },
                None,
                SshAuthMethod::PrivateKey { key_path: None },
            ),
            (
                SshAuthMethod::PrivateKey { key_path: None },
                Some(""),
                SshAuthMethod::PrivateKey { key_path: None },
            ),
            (
                SshAuthMethod::Password,
                Some("/example/ignored"),
                SshAuthMethod::Password,
            ),
        ] {
            let profile_id = uuid::Uuid::new_v4().to_string();
            repo.conn().execute(
                "INSERT INTO cfg_connection_profiles (id, name, driver_id, kind, created_at, updated_at) VALUES (?1, 'PG', 'postgres', 'Postgres', datetime('now'), datetime('now'))",
                params![profile_id],
            ).expect("insert profile");
            let config = DbConfig::Postgres {
                use_uri: false,
                uri: None,
                host: "db.example.test".to_string(),
                port: 5432,
                user: "pg".to_string(),
                database: "app".to_string(),
                ssl_mode: None,
                ssl_root_cert_path: None,
                ssl_client_cert_path: None,
                ssl_client_key_path: None,
                ssh_tunnel: Some(SshTunnelConfig {
                    host: "ssh.example.test".to_string(),
                    port: 22,
                    user: "user".to_string(),
                    auth_method,
                    ssh_config_host: None,
                }),
                ssh_tunnel_profile_id: None,
            };
            let mut dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
            if stored_path == Some("") || matches!(expected, SshAuthMethod::Password) {
                dto.ssh_tunnel_key_path = stored_path.map(str::to_string);
            } else {
                assert_eq!(dto.ssh_tunnel_key_path.as_deref(), stored_path);
            }
            repo.insert(&dto).expect("insert config");

            for _ in 0..2 {
                let loaded = repo
                    .get_for_profile(&profile_id)
                    .expect("load config")
                    .expect("stored config")
                    .to_db_config()
                    .expect("db config");
                let DbConfig::Postgres {
                    ssh_tunnel: Some(ref tunnel),
                    ..
                } = loaded
                else {
                    panic!("expected postgres config with inline tunnel");
                };
                assert_eq!(tunnel.auth_method, expected);
                let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &loaded);
                repo.upsert(&dto).expect("upsert config");
            }
        }
    }

    #[test]
    fn inline_ssh_tunnel_alias_roundtrips_through_repository() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();

        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'PG Aliased', 'postgres', 'Postgres', datetime('now'), datetime('now'))
                "#,
                params![profile_id],
            )
            .expect("insert profile");

        let config = DbConfig::Postgres {
            use_uri: false,
            uri: None,
            host: "db.internal".to_string(),
            port: 5432,
            user: "pg".to_string(),
            database: "app".to_string(),
            ssl_mode: Some("prefer".to_string()),
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: Some(SshTunnelConfig {
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "ec2-user".to_string(),
                auth_method: SshAuthMethod::Password,
                ssh_config_host: Some("web-prod".to_string()),
            }),
            ssh_tunnel_profile_id: None,
        };

        let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
        repo.insert(&dto).expect("insert config");

        let restored = repo
            .get_for_profile(&profile_id)
            .expect("load config")
            .expect("stored config");

        match restored.to_db_config().expect("db config") {
            DbConfig::Postgres { ssh_tunnel, .. } => {
                let tunnel = ssh_tunnel.expect("inline tunnel present");
                assert_eq!(tunnel.ssh_config_host.as_deref(), Some("web-prod"));
            }
            other => panic!("unexpected config: {other:?}"),
        }

        // A tunnel with no alias round-trips as `None`.
        let plain_profile_id = uuid::Uuid::new_v4().to_string();
        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'PG Plain', 'postgres', 'Postgres', datetime('now'), datetime('now'))
                "#,
                params![plain_profile_id],
            )
            .expect("insert plain profile");

        let plain_config = DbConfig::Postgres {
            use_uri: false,
            uri: None,
            host: "db.internal".to_string(),
            port: 5432,
            user: "pg".to_string(),
            database: "app".to_string(),
            ssl_mode: Some("prefer".to_string()),
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: Some(SshTunnelConfig {
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "ec2-user".to_string(),
                auth_method: SshAuthMethod::Password,
                ssh_config_host: None,
            }),
            ssh_tunnel_profile_id: None,
        };

        let plain_dto =
            ConnectionDriverConfigDto::from_db_config(plain_profile_id.clone(), &plain_config);
        repo.insert(&plain_dto).expect("insert plain config");

        let plain_restored = repo
            .get_for_profile(&plain_profile_id)
            .expect("load plain config")
            .expect("stored plain config");

        match plain_restored.to_db_config().expect("db config") {
            DbConfig::Postgres { ssh_tunnel, .. } => {
                let tunnel = ssh_tunnel.expect("plain inline tunnel present");
                assert_eq!(tunnel.ssh_config_host, None);
            }
            other => panic!("unexpected config: {other:?}"),
        }
    }

    /// `s3_path_style` is `NOT NULL DEFAULT 0` and no config sets it any more,
    /// so every write must still bind a value for it.
    #[test]
    fn postgres_driver_config_roundtrips_on_fresh_migrated_db() {
        let (_temp_dir, repo) = temp_repo();
        let config = DbConfig::Postgres {
            use_uri: false,
            uri: None,
            host: "db.internal.test".to_string(),
            port: 6432,
            user: "app".to_string(),
            database: "orders".to_string(),
            ssl_mode: Some("verify-full".to_string()),
            ssl_root_cert_path: Some("/etc/ssl/root.pem".to_string()),
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };

        for (name, write) in [
            (
                "insert",
                ConnectionDriverConfigsRepository::insert as WriteConfig,
            ),
            (
                "upsert",
                ConnectionDriverConfigsRepository::upsert as WriteConfig,
            ),
        ] {
            let profile_id = uuid::Uuid::new_v4().to_string();
            repo.conn()
                .execute(
                    r#"
                    INSERT INTO cfg_connection_profiles (
                        id, name, driver_id, kind, created_at, updated_at
                    ) VALUES (?1, 'PostgreSQL', 'postgres', 'Postgres', datetime('now'), datetime('now'))
                    "#,
                    params![profile_id],
                )
                .expect("insert profile");

            let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
            write(&repo, &dto).unwrap_or_else(|error| panic!("{name} config: {error}"));

            let path_style: i64 = repo
                .conn()
                .query_row(
                    "SELECT s3_path_style FROM cfg_connection_driver_configs WHERE profile_id = ?1",
                    params![profile_id],
                    |row| row.get(0),
                )
                .expect("read s3_path_style");
            assert_eq!(path_style, 0, "{name}");

            let restored = repo
                .get_for_profile(&profile_id)
                .expect("load config")
                .expect("stored config");
            match restored.to_db_config().expect("db config") {
                DbConfig::Postgres {
                    host,
                    port,
                    user,
                    database,
                    ssl_mode,
                    ssl_root_cert_path,
                    ..
                } => {
                    assert_eq!(host, "db.internal.test", "{name}");
                    assert_eq!(port, 6432, "{name}");
                    assert_eq!(user, "app", "{name}");
                    assert_eq!(database, "orders", "{name}");
                    assert_eq!(ssl_mode.as_deref(), Some("verify-full"), "{name}");
                    assert_eq!(
                        ssl_root_cert_path.as_deref(),
                        Some("/etc/ssl/root.pem"),
                        "{name}"
                    );
                }
                other => panic!("unexpected config: {other:?}"),
            }
        }
    }

    /// The config keys of the removed AWS drivers (#311) load no config, so
    /// the loaders drop that profile alone.
    #[test]
    fn aws_config_keys_load_no_config() {
        for key in ["DynamoDB", "CloudWatchLogs", "S3", "AwsSecrets"] {
            let mut dto = ConnectionDriverConfigDto::new("profile".to_string(), key.to_string());
            dto.dynamo_region = Some("us-east-1".to_string());
            dto.s3_access_key_id = Some("stored-key-id".to_string());

            assert!(dto.to_db_config().is_none(), "{key}");
        }
    }

    #[test]
    fn clickhouse_tls_modes_and_paths_round_trip_without_rewriting_legacy() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();
        repo.conn().execute(
            "INSERT INTO cfg_connection_profiles (id, name, driver_id, kind, created_at, updated_at)
             VALUES (?1, 'TLS', 'clickhouse', 'ClickHouse', datetime('now'), datetime('now'))",
            params![profile_id],
        ).expect("profile");
        for mode in [
            None,
            Some("disable"),
            Some("require"),
            Some("verify-ca"),
            Some("verify-full"),
            Some("unknown"),
        ] {
            let config = DbConfig::ClickHouse {
                url: "https://localhost:8443".into(),
                user: "default".into(),
                database: "events".into(),
                request_timeout_seconds: None,
                allow_insecure_http_password: true,
                ssl_mode: mode.map(str::to_string),
                ssl_root_cert_path: Some("/test-ca.pem".into()),
                ssl_client_cert_path: Some("/test-client.pem".into()),
                ssl_client_key_path: Some("/test-key.pem".into()),
            };
            let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
            repo.upsert(&dto).expect("save TLS paths");
            let stored = repo
                .get_for_profile(&profile_id)
                .expect("load")
                .expect("row");
            assert_eq!(stored.clickhouse_ssl_mode.as_deref(), mode);
            assert_eq!(
                serde_json::to_value(stored.to_db_config().expect("config")).unwrap(),
                serde_json::to_value(&config).unwrap()
            );
            let raw: Option<String> = repo.conn().query_row(
                "SELECT clickhouse_ssl_mode FROM cfg_connection_driver_configs WHERE profile_id = ?1",
                params![profile_id], |row| row.get(0),
            ).expect("raw mode after read");
            assert_eq!(raw.as_deref(), mode, "a read must not rewrite the mode");
        }
    }

    #[test]
    fn clickhouse_driver_config_roundtrips_through_repository() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();

        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'ClickHouse', 'clickhouse', 'ClickHouse', datetime('now'), datetime('now'))
                "#,
                params![profile_id],
            )
            .expect("insert profile");

        let config = DbConfig::ClickHouse {
            url: "https://clickhouse.example.com:8443".to_string(),
            user: "analytics".to_string(),
            database: "events".to_string(),
            request_timeout_seconds: Some(45),
            allow_insecure_http_password: false,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
        };

        let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
        repo.insert(&dto).expect("insert config");

        let restored = repo
            .get_for_profile(&profile_id)
            .expect("load config")
            .expect("stored config");

        match restored.to_db_config().expect("db config") {
            DbConfig::ClickHouse {
                url,
                user,
                database,
                request_timeout_seconds,
                allow_insecure_http_password,
                ..
            } => {
                assert_eq!(url, "https://clickhouse.example.com:8443");
                assert_eq!(user, "analytics");
                assert_eq!(database, "events");
                assert_eq!(request_timeout_seconds, Some(45));
                assert!(!allow_insecure_http_password);
            }
            other => panic!("unexpected config: {other:?}"),
        }
        assert!(restored.external_values_json.is_none());
    }

    #[test]
    fn clickhouse_insecure_http_opt_in_roundtrips_through_repository() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();

        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'ClickHouse', 'clickhouse', 'ClickHouse', datetime('now'), datetime('now'))
                "#,
                params![profile_id],
            )
            .expect("insert profile");

        let config = DbConfig::ClickHouse {
            url: "http://clickhouse.example.com:8123".to_string(),
            user: "analytics".to_string(),
            database: "events".to_string(),
            request_timeout_seconds: None,
            allow_insecure_http_password: true,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
        };

        let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
        repo.insert(&dto).expect("insert config");

        let restored = repo
            .get_for_profile(&profile_id)
            .expect("load config")
            .expect("stored config");

        assert!(matches!(
            restored.to_db_config().expect("db config"),
            DbConfig::ClickHouse {
                allow_insecure_http_password: true,
                ..
            }
        ));
    }

    #[test]
    fn clickhouse_timeout_clamps_to_persistence_limit() {
        assert_eq!(
            persist_timeout_seconds(Some(i32::MAX as u64)),
            Some(i32::MAX)
        );
        assert_eq!(
            persist_timeout_seconds(Some(i32::MAX as u64 + 1)),
            Some(i32::MAX)
        );

        let config = DbConfig::ClickHouse {
            url: "http://localhost:8123".to_string(),
            user: "default".to_string(),
            database: "default".to_string(),
            request_timeout_seconds: Some(i32::MAX as u64 + 1),
            allow_insecure_http_password: false,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
        };

        let dto = ConnectionDriverConfigDto::from_db_config("profile".to_string(), &config);

        assert_eq!(dto.connect_timeout_secs, Some(i32::MAX));
        match dto.to_db_config().expect("db config") {
            DbConfig::ClickHouse {
                request_timeout_seconds,
                ..
            } => assert_eq!(request_timeout_seconds, Some(i32::MAX as u64)),
            other => panic!("unexpected config: {other:?}"),
        }
    }

    #[test]
    fn redis_driver_config_roundtrips_topology_fields_through_repository() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();

        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'Redis Cluster', 'redis', 'redis', datetime('now'), datetime('now'))
                "#,
                params![profile_id],
            )
            .expect("insert profile");

        let config = DbConfig::Redis {
            use_uri: false,
            uri: None,
            host: "redis-1.example.com".to_string(),
            port: 6379,
            user: None,
            database: None,
            tls: false,
            ssl_mode: Some("off".to_string()),
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
            topology: Some("sentinel".to_string()),
            sentinel_master_name: Some("mymaster".to_string()),
            additional_nodes: Some(
                "redis-2.example.com:26379,redis-3.example.com:26379".to_string(),
            ),
        };

        let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
        repo.insert(&dto).expect("insert config");

        let restored = repo
            .get_for_profile(&profile_id)
            .expect("load config")
            .expect("stored config");

        match restored.to_db_config().expect("db config") {
            DbConfig::Redis {
                topology,
                sentinel_master_name,
                additional_nodes,
                ..
            } => {
                assert_eq!(topology.as_deref(), Some("sentinel"));
                assert_eq!(sentinel_master_name.as_deref(), Some("mymaster"));
                assert_eq!(
                    additional_nodes.as_deref(),
                    Some("redis-2.example.com:26379,redis-3.example.com:26379")
                );
            }
            other => panic!("unexpected config: {other:?}"),
        }
    }

    #[test]
    fn redis_driver_config_legacy_row_loads_topology_fields_as_none() {
        let (_temp_dir, repo) = temp_repo();
        let profile_id = uuid::Uuid::new_v4().to_string();

        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_profiles (
                    id, name, driver_id, kind, created_at, updated_at
                ) VALUES (?1, 'Legacy Redis', 'redis', 'redis', datetime('now'), datetime('now'))
                "#,
                params![profile_id],
            )
            .expect("insert profile");

        // Simulate a row written before migration 028 added the topology columns:
        // insert without them and let the column defaults (NULL) apply.
        repo.conn()
            .execute(
                r#"
                INSERT INTO cfg_connection_driver_configs (
                    id, profile_id, config_key,
                    use_uri, host, port, ssl_mode,
                    redis_tls
                ) VALUES (?1, ?2, 'Redis', 0, 'legacy-host', 6379, 'off', 0)
                "#,
                params![uuid::Uuid::new_v4().to_string(), profile_id],
            )
            .expect("insert legacy config row");

        let restored = repo
            .get_for_profile(&profile_id)
            .expect("load config")
            .expect("stored config");

        assert_eq!(restored.redis_topology, None);
        assert_eq!(restored.redis_sentinel_master_name, None);
        assert_eq!(restored.redis_additional_nodes, None);

        match restored.to_db_config().expect("db config") {
            DbConfig::Redis {
                topology,
                sentinel_master_name,
                additional_nodes,
                ..
            } => {
                assert_eq!(topology, None);
                assert_eq!(sentinel_master_name, None);
                assert_eq!(additional_nodes, None);
            }
            other => panic!("unexpected config: {other:?}"),
        }
    }

    #[test]
    fn turso_driver_config_roundtrips_url_without_secret_columns() {
        let config = DbConfig::Turso {
            url: "https://example.turso.io".to_string(),
        };
        let dto = ConnectionDriverConfigDto::from_db_config("profile".to_string(), &config);

        assert_eq!(dto.config_key, "Turso");
        assert_eq!(dto.uri.as_deref(), Some("https://example.turso.io"));
        assert!(dto.password_secret_ref.is_none());
        assert!(dto.external_values_json.is_none());
        assert!(matches!(
            dto.to_db_config(),
            Some(DbConfig::Turso { url }) if url == "https://example.turso.io"
        ));
    }

    #[test]
    fn duckdb_driver_config_roundtrips_path_and_ducklake_fields() {
        let config = DbConfig::DuckDB {
            path: "/data/analytics.duckdb".into(),
            ducklake_catalog: Some("metadata.ducklake".to_string()),
            ducklake_data_path: None,
            init_sql: Some("INSTALL httpfs;".to_string()),
        };
        let dto = ConnectionDriverConfigDto::from_db_config("profile".to_string(), &config);

        assert_eq!(dto.config_key, "DuckDB");
        assert_eq!(dto.sqlite_path.as_deref(), Some("/data/analytics.duckdb"));
        assert!(dto.external_kind.is_none());
        assert!(matches!(
            dto.to_db_config(),
            Some(DbConfig::DuckDB { path, ducklake_catalog, ducklake_data_path, init_sql })
                if path.to_str() == Some("/data/analytics.duckdb")
                    && ducklake_catalog.as_deref() == Some("metadata.ducklake")
                    && ducklake_data_path.is_none()
                    && init_sql.as_deref() == Some("INSTALL httpfs;")
        ));
    }
    #[test]
    fn cassandra_driver_config_roundtrips_contact_points_keyspace_datacenter_and_tls() {
        let config = DbConfig::Cassandra {
            contact_points: "10.0.0.1,10.0.0.2".to_string(),
            port: 9042,
            datacenter: "dc1".to_string(),
            keyspace: "app".to_string(),
            user: "reader".to_string(),
            ssl_mode: Some("verify-ca".to_string()),
            ssl_root_cert_path: Some("/etc/ca.pem".to_string()),
            ssl_client_cert_path: Some("/etc/client.pem".to_string()),
            ssl_client_key_path: Some("/etc/client.key".to_string()),
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };
        let dto = ConnectionDriverConfigDto::from_db_config("profile".to_string(), &config);

        assert_eq!(dto.config_key, "Cassandra");
        assert_eq!(dto.host.as_deref(), Some("10.0.0.1,10.0.0.2"));
        assert_eq!(dto.port, Some(9042));
        assert_eq!(dto.database_name.as_deref(), Some("app"));
        assert_eq!(dto.user.as_deref(), Some("reader"));
        assert_eq!(dto.ssl_ca.as_deref(), Some("/etc/ca.pem"));
        // The datacenter has no column of its own and rides in the extras.
        assert!(
            dto.external_values_json
                .as_deref()
                .is_some_and(|extras| extras.contains("\"datacenter\":\"dc1\""))
        );

        assert!(matches!(
            dto.to_db_config(),
            Some(DbConfig::Cassandra {
                contact_points,
                port,
                datacenter,
                keyspace,
                user,
                ssl_mode,
                ssl_root_cert_path,
                ssl_client_cert_path,
                ssl_client_key_path,
                ..
            }) if contact_points == "10.0.0.1,10.0.0.2"
                && port == 9042
                && datacenter == "dc1"
                && keyspace == "app"
                && user == "reader"
                && ssl_mode.as_deref() == Some("verify-ca")
                && ssl_root_cert_path.as_deref() == Some("/etc/ca.pem")
                && ssl_client_cert_path.as_deref() == Some("/etc/client.pem")
                && ssl_client_key_path.as_deref() == Some("/etc/client.key")
        ));
    }

    #[test]
    fn cassandra_config_without_a_datacenter_leaves_the_extras_empty() {
        let config = DbConfig::Cassandra {
            contact_points: "localhost".to_string(),
            port: 9042,
            datacenter: String::new(),
            keyspace: String::new(),
            user: String::new(),
            ssl_mode: Some("disable".to_string()),
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };
        let dto = ConnectionDriverConfigDto::from_db_config("profile".to_string(), &config);

        assert!(dto.external_values_json.is_none());
        assert!(matches!(
            dto.to_db_config(),
            Some(DbConfig::Cassandra { datacenter, keyspace, .. })
                if datacenter.is_empty() && keyspace.is_empty()
        ));
    }

    #[test]
    fn external_driver_config_roundtrips_as_external_for_every_kind() {
        for kind in [
            DbKind::Postgres,
            DbKind::MySQL,
            DbKind::SQLite,
            DbKind::Redis,
        ] {
            let (_temp_dir, repo) = temp_repo();
            let profile_id = uuid::Uuid::new_v4().to_string();
            repo.conn()
                .execute(
                    r#"
                    INSERT INTO cfg_connection_profiles (
                        id, name, driver_id, kind, created_at, updated_at
                    ) VALUES (?1, 'RPC', 'rpc:sock', ?2, datetime('now'), datetime('now'))
                    "#,
                    params![profile_id, db_kind_to_str(kind)],
                )
                .expect("insert profile");

            let mut values = datatab_core::FormValues::new();
            values.insert("host".to_string(), "rpc.internal".to_string());
            values.insert("region".to_string(), "eu".to_string());
            let config = DbConfig::External {
                kind,
                values: values.clone(),
            };

            let dto = ConnectionDriverConfigDto::from_db_config(profile_id.clone(), &config);
            repo.insert(&dto).expect("insert config");

            let restored = repo
                .get_for_profile(&profile_id)
                .expect("load config")
                .expect("stored config")
                .to_db_config()
                .expect("db config");

            match restored {
                DbConfig::External {
                    kind: restored_kind,
                    values: restored_values,
                } => {
                    assert_eq!(restored_kind, kind);
                    assert_eq!(restored_values, values, "{kind:?}");
                }
                other => panic!("{kind:?} reloaded as {other:?}"),
            }
        }
    }
}
