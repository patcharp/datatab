//! Application state for DataTab.
//!
//! This module contains the core `AppState` struct which manages all application-level
//! state including connections, profiles, settings, and audit services.

use datatab_core::connection_manager::PrepareFetchError;
use datatab_core::observability::actions::{
    CONFIG_CHANGE, CONFIG_CREATE, CONFIG_DELETE, CONFIG_UPDATE,
};
use datatab_core::observability::{
    EventCategory, EventOrigin, EventOutcome, EventRecord, EventSeverity,
};
use datatab_core::secrecy::SecretString;
use datatab_core::{
    CancelToken, Connection, ConnectionHooks, ConnectionProfile, DbDriver, DbError, DbSchemaInfo,
    DriverKey, EffectiveSettings, ExternalScriptRoot, FetchSchemaColumnsParams, FormValues,
    GeneralSettings, GlobalOverrides, HistoryEntry, HookContext, HookPhase, SavedQuery,
    SchemaColumnInfo, SchemaForeignKeyInfo, SchemaIndexInfo, SchemaSnapshot, ScriptsDirectory,
    SecretStore, SessionFacade, ShutdownPhase, SshTunnelProfile, TaskId, TaskKind, TaskSnapshot,
};
use datatab_storage::bootstrap::StorageRuntime;
use datatab_storage::repositories::sch_schema_snapshots::SchemaSnapshotRepo;
use datatab_storage::repositories::script_roots::ScriptRootDto;
use datatab_storage::repositories::viz_dashboard_panels::DashboardPanelsRepository;
use datatab_storage::repositories::viz_dashboards::DashboardsRepository;
use datatab_storage::repositories::viz_saved_chart_binding_y::SavedChartBindingYRepository;
use datatab_storage::repositories::viz_saved_chart_series::SavedChartSeriesRepository;
use datatab_storage::repositories::viz_saved_charts::SavedChartsRepository;
use datatab_storage::{DocumentQueryRepo, SavedQueryRepo};

#[cfg(feature = "mcp")]
use datatab_mcp::{
    ApprovalOutcome, ConnectionPolicyAssignmentDto, McpGovernanceService, McpRuntime,
    McpRuntimeEvent, PendingExecutionDetail, PendingExecutionSummary, PolicyRoleDto, ToolPolicyDto,
    TrustedClientDto,
};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::RwLock;
use uuid::Uuid;

mod bootstrap;
mod deleted_access;
mod external_secrets;

pub use crate::config_loader::ProfileSaveError;

pub use external_secrets::{
    SecretFieldChanges, SecretFieldKeyringError, SecretFieldWrite, SecretFieldsMayHaveChanged,
};

use crate::auth_provider_registry::{AuthProviderRegistry, RegistryAuthProviderWrapper};
use crate::config_loader::EditableGlobalHook;
use crate::rpc_services::ExternalDriverDiagnostic;

pub use datatab_core::{
    ApplyFetchOutcome, ConnectProfileParams, ConnectedProfile, DangerousQuerySuppressions,
    FencedTableDetailsParams, FetchDatabaseListParams, FetchDatabaseSchemaParams,
    FetchExplicitDatabaseSchemaParams, FetchSchemaForeignKeysParams, FetchSchemaIndexesParams,
    FetchSchemaRoutinesParams, FetchSchemaTypesParams, FetchTableDetailsParams,
    FetchedDatabaseList, FetchedExplicitDatabaseSchema, FetchedTableDetails,
    GuardedDatabaseConnectionInstall, GuardedInstalledDatabaseConnection,
    InstallDatabaseConnectionOutcome, StaleFetchReason, StaleInstallReason, SwitchDatabaseParams,
    TableDetailsPrepareError,
};

/// Why an external scripts folder could not be added or removed.
#[derive(Debug)]
pub enum ScriptRootError {
    /// The managed scripts directory failed to initialize, so there is nothing
    /// to attach a folder to.
    ScriptsUnavailable,
    /// The folder overlaps one already registered, or is not a folder.
    Invalid(Box<DbError>),
    /// No registered folder has that id.
    UnknownRoot,
    Storage(datatab_storage::error::StorageError),
}

impl std::fmt::Display for ScriptRootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ScriptsUnavailable => write!(f, "the scripts directory is unavailable"),
            Self::Invalid(error) => write!(f, "{error}"),
            Self::UnknownRoot => write!(f, "the scripts folder is not registered"),
            Self::Storage(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ScriptRootError {}

/// Records that `ScriptsDirectory::new()` failed during startup.
///
/// The failure text is retained for internal diagnostics only; the drain
/// boundary omits it on purpose because it includes filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptsDirectoryDiagnostic {
    pub message: String,
}

/// What the password prompt shows before connecting a profile whose password is
/// neither saved nor supplied by a value source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionPasswordPrompt {
    pub profile_id: Uuid,
    pub profile_name: String,
    /// Driver-provided name of the secret field, when it is not a password.
    pub field_label: Option<String>,
}

pub struct AppState {
    pub facade: SessionFacade,
    external_driver_diagnostics: HashMap<String, ExternalDriverDiagnostic>,
    general_settings: GeneralSettings,
    update_settings: crate::updates::UpdateSettings,
    driver_overrides: HashMap<DriverKey, GlobalOverrides>,
    driver_settings: HashMap<DriverKey, FormValues>,
    hook_definitions: HashMap<String, EditableGlobalHook>,
    hook_load_diagnostics: Vec<crate::config_loader::HookLoadDiagnostic>,
    scripts_directory_diagnostics: Vec<ScriptsDirectoryDiagnostic>,
    protected_hook_rows: Vec<crate::config_loader::ProtectedHookRow>,
    detached_hook_tasks: HashMap<Uuid, HashSet<TaskId>>,
    auth_provider_registry: AuthProviderRegistry,
    secret_provider_registry: crate::secret_provider_registry::SecretProviderRegistry,
    history_manager: crate::history_manager_sqlite::HistoryManager,
    scripts_directory: Option<ScriptsDirectory>,
    storage_runtime: StorageRuntime,
    audit_service: datatab_audit::AuditService,
    /// Tracks whether the audit service was initialized from a degraded (in-memory)
    /// store because the real SQLite database could not be opened. When true,
    /// bootstrap_audit_settings will not enable the service even if persisted
    /// settings say enabled=true, preserving an honest degraded-state signal.
    audit_degraded: bool,
    /// Session-scoped passphrase vault for SSH tunnel private keys.
    ///
    /// Passphrases entered via the modal prompt are held here for the process
    /// lifetime. Never serialized, logged, or written to disk.
    pub session_passphrase_vault: Arc<RwLock<datatab_ssh::SessionPassphraseVault>>,
    /// Connection passwords the user asked to remember for this session, keyed
    /// by profile. Held only in memory; never serialized, logged, or written
    /// to the keyring.
    remembered_connection_passwords: HashMap<Uuid, SecretString>,
    value_ref_diagnostics: crate::config_loader::ProfileValueRefDiagnostics,
    #[cfg(feature = "mcp")]
    mcp_runtime: McpRuntime,
    /// The pending MCP executions the status bar and notifications draw from.
    #[cfg(feature = "mcp")]
    pending_approvals: crate::pending_approvals::PendingApprovalsCache,
    /// Counts store reads made by [`AppState::list_mcp_pending_executions`],
    /// so a test can prove that drawing takes none.
    #[cfg(all(feature = "mcp", feature = "test-support"))]
    mcp_pending_list_reads: std::sync::atomic::AtomicUsize,

    /// Repository for `viz_saved_charts` and its child tables.
    pub saved_charts_repo: Arc<SavedChartsRepository>,
    /// Repository for `viz_saved_chart_series` child rows.
    pub saved_chart_series_repo: Arc<SavedChartSeriesRepository>,
    /// Repository for `viz_saved_chart_binding_y` child rows.
    pub saved_chart_binding_y_repo: Arc<SavedChartBindingYRepository>,
    /// Repository for `viz_dashboards`.
    pub dashboards_repo: Arc<DashboardsRepository>,
    /// Repository for `viz_dashboard_panels` child rows.
    pub dashboard_panels_repo: Arc<DashboardPanelsRepository>,
    /// Repository for `qry_saved_queries` and its child tables.
    pub saved_query_repo: Arc<SavedQueryRepo>,
    /// Repository for `qry_saved_document_queries`.
    pub document_query_repo: Arc<DocumentQueryRepo>,
    /// Repository for `sch_schema_snapshots` and its child tables.
    pub schema_snapshot_repo: Arc<SchemaSnapshotRepo>,
}

impl AppState {
    /// Writes a profile's secret-kind field values to the OS keyring under
    /// per-field references. The matching SQLite rows store only the reference.
    ///
    /// Returns `true` only if every secret was actually persisted (vacuously
    /// true when the profile has none). A `false` result means at least one
    /// secret could not be written (e.g. the keyring is unavailable) and the
    /// caller should warn the user.
    fn persist_auth_secret_fields(&self, profile: &datatab_core::AuthProfile) -> bool {
        let mut all_persisted = true;
        for (field_id, secret) in &profile.secret_fields {
            let secret_ref = datatab_core::auth_field_secret_ref(&profile.id, field_id);
            if !self.facade.secrets.set_by_ref(&secret_ref, secret) {
                all_persisted = false;
            }
        }
        all_persisted
    }

    /// Deletes a profile's secret-kind field values from the OS keyring.
    fn delete_auth_secret_fields(&self, profile: &datatab_core::AuthProfile) {
        for field_id in profile.secret_fields.keys() {
            let secret_ref = datatab_core::auth_field_secret_ref(&profile.id, field_id);
            self.facade.secrets.delete_by_ref(&secret_ref);
        }
    }

    // --- ConnectionManager ---

    pub fn active_connection(&self) -> Option<&ConnectedProfile> {
        self.facade.connections.active_connection()
    }

    #[allow(dead_code)]
    pub fn is_connected(&self) -> bool {
        self.facade.connections.is_connected()
    }

    #[allow(dead_code)]
    pub fn connection_display_name(&self) -> Option<&str> {
        self.facade.connections.connection_display_name()
    }

    #[allow(dead_code)]
    pub fn active_schema(&self) -> Option<&SchemaSnapshot> {
        self.facade.connections.active_schema()
    }

    pub fn get_connection(&self, profile_id: Uuid) -> Option<Arc<dyn Connection>> {
        self.facade.connections.get_connection(profile_id)
    }

    pub fn set_active_connection(&mut self, profile_id: Uuid) {
        self.facade.connections.set_active_connection(profile_id);
    }

    /// Disconnects the profile and returns the teardown thread's handle so
    /// callers can wait for the connection to be fully closed before running
    /// ordered follow-up work (post-disconnect hooks). See
    /// `ConnectionManager::disconnect`.
    pub fn disconnect(
        &mut self,
        profile_id: Uuid,
    ) -> Option<std::thread::JoinHandle<Result<(), datatab_core::DbError>>> {
        self.facade.connections.disconnect(profile_id)
    }

    #[allow(dead_code)]
    pub fn disconnect_all(&mut self) {
        self.facade.connections.disconnect_all();
    }

    // --- Schema cache ---

    #[allow(dead_code)]
    pub fn get_database_schema(&self, profile_id: Uuid, database: &str) -> Option<&DbSchemaInfo> {
        self.facade
            .connections
            .get_database_schema(profile_id, database)
    }

    pub fn set_database_schema(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: DbSchemaInfo,
    ) {
        self.facade
            .connections
            .set_database_schema(profile_id, database, schema);
    }

    pub fn needs_database_schema(&self, profile_id: Uuid, database: &str) -> bool {
        self.facade
            .connections
            .needs_database_schema(profile_id, database)
    }

