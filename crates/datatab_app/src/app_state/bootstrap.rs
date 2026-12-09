use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use uuid::Uuid;

use datatab_core::observability::actions::CONFIG_CHANGE;
use datatab_core::observability::{
    EventCategory, EventOutcome, EventRecord, EventSeverity, EventSink,
};
use datatab_core::{
    AuthProfile, ConnectionProfile, DbDriver, DriverKey, ExternalScriptRoot, FormValues,
    GeneralSettings, GlobalOverrides, ProfileManager, ProxyProfile, ScriptsDirectory,
    ServiceConfig, SessionFacade, SshTunnelProfile,
};

use datatab_storage::bootstrap::StorageRuntime;
use datatab_storage::repositories::sch_schema_snapshots::SchemaSnapshotRepo;
use datatab_storage::repositories::viz_dashboard_panels::DashboardPanelsRepository;
use datatab_storage::repositories::viz_dashboards::DashboardsRepository;
use datatab_storage::repositories::viz_saved_chart_binding_y::SavedChartBindingYRepository;
use datatab_storage::repositories::viz_saved_chart_series::SavedChartSeriesRepository;
use datatab_storage::repositories::viz_saved_charts::SavedChartsRepository;
use datatab_storage::{DocumentQueryRepo, SavedQueryRepo};

#[cfg(feature = "mcp")]
use datatab_mcp::{
    ConnectionPolicyAssignmentDto, McpRuntime, PolicyRoleDto, ToolPolicyDto, TrustedClientDto,
};

#[cfg(feature = "sqlite")]
use datatab_driver_sqlite::SqliteDriver;

#[cfg(feature = "postgres")]
use datatab_driver_postgres::PostgresDriver;

#[cfg(feature = "mysql")]
use datatab_core::DbKind;

#[cfg(feature = "mysql")]
use datatab_driver_mysql::MysqlDriver;

#[cfg(feature = "mongodb")]
use datatab_driver_mongodb::MongoDriver;

#[cfg(feature = "redis")]
use datatab_driver_redis::RedisDriver;

#[cfg(feature = "influxdb")]
use datatab_driver_influxdb::InfluxDriver;

#[cfg(feature = "mssql")]
use datatab_driver_mssql::MssqlDriver;

#[cfg(feature = "redshift")]
use datatab_driver_redshift::RedshiftDriver;

#[cfg(feature = "cassandra")]
use datatab_driver_cassandra::CassandraDriver;
#[cfg(feature = "clickhouse")]
use datatab_driver_clickhouse::ClickHouseDriver;
#[cfg(feature = "duckdb")]
use datatab_driver_duckdb::DuckDbDriver;
#[cfg(feature = "turso")]
use datatab_driver_turso::TursoDriver;

use crate::auth_provider_registry::AuthProviderRegistry;
use crate::config_loader::{EditableGlobalHook, HookLoadDiagnostic, ProtectedHookRow};
use crate::rpc_services::external_audit::{ExternalAuditSink, NoOpContextProvider};
use crate::rpc_services::{
    AuthProviderServiceAdaptation, DriverServiceAdaptation, ExternalDriverDiagnostic,
    RpcServiceDiscovery, SecretProviderServiceAdaptation, adapt_auth_provider_service_with,
    adapt_driver_service, adapt_secret_provider_service, auth_provider_probe_input,
    discover_services,
};
use crate::secret_provider_registry::SecretProviderRegistry;

#[cfg(test)]
use crate::rpc_services::{DriverProbe, adapt_driver_service_with};

#[cfg(test)]
use datatab_driver_ipc::driver::IpcDriverLaunchConfig;

use super::{AppState, ScriptsDirectoryDiagnostic};

type DefaultDriverBuild = (
    BuiltDrivers,
    StorageRuntime,
    Vec<ConnectionProfile>,
    Vec<AuthProfile>,
    Vec<ProxyProfile>,
    Vec<SshTunnelProfile>,
);

pub(super) struct BuiltDrivers {
    pub(super) drivers: HashMap<String, Arc<dyn DbDriver>>,
    pub(super) external_driver_diagnostics: HashMap<String, ExternalDriverDiagnostic>,
    pub(super) general_settings: GeneralSettings,
    pub(super) driver_overrides: HashMap<DriverKey, GlobalOverrides>,
    pub(super) driver_settings: HashMap<DriverKey, FormValues>,
    pub(super) hook_definitions: HashMap<String, EditableGlobalHook>,
    pub(super) hook_load_diagnostics: Vec<HookLoadDiagnostic>,
    pub(super) protected_hook_rows: Vec<ProtectedHookRow>,
    pub(super) services: Vec<ServiceConfig>,
    pub(super) value_ref_diagnostics: crate::config_loader::ProfileValueRefDiagnostics,
}

impl AppState {
    pub fn new() -> Result<Self, datatab_storage::error::StorageError> {
        let (built, storage_runtime, profiles, auth_profiles, proxies, ssh_tunnels) =
            Self::build_default_drivers()?;

        Self::new_with_drivers_and_settings(
            built.drivers,
            built.external_driver_diagnostics,
            built.general_settings,
            built.driver_overrides,
            built.driver_settings,
            built.hook_definitions,
            built.hook_load_diagnostics,
            built.protected_hook_rows,
            built.services,
            built.value_ref_diagnostics,
            storage_runtime,
            profiles,
            auth_profiles,
            proxies,
            ssh_tunnels,
        )
    }