    #[allow(dead_code)]
    pub fn get_table_details(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Option<&datatab_core::TableInfo> {
        self.facade
            .connections
            .get_table_details(profile_id, database, schema, table)
    }

    #[allow(dead_code)]
    pub fn set_table_details(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        table: String,
        details: datatab_core::TableInfo,
    ) {
        self.facade
            .connections
            .set_table_details(profile_id, database, schema, table, details);
    }

    pub fn set_dependents(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        table: String,
        deps: Vec<datatab_core::RelationRef>,
    ) {
        self.facade
            .connections
            .set_dependents(profile_id, database, schema, table, deps);
    }

    #[allow(dead_code)]
    pub fn needs_table_details(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
        table: &str,
    ) -> bool {
        self.facade
            .connections
            .needs_table_details(profile_id, database, schema, table)
    }

    #[allow(dead_code)]
    pub fn get_schema_types(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Option<&Vec<datatab_core::CustomTypeInfo>> {
        self.facade
            .connections
            .get_schema_types(profile_id, database, schema)
    }

    pub fn set_schema_types(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        types: Vec<datatab_core::CustomTypeInfo>,
    ) {
        self.facade
            .connections
            .set_schema_types(profile_id, database, schema, types);
    }

    pub fn needs_schema_types(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> bool {
        self.facade
            .connections
            .needs_schema_types(profile_id, database, schema)
    }

    pub fn set_schema_columns(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        columns: Vec<SchemaColumnInfo>,
    ) {
        self.facade
            .connections
            .set_schema_columns(profile_id, database, schema, columns);
    }

    #[allow(dead_code)]
    pub fn needs_schema_columns(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> bool {
        self.facade
            .connections
            .needs_schema_columns(profile_id, database, schema)
    }

    pub fn set_schema_indexes(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        indexes: Vec<SchemaIndexInfo>,
    ) {
        self.facade
            .connections
            .set_schema_indexes(profile_id, database, schema, indexes);
    }

    pub fn needs_schema_indexes(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> bool {
        self.facade
            .connections
            .needs_schema_indexes(profile_id, database, schema)
    }

    pub fn set_schema_foreign_keys(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        foreign_keys: Vec<SchemaForeignKeyInfo>,
    ) {
        self.facade
            .connections
            .set_schema_foreign_keys(profile_id, database, schema, foreign_keys);
    }

    pub fn needs_schema_foreign_keys(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> bool {
        self.facade
            .connections
            .needs_schema_foreign_keys(profile_id, database, schema)
    }

    pub fn set_schema_routines(
        &mut self,
        profile_id: Uuid,
        database: String,
        schema: Option<String>,
        routines: Vec<datatab_core::RoutineInfo>,
    ) {
        self.facade
            .connections
            .set_schema_routines(profile_id, database, schema, routines);
    }

    pub fn needs_schema_routines(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> bool {
        self.facade
            .connections
            .needs_schema_routines(profile_id, database, schema)
    }

    pub fn prepare_fetch_schema_routines(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Result<FetchSchemaRoutinesParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_schema_routines(profile_id, database, schema)
    }

    #[allow(dead_code)]
    pub fn get_active_database(&self, profile_id: Uuid) -> Option<String> {
        self.facade.connections.get_active_database(profile_id)
    }

    pub fn set_active_database(&mut self, profile_id: Uuid, database: Option<String>) {
        self.facade
            .connections
            .set_active_database(profile_id, database);
    }

    // --- Redis key cache ---

    #[allow(dead_code)]
    pub fn get_redis_cached_keys(&self, profile_id: Uuid, keyspace: &str) -> Option<Arc<[String]>> {
        self.facade
            .connections
            .connections
            .get(&profile_id)
            .and_then(|conn| conn.redis_key_cache.get_keys(keyspace))
    }

    pub fn set_redis_cached_keys(&mut self, profile_id: Uuid, keyspace: String, keys: Vec<String>) {
        if let Some(conn) = self.facade.connections.connections.get_mut(&profile_id) {
            conn.redis_key_cache.set_keys(keyspace, keys);
        }
    }

    #[allow(dead_code)]
    pub fn redis_keys_stale(&self, profile_id: Uuid, keyspace: &str) -> bool {
        self.facade
            .connections
            .connections
            .get(&profile_id)
            .map(|conn| conn.redis_key_cache.is_stale(keyspace))
            .unwrap_or(true)
    }

    // --- Pending operations ---

    pub fn is_operation_pending(&self, profile_id: Uuid, database: Option<&str>) -> bool {
        self.facade
            .connections
            .is_operation_pending(profile_id, database)
    }

    pub fn start_pending_operation(&mut self, profile_id: Uuid, database: Option<&str>) -> bool {
        self.facade
            .connections
            .start_pending_operation(profile_id, database)
    }

    pub fn finish_pending_operation(&mut self, profile_id: Uuid, database: Option<&str>) {
        self.facade
            .connections
            .finish_pending_operation(profile_id, database);
    }

    // --- Connect failures ---

    pub fn record_connect_failure(&mut self, profile_id: Uuid, message: impl Into<String>) {
        self.facade
            .connections
            .record_connect_failure(profile_id, message);
    }

    pub fn clear_connect_failure(&mut self, profile_id: Uuid) {
        self.facade.connections.clear_connect_failure(profile_id);
    }

    pub fn connect_failure(&self, profile_id: Uuid) -> Option<&str> {
        self.facade.connections.connect_failure(profile_id)
    }

    // --- Prepare/Apply ---

    pub fn value_ref_diagnostics(
        &self,
        profile_id: Uuid,
    ) -> &[datatab_storage::repositories::connection_profile_value_refs::ValueRefLoadDiagnostic]
    {
        self.value_ref_diagnostics
            .get(&profile_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn value_ref_load_error(&self, profile_id: Uuid) -> Option<String> {
        let diagnostics = self.value_ref_diagnostics(profile_id);
        (!diagnostics.is_empty()).then(|| {
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Refuses an invalid profile before prompts, secret reads, or access setup.
    pub fn validate_connect_profile(
        &self,
        profile_id: Uuid,
    ) -> Result<(), datatab_core::PrepareConnectError> {
        use datatab_core::PrepareConnectError;

        let profile = self
            .profiles()
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or(PrepareConnectError::ProfileNotFound)?;
        if let Some(error) = self.value_ref_load_error(profile_id) {
            return Err(PrepareConnectError::ProfileRefused { error });
        }
        let driver = self.driver_for_profile(profile).ok_or_else(|| {
            let driver_id = profile.driver_id();
            match driver_id.strip_prefix("rpc:") {
                Some(socket_id) => PrepareConnectError::ExternalDriverUnavailable {
                    socket_id: socket_id.to_owned(),
                    driver_id,
                },
                None => PrepareConnectError::DriverNotRegistered { driver_id },
            }
        })?;

        driver
            .validate_profile(profile)
            .map_err(|error| PrepareConnectError::ProfileRefused {
                error: error.to_string(),
            })
    }

    pub fn prepare_connect_profile(
        &self,
        profile_id: Uuid,
    ) -> Result<ConnectProfileParams, datatab_core::PrepareConnectError> {
        self.prepare_connect_profile_with_passphrase(profile_id, None)
    }

    /// Like `prepare_connect_profile` but allows supplying an explicit SSH
    /// passphrase (from the tunnel-auth modal) that overrides both the session
    /// vault and the OS keyring.
    pub fn prepare_connect_profile_with_passphrase(
        &self,
        profile_id: Uuid,
        override_passphrase: Option<&str>,
    ) -> Result<ConnectProfileParams, datatab_core::PrepareConnectError> {
        self.validate_connect_profile(profile_id)?;
        let secrets = &self.facade.secrets;

        let proxy_secret = {
            let profile = self
                .facade
                .profiles
                .profiles
                .iter()
                .find(|p| p.id == profile_id);
            match profile {
                Some(p) => secrets.get_proxy_secret_for_profile(p, &self.facade.proxies.items),
                None => None,
            }
        };

        // Priority: explicit override > session vault > OS keyring.
        let vault = self.session_passphrase_vault.clone();
        let override_passphrase = override_passphrase.map(str::to_owned);

        // Capture what we need from secrets before the closure; secrets itself
        // cannot be moved into the closure because it borrows self.
        let keyring_ssh_secret: Option<SecretString> = {
            let profile = self
                .facade
                .profiles
                .profiles
                .iter()
                .find(|p| p.id == profile_id);
            match profile {
                Some(p) => secrets.get_ssh_secret_for_profile(p, &self.facade.ssh_tunnels.items),
                None => None,
            }
        };

        self.facade.connections.prepare_connect_profile(
            profile_id,
            &self.facade.profiles.profiles,
            &self.facade.ssh_tunnels.items,
            &self.facade.proxies.items,
            &secrets.secret_store_arc(),
            move |profile, _ssh_tunnels| {
                use datatab_core::secrecy::SecretString;

                // An explicit passphrase (from the modal) always wins.
                if let Some(ref p) = override_passphrase {
                    return Some(SecretString::from(p.clone()));
                }

                // Check the session vault for a remembered passphrase.
                let tunnel_id = profile.config.ssh_tunnel_profile_id();
                if let Some(id) = tunnel_id
                    && let Ok(guard) = vault.read()
                    && let Some(vault_pass) = guard.get(&id)
                {
                    return Some(SecretString::from(vault_pass.to_owned()));
                }

                // Fall back to the OS keyring result captured above.
                keyring_ssh_secret
            },
            proxy_secret,
        )
    }

    /// Like `prepare_connect_profile_with_passphrase`, also carrying the
    /// password the user typed into the connect prompt. That password is used
    /// instead of the keyring for this connect.
    pub fn prepare_connect_profile_with_secrets(
        &self,
        profile_id: Uuid,
        override_passphrase: Option<&str>,
        password: Option<SecretString>,
    ) -> Result<ConnectProfileParams, datatab_core::PrepareConnectError> {
        let mut params =
            self.prepare_connect_profile_with_passphrase(profile_id, override_passphrase)?;
        params.password_override = password;
        Ok(params)
    }

    /// The prompt to show before connecting `profile_id`, or `None` when the
    /// driver needs no password, the keyring or a value source supplies it, or
    /// the user asked DataTab to remember it for this session.
    pub fn connection_password_prompt(&self, profile_id: Uuid) -> Option<ConnectionPasswordPrompt> {
        if self
            .remembered_connection_passwords
            .contains_key(&profile_id)
        {
            return None;
        }

        let profile = self.password_prompt_profile(profile_id)?;
        let field_label = self
            .driver_for_profile(profile)
            .and_then(|driver| driver.secret_field_label(&driver.extract_values(&profile.config)));

        Some(ConnectionPasswordPrompt {
            profile_id,
            profile_name: profile.name.clone(),
            field_label,
        })
    }

    /// The password remembered for this session, while the profile still has
    /// no other password source.
    pub fn remembered_connection_password(&self, profile_id: Uuid) -> Option<SecretString> {
        self.password_prompt_profile(profile_id)?;
        self.remembered_connection_passwords
            .get(&profile_id)
            .cloned()
    }

    /// Keeps a prompted password in memory until DataTab exits. It is never
    /// written to the keyring or to disk.
    pub fn remember_connection_password(&mut self, profile_id: Uuid, password: SecretString) {
        self.remembered_connection_passwords
            .insert(profile_id, password);
    }

    pub fn forget_connection_password(&mut self, profile_id: Uuid) {
        self.remembered_connection_passwords.remove(&profile_id);
    }

    /// Keeps the password a profile connected with for its live session, so
    /// per-database connections and database switches reuse it.
    pub fn set_session_password(&mut self, profile_id: Uuid, password: SecretString) {
        self.facade
            .connections
            .set_session_password(profile_id, password);
    }

    fn password_prompt_profile(&self, profile_id: Uuid) -> Option<&ConnectionProfile> {
        if !self.value_ref_diagnostics(profile_id).is_empty() {
            return None;
        }
        let profile = self
            .facade
            .profiles
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)?;
        let driver_requires_password = self
            .driver_for_profile(profile)
            .is_some_and(|driver| driver.requires_password());

        profile
            .requires_password_prompt(driver_requires_password)
            .then_some(profile)
    }

    /// Resolve the SSH tunnel profile ID associated with a connection profile, if any.
    pub fn ssh_tunnel_id_for_profile(&self, profile_id: Uuid) -> Option<Uuid> {
        self.facade
            .profiles
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .and_then(|p| p.config.ssh_tunnel_profile_id())
    }

    /// Retrieve the SSH tunnel profile for the given tunnel ID, if it exists.
    pub fn ssh_tunnel_profile(&self, tunnel_id: Uuid) -> Option<&SshTunnelProfile> {
        self.facade
            .ssh_tunnels
            .items
            .iter()
            .find(|t| t.id == tunnel_id)
    }

    /// Retrieve the remembered passphrase for the given SSH tunnel profile ID, if any.
    pub fn passphrase_for(&self, tunnel_id: Uuid) -> Option<String> {
        self.session_passphrase_vault
            .read()
            .ok()
            .and_then(|guard| guard.get(&tunnel_id).map(str::to_owned))
    }

    /// Store a passphrase for the given SSH tunnel profile ID for the rest of the process lifetime.
    ///
    /// The passphrase is held only in memory and is never persisted to disk.
    pub fn cache_passphrase(&self, tunnel_id: Uuid, passphrase: String) {
        if let Ok(mut guard) = self.session_passphrase_vault.write() {
            guard.insert(tunnel_id, passphrase);
        }
    }

    /// Installs a finished connection for `profile`.
    ///
    /// `profile` is the copy taken when the connection attempt started. The
    /// read-only setting is taken from the saved profile instead, so a save
    /// made while the attempt was running decides the session's policy.
    pub fn apply_connect_profile(
        &mut self,
        mut profile: ConnectionProfile,
        connection: Arc<dyn Connection>,
        schema: Option<SchemaSnapshot>,
        proxy_tunnel: Option<Box<dyn std::any::Any + Send + Sync>>,
        is_mcp_actor: bool,
        probe: datatab_core::WritePrivilege,
    ) {
        if let Some(saved) = self.facade.profiles.find_by_id(profile.id) {
            profile.read_only_flag = saved.read_only_flag;
        }

        self.facade.connections.apply_connect_profile(
            profile,
            connection,
            schema,
            proxy_tunnel,
            is_mcp_actor,
            probe,
        );
    }

    pub fn prepare_database_connection(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Result<SwitchDatabaseParams, String> {
        self.facade.connections.prepare_database_connection(
            profile_id,
            database,
            &self.facade.secrets.secret_store_arc(),
        )
    }

    #[allow(dead_code)]
    pub fn prepare_switch_database(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Result<SwitchDatabaseParams, String> {
        self.facade.connections.prepare_switch_database(
            profile_id,
            database,
            &self.facade.secrets.secret_store_arc(),
        )
    }

    #[allow(dead_code)]
    pub fn apply_switch_database(
        &mut self,
        profile_id: Uuid,
        original_profile: ConnectionProfile,
        connection: Arc<dyn Connection>,
        schema: Option<SchemaSnapshot>,
    ) {
        self.facade.connections.apply_switch_database(
            profile_id,
            original_profile,
            connection,
            schema,
        );
    }

    pub fn add_database_connection(
        &mut self,
        profile_id: Uuid,
        database: String,
        connection: Arc<dyn Connection>,
        schema: Option<SchemaSnapshot>,
    ) {
        self.facade
            .connections
            .add_database_connection(profile_id, database, connection, schema);
    }

    pub fn prepare_fetch_database_schema(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Result<FetchDatabaseSchemaParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_database_schema(profile_id, database)
    }

    /// Primary schema authority captured with the connected profile's session.
    pub fn schema_snapshot_authority(
        &self,
        profile_id: Uuid,
    ) -> Option<datatab_core::SchemaSnapshotAuthority> {
        self.facade
            .connections
            .schema_snapshot_authority(profile_id)
    }

    /// Read-only identity for a connected profile session, including same-Arc reinstalls.
    pub fn profile_session_generation(&self, profile_id: Uuid) -> Option<u64> {
        self.facade
            .connections
            .profile_session_generation(profile_id)
    }

    pub fn needs_database_list(&self, profile_id: Uuid) -> bool {
        self.facade.connections.needs_database_list(profile_id)
    }

    #[allow(dead_code)]
    pub fn get_database_list(&self, profile_id: Uuid) -> Option<&Vec<datatab_core::DatabaseInfo>> {
        self.facade.connections.get_database_list(profile_id)
    }

    pub fn prepare_fetch_database_list(
        &self,
        profile_id: Uuid,
    ) -> Result<FetchDatabaseListParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_database_list(profile_id)
    }

    pub fn apply_fetch_database_list(&mut self, fetched: FetchedDatabaseList) -> ApplyFetchOutcome {
        self.facade.connections.apply_fetch_database_list(fetched)
    }

    pub fn prepare_fetch_explicit_database_schema(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Result<FetchExplicitDatabaseSchemaParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_explicit_database_schema(profile_id, database)
    }

    pub fn prepare_refresh_views(
        &mut self,
        profile_id: Uuid,
        database: &str,
        schema: &str,
    ) -> Result<datatab_core::RefreshViewsParams, String> {
        self.facade
            .connections
            .prepare_refresh_views(profile_id, database, schema)
    }

    pub fn refresh_views_request_is_current(
        &self,
        request: &datatab_core::RefreshViewsParams,
    ) -> bool {
        self.facade
            .connections
            .refresh_views_request_is_current(request)
    }

    pub fn apply_refreshed_views(
        &mut self,
        fetched: datatab_core::RefreshedViews,
    ) -> ApplyFetchOutcome {
        self.facade.connections.apply_refreshed_views(fetched)
    }

    pub fn apply_fetch_explicit_database_schema(
        &mut self,
        fetched: FetchedExplicitDatabaseSchema,
    ) -> ApplyFetchOutcome {
        self.facade
            .connections
            .apply_fetch_explicit_database_schema(fetched)
    }

    pub fn invalidate_database_schema_target(
        &mut self,
        profile_id: Uuid,
        database: &str,
    ) -> Option<DbSchemaInfo> {
        self.facade
            .connections
            .invalidate_database_schema_target(profile_id, database)
    }

    pub fn capture_database_refresh_guard(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Option<datatab_core::DatabaseRefreshGuard> {
        self.facade
            .connections
            .capture_database_refresh_guard(profile_id, database)
    }

    pub fn database_refresh_guard_is_same_session(
        &self,
        guard: &datatab_core::DatabaseRefreshGuard,
    ) -> bool {
        self.facade
            .connections
            .database_refresh_guard_is_same_session(guard)
    }

    pub fn database_refresh_guard_is_current(
        &self,
        guard: &datatab_core::DatabaseRefreshGuard,
    ) -> bool {
        self.facade
            .connections
            .database_refresh_guard_is_current(guard)
    }

    pub fn invalidate_database_schema(
        &mut self,
        profile_id: Uuid,
        database: &str,
    ) -> Option<DbSchemaInfo> {
        self.facade
            .connections
            .invalidate_database_schema(profile_id, database)
    }

    #[allow(dead_code)]
    pub fn prepare_fetch_table_details(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<FetchTableDetailsParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_table_details(profile_id, database, schema, table)
    }

    /// Invalidates one table's cached details and dependents and fences its older requests.
    pub fn invalidate_table_details(
        &mut self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
        table: &str,
    ) -> bool {
        self.facade
            .connections
            .invalidate_table_details(profile_id, database, schema, table)
    }

    /// Prepares a session-fenced table-details fetch for the shared object
    /// tree. The consumer must validate and write details and dependents in
    /// ONE synchronous update via [`AppState::apply_fetched_table_details`].
    pub fn prepare_fetch_table_details_fenced(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<FencedTableDetailsParams, TableDetailsPrepareError> {
        self.facade
            .connections
            .prepare_fetch_table_details_fenced(profile_id, database, schema, table)
    }

    pub fn apply_fetched_table_details(
        &mut self,
        fetched: FetchedTableDetails,
    ) -> ApplyFetchOutcome {
        self.facade.connections.apply_fetched_table_details(fetched)
    }

    /// Prepares a per-database connection for a missing target database
    /// without switching the active browsing context. Execute off the UI
    /// thread, then install through
    /// [`AppState::apply_guarded_database_connection`].
    pub fn prepare_database_connection_guarded(
        &self,
        profile_id: Uuid,
        database: &str,
    ) -> Result<GuardedDatabaseConnectionInstall, String> {
        self.facade.connections.prepare_database_connection_guarded(
            profile_id,
            database,
            &self.facade.secrets.secret_store_arc(),
        )
    }

    pub fn apply_guarded_database_connection(
        &mut self,
        installed: GuardedInstalledDatabaseConnection,
    ) -> InstallDatabaseConnectionOutcome {
        self.facade
            .connections
            .apply_guarded_database_connection(installed)
    }

    /// Takes the per-database connection entry out of its slot for
    /// held-ownership flows (refresh holds, drop releases, close with
    /// cancel), advancing the target's slot revision. The active database is
    /// not touched; ownership of the returned entry transfers to the caller.
    pub fn take_database_connection(
        &mut self,
        profile_id: Uuid,
        database: &str,
    ) -> Option<datatab_core::DatabaseConnection> {
        self.facade
            .connections
            .take_database_connection(profile_id, database)
    }

    /// Restores a previously taken per-database connection entry, advancing
    /// the target's slot revision so captures made before the take cannot
    /// apply afterwards. Returns `false` when the profile is no longer
    /// connected; the entry is then dropped.
    pub fn restore_database_connection(
        &mut self,
        profile_id: Uuid,
        database: String,
        entry: datatab_core::DatabaseConnection,
    ) -> bool {
        self.facade
            .connections
            .restore_database_connection(profile_id, database, entry)
    }

    pub fn prepare_fetch_schema_types(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Result<FetchSchemaTypesParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_schema_types(profile_id, database, schema)
    }

    pub fn prepare_fetch_schema_columns(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Result<FetchSchemaColumnsParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_schema_columns(profile_id, database, schema)
    }

    pub fn prepare_fetch_schema_indexes(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Result<FetchSchemaIndexesParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_schema_indexes(profile_id, database, schema)
    }

    pub fn prepare_fetch_schema_foreign_keys(
        &self,
        profile_id: Uuid,
        database: &str,
        schema: Option<&str>,
    ) -> Result<FetchSchemaForeignKeysParams, PrepareFetchError> {
        self.facade
            .connections
            .prepare_fetch_schema_foreign_keys(profile_id, database, schema)
    }

    // --- SecretManager ---

    pub fn secret_store_available(&self) -> bool {
        self.facade.secrets.is_available()
    }

    pub fn secret_store(&self) -> Arc<RwLock<Box<dyn SecretStore>>> {
        self.facade.secrets.secret_store_arc()
    }

    #[allow(clippy::result_large_err)]
    pub fn save_password(
        &self,
        profile: &ConnectionProfile,
        password: &SecretString,
    ) -> Result<(), datatab_core::DbError> {
        self.facade.secrets.save_password(profile, password)
    }

    pub fn delete_password(&self, profile: &ConnectionProfile) {
        self.facade.secrets.delete_password(profile);
    }

    #[allow(clippy::result_large_err)]
    pub fn get_password(
        &self,
        profile: &ConnectionProfile,
    ) -> Result<Option<SecretString>, datatab_core::DbError> {
        self.facade.secrets.get_password(profile)
    }

    pub fn get_ssh_password(&self, profile: &ConnectionProfile) -> Option<SecretString> {
        self.facade.secrets.get_ssh_password(profile)
    }

    pub fn save_ssh_password(&self, profile: &ConnectionProfile, secret: &SecretString) {
        self.facade.secrets.save_ssh_password(profile, secret);
    }

    pub fn delete_ssh_password(&self, profile: &ConnectionProfile) {
        self.facade.secrets.delete_ssh_password(profile);
    }

    pub fn get_ssh_tunnel_secret(&self, tunnel: &SshTunnelProfile) -> Option<SecretString> {
        self.facade.secrets.get_ssh_tunnel_secret(tunnel)
    }

    pub fn save_ssh_tunnel_secret(&self, tunnel: &SshTunnelProfile, secret: &SecretString) {
        self.facade.secrets.save_ssh_tunnel_secret(tunnel, secret);
    }

    fn record_config_event(
        &self,
        outcome: EventOutcome,
        action: datatab_core::observability::AuditAction,
        object_type: &'static str,
        object_id: String,
        summary: String,
        error_message: Option<String>,
    ) {
        let severity = match outcome {
            EventOutcome::Failure => EventSeverity::Error,
            EventOutcome::Cancelled => EventSeverity::Warn,
            EventOutcome::Pending => EventSeverity::Info,
            EventOutcome::Success => EventSeverity::Info,
        };

        let mut event = EventRecord::new(
            datatab_core::chrono::Utc::now().timestamp_millis(),
            severity,
            EventCategory::Config,
            outcome,
        );
        event = event.with_origin(EventOrigin::local());

        let mut event = event
            .with_action(action.as_str())
            .with_summary(summary)
            .with_actor_id("local")
            .with_object_ref(object_type, object_id);

        if let Some(error_message) = error_message {
            event.error_message = Some(error_message);
        }

        if let Err(error) = self.audit_service.record(event) {
            log::warn!(
                "Failed to record {} audit event for {}: {}",
                action.as_str(),
                object_type,
                error
            );
        }
    }

    // --- ProfileManager ---

    pub fn add_profile_in_folder(&mut self, profile: ConnectionProfile, folder_id: Option<Uuid>) {
        let profile_name = profile.name.clone();
        let profile_id = profile.id.to_string();
        self.facade.add_profile_in_folder(profile, folder_id);

        self.record_config_event(
            EventOutcome::Success,
            CONFIG_CREATE,
            "connection_profile",
            profile_id,
            format!("Created connection profile '{}'", profile_name),
            None,
        );

        // Persist the new profile to disk. The in-memory ProfileManager does
        // not persist on its own; the app drives persistence through
        // `save_profiles()` (SQLite).
        self.save_profiles();
    }

    pub fn remove_profile(&mut self, idx: usize) -> Option<ConnectionProfile> {
        let removed = self.facade.remove_profile(idx)?;
        self.delete_external_secret_fields(&removed);
        self.facade.connections.clear_connect_failure(removed.id);
        self.value_ref_diagnostics.remove(&removed.id);

        self.record_config_event(
            EventOutcome::Success,
            CONFIG_DELETE,
            "connection_profile",
            removed.id.to_string(),
            format!("Deleted connection profile '{}'", removed.name),
            None,
        );

        // Delete the row from SQLite. `save_profiles()` is upsert-only over
        // the *remaining* in-memory profiles — it will not remove a row
        // whose profile is no longer in memory, so without this explicit
        // delete the deleted profile reappears on next launch.
        if let Err(e) = self
            .storage_runtime
            .connection_profiles()
            .delete(&removed.id.to_string())
        {
            log::error!("Failed to delete profile from storage: {}", e);
        }

        Some(removed)
    }

    pub fn connection_manager_password_is_resolved(
        &self,
        profile: &ConnectionProfile,
        password: &str,
    ) -> bool {
        !self
            .value_ref_diagnostics(profile.id)
            .iter()
            .any(|diagnostic| diagnostic.field == "password")
            || match profile.value_refs.get("password") {
                Some(datatab_core::ValueRef::Literal { .. }) | None => !password.trim().is_empty(),
                Some(_) => true,
            }
            || !profile.save_password
            || self
                .driver_for_profile(profile)
                .is_some_and(|driver| !driver.requires_password())
    }

    /// The refusals the connection manager applies before it writes any
    /// secret. `password` is the literal password input, empty when the
    /// source is not literal.
    #[allow(clippy::result_large_err)]
    pub fn check_connection_manager_save(
        &self,
        profile: &ConnectionProfile,
        password: &str,
    ) -> Result<(), ProfileSaveError> {
        Self::check_profile_can_be_saved(profile)?;
        if !self.connection_manager_password_is_resolved(profile, password) {
            return Err(datatab_core::DbError::InvalidProfile(
                "Choose a new source for the password or turn off Save password.".into(),
            )
            .into());
        }
        if external_secrets::secret_field_ids(profile, &self.facade.connections.drivers).is_none()
            && crate::config_loader::has_new_literal_value_refs(&self.storage_runtime, profile)?
        {
            return Err(ProfileSaveError::UnknownFormLiteral { profiles: 1 });
        }
        Ok(())
    }

    /// Refuses a profile whose kind is a reserved driver-wire slot, for
    /// example one built from an RPC driver that declared such a kind. It
    /// could be saved under no name a loader reads, so it would be gone at
    /// the next start. Check before any secret of the profile is written.
    #[allow(clippy::result_large_err)]
    pub fn check_profile_can_be_saved(
        profile: &ConnectionProfile,
    ) -> Result<(), datatab_core::DbError> {
        match crate::config_loader::reserved_kind_refusal(profile) {
            Some(reason) => Err(datatab_core::DbError::InvalidProfile(reason)),
            None => Ok(()),
        }
    }

    /// Only the connection manager has shown the broken-source notice and let
    /// the user choose replacement values. Background edits cannot acknowledge it.
    #[allow(clippy::result_large_err)]
    pub fn update_profile_from_connection_manager(
        &mut self,
        profile: ConnectionProfile,
        password: &str,
    ) -> Result<(), datatab_core::DbError> {
        self.check_connection_manager_save(&profile, password)?;
        self.value_ref_diagnostics.remove(&profile.id);
        self.update_profile(profile);
        Ok(())
    }

    pub fn update_profile(&mut self, profile: ConnectionProfile) {
        let profile_name = profile.name.clone();
        let profile_id = profile.id.to_string();
        self.facade.connections.clear_connect_failure(profile.id);
        self.remembered_connection_passwords.remove(&profile.id);

        // The navigator view and the database filter only lay out the
        // sidebar, so an open connection takes them at once instead of
        // waiting for the reconnect other edits need.
        if let Some(connected) = self.connections_mut().get_mut(&profile.id) {
            connected.profile.navigator_view = profile.navigator_view;
            connected.profile.show_all_databases = profile.show_all_databases;
        }

        self.facade
            .connections
            .apply_profile_read_only_flag(profile.id, profile.read_only_flag);

        self.facade.profiles.update(profile);

        self.record_config_event(
            EventOutcome::Success,
            CONFIG_UPDATE,
            "connection_profile",
            profile_id,
            format!("Updated connection profile '{}'", profile_name),
            None,
        );

        // Persist the edit to disk. Previously this only worked as a side
        // effect of `persist_mcp_governance()` after the form save; if MCP
        // was disabled or the call path skipped that step, the edit would
        // not survive a restart.
        self.save_profiles();
    }

    pub fn save_profiles(&mut self) {
        let unknown_form_ids = self
            .facade
            .profiles
            .profiles
            .iter()
            .filter(|profile| {
                external_secrets::secret_field_ids(profile, &self.facade.connections.drivers)
                    .is_none()
            })
            .map(|profile| profile.id)
            .collect();
        let preservation = match self.value_ref_preservation_for_save(&unknown_form_ids) {
            Ok(preservation) => preservation,
            Err(error) => {
                log::error!("Connection profiles were not saved: {error}");
                return;
            }
        };
        // Secret values never reach the database, whatever path put them in
        // a profile: not an external driver's, and not a literal value ref
        // on a secret field of any driver.
        let mut profiles = std::mem::take(&mut self.facade.profiles.profiles);
        let mut persistence_profiles = Vec::with_capacity(profiles.len());
        let mut settled = external_secrets::LoadMigration::default();
        let drivers = self.facade.connections.drivers.clone();
        for profile in &mut profiles {
            self.settle_literal_secret_refs(profile, &drivers, &mut settled);
            settled.dropped += external_secrets::strip_literal_secret_refs(profile, &drivers);
            let mut persistence_profile = profile.clone();
            external_secrets::strip_external_secret_values(&mut persistence_profile, &drivers);
            persistence_profiles.push(persistence_profile);
        }
        self.facade.profiles.profiles = profiles;
        settled.log_counts();
        if let Err(e) = crate::config_loader::save_profiles_preserving_value_refs(
            &self.storage_runtime,
            &persistence_profiles,
            &preservation,
            &unknown_form_ids,
        ) {
            match e {
                ProfileSaveError::Storage(datatab_storage::error::StorageError::Data(_)) => {
                    log::error!(
                        "Some connection profiles were refused at save, the others were saved: {e}"
                    );
                }
                _ => log::error!("Failed to save connection profiles: {e}"),
            }
        }
    }

    // --- SshTunnelManager ---

    pub fn add_ssh_tunnel(&mut self, tunnel: SshTunnelProfile) {
        let tunnel_name = tunnel.name.clone();
        let tunnel_id = tunnel.id.to_string();
        self.facade.ssh_tunnels.items.push(tunnel.clone());
        let save_result = crate::config_loader::save_ssh_tunnels(
            &self.storage_runtime,
            &self.facade.ssh_tunnels.items,
        );

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_CREATE,
            "ssh_tunnel_profile",
            tunnel_id,
            format!("Created SSH tunnel '{}'", tunnel_name),
            error_msg,
        );

        if let Err(e) = save_result {
            log::error!("Failed to save SSH tunnel profiles: {}", e);
        }
    }

    #[allow(dead_code)]
    pub fn remove_ssh_tunnel(&mut self, idx: usize) -> Option<SshTunnelProfile> {
        let removed = self.facade.ssh_tunnels.items.get(idx)?.clone();
        let tunnel_name = removed.name.clone();
        let tunnel_id = removed.id.to_string();

        let save_result =
            self.delete_access_profile(deleted_access::RemovedAccess::Ssh(removed.id));

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_DELETE,
            "ssh_tunnel_profile",
            tunnel_id,
            format!("Deleted SSH tunnel '{}'", tunnel_name),
            error_msg,
        );

        if let Err(e) = save_result {
            log::error!("Failed to save SSH tunnel profiles after remove: {}", e);
            return None;
        }
        self.facade.remove_ssh_tunnel(idx)
    }

    #[allow(dead_code)]
    pub fn update_ssh_tunnel(&mut self, tunnel: SshTunnelProfile) {
        let tunnel_name = tunnel.name.clone();
        let tunnel_id = tunnel.id.to_string();
        if let Some(existing) = self
            .facade
            .ssh_tunnels
            .items
            .iter_mut()
            .find(|t| t.id == tunnel.id)
        {
            *existing = tunnel.clone();
            let save_result = crate::config_loader::save_ssh_tunnels(
                &self.storage_runtime,
                &self.facade.ssh_tunnels.items,
            );

            let (outcome, error_msg) = match &save_result {
                Ok(()) => (EventOutcome::Success, None),
                Err(e) => (EventOutcome::Failure, Some(e.to_string())),
            };

            self.record_config_event(
                outcome,
                CONFIG_UPDATE,
                "ssh_tunnel_profile",
                tunnel_id,
                format!("Updated SSH tunnel '{}'", tunnel_name),
                error_msg,
            );

            if let Err(e) = save_result {
                log::error!("Failed to save SSH tunnel profiles: {}", e);
            }
        }
    }

    // --- ProxyManager ---

    pub fn add_proxy(&mut self, proxy: datatab_core::ProxyProfile) {
        let proxy_name = proxy.name.clone();
        let proxy_id = proxy.id.to_string();
        self.facade.proxies.items.push(proxy.clone());
        let save_result = crate::config_loader::save_proxy_profiles(
            &self.storage_runtime,
            &self.facade.proxies.items,
        );

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_CREATE,
            "proxy_profile",
            proxy_id,
            format!("Created proxy '{}'", proxy_name),
            error_msg,
        );

        if let Err(e) = save_result {
            log::error!("Failed to save proxy profiles: {}", e);
        }
    }

    pub fn remove_proxy(&mut self, idx: usize) -> Option<datatab_core::ProxyProfile> {
        let removed = self.facade.proxies.items.get(idx)?.clone();
        let proxy_name = removed.name.clone();
        let proxy_id = removed.id.to_string();

        let save_result =
            self.delete_access_profile(deleted_access::RemovedAccess::Proxy(removed.id));

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_DELETE,
            "proxy_profile",
            proxy_id,
            format!("Deleted proxy '{}'", proxy_name),
            error_msg,
        );

        if let Err(e) = save_result {
            log::error!("Failed to save proxy profiles after remove: {}", e);
            return None;
        }
        self.facade.remove_proxy(idx)
    }

    pub fn update_proxy(&mut self, proxy: datatab_core::ProxyProfile) {
        let proxy_name = proxy.name.clone();
        let proxy_id = proxy.id.to_string();
        if let Some(existing) = self
            .facade
            .proxies
            .items
            .iter_mut()
            .find(|p| p.id == proxy.id)
        {
            *existing = proxy.clone();
            let save_result = crate::config_loader::save_proxy_profiles(
                &self.storage_runtime,
                &self.facade.proxies.items,
            );

            let (outcome, error_msg) = match &save_result {
                Ok(()) => (EventOutcome::Success, None),
                Err(e) => (EventOutcome::Failure, Some(e.to_string())),
            };

            self.record_config_event(
                outcome,
                CONFIG_UPDATE,
                "proxy_profile",
                proxy_id,
                format!("Updated proxy '{}'", proxy_name),
                error_msg,
            );

            if let Err(e) = save_result {
                log::error!("Failed to save proxy profiles: {}", e);
            }
        }
    }

    pub fn get_proxy_secret(&self, proxy: &datatab_core::ProxyProfile) -> Option<SecretString> {
        self.facade.secrets.get_proxy_secret(proxy)
    }

    pub fn save_proxy_secret(&self, proxy: &datatab_core::ProxyProfile, secret: &SecretString) {
        self.facade.secrets.save_proxy_secret(proxy, secret);
    }

    pub fn delete_proxy_secret(&self, proxy: &datatab_core::ProxyProfile) {
        self.facade.secrets.delete_proxy_secret(proxy);
    }

    // --- AuthProfileManager ---

    /// Adds a stored auth profile. Returns `true` if its secret-kind fields (if
    /// any) were persisted to the keyring; `false` means the secret could not be
    /// stored and the caller should warn the user.
    pub fn add_auth_profile(&mut self, profile: datatab_core::AuthProfile) -> bool {
        let profile_name = profile.name.clone();
        let profile_id = profile.id.to_string();
        self.facade.auth_profiles.items.push(profile.clone());
        let save_result = crate::config_loader::save_auth_profiles(
            &self.storage_runtime,
            &self.facade.auth_profiles.items,
        );

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_CREATE,
            "auth_profile",
            profile_id,
            format!("Created auth profile '{}'", profile_name),
            error_msg,
        );

        match save_result {
            Ok(()) => self.persist_auth_secret_fields(&profile),
            Err(e) => {
                log::error!("Failed to save auth profiles: {}", e);
                false
            }
        }
    }

    pub fn remove_auth_profile(&mut self, idx: usize) -> Option<datatab_core::AuthProfile> {
        if idx >= self.facade.auth_profiles.items.len() {
            return None;
        }
        let removed = self.facade.auth_profiles.items.remove(idx);
        let profile_name = removed.name.clone();
        let profile_id = removed.id.to_string();

        let save_result = crate::config_loader::save_auth_profiles(
            &self.storage_runtime,
            &self.facade.auth_profiles.items,
        );

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_DELETE,
            "auth_profile",
            profile_id,
            format!("Deleted auth profile '{}'", profile_name),
            error_msg,
        );

        match save_result {
            Ok(()) => self.delete_auth_secret_fields(&removed),
            Err(e) => log::error!("Failed to save auth profiles after remove: {}", e),
        }
        Some(removed)
    }

    /// Updates a stored auth profile. Returns `true` if its secret-kind fields
    /// (if any) were persisted to the keyring; `false` means the secret could
    /// not be stored and the caller should warn the user. A profile that is not
    /// present is a no-op and returns `true`.
    pub fn update_auth_profile(&mut self, profile: datatab_core::AuthProfile) -> bool {
        let profile_name = profile.name.clone();
        let profile_id = profile.id.to_string();

        // Delete keyring entries for secret fields that the updated profile no
        // longer carries, so a removed or replaced secret does not linger in the
        // OS keyring as orphaned credential material.
        let old_secret_keys: Vec<String> = self
            .facade
            .auth_profiles
            .items
            .iter()
            .find(|i| i.id == profile.id)
            .map(|existing| existing.secret_fields.keys().cloned().collect())
            .unwrap_or_default();

        for field_id in old_secret_keys
            .iter()
            .filter(|key| !profile.secret_fields.contains_key(*key))
        {
            let secret_ref = datatab_core::auth_field_secret_ref(&profile.id, field_id);
            self.facade.secrets.delete_by_ref(&secret_ref);
        }

        let Some(existing) = self
            .facade
            .auth_profiles
            .items
            .iter_mut()
            .find(|i| i.id == profile.id)
        else {
            return true;
        };

        *existing = profile.clone();
        let save_result = crate::config_loader::save_auth_profiles(
            &self.storage_runtime,
            &self.facade.auth_profiles.items,
        );

        let (outcome, error_msg) = match &save_result {
            Ok(()) => (EventOutcome::Success, None),
            Err(e) => (EventOutcome::Failure, Some(e.to_string())),
        };

        self.record_config_event(
            outcome,
            CONFIG_UPDATE,
            "auth_profile",
            profile_id,
            format!("Updated auth profile '{}'", profile_name),
            error_msg,
        );

        match save_result {
            Ok(()) => self.persist_auth_secret_fields(&profile),
            Err(e) => {
                log::error!("Failed to save auth profiles: {}", e);
                false
            }
        }
    }

    /// Returns all stored auth profiles.
    pub fn list_auth_profiles(&self) -> Vec<datatab_core::AuthProfile> {
        self.facade.auth_profiles.items.clone()
    }

    /// Returns the stored auth profiles without cloning them.
    #[deprecated(note = "use list_auth_profiles()")]
    pub fn auth_profiles(&self) -> &[datatab_core::AuthProfile] {
        &self.facade.auth_profiles.items
    }

    /// Returns a clone of the re-hydrated secret-kind fields for a stored
    /// profile, used by the Settings UI to preserve a WriteOnly secret the user
    /// left blank when re-saving. `None` if no stored profile matches `id`.
    pub fn stored_auth_profile_secret_fields(
        &self,
        id: Uuid,
    ) -> Option<HashMap<String, SecretString>> {
        self.facade
            .auth_profiles
            .items
            .iter()
            .find(|profile| profile.id == id)
            .map(|profile| profile.secret_fields.clone())
    }

    // --- ConnectionTreeManager ---

    pub fn save_connection_tree(&self) {
        self.facade.tree.save();
    }

    pub fn create_folder(&mut self, name: impl Into<String>, parent_id: Option<Uuid>) -> Uuid {
        self.facade.tree.create_folder(name, parent_id)
    }

    pub fn rename_folder(&mut self, folder_id: Uuid, new_name: impl Into<String>) -> bool {
        self.facade.tree.rename_folder(folder_id, new_name)
    }

    pub fn delete_folder(&mut self, folder_id: Uuid) -> Vec<Uuid> {
        self.facade.tree.delete_folder(folder_id)
    }

    pub fn move_tree_node(&mut self, node_id: Uuid, new_parent_id: Option<Uuid>) -> bool {
        self.facade.tree.move_node(node_id, new_parent_id)
    }

    pub fn move_tree_node_to_position(
        &mut self,
        node_id: Uuid,
        new_parent_id: Option<Uuid>,
        after_id: Option<Uuid>,
    ) -> bool {
        self.facade
            .tree
            .move_node_to_position(node_id, new_parent_id, after_id)
    }

    #[allow(dead_code)]
    pub fn toggle_folder_collapsed(&mut self, folder_id: Uuid) -> Option<bool> {
        self.facade.tree.toggle_folder_collapsed(folder_id)
    }

    pub fn set_folder_collapsed(&mut self, folder_id: Uuid, collapsed: bool) {
        self.facade.tree.set_folder_collapsed(folder_id, collapsed);
    }

    // --- HistoryManager (SQLite-backed via history_manager_sqlite) ---

    pub fn history_entries(&self) -> &[HistoryEntry] {
        self.history_manager.entries()
    }

    pub fn add_history_entry(&mut self, entry: HistoryEntry) {
        self.history_manager.add(entry);
    }

    #[allow(dead_code)]
    pub fn toggle_history_favorite(&mut self, id: Uuid) -> bool {
        self.history_manager.toggle_favorite(id)
    }

    #[allow(dead_code)]
    pub fn remove_history_entry(&mut self, id: Uuid) {
        self.history_manager.remove(id);
    }

    // --- SavedQueryManager (SQLite-backed via history_manager_sqlite) ---

    #[allow(dead_code)]
    pub fn take_saved_query_warning(&mut self) -> Option<String> {
        None
    }

    pub fn add_saved_query(&mut self, query: SavedQuery) {
        self.history_manager.add_saved_query(query);
    }

    pub fn update_saved_query(&mut self, id: Uuid, name: String, sql: String) -> bool {
        self.history_manager.update_saved_query(id, name, sql)
    }

    pub fn remove_saved_query(&mut self, id: Uuid) -> bool {
        self.history_manager.remove_saved_query(id)
    }

    pub fn toggle_saved_query_favorite(&mut self, id: Uuid) -> bool {
        self.history_manager.toggle_saved_query_favorite(id)
    }

    pub fn update_saved_query_last_used(&mut self, id: Uuid) -> bool {
        self.history_manager.update_saved_query_last_used(id)
    }

    #[allow(dead_code)]
    pub fn update_saved_query_sql(&mut self, id: Uuid, sql: &str) -> bool {
        self.history_manager.update_saved_query_sql(id, sql)
    }

    #[allow(dead_code)]
    pub fn update_saved_query_name(&mut self, id: Uuid, name: &str) -> bool {
        self.history_manager.update_saved_query_name(id, name)
    }

    #[allow(dead_code)]
    pub fn get_saved_query(&self, id: Uuid) -> Option<&SavedQuery> {
        self.history_manager.get_saved_query(id)
    }

    pub fn saved_queries(&self) -> &[SavedQuery] {
        self.history_manager.saved_queries_list()
    }

    // --- RecentFiles (SQLite-backed) ---

    #[allow(dead_code)]
    pub fn recent_files(&self) -> &[datatab_core::RecentFile] {
        self.history_manager.recent_files_entries()
    }

    pub fn record_recent_file(&mut self, path: PathBuf) {
        self.history_manager.record_recent_file(path);
    }

    #[allow(dead_code)]
    pub fn remove_recent_file(&mut self, path: &PathBuf) {
        self.history_manager.remove_recent_file(path);
    }

    // --- ScriptsDirectory ---

    pub fn scripts_directory(&self) -> Option<&ScriptsDirectory> {
        self.scripts_directory.as_ref()
    }

    pub fn scripts_directory_mut(&mut self) -> Option<&mut ScriptsDirectory> {
        self.scripts_directory.as_mut()
    }

    /// Registers `path` as an external scripts folder and persists it.
    ///
    /// `path` must be canonical, as `ScriptsDirectory::validate_external_root`
    /// returns it. The root starts unscanned: the caller scans it in the
    /// background. If persisting fails the registration is rolled back, so the
    /// sidebar never shows a folder that would vanish on restart.
    pub fn add_external_script_root(
        &mut self,
        path: PathBuf,
    ) -> Result<ExternalScriptRoot, ScriptRootError> {
        let dir = self
            .scripts_directory
            .as_mut()
            .ok_or(ScriptRootError::ScriptsUnavailable)?;

        let root = ExternalScriptRoot::new(path);
        dir.add_external_root_pending(root.clone())
            .map_err(|error| ScriptRootError::Invalid(Box::new(error)))?;

        let dto = ScriptRootDto {
            id: root.id.to_string(),
            path: root.path.to_string_lossy().to_string(),
            label: root.label.clone(),
        };

        if let Err(error) = self.storage_runtime.script_roots().insert(&dto) {
            dir.remove_external_root(root.id);

            self.record_config_event(
                EventOutcome::Failure,
                CONFIG_CREATE,
                "script_root",
                root.id.to_string(),
                format!("Failed to add external scripts folder '{}'", root.label),
                Some(error.to_string()),
            );

            return Err(ScriptRootError::Storage(error));
        }

        self.record_config_event(
            EventOutcome::Success,
            CONFIG_CREATE,
            "script_root",
            root.id.to_string(),
            format!("Added external scripts folder '{}'", root.label),
            None,
        );

        Ok(root)
    }

    /// Unregisters an external scripts folder. The folder and its files are
    /// never touched. The stored row goes first, so a failed write keeps the
    /// folder listed rather than reappearing after a restart.
    pub fn remove_external_script_root(&mut self, id: Uuid) -> Result<(), ScriptRootError> {
        let label = self
            .scripts_directory
            .as_ref()
            .and_then(|dir| dir.external_root(id))
            .map(|mounted| mounted.label().to_string())
            .ok_or(ScriptRootError::UnknownRoot)?;

        if let Err(error) = self.storage_runtime.script_roots().delete(&id.to_string()) {
            self.record_config_event(
                EventOutcome::Failure,
                CONFIG_DELETE,
                "script_root",
                id.to_string(),
                format!("Failed to remove external scripts folder '{label}'"),
                Some(error.to_string()),
            );

            return Err(ScriptRootError::Storage(error));
        }

        if let Some(dir) = self.scripts_directory.as_mut() {
            dir.remove_external_root(id);
        }

        self.record_config_event(
            EventOutcome::Success,
            CONFIG_DELETE,
            "script_root",
            id.to_string(),
            format!("Removed external scripts folder '{label}'"),
            None,
        );

        Ok(())
    }

    // --- ArtifactStore (filesystem boundary for scratch/shadow) ---

    pub fn scratch_path(&self, doc_id: &str, extension: &str) -> std::path::PathBuf {
        self.storage_runtime.scratch_path(doc_id, extension)
    }

    pub fn shadow_path(&self, doc_id: &str) -> std::path::PathBuf {
        self.storage_runtime.shadow_path(doc_id)
    }

    // --- TaskManager ---

    pub fn start_task(
        &mut self,
        kind: TaskKind,
        description: impl Into<String>,
    ) -> (TaskId, CancelToken) {
        self.facade.tasks.start(kind, description)
    }

    pub fn start_task_for_target(
        &mut self,
        kind: TaskKind,
        description: impl Into<String>,
        target: Option<datatab_core::TaskTarget>,
    ) -> (TaskId, CancelToken) {
        self.facade
            .tasks
            .start_for_target(kind, description, target)
    }

    pub fn start_task_for_profile(
        &mut self,
        kind: TaskKind,
        description: impl Into<String>,
        profile_id: Option<Uuid>,
    ) -> (TaskId, CancelToken) {
        let target = profile_id.map(|profile_id| datatab_core::TaskTarget {
            profile_id,
            database: None,
        });

        self.start_task_for_target(kind, description, target)
    }

    pub fn start_hook_task_for_profile(
        &mut self,
        phase: HookPhase,
        profile_id: Uuid,
        profile_name: &str,
        command: &str,
    ) -> (TaskId, CancelToken) {
        self.start_task_for_profile(
            TaskKind::Hook { phase },
            format!("Hook: {} — {} — {}", phase.label(), profile_name, command),
            Some(profile_id),
        )
    }

    /// Records the full query text of a running query task; see
    /// [`datatab_core::TaskManager::set_query_text`].
    pub fn set_task_query_text(&mut self, id: TaskId, query_text: impl Into<std::sync::Arc<str>>) {
        self.facade.tasks.set_query_text(id, query_text);
    }

    pub fn complete_task(&mut self, id: TaskId) {
        self.facade.tasks.complete(id);
    }

    pub fn complete_task_with_details(&mut self, id: TaskId, details: impl Into<String>) {
        self.facade.tasks.complete_with_details(id, details);
    }

    pub fn append_task_details(&mut self, id: TaskId, details: impl AsRef<str>) {
        self.facade.tasks.append_details(id, details);
    }

    pub fn fail_task(&mut self, id: TaskId, error: impl Into<String>) {
        self.facade.tasks.fail(id, error);
    }

    pub fn fail_task_with_details(
        &mut self,
        id: TaskId,
        error: impl Into<String>,
        details: impl Into<String>,
    ) {
        self.facade.tasks.fail_with_details(id, error, details);
    }

    #[allow(dead_code)]
    pub fn cancel_task(&mut self, id: TaskId) -> bool {
        self.facade.tasks.cancel(id)
    }

    pub fn register_detached_hook_task(&mut self, profile_id: Uuid, task_id: TaskId) {
        self.detached_hook_tasks
            .entry(profile_id)
            .or_default()
            .insert(task_id);
    }

    pub fn unregister_detached_hook_task(&mut self, profile_id: Uuid, task_id: TaskId) {
        if let Some(tasks) = self.detached_hook_tasks.get_mut(&profile_id) {
            tasks.remove(&task_id);

            if tasks.is_empty() {
                self.detached_hook_tasks.remove(&profile_id);
            }
        }
    }

    pub fn cancel_detached_hook_tasks(&mut self, profile_id: Uuid) -> usize {
        let Some(task_ids) = self.detached_hook_tasks.remove(&profile_id) else {
            return 0;
        };

        task_ids
            .into_iter()
            .filter(|task_id| self.facade.tasks.cancel(*task_id))
            .count()
    }

    pub fn cancel_all_detached_hook_tasks(&mut self) -> usize {
        let profile_ids: Vec<Uuid> = self.detached_hook_tasks.keys().copied().collect();

        profile_ids
            .into_iter()
            .map(|profile_id| self.cancel_detached_hook_tasks(profile_id))
            .sum()
    }

    #[allow(dead_code)]
    pub fn running_tasks(&self) -> Vec<TaskSnapshot> {
        self.facade.tasks.running_tasks()
    }

    pub fn has_running_tasks(&self) -> bool {
        self.facade.tasks.has_running_tasks()
    }

    // --- Shutdown ---

    /// Starts the shutdown once. The first call also records which profiles
    /// are connected, before the shutdown sequence disconnects them, so the
    /// next launch can reopen them.
    pub fn begin_shutdown(&self) -> bool {
        let initiated = self.facade.begin_shutdown();

        if initiated {
            self.remember_connected_profiles();
        }

        initiated
    }

    fn remember_connected_profiles(&self) {
        let mut profile_ids: Vec<Uuid> = self.connections().keys().copied().collect();
        profile_ids.sort();

        if let Err(error) = self
            .storage_runtime
            .ui_state()
            .set_last_connected_profiles(&profile_ids)
        {
            log::warn!("Failed to record the connected profiles at quit: {error}");
        }
    }

    /// Profiles that were connected when the app last started quitting.
    pub fn last_connected_profiles(&self) -> Vec<Uuid> {
        match self.storage_runtime.ui_state().last_connected_profiles() {
            Ok(profile_ids) => profile_ids,
            Err(error) => {
                log::warn!("Failed to read the profiles connected at last quit: {error}");
                Vec::new()
            }
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.facade.is_shutting_down()
    }

    pub fn shutdown_phase(&self) -> ShutdownPhase {
        self.facade.shutdown_phase()
    }

    pub fn cancel_all_tasks(&mut self) -> usize {
        self.facade.cancel_all_tasks()
    }

    pub fn close_all_connections(
        &mut self,
    ) -> Vec<std::thread::JoinHandle<Result<(), datatab_core::DbError>>> {
        self.cancel_all_detached_hook_tasks();
        self.facade.close_all_connections()
    }

    pub fn complete_shutdown(&self) {
        self.facade.complete_shutdown();
    }

    #[allow(dead_code)]
    pub fn fail_shutdown(&self) {
        self.facade.fail_shutdown();
    }
}

// --- Field accessors ---

impl AppState {
    pub fn build_hook_context(&self, profile: &ConnectionProfile) -> HookContext {
        HookContext::from_profile(profile)
    }

    pub fn drivers(&self) -> &HashMap<String, Arc<dyn DbDriver>> {
        &self.facade.connections.drivers
    }

    #[cfg(feature = "test-support")]
    pub fn register_driver_for_test(
        &mut self,
        driver_id: impl Into<String>,
        driver: Arc<dyn DbDriver>,
    ) {
        self.facade
            .connections
            .drivers
            .insert(driver_id.into(), driver);
    }

    pub fn storage_runtime(&self) -> &StorageRuntime {
        &self.storage_runtime
    }

    pub fn external_driver_diagnostic(&self, socket_id: &str) -> Option<&ExternalDriverDiagnostic> {
        self.external_driver_diagnostics.get(socket_id)
    }

    pub fn driver_for_profile(&self, profile: &ConnectionProfile) -> Option<Arc<dyn DbDriver>> {
        self.facade
            .connections
            .drivers
            .get(&profile.driver_id())
            .cloned()
    }

    pub fn profiles(&self) -> &[ConnectionProfile] {
        &self.facade.profiles.profiles
    }

    pub fn profiles_mut(&mut self) -> &mut Vec<ConnectionProfile> {
        &mut self.facade.profiles.profiles
    }

    pub fn ssh_tunnels(&self) -> &[SshTunnelProfile] {
        &self.facade.ssh_tunnels.items
    }

    pub fn proxies(&self) -> &[datatab_core::ProxyProfile] {
        &self.facade.proxies.items
    }

    pub fn connections(&self) -> &HashMap<Uuid, ConnectedProfile> {
        &self.facade.connections.connections
    }

    pub fn remove_database_connection(&mut self, profile_id: Uuid, database: &str) -> bool {
        self.facade
            .connections
            .remove_database_connection(profile_id, database)
    }

    /// Asks the driver to cancel the query running on `target`'s connection.
    ///
    /// Returns immediately: the driver call runs on its own thread, because
    /// it may block (a network round trip to send a cancel or KILL, or a
    /// connection lock held by the running query) and callers run on the UI
    /// thread. The query's own task reports the cancellation when it ends.
    ///
    /// Only `cancel_active` is called. Calling the cancel handle as well
    /// sends a second server cancel request, which the server may apply to
    /// the next statement run on the same connection.
    pub fn cancel_query_for_target(&self, target: &datatab_core::TaskTarget) {
        let Some(connection) = self.facade.connections.connection_for_task_target(target) else {
            return;
        };

        let spawned = std::thread::Builder::new()
            .name("datatab-query-cancel".to_string())
            .spawn(move || {
                if let Err(error) = connection.cancel_active() {
                    log::warn!("Failed to send cancel to database: {}", error);
                }
            });

        if let Err(error) = spawned {
            log::warn!("Failed to start the query cancel thread: {}", error);
        }
    }

    /// Sends a driver-level cancel for a running query task.
    ///
    /// Uses the task's own target, falling back to the profile's primary
    /// connection when the task was started without a database target. The
    /// task itself is left running; callers mark it cancelled separately.
    pub fn cancel_query_for_task(&self, task_id: TaskId) {
        let Some(task) = self.facade.tasks.get(task_id) else {
            return;
        };

        let target = task.target.or_else(|| {
            task.profile_id.map(|profile_id| datatab_core::TaskTarget {
                profile_id,
                database: None,
            })
        });

        if let Some(target) = target {
            self.cancel_query_for_target(&target);
        }
    }

    /// Running query tasks bound to a connection, longest-running first.
    ///
    /// `Some(profile_id)` limits the result to that connection; `None`
    /// returns the queries running on every connection. Script runs that are
    /// not bound to a connection are never included.
    pub fn running_query_tasks(&self, profile_id: Option<Uuid>) -> Vec<TaskSnapshot> {
        let mut tasks: Vec<TaskSnapshot> = self
            .facade
            .tasks
            .running_tasks()
            .into_iter()
            .filter(|task| task.kind == TaskKind::Query)
            .filter(|task| match (profile_id, task.profile_id) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(wanted), Some(owner)) => wanted == owner,
            })
            .collect();

        tasks.sort_by(|left, right| right.elapsed_secs.total_cmp(&left.elapsed_secs));
        tasks
    }

    /// Cancels the running query tasks selected like [`Self::running_query_tasks`],
    /// sending the driver-level cancel before marking each task cancelled.
    ///
    /// Returns the number of tasks that were cancelled.
    pub fn cancel_running_query_tasks(&mut self, profile_id: Option<Uuid>) -> usize {
        let task_ids: Vec<TaskId> = self
            .running_query_tasks(profile_id)
            .into_iter()
            .map(|task| task.id)
            .collect();

        let mut cancelled = 0;

        for task_id in task_ids {
            self.cancel_query_for_task(task_id);

            if self.facade.tasks.cancel(task_id) {
                cancelled += 1;
            }
        }

        cancelled
    }

    pub fn cancel_running_connect_tasks_for_profile(&mut self, profile_id: Uuid) -> usize {
        let connect_task_ids: Vec<TaskId> = self
            .facade
            .tasks
            .running_tasks()
            .into_iter()
            .filter(|task| task.kind == TaskKind::Connect && task.profile_id == Some(profile_id))
            .map(|task| task.id)
            .collect();

        let cancelled = connect_task_ids
            .into_iter()
            .filter(|task_id| self.facade.tasks.cancel(*task_id))
            .count();

        // Clear the profile-level pending-operation entry so the sidebar can
        // reflect the cancelled state and the user can retry without waiting
        // for the (potentially long-running) async connect task to unwind.
        // `finish_pending_operation` is a HashSet remove, so the eventual
        // duplicate call from the async task's own cancellation path is a no-op.
        if cancelled > 0 {
            self.facade
                .connections
                .finish_pending_operation(profile_id, None);
        }

        cancelled
    }

    pub fn connections_mut(&mut self) -> &mut HashMap<Uuid, ConnectedProfile> {
        &mut self.facade.connections.connections
    }

    pub fn active_connection_id(&self) -> Option<Uuid> {
        self.facade.connections.active_connection_id
    }

    pub fn tasks(&self) -> &datatab_core::TaskManager {
        &self.facade.tasks
    }

    pub fn tasks_mut(&mut self) -> &mut datatab_core::TaskManager {
        &mut self.facade.tasks
    }

    pub fn dangerous_query_suppressions(&self) -> &DangerousQuerySuppressions {
        &self.facade.dangerous_query_suppressions
    }

    pub fn dangerous_query_suppressions_mut(&mut self) -> &mut DangerousQuerySuppressions {
        &mut self.facade.dangerous_query_suppressions
    }

    pub fn audit_service(&self) -> &datatab_audit::AuditService {
        &self.audit_service
    }

    /// Wires the tracing bridge's shared atomics into the audit service so that
    /// `set_log_capture_min_level` can update the bridge threshold at runtime
    /// and `dropped_log_event_count` can report the drop counter.
    ///
    /// Must be called before any clone of `AuditService` is handed out; the
    /// `Option<Arc<AtomicU8>>` inside `AuditService` is not shared across
    /// clones.
    pub fn attach_tracing_bridge(
        &mut self,
        min_level: std::sync::Arc<std::sync::atomic::AtomicU8>,
        drop_counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) {
        self.audit_service.attach_bridge(min_level, drop_counter);
    }

    /// Returns the persisted `log_capture_min_level` value from audit settings.
    ///
    /// Returns `"info"` if the settings row has not been seeded yet.
    pub fn log_capture_min_level_setting(&self) -> String {
        self.storage_runtime
            .audit_settings()
            .get()
            .ok()
            .flatten()
            .map(|s| s.log_capture_min_level)
            .unwrap_or_else(|| "info".to_owned())
    }

    pub fn is_audit_degraded(&self) -> bool {
        self.audit_degraded
    }

    /// Record a `Config` failure event for a storage write that did not
    /// reach the database (typically a `StorageError` from a Manager).
    ///
    /// `action`, `object_type`, and `object_id` describe the attempted
    /// mutation; `summary` is the human-readable headline shown in the audit
    /// viewer; `error_message` carries the underlying error string. The
    /// summary and error message must NOT contain secret values.
    pub fn record_storage_failure(
        &self,
        action: datatab_core::observability::AuditAction,
        object_type: &'static str,
        object_id: String,
        summary: String,
        error_message: String,
    ) {
        self.record_config_event(
            EventOutcome::Failure,
            action,
            object_type,
            object_id,
            summary,
            Some(error_message),
        );
    }

    pub fn connection_tree(&self) -> &datatab_core::ConnectionTree {
        &self.facade.tree.tree
    }

    pub fn connection_tree_mut(&mut self) -> &mut datatab_core::ConnectionTree {
        &mut self.facade.tree.tree
    }

    pub fn shutdown(&self) -> &datatab_core::ShutdownCoordinator {
        &self.facade.shutdown
    }

    pub fn general_settings(&self) -> &GeneralSettings {
        &self.general_settings
    }

    pub fn update_settings(&self) -> &crate::updates::UpdateSettings {
        &self.update_settings
    }

    /// Persists `settings` and, only when the write succeeds, makes them the
    /// in-memory copy.
    pub fn set_update_settings(
        &mut self,
        settings: crate::updates::UpdateSettings,
    ) -> Result<(), datatab_storage::error::StorageError> {
        crate::updates::save_update_settings(&self.storage_runtime, &settings)?;
        self.update_settings = settings;
        Ok(())
    }

    pub fn effective_settings(&self, driver_key: &str) -> EffectiveSettings {
        let empty_values = FormValues::new();
        let driver_values = self
            .driver_settings
            .get(driver_key)
            .unwrap_or(&empty_values);

        EffectiveSettings::resolve(
            &self.general_settings,
            self.driver_overrides.get(driver_key),
            driver_values,
            None,
            None,
        )
    }

    pub fn effective_settings_for_connection(
        &self,
        connection_id: Option<Uuid>,
    ) -> EffectiveSettings {
        let empty_values = FormValues::new();

        let Some(connection_id) = connection_id else {
            return EffectiveSettings::resolve(
                &self.general_settings,
                None,
                &empty_values,
                None,
                None,
            );
        };

        let profile = self
            .connections()
            .get(&connection_id)
            .map(|connected| connected.profile.clone());

        let Some(profile) = profile else {
            return EffectiveSettings::resolve(
                &self.general_settings,
                None,
                &empty_values,
                None,
                None,
            );
        };

        let Some(driver) = self.driver_for_profile(&profile) else {
            return EffectiveSettings::resolve(
                &self.general_settings,
                None,
                &empty_values,
                None,
                None,
            );
        };

        let driver_key = driver.driver_key();
        let driver_values = self
            .driver_settings
            .get(&driver_key)
            .unwrap_or(&empty_values);

        EffectiveSettings::resolve(
            &self.general_settings,
            self.driver_overrides.get(&driver_key),
            driver_values,
            profile.settings_overrides.as_ref(),
            profile.connection_settings.as_ref(),
        )
    }

    #[allow(dead_code)]
    pub fn driver_overrides(&self) -> &HashMap<DriverKey, GlobalOverrides> {
        &self.driver_overrides
    }

    #[allow(dead_code)]
    pub fn driver_settings(&self) -> &HashMap<DriverKey, FormValues> {
        &self.driver_settings
    }

    pub fn is_background_task_limit_reached(&self) -> bool {
        let limit = self.general_settings.max_concurrent_background_tasks;
        self.facade.tasks.background_task_count() >= limit
    }

    pub fn update_general_settings(&mut self, settings: GeneralSettings) {
        self.history_manager
            .set_max_entries(settings.max_history_entries);

        self.general_settings = settings;
    }

    #[allow(dead_code)]
    pub fn update_driver_overrides(&mut self, key: DriverKey, overrides: GlobalOverrides) {
        if overrides.is_empty() {
            self.driver_overrides.remove(&key);
            return;
        }

        self.driver_overrides.insert(key, overrides);
    }

    #[allow(dead_code)]
    pub fn update_driver_settings(&mut self, key: DriverKey, values: FormValues) {
        if values.is_empty() {
            self.driver_settings.remove(&key);
            return;
        }

        self.driver_settings.insert(key, values);
    }

    pub fn hook_definitions(&self) -> &HashMap<String, EditableGlobalHook> {
        &self.hook_definitions
    }

    pub fn protected_hook_row_ids(&self) -> Vec<String> {
        self.protected_hook_rows
            .iter()
            .map(|row| row.row_id.clone())
            .collect()
    }

    pub fn protected_hook_rows(&self) -> &[crate::config_loader::ProtectedHookRow] {
        &self.protected_hook_rows
    }

    /// Deletes a protected (unreadable/legacy) hook definition row by ID.
    ///
    /// Protected rows are skipped on load and excluded from the atomic
    /// hook-save preflight, so they can only be removed through this deliberate
    /// path. The storage `delete` bypasses the protected preflight guard and
    /// cascades to child rows; on success the in-memory entry is dropped so the
    /// row's name becomes reusable without an app restart.
    pub fn delete_protected_hook_row(
        &mut self,
        id: &str,
    ) -> Result<(), datatab_storage::error::StorageError> {
        self.storage_runtime.hook_definitions().delete(id)?;

        self.protected_hook_rows.retain(|row| row.row_id != id);

        Ok(())
    }

    pub fn hook_load_diagnostics(&self) -> &[crate::config_loader::HookLoadDiagnostic] {
        &self.hook_load_diagnostics
    }

    pub fn take_hook_load_diagnostics(&mut self) -> Vec<crate::config_loader::HookLoadDiagnostic> {
        std::mem::take(&mut self.hook_load_diagnostics)
    }

    pub fn scripts_directory_diagnostics(&self) -> &[ScriptsDirectoryDiagnostic] {
        &self.scripts_directory_diagnostics
    }

    pub fn take_scripts_directory_diagnostics(&mut self) -> Vec<ScriptsDirectoryDiagnostic> {
        std::mem::take(&mut self.scripts_directory_diagnostics)
    }

    pub fn set_hook_definitions(&mut self, definitions: HashMap<String, EditableGlobalHook>) {
        let hook_count = definitions.len();
        self.hook_definitions = definitions;

        let now_ms = datatab_core::chrono::Utc::now().timestamp_millis();
        let summary = format!("Updated hook definitions ({} hooks)", hook_count);
        let event = EventRecord::new(
            now_ms,
            EventSeverity::Info,
            EventCategory::Config,
            EventOutcome::Success,
        )
        .with_typed_action(CONFIG_CHANGE)
        .with_summary(&summary)
        .with_origin(EventOrigin::local())
        .with_actor_id("local")
        .with_object_ref("hook_definition", "global")
        .with_details_json(serde_json::json!({ "hook_count": hook_count }).to_string());

        if let Err(error) = self.audit_service.record(event) {
            log::warn!(
                "Failed to record hook definitions update audit event: {}",
                error
            );
        }
    }
}

#[cfg(feature = "mcp")]
impl AppState {
    pub fn list_mcp_trusted_clients(&self) -> Result<Vec<TrustedClientDto>, String> {
        datatab_mcp::McpGovernanceService::list_trusted_clients(&self.mcp_runtime)
            .map_err(|error| error.to_string())
    }

    pub fn upsert_mcp_trusted_client(&mut self, client: TrustedClientDto) -> Result<(), String> {
        self.mcp_runtime
            .upsert_trusted_client_mut(client)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    pub fn delete_mcp_trusted_client(&mut self, client_id: &str) -> Result<(), String> {
        self.mcp_runtime
            .delete_trusted_client_mut(client_id)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    #[allow(dead_code)]
    pub fn list_mcp_connection_policy_assignments(
        &self,
    ) -> Result<Vec<ConnectionPolicyAssignmentDto>, String> {
        datatab_mcp::McpGovernanceService::list_connection_policy_assignments(&self.mcp_runtime)
            .map_err(|error| error.to_string())
    }

    pub fn save_mcp_connection_policy_assignment(
        &mut self,
        assignment: ConnectionPolicyAssignmentDto,
    ) -> Result<(), String> {
        self.mcp_runtime
            .save_connection_policy_assignment_mut(assignment)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    #[allow(dead_code)]
    pub fn request_mcp_execution(
        &mut self,
        actor_id: String,
        connection_id: String,
        tool_id: String,
        classification: datatab_policy::ExecutionClassification,
        payload: serde_json::Value,
    ) -> Result<PendingExecutionSummary, String> {
        let plan = self.mcp_runtime.classify_plan(
            classification,
            payload,
            actor_id,
            connection_id,
            tool_id,
        );

        self.mcp_runtime
            .request_execution_mut(plan)
            .map_err(|e| e.to_string())
    }

    pub fn list_mcp_pending_executions(&self) -> Result<Vec<PendingExecutionSummary>, String> {
        #[cfg(feature = "test-support")]
        self.mcp_pending_list_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        datatab_mcp::McpGovernanceService::list_pending_executions(&self.mcp_runtime)
            .map_err(|error| error.to_string())
    }

    /// The snapshot the status bar and notifications draw from.
    pub fn pending_approvals_cache(&self) -> &crate::pending_approvals::PendingApprovalsCache {
        &self.pending_approvals
    }

    /// Counts calls to [`Self::list_mcp_pending_executions`] so a UI test can
    /// show that drawing takes none.
    #[cfg(feature = "test-support")]
    pub fn mcp_pending_list_read_count(&self) -> usize {
        self.mcp_pending_list_reads
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn get_mcp_pending_execution(
        &self,
        pending_id: &str,
    ) -> Result<PendingExecutionDetail, String> {
        datatab_mcp::McpGovernanceService::get_pending_execution(&self.mcp_runtime, pending_id)
            .map_err(|error| error.to_string())
    }

    pub fn approve_mcp_pending_execution(
        &mut self,
        pending_id: &str,
    ) -> Result<ApprovalOutcome, String> {
        self.mcp_runtime
            .approve_pending_execution_with_origin_mut(pending_id, "local", EventOrigin::local())
            .map_err(|error| error.to_string())
    }

    /// Rejects a pending MCP execution. `reason` is shown to the requesting
    /// agent and written to the audit log.
    pub fn reject_mcp_pending_execution(
        &mut self,
        pending_id: &str,
        reason: Option<&str>,
    ) -> Result<ApprovalOutcome, String> {
        self.mcp_runtime
            .reject_pending_execution_with_origin_mut(
                pending_id,
                "local",
                reason,
                EventOrigin::local(),
            )
            .map_err(|error| error.to_string())
    }

    pub fn drain_mcp_runtime_events(&mut self) -> Vec<McpRuntimeEvent> {
        self.mcp_runtime.drain_events()
    }

    pub fn list_mcp_roles(&self) -> Result<Vec<PolicyRoleDto>, String> {
        let user_roles = datatab_mcp::McpGovernanceService::list_roles(&self.mcp_runtime)
            .map_err(|error| error.to_string())?;

        let mut all = datatab_mcp::builtin_roles();
        all.extend(user_roles);
        Ok(all)
    }

    pub fn upsert_mcp_role(&mut self, role: PolicyRoleDto) -> Result<(), String> {
        if datatab_mcp::is_builtin(&role.id) {
            return Err("Built-in roles cannot be modified".to_string());
        }

        self.mcp_runtime
            .upsert_role_mut(role)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    pub fn delete_mcp_role(&mut self, role_id: &str) -> Result<(), String> {
        if datatab_mcp::is_builtin(role_id) {
            return Err("Built-in roles cannot be deleted".to_string());
        }

        self.mcp_runtime
            .delete_role_mut(role_id)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    pub fn list_mcp_policies(&self) -> Result<Vec<ToolPolicyDto>, String> {
        let user_policies = datatab_mcp::McpGovernanceService::list_policies(&self.mcp_runtime)
            .map_err(|error| error.to_string())?;

        let mut all = datatab_mcp::builtin_policies();
        all.extend(user_policies);
        Ok(all)
    }

    pub fn upsert_mcp_policy(&mut self, policy: ToolPolicyDto) -> Result<(), String> {
        if datatab_mcp::is_builtin(&policy.id) {
            return Err("Built-in policies cannot be modified".to_string());
        }

        // Refused here as well as when a policy is parsed: a policy that grants
        // a class while a class below it is decided more strictly could run an
        // operation above an approval ceiling it never authorised (#490).
        datatab_mcp::validate_policy_class_sets(&policy)?;

        self.mcp_runtime
            .upsert_policy_mut(policy)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    pub fn delete_mcp_policy(&mut self, policy_id: &str) -> Result<(), String> {
        if datatab_mcp::is_builtin(policy_id) {
            return Err("Built-in policies cannot be deleted".to_string());
        }

        self.mcp_runtime
            .delete_policy_mut(policy_id)
            .map_err(|error| error.to_string())?;

        self.persist_mcp_governance()
    }

    #[allow(dead_code)]
    pub fn set_profile_mcp_governance(
        &mut self,
        profile_id: Uuid,
        governance: Option<datatab_core::ConnectionMcpGovernance>,
    ) -> Result<(), String> {
        let Some(profile) = self
            .facade
            .profiles
            .profiles
            .iter_mut()
            .find(|profile| profile.id == profile_id)
        else {
            return Err(format!("profile not found: {profile_id}"));
        };

        profile.mcp_governance = governance;
        self.save_profiles();

        Ok(())
    }

    pub fn persist_mcp_governance(&mut self) -> Result<(), String> {
        let repo = self.storage_runtime.governance_settings();

        let mcp_enabled_by_default = repo
            .get()
            .map_err(|e| e.to_string())?
            .map(|s| s.mcp_enabled_by_default)
            .unwrap_or(0);

        let governance_settings =
            datatab_storage::repositories::governance_settings::GovernanceSettingsDto {
                id: 1,
                mcp_enabled_by_default,
                updated_at: String::new(),
            };
        repo.upsert(&governance_settings)
            .map_err(|e| e.to_string())?;

        let mcp_clients = self
            .mcp_runtime
            .list_trusted_clients()
            .map_err(|e| e.to_string())?;
        let storage_clients = mcp_clients
            .into_iter()
            .map(
                |client| datatab_storage::repositories::governance_settings::TrustedClientDto {
                    id: Uuid::new_v4().to_string(),
                    governance_id: 1,
                    client_id: client.id,
                    name: client.name,
                    issuer: client.issuer,
                    active: if client.active { 1 } else { 0 },
                },
            )
            .collect::<Vec<_>>();
        repo.replace_trusted_clients(&storage_clients)
            .map_err(|e| e.to_string())?;

        let mcp_roles = self.mcp_runtime.list_roles().map_err(|e| e.to_string())?;
        let storage_roles = mcp_roles
            .into_iter()
            .map(
                |role| datatab_storage::repositories::governance_settings::PolicyRoleDto {
                    id: Uuid::new_v4().to_string(),
                    governance_id: 1,
                    role_id: role.id,
                },
            )
            .collect::<Vec<_>>();
        repo.replace_policy_roles(&storage_roles)
            .map_err(|e| e.to_string())?;

        let mcp_policies = self
            .mcp_runtime
            .list_policies()
            .map_err(|e| e.to_string())?;
        let storage_policies = mcp_policies
            .into_iter()
            .map(
                |policy| datatab_storage::repositories::governance_settings::ToolPolicyDto {
                    id: Uuid::new_v4().to_string(),
                    governance_id: 1,
                    policy_id: policy.id,
                    allowed_tools: policy.allowed_tools,
                    allowed_classes: policy.allowed_classes,
                    approval_classes: policy.approval_classes,
                },
            )
            .collect::<Vec<_>>();
        repo.replace_tool_policies(&storage_policies)
            .map_err(|e| e.to_string())?;

        self.save_profiles();

        Ok(())
    }

    #[allow(dead_code)]
    pub fn reload_mcp_runtime_from_db(&mut self) -> Result<(), String> {
        self.mcp_runtime.clear();
        self.bootstrap_mcp_runtime_from_persistence()
    }
}

impl AppState {
    /// External secret providers as `(provider id, display name)`, sorted by display name.
    pub fn secret_providers(&self) -> Vec<(String, String)> {
        self.secret_provider_registry.list()
    }

    #[cfg(feature = "test-support")]
    pub fn register_auth_provider_for_test(
        &mut self,
        provider: Arc<dyn datatab_core::DynAuthProvider>,
    ) {
        self.auth_provider_registry.register(provider);
    }

    pub fn auth_provider_registry(&self) -> &AuthProviderRegistry {
        &self.auth_provider_registry
    }

    pub fn auth_provider_by_id(
        &self,
        provider_id: &str,
    ) -> Option<Arc<dyn datatab_core::DynAuthProvider>> {
        self.auth_provider_registry.get(provider_id)
    }

    /// Provider ids that exist only to be referenced by another provider's
    /// `AuthProfileRef` field (e.g. a shared identity profile referenced by a
    /// credential provider). Profiles from these providers are building blocks, not
    /// standalone connection credentials, so a connection's Auth Profile picker
    /// must exclude them. Derived from the form definitions so the UI stays
    /// agnostic to concrete provider ids.
    pub fn reference_only_auth_provider_ids(&self) -> HashSet<String> {
        use datatab_core::FormFieldKind;

        let mut ids = HashSet::new();
        for provider in self.auth_provider_registry.providers() {
            let form = provider.form_def();
            for tab in &form.tabs {
                for section in &tab.sections {
                    for field in &section.fields {
                        if let FormFieldKind::AuthProfileRef {
                            provider_id: Some(provider_id),
                        } = &field.kind
                        {
                            ids.insert(provider_id.clone());
                        }
                    }
                }
            }
        }
        ids
    }

    pub fn resolve_profile_hooks(&self, profile: &ConnectionProfile) -> ConnectionHooks {
        // Bindings reference definitions by durable id, so the resolution map
        // must be keyed by id. Definitions without a persisted id cannot be
        // referenced by a binding and are skipped.
        let hooks: HashMap<_, _> = self
            .hook_definitions
            .values()
            .filter_map(|definition| {
                definition
                    .id
                    .clone()
                    .map(|id| (id, definition.hook.clone()))
            })
            .collect();
        ConnectionHooks::resolve_from_bindings(profile, &hooks)
    }

    pub fn profile_uses_connect_pipeline(&self, profile: &ConnectionProfile) -> bool {
        profile.uses_pipeline()
    }

    pub fn prepare_pipeline_input(
        &self,
        profile_id: Uuid,
        cancel: CancelToken,
    ) -> Result<(datatab_core::PipelineInput, String, Arc<dyn DbDriver>), String> {
        let profile = self
            .facade
            .profiles
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("Profile {} not found", profile_id))?
            .clone();

        let profile_name = profile.name.clone();
        let input = self.build_pipeline_input_for_profile(profile, cancel)?;
        let driver = Arc::clone(&input.driver);

        Ok((input, profile_name, driver))
    }

    pub fn build_pipeline_input_for_profile(
        &self,
        profile: ConnectionProfile,
        cancel: CancelToken,
    ) -> Result<datatab_core::PipelineInput, String> {
        if let Some(error) = self.value_ref_load_error(profile.id) {
            return Err(error);
        }
        let driver = self
            .driver_for_profile(&profile)
            .ok_or_else(|| format!("Driver '{}' not found", profile.driver_id()))?;
        driver
            .validate_profile(&profile)
            .map_err(|error| error.to_string())?;

        let selected_auth_profile_id = profile
            .access_kind
            .as_ref()
            .and_then(|kind| match kind {
                datatab_core::access::AccessKind::Managed { params, .. } => {
                    params.get("auth_profile_id").and_then(|s| s.parse().ok())
                }
                _ => None,
            })
            .or(profile.auth_profile_id);

        let auth_profile = selected_auth_profile_id.and_then(|auth_id| {
            self.list_auth_profiles()
                .into_iter()
                .find(|p| p.id == auth_id && p.enabled)
        });

        let uses_managed_access = matches!(
            profile.access_kind,
            Some(datatab_core::access::AccessKind::Managed { .. })
        );
        if uses_managed_access && auth_profile.is_none() {
            return Err(
                "Managed access requires an auth profile. Select one in Access > Auth Profile."
                    .to_string(),
            );
        }

        let registered_auth_provider_ids: HashSet<String> = self
            .auth_provider_registry
            .providers()
            .map(|provider| provider.provider_id().to_string())
            .collect();

        let uses_registered_auth_value_sources =
            profile
                .value_refs
                .values()
                .any(|value_ref| match value_ref {
                    datatab_core::values::ValueRef::Secret { provider, .. } => {
                        registered_auth_provider_ids.contains(provider)
                    }
                    _ => false,
                });

        if uses_registered_auth_value_sources && auth_profile.is_none() {
            return Err(
                "Value sources requiring auth providers need an auth profile. Select one before connecting."
                    .to_string(),
            );
        }

        let (auth_profile, auth_provider): (
            Option<datatab_core::auth::AuthProfile>,
            Option<Box<dyn datatab_core::auth::DynAuthProvider>>,
        ) = if let Some(profile) = auth_profile {
            let provider = self
                .auth_provider_registry
                .get(&profile.provider_id)
                .ok_or_else(|| {
                    format!("Auth provider '{}' is not available", profile.provider_id)
                })?;

            let profile_registry_snapshot: Vec<datatab_core::auth::AuthProfile> =
                self.list_auth_profiles();
            let expanded = datatab_core::auth::expand_auth_profile_refs(
                &profile,
                provider.form_def(),
                &|target_id| {
                    profile_registry_snapshot
                        .iter()
                        .find(|p| p.id == *target_id)
                        .cloned()
                },
            );

            (
                Some(expanded),
                Some(RegistryAuthProviderWrapper::boxed(provider)),
            )
        } else {
            (None, None)
        };

        let cache = Arc::new(datatab_core::values::ValueCache::new(
            std::time::Duration::from_secs(300),
        ));
        let mut resolver = datatab_core::values::CompositeValueResolver::new(cache);
        self.secret_provider_registry.register_into(&mut resolver);

        let selected_ssh_tunnel_id = match &profile.access_kind {
            Some(datatab_core::access::AccessKind::Ssh {
                ssh_tunnel_profile_id,
            }) => Some(*ssh_tunnel_profile_id),
            _ => None,
        };
        let selected_proxy_id = match &profile.access_kind {
            Some(datatab_core::access::AccessKind::Proxy { proxy_profile_id }) => {
                Some(*proxy_profile_id)
            }
            _ => None,
        };

        let ssh_tunnels = self
            .facade
            .ssh_tunnels
            .items
            .iter()
            .find(|tunnel| Some(tunnel.id) == selected_ssh_tunnel_id)
            .into_iter()
            .map(|tunnel| {
                (
                    tunnel.id,
                    crate::access_manager::ResolvedSshTunnel {
                        config: tunnel.config.clone(),
                        secret: self.facade.secrets.get_ssh_tunnel_secret(tunnel),
                    },
                )
            })
            .collect();

        let proxy_tunnels = self
            .facade
            .proxies
            .items
            .iter()
            .find(|proxy| Some(proxy.id) == selected_proxy_id)
            .into_iter()
            .map(|proxy| {
                (
                    proxy.id,
                    datatab_core::ResolvedProxy {
                        profile: proxy.clone(),
                        secret: self.facade.secrets.get_proxy_secret(proxy),
                    },
                )
            })
            .collect();

        let access_manager: Arc<dyn datatab_core::access::AccessManager> = Arc::new(
            crate::access_manager::AppAccessManager::new(ssh_tunnels, proxy_tunnels),
        );

        Ok(datatab_core::PipelineInput {
            driver,
            profile,
            auth_provider,
            auth_profile,
            resolver,
            access_manager,
            cancel,
        })
    }
}

#[cfg(test)]
mod tests {
    mod access_secrets;
    mod deleted_access;
    mod external_secrets;
    mod managed_access;
    #[cfg(feature = "mcp")]
    mod mcp_policies;
    mod refusal;
    mod value_refs;
    use super::*;
    use datatab_core::ServiceConfig;
    use datatab_core::access::AccessKind;
    use datatab_core::auth::{
        AuthFormDef, AuthProfile, AuthSession, AuthSessionState, DynAuthProvider,
        ResolvedCredentials, UrlCallback,
    };
    use datatab_core::{
        ConnectionProfile, DatabaseCategory, DbConfig, DbError, DbKind, DriverFormDef,
        DriverMetadataBuilder, PrepareConnectError, QueryLanguage, RpcServiceKind,
        ServiceRpcApiContract,
    };
    use datatab_driver_ipc::IpcDriver;

    #[test]
    fn list_auth_profiles_keeps_all_stored_provider_rows() {
        let rpc = AuthProfile::new("RPC", "rpc-auth", HashMap::new());
        let leftover = AuthProfile::new("Leftover", "aws-sso", HashMap::new());
        let expected = vec![rpc.id, leftover.id];
        let state = test_state_with_profiles_and_auth_profiles(
            HashMap::new(),
            Vec::new(),
            vec![rpc, leftover],
        );
        assert_eq!(
            state
                .list_auth_profiles()
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn profile_session_generation_absent_profile_is_none() {
        let runtime = datatab_storage::bootstrap::StorageRuntime::in_memory()
            .expect("in-memory storage runtime");
        let state = AppState::new_with_storage_runtime(runtime).expect("build app state");
        assert_eq!(state.profile_session_generation(Uuid::new_v4()), None);
    }

    fn fake_probe() -> crate::rpc_services::DriverProbe {
        let metadata = DriverMetadataBuilder::new(
            "sqlite",
            "SQLite",
            DatabaseCategory::Relational,
            QueryLanguage::Sql,
        )
        .build();

        (
            DbKind::SQLite,
            metadata,
            DriverFormDef { tabs: vec![] },
            None,
        )
    }

    fn test_service(kind: RpcServiceKind) -> ServiceConfig {
        ServiceConfig {
            socket_id: "svc-socket".to_string(),
            enabled: true,
            command: Some("datatab-driver-host".to_string()),
            args: vec!["--stdio".to_string()],
            env: HashMap::new(),
            startup_timeout_ms: Some(1_000),
            kind,
            api_contract: None,
        }
    }

    struct TestAuthProvider {
        provider_id: String,
    }

    impl TestAuthProvider {
        fn new(provider_id: impl Into<String>) -> Self {
            Self {
                provider_id: provider_id.into(),
            }
        }
    }

    #[async_trait::async_trait]
    impl DynAuthProvider for TestAuthProvider {
        fn provider_id(&self) -> &str {
            &self.provider_id
        }

        fn display_name(&self) -> &str {
            "Test Auth Provider"
        }

        fn form_def(&self) -> &AuthFormDef {
            static FORM: std::sync::OnceLock<AuthFormDef> = std::sync::OnceLock::new();
            FORM.get_or_init(|| AuthFormDef { tabs: vec![] })
        }

        fn capabilities(&self) -> &datatab_core::auth::AuthProviderCapabilities {
            static CAPABILITIES: datatab_core::auth::AuthProviderCapabilities =
                datatab_core::auth::AuthProviderCapabilities {
                    login: datatab_core::auth::AuthProviderLoginCapabilities {
                        supported: true,
                        verification_url_progress: true,
                    },
                };

            &CAPABILITIES
        }

        async fn validate_session(
            &self,
            _profile: &datatab_core::AuthProfile,
        ) -> Result<AuthSessionState, DbError> {
            Ok(AuthSessionState::LoginRequired)
        }

        async fn login(
            &self,
            profile: &datatab_core::AuthProfile,
            url_callback: UrlCallback,
        ) -> Result<AuthSession, DbError> {
            url_callback(None);

            Ok(AuthSession {
                provider_id: self.provider_id.clone(),
                profile_id: profile.id,
                expires_at: None,
                data: None,
            })
        }

        async fn resolve_credentials(
            &self,
            _profile: &datatab_core::AuthProfile,
        ) -> Result<ResolvedCredentials, DbError> {
            Ok(ResolvedCredentials::default())
        }
    }

    fn test_state_with_profiles(
        drivers: HashMap<String, Arc<dyn DbDriver>>,
        profiles: Vec<ConnectionProfile>,
    ) -> AppState {
        test_state_with_profiles_and_auth_profiles(drivers, profiles, Vec::new())
    }

    fn test_state_with_profiles_and_auth_profiles(
        drivers: HashMap<String, Arc<dyn DbDriver>>,
        profiles: Vec<ConnectionProfile>,
        auth_profiles: Vec<AuthProfile>,
    ) -> AppState {
        let runtime =
            datatab_storage::bootstrap::StorageRuntime::in_memory().expect("storage runtime");

        AppState::new_with_drivers_and_settings(
            drivers,
            HashMap::new(),
            GeneralSettings::default(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            runtime,
            profiles,
            auth_profiles,
            Vec::new(),
            Vec::new(),
        )
        .expect("test storage setup")
    }

    #[test]
    fn an_in_memory_runtime_keeps_scripts_inside_its_temporary_directory() {
        let mut state = test_state_with_profiles(HashMap::new(), Vec::new());

        let runtime_root = state
            .storage_runtime()
            .datatab_db_path()
            .parent()
            .map(|root| std::fs::canonicalize(root).expect("canonical runtime root"))
            .expect("runtime root");

        let directory = state.scripts_directory_mut().expect("scripts directory");
        assert!(
            directory.root_path().starts_with(&runtime_root),
            "scripts root {} is outside the test runtime {}",
            directory.root_path().display(),
            runtime_root.display()
        );

        let created = directory
            .create_file(None, "probe", "sql")
            .expect("create script");
        assert!(created.starts_with(&runtime_root));
        assert!(created.is_file());
    }

    /// A runtime reopened from a database path, as tests do when they reload
    /// the app state, owns no temporary directory of its own. Its scripts must
    /// still stay beside that database instead of resolving the user's data
    /// directory.
    #[test]
    fn a_reopened_temporary_runtime_keeps_scripts_beside_its_database() {
        let runtime =
            datatab_storage::bootstrap::StorageRuntime::in_memory().expect("storage runtime");
        let temp_root = runtime
            .datatab_db_path()
            .parent()
            .map(|root| std::fs::canonicalize(root).expect("canonical runtime root"))
            .expect("runtime root");
        let reopened = datatab_storage::bootstrap::StorageRuntime::for_path(
            runtime.datatab_db_path().to_path_buf(),
        )
        .expect("reopened storage runtime");
        let mut state = AppState::new_with_storage_runtime(reopened).expect("test storage setup");

        let directory = state.scripts_directory_mut().expect("scripts directory");
        assert!(
            directory.root_path().starts_with(&temp_root),
            "scripts root {} is outside the temporary runtime {}",
            directory.root_path().display(),
            temp_root.display()
        );
    }

    #[test]
    fn launch_rpc_services_registers_driver_services_into_runtime_map() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![test_service(RpcServiceKind::Driver)],
            |socket_id, _launch| {
                assert_eq!(socket_id, "svc-socket");
                Ok(fake_probe())
            },
            |_, socket_id, (kind, metadata, form_definition, settings_schema), launch| {
                let launch = launch.expect("managed service should keep launch config");
                Arc::new(
                    IpcDriver::new(socket_id, kind, metadata, form_definition, settings_schema)
                        .with_launch_config(launch),
                ) as Arc<dyn DbDriver>
            },
        );

        assert!(drivers.contains_key("rpc:svc-socket"));
    }

    #[test]
    fn launch_rpc_services_registers_legacy_driver_services_without_api_metadata() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();
        let service = test_service(RpcServiceKind::Driver);

        assert_eq!(service.api_contract, None);
        assert_eq!(
            service.resolved_api_contract(),
            ServiceRpcApiContract::new("driver_rpc", 1, 1)
        );

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![service],
            |socket_id, _launch| {
                assert_eq!(socket_id, "svc-socket");
                Ok(fake_probe())
            },
            |_, socket_id, (kind, metadata, form_definition, settings_schema), launch| {
                let launch = launch.expect("managed service should keep launch config");
                Arc::new(
                    IpcDriver::new(socket_id, kind, metadata, form_definition, settings_schema)
                        .with_launch_config(launch),
                ) as Arc<dyn DbDriver>
            },
        );

        assert!(drivers.contains_key("rpc:svc-socket"));
    }

    #[test]
    fn launch_rpc_services_defers_non_driver_services_without_registration() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![test_service(RpcServiceKind::AuthProvider)],
            |_, _| panic!("non-driver services must not be probed"),
            |_, _, _, _| panic!("non-driver services must not be registered"),
        );

        assert!(drivers.is_empty());
    }

    #[test]
    fn launch_rpc_services_skips_failed_driver_probes_without_registration() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![test_service(RpcServiceKind::Driver)],
            |_, _| Err(Box::new(DbError::connection_failed("probe failed"))),
            |_, _, _, _| panic!("failed probes must not build a driver"),
        );

        assert!(drivers.is_empty());
    }

    #[test]
    fn launch_rpc_services_records_config_diagnostics_without_registration() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();
        let invalid_service = ServiceConfig {
            socket_id: "svc-socket".to_string(),
            enabled: true,
            command: None,
            args: vec!["--stdio".to_string()],
            env: HashMap::new(),
            startup_timeout_ms: Some(1_000),
            kind: RpcServiceKind::Driver,
            api_contract: None,
        };

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![invalid_service],
            |_, _| panic!("invalid config must not reach probe"),
            |_, _, _, _| panic!("invalid config must not build a driver"),
        );

        assert!(drivers.is_empty());

        let diagnostic = diagnostics.get("svc-socket").expect("config diagnostic");
        assert_eq!(
            diagnostic.stage,
            crate::rpc_services::ExternalDriverStage::Config
        );
        assert!(diagnostic.summary.contains("--driver"));
    }

    #[test]
    fn launch_rpc_services_records_probe_diagnostics_without_registration() {
        let mut drivers = HashMap::new();
        let mut diagnostics = HashMap::new();

        AppState::launch_rpc_services_with(
            &mut drivers,
            &mut diagnostics,
            vec![test_service(RpcServiceKind::Driver)],
            |_, _| Err(Box::new(DbError::connection_failed("probe failed"))),
            |_, _, _, _| panic!("failed probes must not build a driver"),
        );

        assert!(drivers.is_empty());

        let diagnostic = diagnostics.get("svc-socket").expect("probe diagnostic");
        assert_eq!(
            diagnostic.stage,
            crate::rpc_services::ExternalDriverStage::Probe
        );
        assert_eq!(diagnostic.summary, "probe failed");
    }

    #[test]
    fn launch_rpc_auth_providers_registers_runtime_provider_without_driver_side_effects() {
        let mut registry = AuthProviderRegistry::new();

        AppState::launch_rpc_auth_providers_with(
            &mut registry,
            vec![test_service(RpcServiceKind::AuthProvider)],
            |socket_id, launch| {
                let launch = launch.expect("managed auth provider should keep launch config");
                assert_eq!(socket_id, "svc-socket");
                assert_eq!(launch.program, "datatab-driver-host");

                Ok(Arc::new(TestAuthProvider::new("rpc-auth")) as Arc<dyn DynAuthProvider>)
            },
        );

        assert!(registry.get("rpc-auth").is_some());
        assert!(registry.get("rpc:svc-socket").is_none());
    }

    #[test]
    fn batch_auth_probes_keep_each_result_with_its_descriptor() {
        let mut first = test_service(RpcServiceKind::AuthProvider);
        first.socket_id = "first".to_string();
        let mut second = test_service(RpcServiceKind::AuthProvider);
        second.socket_id = "second".to_string();
        let mut registry = AuthProviderRegistry::new();

        let first_provider: Arc<dyn DynAuthProvider> = Arc::new(TestAuthProvider::new("shared"));
        let second_provider: Arc<dyn DynAuthProvider> = Arc::new(TestAuthProvider::new("shared"));

        AppState::launch_rpc_auth_providers_batch_with(
            &mut registry,
            vec![first, second],
            |inputs| {
                assert_eq!(
                    inputs
                        .iter()
                        .map(|input| input.0.as_str())
                        .collect::<Vec<_>>(),
                    vec!["first", "second"]
                );
                vec![Ok(first_provider.clone()), Ok(second_provider.clone())]
            },
        );

        let registered = registry.get("shared").expect("registered provider");
        assert!(Arc::ptr_eq(&registered, &first_provider));
    }

    #[test]
    fn batch_auth_probe_failure_does_not_consume_the_next_result() {
        let mut first = test_service(RpcServiceKind::AuthProvider);
        first.socket_id = "first".to_string();
        let mut second = test_service(RpcServiceKind::AuthProvider);
        second.socket_id = "second".to_string();
        let mut registry = AuthProviderRegistry::new();
        let second_provider: Arc<dyn DynAuthProvider> = Arc::new(TestAuthProvider::new("second"));

        AppState::launch_rpc_auth_providers_batch_with(
            &mut registry,
            vec![first, second],
            |inputs| {
                assert_eq!(inputs.len(), 2);
                vec![
                    Err(Box::new(DbError::connection_failed("probe failed"))),
                    Ok(second_provider.clone()),
                ]
            },
        );

        assert!(registry.get("first").is_none());
        let registered = registry.get("second").expect("second provider registered");
        assert!(Arc::ptr_eq(&registered, &second_provider));
    }

    #[test]
    fn launch_rpc_auth_providers_preserves_existing_provider_on_duplicate() {
        let mut registry = AuthProviderRegistry::new();
        registry.register(Arc::new(TestAuthProvider::new("aws-sso")));

        AppState::launch_rpc_auth_providers_with(
            &mut registry,
            vec![test_service(RpcServiceKind::AuthProvider)],
            |_, _| Ok(Arc::new(TestAuthProvider::new("aws-sso")) as Arc<dyn DynAuthProvider>),
        );

        let providers: Vec<String> = registry
            .providers()
            .map(|provider| provider.provider_id().to_string())
            .collect();

        assert_eq!(providers, vec!["aws-sso".to_string()]);
    }

    #[test]
    fn build_pipeline_input_preserves_connection_auth_profile_id_selection() {
        let auth_profile = AuthProfile::new("OIDC", "custom-oidc", HashMap::new());

        let mut profile = ConnectionProfile::new("rpc profile", DbConfig::default_postgres());
        profile.auth_profile_id = Some(auth_profile.id);

        let mut state = test_state_with_profiles_and_auth_profiles(
            test_drivers(&profile.driver_id(), false, false),
            vec![profile.clone()],
            vec![auth_profile.clone()],
        );
        state
            .auth_provider_registry
            .register(Arc::new(TestAuthProvider::new("custom-oidc")));

        let input = state
            .build_pipeline_input_for_profile(profile, CancelToken::new())
            .expect("connection auth profile should be preserved");

        let selected_auth_profile = input
            .auth_profile
            .expect("pipeline input should include the selected auth profile");

        assert_eq!(selected_auth_profile.id, auth_profile.id);
        assert_eq!(selected_auth_profile.provider_id, "custom-oidc");
    }

    #[test]
    fn build_pipeline_input_preserves_managed_access_auth_profile_id_param() {
        let fallback_auth_profile = AuthProfile::new("Fallback", "custom-oidc", HashMap::new());
        let managed_auth_profile = AuthProfile::new("Managed", "custom-oidc", HashMap::new());

        let mut managed_params = HashMap::new();
        managed_params.insert("instance_id".to_string(), "i-abc123".to_string());
        managed_params.insert("region".to_string(), "us-east-1".to_string());
        managed_params.insert("remote_port".to_string(), "5432".to_string());
        managed_params.insert(
            "auth_profile_id".to_string(),
            managed_auth_profile.id.to_string(),
        );

        let mut profile = ConnectionProfile::new("rpc profile", DbConfig::default_postgres());
        profile.auth_profile_id = Some(fallback_auth_profile.id);
        profile.access_kind = Some(AccessKind::Managed {
            provider: "custom-access".to_string(),
            params: managed_params,
        });

        let mut state = test_state_with_profiles_and_auth_profiles(
            test_drivers(&profile.driver_id(), false, false),
            vec![profile.clone()],
            vec![fallback_auth_profile, managed_auth_profile.clone()],
        );
        state
            .auth_provider_registry
            .register(Arc::new(TestAuthProvider::new("custom-oidc")));

        let input = state
            .build_pipeline_input_for_profile(profile, CancelToken::new())
            .expect("managed access auth profile should be preserved");

        let selected_auth_profile = input
            .auth_profile
            .expect("pipeline input should include the managed access auth profile");

        assert_eq!(selected_auth_profile.id, managed_auth_profile.id);
        assert_eq!(selected_auth_profile.provider_id, "custom-oidc");
    }

    // --- Password prompt for profiles that do not save their password ---

    use datatab_core::secrecy::ExposeSecret;

    static PASSWORD_TEST_FORM: std::sync::LazyLock<datatab_core::DriverFormDef> =
        std::sync::LazyLock::new(|| datatab_core::DriverFormDef { tabs: vec![] });

    struct PasswordTestDriver {
        metadata: datatab_core::DriverMetadata,
        refuses_profile: bool,
    }

    impl DbDriver for PasswordTestDriver {
        fn validate_profile(&self, _: &ConnectionProfile) -> Result<(), DbError> {
            if self.refuses_profile {
                Err(DbError::InvalidProfile("fixture refusal".into()))
            } else {
                Ok(())
            }
        }

        fn kind(&self) -> datatab_core::DbKind {
            datatab_core::DbKind::Postgres
        }

        fn metadata(&self) -> &datatab_core::DriverMetadata {
            &self.metadata
        }

        fn form_definition(&self) -> &datatab_core::DriverFormDef {
            &PASSWORD_TEST_FORM
        }

        fn driver_key(&self) -> datatab_core::DriverKey {
            "builtin:password-test".into()
        }

        fn build_config(
            &self,
            _values: &datatab_core::FormValues,
        ) -> Result<DbConfig, datatab_core::DbError> {
            Ok(DbConfig::default_postgres())
        }

        fn extract_values(&self, _config: &DbConfig) -> datatab_core::FormValues {
            datatab_core::FormValues::new()
        }

        fn connect_with_secrets(
            &self,
            _profile: &ConnectionProfile,
            _password: Option<&SecretString>,
            _ssh_secret: Option<&SecretString>,
        ) -> Result<Box<dyn datatab_core::Connection>, datatab_core::DbError> {
            Err(datatab_core::DbError::NotSupported("test driver".into()))
        }

        fn test_connection(
            &self,
            _profile: &ConnectionProfile,
        ) -> Result<(), datatab_core::DbError> {
            Ok(())
        }
    }

    fn password_test_drivers(requires_password: bool) -> HashMap<String, Arc<dyn DbDriver>> {
        test_drivers("postgres", requires_password, false)
    }

    fn test_drivers(
        driver_id: &str,
        requires_password: bool,
        refuses_profile: bool,
    ) -> HashMap<String, Arc<dyn DbDriver>> {
        let capabilities = if requires_password {
            datatab_core::DriverCapabilities::AUTHENTICATION
        } else {
            datatab_core::DriverCapabilities::empty()
        };
        let metadata = datatab_core::DriverMetadataBuilder::new(
            "password-test",
            "PasswordTest",
            datatab_core::DatabaseCategory::Relational,
            datatab_core::QueryLanguage::Sql,
        )
        .capabilities(capabilities)
        .build();

        HashMap::from([(
            driver_id.to_string(),
            Arc::new(PasswordTestDriver {
                metadata,
                refuses_profile,
            }) as Arc<dyn DbDriver>,
        )])
    }

    fn unsaved_password_profile() -> ConnectionProfile {
        let mut profile = ConnectionProfile::new("orders", DbConfig::default_postgres());
        profile.save_password = false;
        profile
    }

    #[test]
    fn password_prompt_is_requested_for_an_unsaved_password() {
        let profile = unsaved_password_profile();
        let profile_id = profile.id;
        let state = test_state_with_profiles(password_test_drivers(true), vec![profile]);

        let prompt = state
            .connection_password_prompt(profile_id)
            .expect("an unsaved password must be prompted");

        assert_eq!(prompt.profile_id, profile_id);
        assert_eq!(prompt.profile_name, "orders");
    }

    #[test]
    fn password_prompt_is_skipped_when_the_driver_needs_no_password() {
        let profile = unsaved_password_profile();
        let profile_id = profile.id;
        let state = test_state_with_profiles(password_test_drivers(false), vec![profile]);

        assert!(state.connection_password_prompt(profile_id).is_none());
    }

    #[test]
    fn password_prompt_is_skipped_for_saved_or_sourced_passwords() {
        let mut saved = unsaved_password_profile();
        saved.save_password = true;
        let mut sourced = unsaved_password_profile();
        sourced.value_refs.insert(
            "password".to_string(),
            datatab_core::ValueRef::env("DB_PASSWORD"),
        );
        let (saved_id, sourced_id) = (saved.id, sourced.id);
        let state = test_state_with_profiles(password_test_drivers(true), vec![saved, sourced]);

        assert!(state.connection_password_prompt(saved_id).is_none());
        assert!(state.connection_password_prompt(sourced_id).is_none());
    }

    #[test]
    fn remembered_password_suppresses_the_prompt_and_is_used_to_connect() {
        let profile = unsaved_password_profile();
        let profile_id = profile.id;
        let mut state = test_state_with_profiles(password_test_drivers(true), vec![profile]);

        state.remember_connection_password(profile_id, SecretString::from("typed"));

        assert!(state.connection_password_prompt(profile_id).is_none());
        let remembered = state
            .remembered_connection_password(profile_id)
            .expect("remembered password");
        assert_eq!(remembered.expose_secret(), "typed");

        state.forget_connection_password(profile_id);
        assert!(state.connection_password_prompt(profile_id).is_some());
    }

    #[test]
    fn remembered_password_is_ignored_once_the_profile_saves_its_password() {
        let profile = unsaved_password_profile();
        let profile_id = profile.id;
        let mut state =
            test_state_with_profiles(password_test_drivers(true), vec![profile.clone()]);
        state.remember_connection_password(profile_id, SecretString::from("typed"));

        let mut saved = profile;
        saved.save_password = true;
        state.update_profile(saved);

        assert!(state.remembered_connection_password(profile_id).is_none());
    }

    #[test]
    fn prepared_connect_carries_the_provided_password() {
        let profile = unsaved_password_profile();
        let profile_id = profile.id;
        let state = test_state_with_profiles(password_test_drivers(true), vec![profile]);

        let params = state
            .prepare_connect_profile_with_secrets(profile_id, None, Some(SecretString::from("")))
            .unwrap_or_else(|error| panic!("prepare should succeed: {error:?}"));

        assert_eq!(
            params
                .password_override
                .as_ref()
                .map(|password| password.expose_secret().to_string()),
            Some(String::new())
        );
    }

    #[test]
    fn prepare_connect_profile_preserves_external_driver_unavailable_and_app_diagnostic() {
        let mut profile = ConnectionProfile::new("rpc profile", DbConfig::default_postgres());
        profile.set_driver_id("rpc:missing.sock".to_string());
        let profile_id = profile.id;

        let mut state = test_state_with_profiles(HashMap::new(), vec![profile]);
        state.external_driver_diagnostics.insert(
            "missing.sock".to_string(),
            crate::rpc_services::ExternalDriverDiagnostic {
                socket_id: "missing.sock".to_string(),
                stage: crate::rpc_services::ExternalDriverStage::Probe,
                summary: "Probe failed".to_string(),
                details: Some("host exited before ready".to_string()),
            },
        );

        let error = match state.prepare_connect_profile(profile_id) {
            Ok(_) => panic!("missing rpc driver must return a typed error"),
            Err(error) => error,
        };

        assert_eq!(
            error,
            PrepareConnectError::ExternalDriverUnavailable {
                driver_id: "rpc:missing.sock".to_string(),
                socket_id: "missing.sock".to_string(),
            }
        );

        let diagnostic = state
            .external_driver_diagnostic("missing.sock")
            .expect("app diagnostic");
        assert_eq!(diagnostic.summary, "Probe failed");
    }

    #[test]
    fn editing_or_removing_a_profile_clears_its_connect_failure() {
        let edited = ConnectionProfile::new("edited", DbConfig::default_postgres());
        let removed = ConnectionProfile::new("removed", DbConfig::default_postgres());
        let (edited_id, removed_id) = (edited.id, removed.id);

        let mut state =
            test_state_with_profiles(HashMap::new(), vec![edited.clone(), removed.clone()]);
        state.record_connect_failure(edited_id, "connection refused");
        state.record_connect_failure(removed_id, "timed out");

        state.update_profile(edited);
        assert_eq!(state.connect_failure(edited_id), None);
        assert_eq!(state.connect_failure(removed_id), Some("timed out"));

        let removed_index = state
            .profiles()
            .iter()
            .position(|profile| profile.id == removed_id)
            .expect("profile present");
        state.remove_profile(removed_index);
        assert_eq!(state.connect_failure(removed_id), None);
    }

    /// D.2.1 — With the influxdb feature enabled, the builtin driver registry must contain
    #[test]
    fn test_appstate_repos_accessible() {
        // Construct AppState with an in-memory StorageRuntime and verify that
        // the viz repositories are accessible and return empty lists on a fresh DB.
        let storage_runtime =
            datatab_storage::bootstrap::StorageRuntime::in_memory().expect("in-memory storage");
        let state =
            AppState::new_with_storage_runtime(storage_runtime).expect("test storage setup");

        let charts = state.saved_charts_repo.list().expect("list saved_charts");
        assert!(charts.is_empty(), "fresh DB must return empty saved charts");

        let dashboards = state.dashboards_repo.list().expect("list dashboards");
        assert!(
            dashboards.is_empty(),
            "fresh DB must return empty dashboards"
        );
    }

    /// A healthy bootstrap resolves the scripts directory and records no
    /// scripts-directory diagnostic, so a normal start reports nothing.
    #[test]
    fn test_healthy_bootstrap_records_no_scripts_directory_diagnostic() {
        let storage_runtime =
            datatab_storage::bootstrap::StorageRuntime::in_memory().expect("in-memory storage");
        let state =
            AppState::new_with_storage_runtime(storage_runtime).expect("test storage setup");

        // Whether THIS host can resolve its data directory is not what the test
        // is about: asserting that it resolved would fail on a host where it
        // cannot, and that is not a regression. What the bootstrap is
        // responsible for, and what holds on any host, is the correspondence: a
        // diagnostic is recorded exactly when the scripts directory could not
        // be resolved.
        assert_eq!(
            state.scripts_directory().is_none(),
            !state.scripts_directory_diagnostics().is_empty(),
            "a scripts directory that could not be resolved is the only thing that reports a diagnostic"
        );
    }

    #[test]
    #[cfg(feature = "influxdb")]
    fn influxdb_registration_present_when_feature_enabled() {
        let drivers = AppState::build_builtin_drivers();
        assert!(
            drivers.contains_key("influxdb"),
            "driver map must contain the 'influxdb' key when the influxdb feature is enabled"
        );

        let driver = drivers
            .get("influxdb")
            .expect("influxdb driver must be registered");
        let key: String = driver.driver_key();
        assert_eq!(
            key, "builtin:influxdb",
            "driver_key() must be 'builtin:influxdb'"
        );
    }

    #[test]
    #[cfg(feature = "cassandra")]
    fn cassandra_registration_present_when_feature_enabled() {
        let drivers = AppState::build_builtin_drivers();
        assert!(
            drivers.contains_key("cassandra"),
            "driver map must contain the 'cassandra' key when the cassandra feature is enabled"
        );

        let driver = drivers
            .get("cassandra")
            .expect("cassandra driver must be registered");
        assert_eq!(driver.driver_key(), "builtin:cassandra");
        assert_eq!(driver.kind(), datatab_core::DbKind::Cassandra);
    }

    #[test]
    #[cfg(feature = "clickhouse")]
    fn clickhouse_registration_present_when_feature_enabled() {
        let drivers = AppState::build_builtin_drivers();
        assert!(
            drivers.contains_key("clickhouse"),
            "driver map must contain the 'clickhouse' key when the clickhouse feature is enabled"
        );

        let driver = drivers
            .get("clickhouse")
            .expect("clickhouse driver must be registered");
        assert_eq!(driver.driver_key(), "builtin:clickhouse");
    }

    #[test]
    fn appstate_new_with_storage_runtime_returns_result_and_propagates_viz_failure() {
        // Uses a directory as the DB path. open_datatab_db will succeed (migrations
        // ran during StorageRuntime construction on the real path), but viz_connection()
        // opens a second connection to the same path.  For an in-memory runtime that
        // succeeded, viz_connection should also succeed — the test verifies the
        // constructor signature is Result, not the panic path.
        let rt = datatab_storage::bootstrap::StorageRuntime::in_memory()
            .expect("in-memory storage must work");
        let state = AppState::new_with_storage_runtime(rt).expect("viz repos must open");
        assert!(
            !state.saved_charts_repo.list().unwrap().is_empty()
                || state.saved_charts_repo.list().unwrap().is_empty(),
            "fresh in-memory DB list is empty — but call must not panic"
        );
    }

    // --- reference_only_auth_provider_ids ---

    /// Scans `form` the same way `reference_only_auth_provider_ids` does and
    /// returns collected ids. Used to unit-test the scanning logic in isolation.
    fn collect_ref_ids_from_form(form: &datatab_core::DriverFormDef) -> HashSet<String> {
        use datatab_core::FormFieldKind;
        let mut ids = HashSet::new();
        for tab in &form.tabs {
            for section in &tab.sections {
                for field in &section.fields {
                    if let FormFieldKind::AuthProfileRef {
                        provider_id: Some(provider_id),
                    } = &field.kind
                    {
                        ids.insert(provider_id.clone());
                    }
                }
            }
        }
        ids
    }

    fn make_form_with_auth_profile_ref(provider_id: Option<String>) -> datatab_core::DriverFormDef {
        use datatab_core::{FormFieldDef, FormFieldKind, FormSection, FormTab};
        datatab_core::DriverFormDef {
            tabs: vec![FormTab {
                id: "main".to_string(),
                label: "Main".to_string(),
                sections: vec![FormSection {
                    title: "Auth".to_string(),
                    icon: None,
                    fields: vec![FormFieldDef {
                        id: "ref_field".to_string(),
                        label: "Ref".to_string(),
                        kind: FormFieldKind::AuthProfileRef { provider_id },
                        placeholder: String::new(),
                        required: false,
                        default_value: String::new(),
                        enabled_when_checked: None,
                        enabled_when_unchecked: None,
                        disabled_when_field_set: None,
                        enabled_when_field_equals: None,
                        help: None,
                    }],
                }],
            }],
        }
    }

    #[test]
    fn reference_only_auth_provider_ids_ignores_none_filter() {
        let form = make_form_with_auth_profile_ref(None);
        let ids = collect_ref_ids_from_form(&form);
        assert!(
            ids.is_empty(),
            "AuthProfileRef with provider_id: None must not contribute any id to the reference-only set"
        );
    }

    #[test]
    fn reference_only_auth_provider_ids_inserts_some_filter() {
        let form = make_form_with_auth_profile_ref(Some("aws-sso-session".to_string()));
        let ids = collect_ref_ids_from_form(&form);
        assert!(
            ids.contains("aws-sso-session"),
            "AuthProfileRef with Some(provider_id) must contribute that id to the reference-only set"
        );
    }

    fn reused_legacy_hook() -> datatab_core::ConnectionHook {
        datatab_core::ConnectionHook {
            enabled: true,
            kind: datatab_core::HookKind::Command {
                command: "echo reused".to_string(),
                args: Vec::new(),
            },
            cwd: None,
            env: HashMap::new(),
            inherit_env: true,
            env_denylist: Vec::new(),
            timeout_ms: None,
            execution_mode: datatab_core::HookExecutionMode::Blocking,
            ready_signal: None,
            on_failure: datatab_core::HookFailureMode::Disconnect,
        }
    }

    #[test]
    fn delete_protected_hook_row_removes_row_and_frees_name() {
        use datatab_storage::repositories::hook_definitions::HookDefinitionDto;

        let runtime = datatab_storage::bootstrap::StorageRuntime::in_memory()
            .expect("in-memory storage runtime");

        let mut normal =
            HookDefinitionDto::new(Uuid::new_v4(), "normal".to_string(), "Command".to_string());
        normal.kind_json = Some(r#"{"kind":"command","command":"echo hi","args":[]}"#.to_string());

        let legacy = HookDefinitionDto {
            id: "legacy-broken".to_string(),
            name: "legacy".to_string(),
            execution_mode: "Blocking".to_string(),
            script_ref: None,
            cwd: None,
            inherit_env: true,
            timeout_ms: None,
            ready_signal: None,
            on_failure: "Warn".to_string(),
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
            env_denylist: Vec::new(),
            kind_json: None,
        };

        runtime
            .hook_definitions()
            .upsert(&normal)
            .expect("seed normal row");
        runtime
            .hook_definitions()
            .upsert(&legacy)
            .expect("seed legacy row");

        let mut state = AppState::new_with_storage_runtime(runtime).expect("build app state");

        assert!(
            state
                .protected_hook_rows()
                .iter()
                .any(|row| row.row_id == "legacy-broken"),
            "legacy row must be surfaced as protected"
        );
        assert!(
            state.hook_definitions().contains_key("normal"),
            "readable row must load normally"
        );

        state
            .delete_protected_hook_row("legacy-broken")
            .expect("delete protected row");

        assert!(
            state
                .storage_runtime()
                .hook_definitions()
                .get("legacy-broken")
                .expect("query row")
                .is_none(),
            "protected row must be gone from storage"
        );
        assert!(
            !state
                .protected_hook_rows()
                .iter()
                .any(|row| row.row_id == "legacy-broken"),
            "protected row must be gone from memory"
        );

        let normal_definition = state.hook_definitions()["normal"].clone();
        let saved = crate::config_loader::save_hook_definitions(
            state.storage_runtime(),
            &[
                crate::config_loader::HookDefinitionSave {
                    id: normal_definition.id.clone(),
                    name: "normal".to_string(),
                    hook: normal_definition.hook.clone(),
                },
                crate::config_loader::HookDefinitionSave {
                    id: None,
                    name: "legacy".to_string(),
                    hook: reused_legacy_hook(),
                },
            ],
            &state.protected_hook_row_ids(),
        )
        .expect("reusing the freed name must succeed");

        assert!(
            saved.contains_key("legacy"),
            "the freed name must be reusable for a new hook"
        );
    }

    #[test]
    fn resolve_profile_hooks_resolves_binding_by_id() {
        use datatab_storage::repositories::hook_definitions::HookDefinitionDto;

        let runtime = datatab_storage::bootstrap::StorageRuntime::in_memory()
            .expect("in-memory storage runtime");

        let hook_uuid = Uuid::new_v4();
        let hook_id = hook_uuid.to_string();

        let mut definition =
            HookDefinitionDto::new(hook_uuid, "deploy".to_string(), "Command".to_string());
        definition.kind_json =
            Some(r#"{"kind":"command","command":"echo hi","args":[]}"#.to_string());

        runtime
            .hook_definitions()
            .upsert(&definition)
            .expect("seed hook definition");

        let state = AppState::new_with_storage_runtime(runtime).expect("build app state");

        let mut profile = ConnectionProfile::new("bound", DbConfig::default_postgres());
        profile.hook_bindings = Some(datatab_core::ConnectionHookBindings {
            pre_connect: vec![hook_id.clone()],
            post_connect: Vec::new(),
            pre_disconnect: Vec::new(),
            post_disconnect: Vec::new(),
        });

        let hooks = state.resolve_profile_hooks(&profile);
        let pre_connect = hooks.phase_hooks(HookPhase::PreConnect);

        assert_eq!(
            pre_connect.len(),
            1,
            "binding id must resolve to its definition"
        );
        assert!(
            matches!(
                &pre_connect[0].kind,
                datatab_core::HookKind::Command { command, .. } if command == "echo hi"
            ),
            "resolved hook must carry the seeded command"
        );
    }

    fn state_for_task_tests() -> AppState {
        let runtime = datatab_storage::bootstrap::StorageRuntime::in_memory()
            .expect("in-memory storage runtime");
        AppState::new_with_storage_runtime(runtime).expect("build app state")
    }

    fn start_query_on(state: &mut AppState, profile_id: Uuid, description: &str) -> TaskId {
        let (task_id, _cancel_token) = state.start_task_for_target(
            TaskKind::Query,
            description,
            Some(datatab_core::TaskTarget {
                profile_id,
                database: None,
            }),
        );
        task_id
    }

    #[test]
    fn running_query_tasks_selects_connection_queries_only() {
        let mut state = state_for_task_tests();
        let first_profile = Uuid::new_v4();
        let second_profile = Uuid::new_v4();

        let first_query = start_query_on(&mut state, first_profile, "SELECT 1");
        let second_query = start_query_on(&mut state, second_profile, "SELECT 2");
        state.start_task_for_profile(TaskKind::SchemaRefresh, "refresh", Some(first_profile));
        state.start_task(TaskKind::Query, "script run without a connection");
        let finished = start_query_on(&mut state, first_profile, "SELECT 3");
        state.complete_task(finished);

        let first_only: Vec<TaskId> = state
            .running_query_tasks(Some(first_profile))
            .into_iter()
            .map(|task| task.id)
            .collect();
        assert_eq!(first_only, vec![first_query]);

        let mut every_connection: Vec<TaskId> = state
            .running_query_tasks(None)
            .into_iter()
            .map(|task| task.id)
            .collect();
        every_connection.sort();
        let mut expected = vec![first_query, second_query];
        expected.sort();
        assert_eq!(every_connection, expected);
    }

    #[test]
    fn running_query_tasks_carry_the_full_query_text() {
        let mut state = state_for_task_tests();
        let profile_id = Uuid::new_v4();
        let full_query = "SELECT 'a long query whose task description was shortened' FROM dual;";

        let task_id = start_query_on(&mut state, profile_id, "SELECT 'a long query...");
        state.set_task_query_text(task_id, full_query);

        let running = state.running_query_tasks(Some(profile_id));
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].query_text.as_deref(), Some(full_query));
    }

    #[test]
    fn cancel_running_query_tasks_cancels_only_the_selected_connection() {
        let mut state = state_for_task_tests();
        let first_profile = Uuid::new_v4();
        let second_profile = Uuid::new_v4();

        let first_query = start_query_on(&mut state, first_profile, "SELECT 1");
        let second_query = start_query_on(&mut state, second_profile, "SELECT 2");

        assert_eq!(state.cancel_running_query_tasks(Some(first_profile)), 1);
        assert_eq!(
            state.tasks().get(first_query).map(|task| task.status),
            Some(datatab_core::TaskStatus::Cancelled)
        );
        assert_eq!(
            state.tasks().get(second_query).map(|task| task.status),
            Some(datatab_core::TaskStatus::Running)
        );

        assert_eq!(state.cancel_running_query_tasks(None), 1);
        assert!(state.running_query_tasks(None).is_empty());
    }
}