    pub fn new_with_storage_runtime(
        storage_runtime: StorageRuntime,
    ) -> Result<Self, datatab_storage::error::StorageError> {
        let (built, storage_runtime, profiles, auth_profiles, proxies, ssh_tunnels) =
            Self::build_default_drivers_with_runtime(storage_runtime)?;

        Self::new_with_drivers_and_settings(
            built.drivers,
            built.external_driver_diagnostics,
            built.general_settings,
            built.driver_overrides,
            built.driver_settings,
            built.hook_definitions,
            built.hook_load_diagnostics,
            built.protected_hook_rows,
            built.services,
            built.value_ref_diagnostics,
            storage_runtime,
            profiles,
            auth_profiles,
            proxies,
            ssh_tunnels,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_with_drivers_and_settings(
        mut drivers: HashMap<String, Arc<dyn DbDriver>>,
        mut external_driver_diagnostics: HashMap<String, ExternalDriverDiagnostic>,
        general_settings: GeneralSettings,
        driver_overrides: HashMap<DriverKey, GlobalOverrides>,
        driver_settings: HashMap<DriverKey, FormValues>,
        hook_definitions: HashMap<String, EditableGlobalHook>,
        hook_load_diagnostics: Vec<HookLoadDiagnostic>,
        protected_hook_rows: Vec<ProtectedHookRow>,
        services: Vec<ServiceConfig>,
        value_ref_diagnostics: crate::config_loader::ProfileValueRefDiagnostics,
        storage_runtime: datatab_storage::bootstrap::StorageRuntime,
        profiles: Vec<ConnectionProfile>,
        auth_profiles: Vec<datatab_core::AuthProfile>,
        proxies: Vec<datatab_core::ProxyProfile>,
        ssh_tunnels: Vec<SshTunnelProfile>,
    ) -> Result<Self, datatab_storage::error::StorageError> {
        let mut scripts_directory_diagnostics = Vec::new();
        // The scripts folder sits beside the runtime's database, so a test
        // runtime keeps its scripts in its own temporary directory instead of
        // creating `~/.local/share/datatab/scripts` in the developer's home.
        // A real runtime's database is `<data dir>/datatab.db`, so this is the
        // same folder the app has always used.
        let opened_scripts_directory = match storage_runtime.datatab_db_path().parent() {
            Some(data_dir) => ScriptsDirectory::new_at(data_dir.join("scripts")),
            None => ScriptsDirectory::new(),
        };
        let scripts_directory = match opened_scripts_directory {
            Ok(mut directory) => {
                directory
                    .register_external_roots(Self::load_external_script_roots(&storage_runtime));
                Some(directory)
            }
            Err(error) => {
                log::warn!("Failed to initialize scripts directory: {}", error);
                scripts_directory_diagnostics.push(ScriptsDirectoryDiagnostic {
                    message: error.to_string(),
                });
                None
            }
        };

        let (audit_service, audit_degraded, audit_emitter, pending_execution_store) =
            Self::init_audit_backend(&storage_runtime);

        if !services.is_empty() {
            Self::launch_rpc_services(
                &mut drivers,
                &mut external_driver_diagnostics,
                services.clone(),
                Some(audit_emitter.clone()),
            );
        }

        let secret_provider_registry = Self::build_secret_provider_registry(services.clone());
        let auth_provider_registry = Self::build_auth_provider_registry(services, audit_emitter);

        let facade = Self::build_session_facade(
            drivers,
            profiles,
            auth_profiles,
            proxies,
            ssh_tunnels,
            &storage_runtime,
        );

        let mut history_manager =
            crate::history_manager_sqlite::HistoryManager::new(&storage_runtime);
        history_manager.set_max_entries(general_settings.max_history_entries);

        #[cfg(feature = "mcp")]
        let mcp_runtime = Self::init_mcp_runtime(&audit_service, pending_execution_store);
        #[cfg(not(feature = "mcp"))]
        let _ = pending_execution_store;
        // The snapshot's reader gets its own connection: a read that waits on
        // the database lock then runs beside the runtime's writer instead of
        // on it.
        #[cfg(feature = "mcp")]
        let pending_approvals = match storage_runtime.pending_executions() {
            Ok(store) => crate::pending_approvals::PendingApprovalsCache::new(Arc::new(store)),
            Err(error) => {
                log::debug!("Failed to open the pending approvals reader: {error}");
                crate::pending_approvals::PendingApprovalsCache::empty()
            }
        };

        let (
            saved_charts_repo,
            saved_chart_series_repo,
            saved_chart_binding_y_repo,
            dashboards_repo,
            dashboard_panels_repo,
            saved_query_repo,
            document_query_repo,
            schema_snapshot_repo,
        ) = Self::build_viz_repositories(&storage_runtime)?;

        let update_settings = crate::updates::load_update_settings(&storage_runtime);

        let mut state = Self {
            facade,
            external_driver_diagnostics,
            value_ref_diagnostics,
            general_settings,
            update_settings,
            driver_overrides,
            driver_settings,
            hook_definitions,
            hook_load_diagnostics,
            scripts_directory_diagnostics,
            protected_hook_rows,
            detached_hook_tasks: HashMap::new(),
            auth_provider_registry,
            secret_provider_registry,
            history_manager,
            scripts_directory,
            storage_runtime,
            audit_service,
            audit_degraded,
            session_passphrase_vault: Arc::new(RwLock::new(
                datatab_ssh::SessionPassphraseVault::new(),
            )),
            remembered_connection_passwords: HashMap::new(),
            #[cfg(feature = "mcp")]
            mcp_runtime,
            #[cfg(feature = "mcp")]
            pending_approvals,
            #[cfg(all(feature = "mcp", feature = "test-support"))]
            mcp_pending_list_reads: std::sync::atomic::AtomicUsize::new(0),
            saved_charts_repo,
            saved_chart_series_repo,
            saved_chart_binding_y_repo,
            dashboards_repo,
            dashboard_panels_repo,
            saved_query_repo,
            document_query_repo,
            schema_snapshot_repo,
        };

        Self::run_post_construction_bootstraps(&mut state);

        Ok(state)
    }

    /// Reads the registered external scripts folders. A read failure or a row
    /// with a malformed id is logged and skipped, so the managed scripts still
    /// load; the folders themselves are scanned later, off the startup path.
    fn load_external_script_roots(storage_runtime: &StorageRuntime) -> Vec<ExternalScriptRoot> {
        let rows = match storage_runtime.script_roots().list() {
            Ok(rows) => rows,
            Err(error) => {
                log::warn!("Failed to load external scripts folders: {error}");
                return Vec::new();
            }
        };

        rows.into_iter()
            .filter_map(|row| match Uuid::parse_str(&row.id) {
                Ok(id) => Some(ExternalScriptRoot {
                    id,
                    path: PathBuf::from(row.path),
                    label: row.label,
                }),
                Err(error) => {
                    log::warn!("Skipping external scripts folder with malformed id: {error}");
                    None
                }
            })
            .collect()
    }

    /// Initializes the audit backend used during startup, falling back to a
    /// degraded in-memory store when the real SQLite-backed store cannot be
    /// opened, and derives the external-audit emitter from it.
    #[expect(
        clippy::expect_used,
        reason = "the existing degraded-startup path aborts if constructing \
                  the fallback audit store fails; this annotation preserves \
                  that failure policy rather than changing audit initialization"
    )]
    fn init_audit_backend(
        storage_runtime: &datatab_storage::bootstrap::StorageRuntime,
    ) -> (
        datatab_audit::AuditService,
        bool,
        Arc<dyn datatab_ipc::ExternalAuditEmitter>,
        Option<datatab_storage::pending_executions::SqlitePendingExecutionStore>,
    ) {
        let (audit_service, audit_degraded, pending_store) =
            match storage_runtime.audit_and_pending_executions() {
                Ok((repo, store, writer)) => {
                    let service = datatab_audit::AuditService::from_repository(
                        repo,
                        storage_runtime.datatab_db_path().to_path_buf(),
                    )
                    .with_decision_writer(writer);
                    (service, false, Some(store))
                }
                Err(e) => {
                    log::error!(
                        "Failed to initialize audit service at {:?}: {}",
                        storage_runtime.datatab_db_path(),
                        e
                    );
                    let store = datatab_audit::store::sqlite::SqliteAuditStore::in_memory()
                        .expect("in-memory audit store must work: rusqlite :memory: unavailable");
                    let svc = datatab_audit::AuditService::new(store);
                    svc.set_enabled(false);
                    (svc, true, None)
                }
            };

        let drop_counter = audit_service.external_audit_drop_counter();
        let audit_emitter: Arc<dyn datatab_ipc::ExternalAuditEmitter> =
            Arc::new(ExternalAuditSink::new(
                Arc::new(audit_service.clone()) as Arc<dyn EventSink>,
                drop_counter,
                Arc::new(NoOpContextProvider),
                crate::rpc_services::external_audit::ExternalAuditConfig::default(),
            ));

        (audit_service, audit_degraded, audit_emitter, pending_store)
    }

    /// Builds the auth-provider registry from RPC-backed auth providers
    /// declared by `services`.
    fn build_auth_provider_registry(
        services: Vec<ServiceConfig>,
        audit_emitter: Arc<dyn datatab_ipc::ExternalAuditEmitter>,
    ) -> AuthProviderRegistry {
        let mut auth_provider_registry = AuthProviderRegistry::new();

        if !services.is_empty() {
            Self::launch_rpc_auth_providers(
                &mut auth_provider_registry,
                services,
                Some(audit_emitter),
            );
        }

        auth_provider_registry
    }

    /// Builds the registry of external secret providers declared by `services`.
    /// No built-in secret providers are registered.
    fn build_secret_provider_registry(services: Vec<ServiceConfig>) -> SecretProviderRegistry {
        let mut secret_provider_registry = SecretProviderRegistry::new();

        if !services.is_empty() {
            Self::launch_rpc_secret_providers(&mut secret_provider_registry, services);
        }

        secret_provider_registry
    }

    /// Builds the `SessionFacade` from the profile/ssh/proxy/auth managers and
    /// the SQLite-backed connection tree store.
    fn build_session_facade(
        drivers: HashMap<String, Arc<dyn DbDriver>>,
        profiles: Vec<ConnectionProfile>,
        auth_profiles: Vec<datatab_core::AuthProfile>,
        proxies: Vec<datatab_core::ProxyProfile>,
        ssh_tunnels: Vec<SshTunnelProfile>,
        storage_runtime: &datatab_storage::bootstrap::StorageRuntime,
    ) -> SessionFacade {
        let profile_manager = ProfileManager::with_profiles(profiles, None);
        let ssh_manager =
            datatab_core::SshTunnelManager::with_items(ssh_tunnels, None, "SSH tunnel profiles");
        let proxy_manager = datatab_core::ProxyManager::with_items(proxies, None, "proxy profiles");
        let auth_manager =
            datatab_core::AuthProfileManager::with_items(auth_profiles, None, "auth profiles");

        let tree_store: Box<dyn datatab_core::TreeStore> =
            Box::new(datatab_storage::sqlite_tree_store::SqliteTreeStore::new(
                storage_runtime.datatab_db_path().to_path_buf(),
            ));

        SessionFacade::with_all_custom_managers_and_tree_store(
            drivers,
            profile_manager,
            ssh_manager,
            proxy_manager,
            auth_manager,
            tree_store,
        )
    }

    #[cfg(feature = "mcp")]
    fn init_mcp_runtime(
        audit_service: &datatab_audit::AuditService,
        store: Option<datatab_storage::pending_executions::SqlitePendingExecutionStore>,
    ) -> McpRuntime {
        let approval_store: Box<dyn datatab_approval::PendingExecutionStore> = match store {
            Some(store) => Box::new(store),
            None => {
                log::error!(
                    "Failed to open the pending executions store; \
                     approvals will not survive restart"
                );
                Box::new(datatab_approval::InMemoryPendingExecutionStore::default())
            }
        };
        McpRuntime::new(audit_service.clone(), approval_store)
    }

    /// Constructs the `viz_*` repositories sharing a single connection.
    ///
    /// Decision C.1: one shared `Arc<Mutex<Connection>>` is used for all repos
    /// so they serialize through the same lock, matching the pattern used by
    /// saved_filters.
    #[allow(clippy::type_complexity)]
    fn build_viz_repositories(
        storage_runtime: &datatab_storage::bootstrap::StorageRuntime,
    ) -> Result<
        (
            Arc<SavedChartsRepository>,
            Arc<SavedChartSeriesRepository>,
            Arc<SavedChartBindingYRepository>,
            Arc<DashboardsRepository>,
            Arc<DashboardPanelsRepository>,
            Arc<SavedQueryRepo>,
            Arc<DocumentQueryRepo>,
            Arc<SchemaSnapshotRepo>,
        ),
        datatab_storage::error::StorageError,
    > {
        let viz_conn = storage_runtime.viz_connection()?;
        let saved_charts_repo = Arc::new(SavedChartsRepository::new(Arc::clone(&viz_conn)));
        let saved_chart_series_repo =
            Arc::new(SavedChartSeriesRepository::new(Arc::clone(&viz_conn)));
        let saved_chart_binding_y_repo =
            Arc::new(SavedChartBindingYRepository::new(Arc::clone(&viz_conn)));
        let dashboards_repo = Arc::new(DashboardsRepository::new(Arc::clone(&viz_conn)));
        let dashboard_panels_repo = Arc::new(DashboardPanelsRepository::new(Arc::clone(&viz_conn)));
        let saved_query_repo = Arc::new(SavedQueryRepo::new(Arc::clone(&viz_conn)));
        let document_query_repo = Arc::new(DocumentQueryRepo::new(Arc::clone(&viz_conn)));
        let schema_snapshot_repo = Arc::new(SchemaSnapshotRepo::new(Arc::clone(&viz_conn)));

        Ok((
            saved_charts_repo,
            saved_chart_series_repo,
            saved_chart_binding_y_repo,
            dashboards_repo,
            dashboard_panels_repo,
            saved_query_repo,
            document_query_repo,
            schema_snapshot_repo,
        ))
    }

    /// Runs the bootstrap steps that require a fully constructed `AppState`:
    /// MCP runtime hydration, audit settings bootstrap, and auth secret
    /// hydration/migration.
    fn run_post_construction_bootstraps(state: &mut Self) {
        #[cfg(feature = "mcp")]
        if let Err(e) = state.bootstrap_mcp_runtime_from_persistence() {
            log::warn!("Failed to bootstrap MCP runtime from persistence: {}", e);
        }

        if let Err(e) = state.bootstrap_audit_settings() {
            log::warn!("Failed to bootstrap audit settings: {}", e);
            let now_ms = datatab_core::chrono::Utc::now().timestamp_millis();
            let event = EventRecord::new(
                now_ms,
                EventSeverity::Error,
                EventCategory::System,
                EventOutcome::Failure,
            )
            .with_typed_action(CONFIG_CHANGE)
            .with_summary(format!("Audit bootstrap failed: {}", e))
            .with_actor_id("system");
            if let Err(rec_err) = state.audit_service().record(event) {
                log::warn!(
                    "Failed to record audit bootstrap failure event: {}",
                    rec_err
                );
            }
        }

        state.hydrate_and_migrate_auth_secrets();
        state.migrate_external_secret_values();
    }

    /// Re-hydrates secret-kind auth profile fields from the OS keyring and
    /// migrates any legacy plaintext secrets out of SQLite.
    ///
    /// Runs once at startup, after the provider registry and secret manager
    /// exist. For every stored profile it asks the owning provider's form
    /// definition which fields are secret-kind (`Password` / `WriteOnly`), then:
    ///
    /// - if the value is still sitting in `fields` as plaintext (a profile saved
    ///   before secrets were keyring-routed), it is moved into the keyring and,
    ///   ONLY once the keyring write is confirmed, dropped from `fields` and the
    ///   profile re-persisted so SQLite keeps just a keyring-reference marker.
    ///   If the keyring is unavailable the plaintext is left untouched so the
    ///   secret is never destroyed; migration retries on a later launch; otherwise
    /// - the value is read back from the keyring into `secret_fields`.
    ///
    /// Providers not present in the registry are skipped (their secret layout is
    /// unknown), leaving their data untouched.
    #[expect(
        clippy::indexing_slicing,
        reason = "`count` is captured from `items.len()` before the loop and no \
                  statement inside the loop body removes from or reassigns \
                  `auth_profiles.items`, so every `items[idx]` access has \
                  `idx < items.len()`"
    )]
    fn hydrate_and_migrate_auth_secrets(&mut self) {
        let mut needs_persist = false;
        let count = self.facade.auth_profiles.items.len();

        for idx in 0..count {
            let provider_id = self.facade.auth_profiles.items[idx].provider_id.clone();
            let profile_id = self.facade.auth_profiles.items[idx].id;

            let Some(provider) = self.auth_provider_by_id(&provider_id) else {
                continue;
            };

            let secret_field_ids: Vec<String> = provider
                .form_def()
                .tabs
                .iter()
                .flat_map(|tab| tab.sections.iter())
                .flat_map(|section| section.fields.iter())
                .filter(|field| {
                    matches!(
                        field.kind,
                        datatab_core::FormFieldKind::Password
                            | datatab_core::FormFieldKind::WriteOnly
                    )
                })
                .map(|field| field.id.clone())
                .collect();
            drop(provider);

            for field_id in secret_field_ids {
                let secret_ref = datatab_core::auth_field_secret_ref(&profile_id, &field_id);

                // Already-migrated profile: the secret lives in the keyring only.
                let Some(plaintext) = self.facade.auth_profiles.items[idx]
                    .fields
                    .get(&field_id)
                    .cloned()
                else {
                    if let Some(secret) = self.facade.secrets.get_by_ref(&secret_ref) {
                        self.facade.auth_profiles.items[idx]
                            .secret_fields
                            .insert(field_id, secret);
                    }
                    continue;
                };

                // Legacy plaintext secret: move it to the keyring, but only drop
                // the plaintext copy once the write is confirmed. A locked or
                // unavailable keyring must never destroy the only copy.
                let secret = datatab_core::secrecy::SecretString::from(plaintext);
                if self.facade.secrets.set_by_ref(&secret_ref, &secret) {
                    self.facade.auth_profiles.items[idx]
                        .fields
                        .remove(&field_id);
                    self.facade.auth_profiles.items[idx]
                        .secret_fields
                        .insert(field_id, secret);
                    needs_persist = true;
                } else {
                    log::warn!(
                        "Deferred auth secret migration for field '{}': keyring \
                         unavailable; leaving the existing value in place",
                        field_id
                    );
                }
            }
        }

        if needs_persist
            && let Err(e) = crate::config_loader::save_auth_profiles(
                &self.storage_runtime,
                &self.facade.auth_profiles.items,
            )
        {
            log::error!("Failed to persist migrated auth profile secrets: {}", e);
        }
    }

    #[cfg(feature = "mcp")]
    pub(super) fn bootstrap_mcp_runtime_from_persistence(&mut self) -> Result<(), String> {
        let repo = self.storage_runtime.governance_settings();

        if let Some(settings) = repo.get().map_err(|e| e.to_string())? {
            self.mcp_runtime
                .set_mcp_enabled(settings.mcp_enabled_by_default != 0);
        }

        let storage_clients = repo.get_trusted_clients().map_err(|e| e.to_string())?;
        for client in storage_clients {
            self.mcp_runtime
                .upsert_trusted_client_mut(TrustedClientDto {
                    id: client.client_id,
                    name: client.name,
                    issuer: client.issuer,
                    active: client.active != 0,
                })
                .map_err(|e| format!("failed to upsert trusted client: {}", e))?;
        }

        let storage_roles = repo.get_policy_roles().map_err(|e| e.to_string())?;
        for role in storage_roles {
            self.mcp_runtime
                .upsert_role_mut(PolicyRoleDto {
                    id: role.role_id,
                    policy_ids: Vec::new(),
                })
                .map_err(|e| format!("failed to upsert policy role: {}", e))?;
        }

        let storage_policies = repo.get_tool_policies().map_err(|e| e.to_string())?;
        for policy in storage_policies {
            let dto = ToolPolicyDto {
                id: policy.policy_id,
                allowed_tools: policy.allowed_tools,
                allowed_classes: policy.allowed_classes,
                approval_classes: policy.approval_classes,
            };

            // A stored policy whose class sets contradict the permission ladder
            // is kept so Settings can show it and a person can repair it, and
            // reported once here; its classes grant nothing, because the engine
            // will not be built from it (#490).
            if let Err(error) = datatab_mcp::validate_policy_class_sets(&dto) {
                log::warn!("Stored MCP policy grants nothing: {}", error);
            }

            self.mcp_runtime
                .upsert_policy_mut(dto)
                .map_err(|e| format!("failed to upsert tool policy: {}", e))?;
        }

        for profile in self.facade.profiles.profiles.clone() {
            let Some(profile_governance) = profile.mcp_governance else {
                continue;
            };

            if !profile_governance.enabled {
                continue;
            }

            let assignments = profile_governance
                .policy_bindings
                .into_iter()
                .map(|binding| datatab_policy::ConnectionPolicyAssignment {
                    actor_id: binding.actor_id,
                    scope: datatab_policy::PolicyBindingScope {
                        connection_id: profile.id.to_string(),
                    },
                    role_ids: binding.role_ids,
                    policy_ids: binding.policy_ids,
                })
                .collect();

            self.mcp_runtime
                .save_connection_policy_assignment_mut(ConnectionPolicyAssignmentDto {
                    connection_id: profile.id.to_string(),
                    assignments,
                })
                .map_err(|e| format!("failed to save connection policy assignment: {}", e))?;
        }

        self.mcp_runtime.drain_events();
        Ok(())
    }

    fn bootstrap_audit_settings(&mut self) -> Result<(), String> {
        use datatab_storage::repositories::audit_settings::AuditSettingsDto;

        let repo = self.storage_runtime.audit_settings();

        let settings = match repo.get().map_err(|e| e.to_string())? {
            Some(s) => s,
            None => {
                let defaults = AuditSettingsDto::default();
                repo.upsert(&defaults).map_err(|e| e.to_string())?;
                defaults
            }
        };

        if self.audit_degraded {
            log::warn!(
                "Audit service is in degraded state (DB init failed); preserving disabled status \
                 even though settings have enabled={}. Audit events will not be recorded.",
                settings.enabled
            );
        } else {
            self.audit_service.set_enabled(settings.enabled);
        }
        self.audit_service
            .set_redact_sensitive(settings.redact_sensitive_values);
        self.audit_service
            .set_capture_query_text(settings.capture_query_text);
        self.audit_service
            .set_max_detail_bytes(settings.max_detail_bytes);

        if settings.purge_on_startup && settings.retention_days > 0 {
            self.run_startup_audit_purge(settings.retention_days);
        }

        if settings.background_purge_interval_minutes > 0 {
            log::info!(
                "Background audit purge configured (interval={}min, retention={}days)",
                settings.background_purge_interval_minutes,
                settings.retention_days
            );
        }

        let now_ms = datatab_core::chrono::Utc::now().timestamp_millis();
        let event = EventRecord::new(
            now_ms,
            EventSeverity::Info,
            EventCategory::System,
            EventOutcome::Success,
        )
        .with_typed_action(CONFIG_CHANGE)
        .with_summary("Audit settings bootstrapped successfully")
        .with_actor_id("system");
        if let Err(rec_err) = self.audit_service.record(event) {
            log::warn!(
                "Failed to record audit bootstrap success event: {}",
                rec_err
            );
        }

        Ok(())
    }

    /// Runs the startup audit-log purge when `purge_on_startup` is enabled,
    /// recording a success or failure audit event for the purge itself.
    fn run_startup_audit_purge(&self, retention_days: u32) {
        log::info!(
            "Audit purge_on_startup enabled (retention_days={}), running purge...",
            retention_days
        );
        match self.audit_service.purge_old_events(retention_days, 500) {
            Ok(stats) => {
                log::info!(
                    "Audit purge completed: deleted {} events in {} batches ({}ms)",
                    stats.deleted_count,
                    stats.batches,
                    stats.duration_ms
                );
                let now_ms = datatab_core::chrono::Utc::now().timestamp_millis();
                let event = EventRecord::new(
                    now_ms,
                    EventSeverity::Info,
                    EventCategory::System,
                    EventOutcome::Success,
                )
                .with_typed_action(CONFIG_CHANGE)
                .with_summary(format!(
                    "Startup audit purge completed: deleted {} events",
                    stats.deleted_count
                ))
                .with_duration_ms(stats.duration_ms as i64)
                .with_actor_id("system");
                if let Err(rec_err) = self.audit_service.record(event) {
                    log::warn!(
                        "Failed to record startup purge success audit event: {}",
                        rec_err
                    );
                }
            }
            Err(e) => {
                log::warn!("Audit purge on startup failed: {}", e);
                let now_ms = datatab_core::chrono::Utc::now().timestamp_millis();
                let event = EventRecord::new(
                    now_ms,
                    EventSeverity::Error,
                    EventCategory::System,
                    EventOutcome::Failure,
                )
                .with_typed_action(CONFIG_CHANGE)
                .with_summary(format!("Startup audit purge failed: {}", e))
                .with_actor_id("system");
                if let Err(rec_err) = self.audit_service.record(event) {
                    log::warn!(
                        "Failed to record startup purge failure audit event: {}",
                        rec_err
                    );
                }
            }
        }
    }

    #[allow(clippy::result_large_err)]
    fn build_default_drivers() -> Result<DefaultDriverBuild, datatab_storage::error::StorageError> {
        #[expect(
            clippy::expect_used,
            clippy::unwrap_in_result,
            reason = "internal storage bootstrap failure is unrecoverable: the \
                      application cannot start without its database, so \
                      aborting here is the intended behavior rather than \
                      propagating a `StorageError`"
        )]
        let runtime = datatab_storage::bootstrap::initialize()
            .expect("failed to initialize internal storage — cannot continue");

        Self::build_default_drivers_with_runtime(runtime)
    }

    #[allow(clippy::result_large_err)]
    fn build_default_drivers_with_runtime(
        runtime: StorageRuntime,
    ) -> Result<DefaultDriverBuild, datatab_storage::error::StorageError> {
        let drivers = Self::build_builtin_drivers();
        let external_driver_diagnostics = HashMap::new();

        let (loaded, runtime) = Self::load_app_config_from_runtime(runtime)?;

        Ok((
            BuiltDrivers {
                drivers,
                external_driver_diagnostics,
                general_settings: loaded.general_settings,
                driver_overrides: loaded.driver_overrides,
                driver_settings: loaded.driver_settings,
                hook_definitions: loaded.hook_definitions,
                hook_load_diagnostics: loaded.hook_load_diagnostics,
                protected_hook_rows: loaded.protected_hook_rows,
                services: loaded.services,
                value_ref_diagnostics: loaded.value_ref_diagnostics,
            },
            runtime,
            loaded.profiles,
            loaded.auth_profiles,
            loaded.proxy_profiles,
            loaded.ssh_tunnels,
        ))
    }

    fn load_app_config_from_runtime(
        runtime: datatab_storage::bootstrap::StorageRuntime,
    ) -> Result<
        (
            crate::config_loader::LoadedConfig,
            datatab_storage::bootstrap::StorageRuntime,
        ),
        datatab_storage::error::StorageError,
    > {
        let loaded = crate::config_loader::load_config(&runtime)?;
        Ok((loaded, runtime))
    }

    fn launch_rpc_services(
        drivers: &mut HashMap<String, Arc<dyn DbDriver>>,
        diagnostics: &mut HashMap<String, ExternalDriverDiagnostic>,
        services: Vec<ServiceConfig>,
        audit_emitter: Option<Arc<dyn datatab_ipc::ExternalAuditEmitter>>,
    ) {
        for discovery in discover_services(services) {
            let descriptor = match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => descriptor,
                RpcServiceDiscovery::InvalidConfig { diagnostic } => {
                    log::warn!(
                        "Skipping RPC service '{}': invalid launch configuration: {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                    diagnostics.insert(diagnostic.socket_id.clone(), diagnostic);
                    continue;
                }
            };

            match adapt_driver_service(
                descriptor,
                |driver_id| drivers.contains_key(driver_id),
                audit_emitter.clone(),
            ) {
                DriverServiceAdaptation::Registered { driver_id, service } => {
                    if let Some(socket_id) = driver_id.strip_prefix("rpc:") {
                        diagnostics.remove(socket_id);
                    }
                    drivers.insert(driver_id, service);
                }
                DriverServiceAdaptation::SkippedDisabled { socket_id } => {
                    log::info!("Skipping disabled service '{}'", socket_id);
                }
                DriverServiceAdaptation::SkippedNonDriver { socket_id, kind } => {
                    log::info!(
                        "Deferring non-driver RPC service '{}' of kind {:?}",
                        socket_id,
                        kind
                    );
                }
                DriverServiceAdaptation::SkippedDuplicate { socket_id } => {
                    log::warn!(
                        "Skipping external RPC service '{}': driver id already exists",
                        socket_id
                    );
                }
                DriverServiceAdaptation::ProbeFailed { diagnostic } => {
                    log::warn!(
                        "Skipping RPC service '{}': {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                    diagnostics.insert(diagnostic.socket_id.clone(), diagnostic);
                }
            }
        }
    }

    fn launch_rpc_auth_providers(
        registry: &mut AuthProviderRegistry,
        services: Vec<ServiceConfig>,
        audit_emitter: Option<Arc<dyn datatab_ipc::ExternalAuditEmitter>>,
    ) {
        Self::launch_rpc_auth_providers_batch_with(registry, services, |inputs| {
            datatab_ipc::RpcAuthProvider::probe_many(inputs)
                .into_iter()
                .map(|result| {
                    result.map(|provider| {
                        let provider = match &audit_emitter {
                            Some(emitter) => provider.with_audit_emitter(emitter.clone()),
                            None => provider,
                        };
                        Arc::new(provider) as Arc<dyn datatab_core::auth::DynAuthProvider>
                    })
                })
                .collect()
        });
    }

    pub(super) fn launch_rpc_auth_providers_batch_with<Probe>(
        registry: &mut AuthProviderRegistry,
        services: Vec<ServiceConfig>,
        probe: Probe,
    ) where
        Probe: FnOnce(
            &[(String, Option<datatab_ipc::IpcServiceLaunchConfig>)],
        ) -> Vec<
            Result<Arc<dyn datatab_core::auth::DynAuthProvider>, Box<datatab_core::DbError>>,
        >,
    {
        let discoveries = discover_services(services);
        let inputs: Vec<_> = discoveries
            .iter()
            .filter_map(|discovery| match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => {
                    auth_provider_probe_input(descriptor)
                }
                RpcServiceDiscovery::InvalidConfig { .. } => None,
            })
            .collect();
        let mut results = probe(&inputs).into_iter();
        let paired = discoveries.into_iter().map(|discovery| {
            let result = match &discovery {
                RpcServiceDiscovery::Descriptor(descriptor)
                    if auth_provider_probe_input(descriptor).is_some() =>
                {
                    Some(results.next().unwrap_or_else(|| {
                        Err(Box::new(datatab_core::DbError::connection_failed(
                            "Missing auth-provider probe result",
                        )))
                    }))
                }
                _ => None,
            };
            (discovery, result)
        });
        for (discovery, result) in paired {
            let descriptor = match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => descriptor,
                RpcServiceDiscovery::InvalidConfig { diagnostic } => {
                    log::warn!(
                        "Skipping RPC auth-provider service '{}': invalid launch configuration: {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                    continue;
                }
            };

            match adapt_auth_provider_service_with(
                descriptor,
                |provider_id| registry.get(provider_id).is_some(),
                |_, _| {
                    result.unwrap_or_else(|| {
                        Err(Box::new(datatab_core::DbError::connection_failed(
                            "Missing auth-provider probe result",
                        )))
                    })
                },
            ) {
                AuthProviderServiceAdaptation::Registered {
                    provider_id,
                    service,
                } => {
                    log::info!("Registered external RPC auth provider '{}'", provider_id);
                    registry.register(service);
                }
                AuthProviderServiceAdaptation::SkippedDisabled { socket_id } => {
                    log::info!("Skipping disabled auth-provider service '{}'", socket_id);
                }
                AuthProviderServiceAdaptation::SkippedNonAuthProvider { socket_id, kind } => {
                    log::info!(
                        "Deferring non-auth RPC service '{}' of kind {:?}",
                        socket_id,
                        kind
                    );
                }
                AuthProviderServiceAdaptation::SkippedDuplicate {
                    socket_id,
                    provider_id,
                } => {
                    log::warn!(
                        "Skipping RPC auth-provider service '{}': provider id '{}' already exists",
                        socket_id,
                        provider_id
                    );
                }
                AuthProviderServiceAdaptation::Incompatible { diagnostic }
                | AuthProviderServiceAdaptation::ProbeFailed { diagnostic } => {
                    log::warn!(
                        "Skipping RPC auth-provider service '{}': {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                }
            }
        }
    }

    fn launch_rpc_secret_providers(
        registry: &mut SecretProviderRegistry,
        services: Vec<ServiceConfig>,
    ) {
        for discovery in discover_services(services) {
            let descriptor = match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => descriptor,
                RpcServiceDiscovery::InvalidConfig { diagnostic } => {
                    log::warn!(
                        "Skipping RPC secret-provider service '{}': invalid launch configuration: {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                    continue;
                }
            };

            match adapt_secret_provider_service(descriptor, |provider_id| {
                registry.contains(provider_id)
            }) {
                SecretProviderServiceAdaptation::Registered {
                    provider_id,
                    service,
                } => {
                    log::info!("Registered external RPC secret provider '{}'", provider_id);
                    registry.register(service);
                }
                SecretProviderServiceAdaptation::SkippedDisabled { socket_id } => {
                    log::info!("Skipping disabled secret-provider service '{}'", socket_id);
                }
                SecretProviderServiceAdaptation::SkippedNonSecretProvider { socket_id, kind } => {
                    log::info!(
                        "Deferring non-secret RPC service '{}' of kind {:?}",
                        socket_id,
                        kind
                    );
                }
                SecretProviderServiceAdaptation::SkippedDuplicate {
                    socket_id,
                    provider_id,
                } => {
                    log::warn!(
                        "Skipping RPC secret-provider service '{}': provider id '{}' already exists",
                        socket_id,
                        provider_id
                    );
                }
                SecretProviderServiceAdaptation::Incompatible { diagnostic }
                | SecretProviderServiceAdaptation::ProbeFailed { diagnostic } => {
                    log::warn!(
                        "Skipping RPC secret-provider service '{}': {}",
                        diagnostic.socket_id,
                        diagnostic.summary
                    );
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn launch_rpc_services_with<Probe, Build>(
        drivers: &mut HashMap<String, Arc<dyn DbDriver>>,
        diagnostics: &mut HashMap<String, ExternalDriverDiagnostic>,
        services: Vec<ServiceConfig>,
        mut probe: Probe,
        mut build: Build,
    ) where
        Probe: FnMut(
            &str,
            Option<&IpcDriverLaunchConfig>,
        ) -> Result<DriverProbe, Box<datatab_core::DbError>>,
        Build:
            FnMut(String, String, DriverProbe, Option<IpcDriverLaunchConfig>) -> Arc<dyn DbDriver>,
    {
        for discovery in discover_services(services) {
            let descriptor = match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => descriptor,
                RpcServiceDiscovery::InvalidConfig { diagnostic } => {
                    diagnostics.insert(diagnostic.socket_id.clone(), diagnostic);
                    continue;
                }
            };

            match adapt_driver_service_with(
                descriptor,
                |driver_id| drivers.contains_key(driver_id),
                |socket_id, launch| probe(socket_id, launch),
                |driver_id, socket_id, probe_result, launch| {
                    build(driver_id, socket_id, probe_result, launch)
                },
            ) {
                DriverServiceAdaptation::Registered { driver_id, service } => {
                    if let Some(socket_id) = driver_id.strip_prefix("rpc:") {
                        diagnostics.remove(socket_id);
                    }
                    drivers.insert(driver_id, service);
                }
                DriverServiceAdaptation::SkippedDisabled { socket_id } => {
                    log::info!("Skipping disabled service '{}'", socket_id);
                }
                DriverServiceAdaptation::SkippedNonDriver { socket_id, kind } => {
                    log::info!(
                        "Deferring non-driver RPC service '{}' of kind {:?}",
                        socket_id,
                        kind
                    );
                }
                DriverServiceAdaptation::SkippedDuplicate { socket_id } => {
                    log::warn!(
                        "Skipping external RPC service '{}': driver id already exists",
                        socket_id
                    );
                }
                DriverServiceAdaptation::ProbeFailed { diagnostic } => {
                    diagnostics.insert(diagnostic.socket_id.clone(), diagnostic);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn launch_rpc_auth_providers_with<Probe>(
        registry: &mut AuthProviderRegistry,
        services: Vec<ServiceConfig>,
        mut probe: Probe,
    ) where
        Probe: FnMut(
            &str,
            Option<&datatab_ipc::IpcServiceLaunchConfig>,
        ) -> Result<
            Arc<dyn datatab_core::auth::DynAuthProvider>,
            Box<datatab_core::DbError>,
        >,
    {
        for discovery in discover_services(services) {
            let descriptor = match discovery {
                RpcServiceDiscovery::Descriptor(descriptor) => descriptor,
                RpcServiceDiscovery::InvalidConfig { .. } => continue,
            };

            match adapt_auth_provider_service_with(
                descriptor,
                |provider_id| registry.get(provider_id).is_some(),
                |socket_id, launch| probe(socket_id, launch),
            ) {
                AuthProviderServiceAdaptation::Registered { service, .. } => {
                    registry.register(service);
                }
                AuthProviderServiceAdaptation::SkippedDisabled { .. }
                | AuthProviderServiceAdaptation::SkippedNonAuthProvider { .. }
                | AuthProviderServiceAdaptation::SkippedDuplicate { .. }
                | AuthProviderServiceAdaptation::Incompatible { .. }
                | AuthProviderServiceAdaptation::ProbeFailed { .. } => {}
            }
        }
    }

    pub(super) fn build_builtin_drivers() -> HashMap<String, Arc<dyn DbDriver>> {
        #[allow(unused_mut)]
        let mut drivers: HashMap<String, Arc<dyn DbDriver>> = HashMap::new();

        #[cfg(feature = "sqlite")]
        {
            drivers.insert("sqlite".to_string(), Arc::new(SqliteDriver::new()));
        }

        #[cfg(feature = "postgres")]
        {
            drivers.insert("postgres".to_string(), Arc::new(PostgresDriver::new()));
        }

        #[cfg(feature = "mysql")]
        {
            drivers.insert(
                "mysql".to_string(),
                Arc::new(MysqlDriver::new(DbKind::MySQL)),
            );
            drivers.insert(
                "mariadb".to_string(),
                Arc::new(MysqlDriver::new(DbKind::MariaDB)),
            );
        }

        #[cfg(feature = "mongodb")]
        {
            drivers.insert("mongodb".to_string(), Arc::new(MongoDriver::new()));
        }

        #[cfg(feature = "redis")]
        {
            drivers.insert("redis".to_string(), Arc::new(RedisDriver::new()));
        }

        #[cfg(feature = "influxdb")]
        {
            drivers.insert("influxdb".to_string(), Arc::new(InfluxDriver::new()));
        }

        #[cfg(feature = "mssql")]
        {
            drivers.insert("mssql".to_string(), Arc::new(MssqlDriver::new()));
        }

        #[cfg(feature = "redshift")]
        {
            drivers.insert("redshift".to_string(), Arc::new(RedshiftDriver::new()));
        }

        #[cfg(feature = "clickhouse")]
        {
            drivers.insert("clickhouse".to_string(), Arc::new(ClickHouseDriver::new()));
        }

        #[cfg(feature = "turso")]
        {
            drivers.insert("turso".to_string(), Arc::new(TursoDriver::new()));
        }

        #[cfg(feature = "duckdb")]
        {
            drivers.insert("duckdb".to_string(), Arc::new(DuckDbDriver::new()));
        }

        #[cfg(feature = "cassandra")]
        {
            drivers.insert("cassandra".to_string(), Arc::new(CassandraDriver::new()));
        }

        drivers
    }
}
