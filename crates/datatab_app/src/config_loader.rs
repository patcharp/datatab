//! Configuration loader that reads and writes all durable config from `datatab.db` repositories.
//!
//! This is the authoritative config-loading path for the app.

use std::collections::{HashMap, HashSet};

use datatab_core::{
    AccessKind, ConnectionHook, ConnectionHookBindings, ConnectionHooks, ConnectionMcpGovernance,
    ConnectionMcpPolicyBinding, ConnectionProfile, DbKind, DriverKey, FormValues, GeneralSettings,
    GlobalOverrides, HookExecutionMode, HookFailureMode, HookKind, HookPhase, ProxyProfile,
    RpcServiceKind, ScriptLanguage, ScriptSource, ServiceConfig, SshTunnelProfile, ValueRef,
};
use datatab_storage::bootstrap::StorageRuntime;
use datatab_storage::repositories::connection_driver_configs::ConnectionDriverConfigDto;
use datatab_storage::repositories::connection_profile_governance_binding_policies::ConnectionProfileGovernanceBindingPolicyDto;
use datatab_storage::repositories::connection_profile_governance_binding_roles::ConnectionProfileGovernanceBindingRoleDto;
use datatab_storage::repositories::connection_profile_governance_bindings::ConnectionProfileGovernanceBindingDto;
use datatab_storage::repositories::connection_profile_hook_bindings::ConnectionProfileHookBindingDto;
use datatab_storage::repositories::connection_profile_hooks::ConnectionProfileHookDto;
use datatab_storage::repositories::connection_profile_settings::ConnectionProfileSettingDto;
use datatab_storage::repositories::connection_profile_value_refs::{
    ConnectionProfileValueRefDto, ValueRefLoadDiagnostic,
};
use datatab_storage::repositories::connection_profiles::ConnectionProfileDto;
use datatab_storage::repositories::driver_overrides::DriverOverridesDto;
use datatab_storage::repositories::driver_setting_values::DriverSettingValueDto;
use datatab_storage::repositories::general_settings::{
    GeneralSettingsDto, GeneralSettingsRepository,
};
use datatab_storage::repositories::hook_definitions::{
    HookDefinitionDto, HookDefinitionReplacement,
};

/// A profile save refusal that callers can present without parsing error text.
#[derive(Debug)]
pub enum ProfileSaveError {
    UnknownFormLiteral { profiles: usize },
    Database(Box<datatab_core::DbError>),
    Storage(datatab_storage::error::StorageError),
}

impl std::fmt::Display for ProfileSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownFormLiteral { profiles } => write!(
                formatter,
                "Save refused for {profiles} connection profile(s): newly supplied literal refs require a registered driver form"
            ),
            Self::Database(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ProfileSaveError {}

impl From<datatab_core::DbError> for ProfileSaveError {
    fn from(error: datatab_core::DbError) -> Self {
        Self::Database(Box::new(error))
    }
}

impl From<datatab_storage::error::StorageError> for ProfileSaveError {
    fn from(error: datatab_storage::error::StorageError) -> Self {
        Self::Storage(error)
    }
}

impl From<datatab_storage::error::RepositoryError> for ProfileSaveError {
    fn from(error: datatab_storage::error::RepositoryError) -> Self {
        Self::from(datatab_storage::error::StorageError::from(error))
    }
}

impl From<ProfileSaveError> for datatab_core::DbError {
    fn from(error: ProfileSaveError) -> Self {
        match error {
            ProfileSaveError::Database(error) => *error,
            ProfileSaveError::Storage(error) => error.into(),
            error @ ProfileSaveError::UnknownFormLiteral { .. } => {
                Self::InvalidProfile(error.to_string())
            }
        }
    }
}

pub type ProfileValueRefDiagnostics = HashMap<uuid::Uuid, Vec<ValueRefLoadDiagnostic>>;

pub fn save_general_settings(
    runtime: &StorageRuntime,
    settings: &GeneralSettings,
) -> Result<(), datatab_storage::error::StorageError> {
    save_general_settings_to(&runtime.general_settings(), settings)
}

/// Saves `settings` through a connection of its own to the database at
/// `db_path`. The repository connection of a [`StorageRuntime`] cannot leave
/// the thread that owns it, so a write made on a background thread opens its
/// own.
pub fn save_general_settings_at(
    db_path: &std::path::Path,
    settings: &GeneralSettings,
) -> Result<(), datatab_storage::error::StorageError> {
    let connection = datatab_storage::sqlite::open_database(db_path)?;
    // The repository takes the shared connection type; this one never leaves
    // the thread that opened it.
    #[allow(clippy::arc_with_non_send_sync)]
    let repo = GeneralSettingsRepository::new(std::sync::Arc::new(connection));

    save_general_settings_to(&repo, settings)
}

fn save_general_settings_to(
    repo: &GeneralSettingsRepository,
    settings: &GeneralSettings,
) -> Result<(), datatab_storage::error::StorageError> {
    let editor_row_limit = i64::try_from(settings.editor_row_limit)
        .ok()
        .filter(|limit| *limit > 0)
        .ok_or_else(|| {
            datatab_storage::error::StorageError::Data(
                "editor_row_limit must be positive and fit in i64".to_string(),
            )
        })?;

    let dto = GeneralSettingsDto {
        id: 1,
        theme: general_settings_theme_to_storage(settings.theme).to_string(),
        restore_session_on_startup: if settings.restore_session_on_startup {
            1
        } else {
            0
        },
        reopen_last_connections: if settings.reopen_last_connections {
            1
        } else {
            0
        },
        default_focus_on_startup: match settings.default_focus_on_startup {
            datatab_core::StartupFocus::LastTab => "last_tab".to_string(),
            datatab_core::StartupFocus::Sidebar => "sidebar".to_string(),
        },
        max_history_entries: settings.max_history_entries as i64,
        auto_save_interval_ms: settings.auto_save_interval_ms as i64,
        default_refresh_policy: match settings.default_refresh_policy {
            datatab_core::RefreshPolicySetting::Interval => "interval".to_string(),
            datatab_core::RefreshPolicySetting::Manual => "manual".to_string(),
        },
        default_refresh_interval_secs: settings.default_refresh_interval_secs as i32,
        max_concurrent_background_tasks: settings.max_concurrent_background_tasks as i64,
        auto_refresh_pause_on_error: if settings.auto_refresh_pause_on_error {
            1
        } else {
            0
        },
        auto_refresh_only_if_visible: if settings.auto_refresh_only_if_visible {
            1
        } else {
            0
        },
        confirm_dangerous_queries: if settings.confirm_dangerous_queries {
            1
        } else {
            0
        },
        dangerous_requires_where: if settings.dangerous_requires_where {
            1
        } else {
            0
        },
        dangerous_requires_preview: if settings.dangerous_requires_preview {
            1
        } else {
            0
        },
        style: match settings.style {
            datatab_core::AppStyle::Default => "default".to_string(),
            datatab_core::AppStyle::Compact => "compact".to_string(),
        },
        schema_snapshot_retention: settings.schema_snapshot_retention as i64,
        object_preview_size_limit_mib: settings.object_preview_size_limit_mib as i64,
        language: settings.language.clone(),
        key_value_size_limit_mib: settings.key_value_size_limit_mib as i64,
        vim_mode: if settings.vim_mode { 1 } else { 0 },
        table_alias_completion: i32::from(settings.table_alias_completion),
        table_alias_use_as: i32::from(settings.table_alias_use_as),
        editor_row_limit,
        vim_leader: settings.vim_leader.clone(),
        ui_font_family: settings.ui_font_family.clone(),
        ui_font_size: f64::from(settings.ui_font_size),
        editor_font_family: settings.editor_font_family.clone(),
        editor_font_size: f64::from(settings.editor_font_size),
        grid_font_family: settings.grid_font_family.clone(),
        grid_font_size: f64::from(settings.grid_font_size),
        toast_auto_dismiss_secs: i64::from(settings.toast_auto_dismiss_secs),
        grid_fk_labels: if settings.grid_fk_labels { 1 } else { 0 },
        scrollbar_visibility: scrollbar_visibility_to_storage(settings.scrollbar_visibility)
            .to_string(),
        workspace_inspector_width_px: settings.workspace_inspector_width_px.map(f64::from),
        send_error_reports: i32::from(settings.send_error_reports),
        updated_at: String::new(),
    };
    repo.upsert(&dto)?;

    Ok(())
}

pub fn save_driver_settings(
    runtime: &StorageRuntime,
    overrides: &HashMap<DriverKey, GlobalOverrides>,
    settings: &HashMap<DriverKey, FormValues>,
) -> Result<(), datatab_storage::error::StorageError> {
    let overrides_repo = runtime.driver_overrides();
    let values_repo = runtime.driver_setting_values();

    // The delete and replace steps below are driven by the keys in this list.
    // A failed read must fail the save: treating it as empty would delete the
    // stored rows the save meant to keep.
    let existing_overrides = overrides_repo.all()?;
    let existing_overrides_keys: std::collections::HashSet<_> = existing_overrides
        .iter()
        .map(|d| d.driver_key.clone())
        .collect();

    // Build the full set of keys present in the desired state.
    let desired: std::collections::HashSet<_> =
        overrides.keys().chain(settings.keys()).cloned().collect();

    for key in &desired {
        if let Some(ov) = overrides.get(key) {
            let dto = DriverOverridesDto {
                driver_key: key.clone(),
                refresh_policy: ov.refresh_policy.map(|rp| match rp {
                    datatab_core::RefreshPolicySetting::Interval => "interval".to_string(),
                    datatab_core::RefreshPolicySetting::Manual => "manual".to_string(),
                }),
                refresh_interval_secs: ov.refresh_interval_secs.map(|v| v as i32),
                confirm_dangerous: ov.confirm_dangerous.map(|v| if v { 1 } else { 0 }),
                requires_where: ov.requires_where.map(|v| if v { 1 } else { 0 }),
                requires_preview: ov.requires_preview.map(|v| if v { 1 } else { 0 }),
                updated_at: String::new(),
            };
            overrides_repo.upsert(&dto)?;
        } else {
            if existing_overrides_keys.contains(key) {
                overrides_repo.delete(key)?;
            }
        }

        if let Some(sv) = settings.get(key) {
            let values: Vec<DriverSettingValueDto> = sv
                .iter()
                .map(|(k, v)| DriverSettingValueDto {
                    id: uuid::Uuid::new_v4().to_string(),
                    driver_key: key.clone(),
                    setting_key: k.clone(),
                    setting_value: Some(v.clone()),
                })
                .collect();
            values_repo.replace_for_driver(key, &values)?;
        } else {
            values_repo.delete_for_driver(key)?;
        }
    }

    for key in existing_overrides_keys.difference(&desired) {
        overrides_repo.delete(key)?;
        values_repo.delete_for_driver(key)?;
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditableGlobalHook {
    pub id: Option<String>,
    pub hook: ConnectionHook,
}

impl std::ops::Deref for EditableGlobalHook {
    type Target = ConnectionHook;

    fn deref(&self) -> &Self::Target {
        &self.hook
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDefinitionSave {
    pub id: Option<String>,
    pub name: String,
    pub hook: ConnectionHook,
}

pub fn save_hook_definitions(
    runtime: &StorageRuntime,
    hooks: &[HookDefinitionSave],
    protected_ids: &[String],
) -> Result<HashMap<String, EditableGlobalHook>, datatab_storage::error::StorageError> {
    let replacements: Result<Vec<_>, _> = hooks.iter().map(hook_definition_replacement).collect();
    let saved = runtime
        .hook_definitions()
        .replace_all_atomic(&replacements?, &protected_ids.iter().cloned().collect())?;

    let hooks_by_id: HashMap<_, _> = hooks
        .iter()
        .filter_map(|hook| hook.id.as_ref().map(|id| (id.clone(), hook.hook.clone())))
        .collect();
    let hooks_by_name: HashMap<_, _> = hooks
        .iter()
        .map(|hook| (hook.name.clone(), hook.hook.clone()))
        .collect();

    Ok(saved
        .into_iter()
        .filter_map(|definition| {
            let hook = hooks_by_id
                .get(&definition.id)
                .or_else(|| hooks_by_name.get(&definition.name))?
                .clone();
            Some((
                definition.name,
                EditableGlobalHook {
                    id: Some(definition.id),
                    hook,
                },
            ))
        })
        .collect())
}

fn hook_definition_replacement(
    hook: &HookDefinitionSave,
) -> Result<HookDefinitionReplacement, datatab_storage::error::StorageError> {
    let execution_mode = match hook.hook.execution_mode {
        HookExecutionMode::Blocking => "Blocking",
        HookExecutionMode::Detached => "Detached",
    };
    let on_failure = match hook.hook.on_failure {
        HookFailureMode::Warn => "Warn",
        HookFailureMode::Ignore => "Ignore",
        HookFailureMode::Disconnect => "Disconnect",
    };
    let definition_id = hook.id.clone().unwrap_or_default();

    Ok(HookDefinitionReplacement {
        id: hook.id.clone(),
        definition: HookDefinitionDto {
            id: definition_id,
            name: hook.name.clone(),
            execution_mode: execution_mode.to_string(),
            script_ref: None,
            cwd: hook
                .hook
                .cwd
                .as_ref()
                .map(|path| path.to_string_lossy().to_string()),
            inherit_env: hook.hook.inherit_env,
            timeout_ms: hook.hook.timeout_ms.map(|value| value as i64),
            ready_signal: hook.hook.ready_signal.clone(),
            on_failure: on_failure.to_string(),
            enabled: hook.hook.enabled,
            created_at: String::new(),
            updated_at: String::new(),
            kind_json: Some(
                serde_json::to_string(&hook.hook.kind).map_err(|error| {
                    datatab_storage::error::StorageError::Data(error.to_string())
                })?,
            ),
            env_denylist: hook.hook.env_denylist.clone(),
        },
        // The canonical hook kind is persisted in `kind_json`; the legacy
        // `cfg_hook_commands` child row is never read back, so leaving it
        // unset lets the atomic replace drop any stale row instead of
        // mirroring dead data.
        command: None,
        environment: hook.hook.env.clone(),
    })
}

pub fn save_services(
    runtime: &StorageRuntime,
    services: &[ServiceConfig],
) -> Result<(), datatab_storage::error::StorageError> {
    let repo = runtime.services();

    // Propagate read errors from the repository.
    let existing_rows = repo.all()?;
    let existing_ids: std::collections::HashSet<_> =
        existing_rows.iter().map(|d| d.socket_id.clone()).collect();

    // Build the full set of IDs present in the desired state.
    let desired_ids: std::collections::HashSet<_> =
        services.iter().map(|s| s.socket_id.clone()).collect();

    // Upsert all services that are in the desired state.
    for svc in services {
        let api_contract = svc.api_contract.clone();
        let dto = datatab_storage::repositories::services::ServiceDto {
            socket_id: svc.socket_id.clone(),
            enabled: svc.enabled,
            command: svc.command.clone(),
            startup_timeout_ms: svc.startup_timeout_ms.map(|v| v as i64),
            service_kind: rpc_service_kind_to_storage(svc.kind).to_string(),
            api_family: api_contract
                .as_ref()
                .map(|contract| contract.family.clone()),
            api_major: api_contract.as_ref().map(|contract| contract.major as i64),
            api_minor: api_contract.as_ref().map(|contract| contract.minor as i64),
            created_at: String::new(),
            updated_at: String::new(),
        };
        repo.upsert(&dto)?;

        repo.set_args(&svc.socket_id, &svc.args)?;
        repo.set_env(&svc.socket_id, &svc.env)?;
    }

    // Delete services that are in DB but not in the desired state.
    for socket_id in existing_ids.difference(&desired_ids) {
        repo.delete(socket_id)?;
    }

    Ok(())
}

/// Stored literals may be retained on an unknown form, but no new literal
/// can be classified safely. Legacy rows keep the value in `ref_value`.
pub(crate) fn has_new_literal_value_refs(
    runtime: &StorageRuntime,
    profile: &ConnectionProfile,
) -> Result<bool, datatab_storage::error::StorageError> {
    use datatab_storage::repositories::connection_profile_value_refs::RefKind;

    let stored = runtime
        .connection_profiles()
        .value_refs()
        .get_for_profile(&profile.id.to_string())?;
    Ok(profile.value_refs.iter().any(|(field, reference)| {
        let ValueRef::Literal { value } = reference else {
            return false;
        };
        !stored.iter().any(|row| {
            row.ref_key == *field
                && row.load_kind() == Ok(RefKind::Literal)
                && row.literal_value.as_ref().unwrap_or(&row.ref_value) == value
        })
    }))
}

pub fn save_profiles(
    runtime: &StorageRuntime,
    profiles: &[ConnectionProfile],
    unknown_form_ids: &HashSet<uuid::Uuid>,
) -> Result<(), ProfileSaveError> {
    save_profiles_preserving_value_refs(runtime, profiles, &HashMap::new(), unknown_form_ids)
}

/// Why `profile` cannot be saved, when its kind or its config's kind is a
/// reserved driver-wire slot (`DbKind::is_reserved`). Such a kind has no
/// stored name, so the saved profile would be gone at the next start.
pub(crate) fn reserved_kind_refusal(profile: &ConnectionProfile) -> Option<String> {
    (profile.kind().is_reserved() || profile.config.kind().is_reserved()).then(|| {
        format!(
            "Connection profile '{}' cannot be saved: its driver declares a reserved database kind",
            profile.id
        )
    })
}

/// The stored form of `ConnectionProfile::keyring_secret_fields`: field ids
/// only, `None` when there are none. A list that cannot be serialized fails
/// the save rather than dropping the markers, which would lose track of the
/// keyring entries.
fn keyring_secret_fields_column(
    profile: &ConnectionProfile,
) -> Result<Option<String>, datatab_storage::error::StorageError> {
    if profile.keyring_secret_fields.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(&profile.keyring_secret_fields)
        .map(Some)
        .map_err(|error| {
            datatab_storage::error::StorageError::Data(format!(
                "could not serialize the keyring secret fields of a profile: {error}"
            ))
        })
}

fn parse_keyring_secret_fields(column: Option<&str>) -> std::collections::BTreeSet<String> {
    let Some(column) = column else {
        return std::collections::BTreeSet::new();
    };
    serde_json::from_str(column).unwrap_or_else(|error| {
        log::warn!("Ignoring an unreadable list of keyring secret fields: {error}");
        std::collections::BTreeSet::new()
    })
}

/// Saves `profiles`. A profile with a reserved kind is refused: no row is
/// written for it, the other profiles are still saved, and the returned
/// error names each refused profile and the reason. The caller classifies
/// unknown forms explicitly, separately from broken-ref preservation. Refuse
/// new literals on those forms before any profile is written.
pub(crate) fn save_profiles_preserving_value_refs(
    runtime: &StorageRuntime,
    profiles: &[ConnectionProfile],
    diagnostics: &ProfileValueRefDiagnostics,
    unknown_form_ids: &HashSet<uuid::Uuid>,
) -> Result<(), ProfileSaveError> {
    let mut refused_literals = 0;
    for profile in profiles {
        if unknown_form_ids.contains(&profile.id)
            && reserved_kind_refusal(profile).is_none()
            && has_new_literal_value_refs(runtime, profile)?
        {
            refused_literals += 1;
        }
    }
    if refused_literals > 0 {
        return Err(ProfileSaveError::UnknownFormLiteral {
            profiles: refused_literals,
        });
    }
    let repo = runtime.connection_profiles();
    let mut refused = Vec::new();

    for profile in profiles {
        if let Some(reason) = reserved_kind_refusal(profile) {
            refused.push(reason);
            continue;
        }

        let (access_kind_str, access_provider_str, ssh_tunnel_profile_id_str) =
            access_kind_columns(&profile.access_kind);

        let dto = ConnectionProfileDto {
            id: profile.id.to_string(),
            name: profile.name.clone(),
            // An external profile keeps its stored id, even none: with
            // `driver_id()` it would gain the built-in id its kind falls back
            // to, and reload with that driver's form. A built-in profile keeps
            // its built-in id, as before.
            driver_id: match profile.config {
                datatab_core::DbConfig::External { .. } => profile.driver_id.clone(),
                _ => Some(profile.driver_id()),
            },
            description: None,
            favorite: false,
            color: None,
            icon: None,
            save_password: profile.save_password,
            kind: Some(db_kind_to_str(profile.kind())),
            access_kind: access_kind_str,
            access_provider: access_provider_str,
            auth_profile_id: profile.auth_profile_id.map(|u| u.to_string()),
            proxy_profile_id: profile.proxy_profile_id.map(|u| u.to_string()),
            ssh_tunnel_profile_id: ssh_tunnel_profile_id_str,
            created_at: String::new(),
            updated_at: String::new(),
            environment: profile
                .environment
                .map(|environment| environment.as_str().to_string()),
            navigator_view: profile.navigator_view.as_str().to_string(),
            show_all_databases: profile.show_all_databases,
            read_only: profile.read_only_flag,
            keyring_secret_fields: keyring_secret_fields_column(profile)?,
        };

        repo.upsert(&dto)?;

        let profile_id = &profile.id.to_string();

        // DbConfig → connection_driver_configs (native columns)
        let driver_configs_repo = repo.driver_configs();
        driver_configs_repo.delete_for_profile(profile_id)?;
        let driver_dto =
            ConnectionDriverConfigDto::from_db_config(profile_id.to_string(), &profile.config);
        driver_configs_repo.upsert(&driver_dto)?;

        // settings_overrides → connection_profile_settings with "overrides." prefix
        let settings_repo = repo.settings();
        settings_repo.delete_by_key_prefix(profile_id, "overrides.")?;
        if let Some(ref ov) = profile.settings_overrides {
            save_global_overrides(&settings_repo, profile_id, ov)?;
        }

        // connection_settings → connection_profile_settings with "conn." prefix
        settings_repo.delete_by_key_prefix(profile_id, "conn.")?;
        if let Some(ref cs) = profile.connection_settings {
            for (k, v) in cs {
                let setting_dto = datatab_storage::repositories::connection_profile_settings::ConnectionProfileSettingDto::new(
                    profile_id.clone(),
                    format!("conn.{}", k),
                    Some(v.clone()),
                );
                settings_repo.upsert(&setting_dto)?;
            }
        }

        // hooks → connection_profile_hooks (normalized)
        let hooks_repo = repo.hooks();
        let hook_args_repo = repo.hook_args();
        let hook_envs_repo = repo.hook_envs();
        hooks_repo.delete_for_profile(profile_id)?;
        if let Some(ref hooks) = profile.hooks {
            save_connection_hooks(
                &hooks_repo,
                &hook_args_repo,
                &hook_envs_repo,
                profile_id,
                hooks,
            )?;
        }

        // hook_bindings → connection_profile_hook_bindings (proper rows)
        let bindings_repo = repo.hook_bindings();
        bindings_repo.delete_for_profile(profile_id)?;
        if let Some(ref bindings) = profile.hook_bindings {
            save_hook_bindings(&bindings_repo, profile_id, bindings)?;
        }

        // value_refs → connection_profile_value_refs
        // An unrelated save must not erase rows dropped during load.
        if !diagnostics.contains_key(&profile.id) {
            let value_refs_repo = repo.value_refs();
            value_refs_repo.delete_for_profile(profile_id)?;
            for (key, value_ref) in &profile.value_refs {
                let dto = value_ref_to_dto(profile_id, key, value_ref);
                value_refs_repo.insert(&dto)?;
            }
        }

        // access_kind params → connection_profile_access_params
        let access_params_repo = repo.access_params();
        access_params_repo.delete_for_profile(profile_id)?;
        if let Some(AccessKind::Managed { ref params, .. }) = profile.access_kind {
            access_params_repo.upsert_batch(profile_id, params)?;
        }

        // mcp_governance → governance table + binding tables
        let gov_repo = repo.governance();
        let gov_bindings_repo = repo.governance_bindings();
        gov_repo.delete_for_profile(profile_id)?;
        gov_bindings_repo.delete_for_profile(profile_id)?;
        if let Some(ref gov) = profile.mcp_governance {
            let enabled_dto =
                datatab_storage::repositories::connection_profile_governance::ConnectionProfileGovernanceDto::new(
                    profile_id.clone(),
                    "enabled".to_string(),
                    Some(gov.enabled.to_string()),
                );
            gov_repo.upsert(&enabled_dto)?;

            let gov_binding_roles_repo = repo.governance_binding_roles();
            let gov_binding_policies_repo = repo.governance_binding_policies();
            for (i, binding) in gov.policy_bindings.iter().enumerate() {
                let b_dto = ConnectionProfileGovernanceBindingDto::new(
                    profile_id.clone(),
                    binding.actor_id.clone(),
                    i as i32,
                );
                gov_bindings_repo.insert(&b_dto)?;
                for role_id in &binding.role_ids {
                    let r_dto = ConnectionProfileGovernanceBindingRoleDto::new(
                        b_dto.id.clone(),
                        role_id.clone(),
                    );
                    gov_binding_roles_repo.insert(&r_dto)?;
                }
                for policy_id in &binding.policy_ids {
                    let p_dto = ConnectionProfileGovernanceBindingPolicyDto::new(
                        b_dto.id.clone(),
                        policy_id.clone(),
                    );
                    gov_binding_policies_repo.insert(&p_dto)?;
                }
            }
        }
    }

    if !refused.is_empty() {
        return Err(datatab_storage::error::StorageError::Data(refused.join("; ")).into());
    }

    Ok(())
}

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
        // parse this one, and `save_profiles` refuses such a profile.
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

/// The config a profile row gets when it has no driver-config row. `None` for
/// a reserved wire slot, which has no config.
fn default_db_config_for_kind(kind: DbKind) -> Option<datatab_core::DbConfig> {
    let config = match kind {
        DbKind::Postgres => datatab_core::DbConfig::default_postgres(),
        DbKind::SQLite => datatab_core::DbConfig::default_sqlite(),
        DbKind::MySQL | DbKind::MariaDB => datatab_core::DbConfig::default_mysql(),
        DbKind::MongoDB => datatab_core::DbConfig::default_mongodb(),
        DbKind::Redis => datatab_core::DbConfig::default_redis(),
        DbKind::InfluxDB => datatab_core::DbConfig::default_influxdb(),
        DbKind::SqlServer => datatab_core::DbConfig::default_sqlserver(),
        DbKind::Redshift => datatab_core::DbConfig::default_redshift(),
        DbKind::ClickHouse => datatab_core::DbConfig::default_clickhouse(),
        DbKind::Turso => datatab_core::DbConfig::default_turso(),
        DbKind::DuckDB => datatab_core::DbConfig::default_duckdb(),
        DbKind::Cassandra => datatab_core::DbConfig::default_cassandra(),
        DbKind::ReservedDynamoDb
        | DbKind::ReservedCloudWatchLogs
        | DbKind::ReservedS3
        | DbKind::ReservedAwsSecrets => return None,
    };

    Some(config)
}

fn access_kind_columns(
    access_kind: &Option<AccessKind>,
) -> (Option<String>, Option<String>, Option<String>) {
    match access_kind {
        None => (None, None, None),
        Some(AccessKind::Direct) => (Some("direct".to_string()), None, None),
        Some(AccessKind::Ssh {
            ssh_tunnel_profile_id,
        }) => (
            Some("ssh".to_string()),
            None,
            Some(ssh_tunnel_profile_id.to_string()),
        ),
        Some(AccessKind::Proxy {
            proxy_profile_id: _,
        }) => (Some("proxy".to_string()), None, None),
        Some(AccessKind::Managed { provider, .. }) => {
            (Some("managed".to_string()), Some(provider.clone()), None)
        }
    }
}

fn save_global_overrides(
    settings_repo: &datatab_storage::repositories::connection_profile_settings::ConnectionProfileSettingsRepository,
    profile_id: &str,
    ov: &GlobalOverrides,
) -> Result<(), datatab_storage::error::StorageError> {
    use datatab_core::RefreshPolicySetting;
    use datatab_storage::repositories::connection_profile_settings::ConnectionProfileSettingDto;

    if let Some(ref policy) = ov.refresh_policy {
        let v = match policy {
            RefreshPolicySetting::Interval => "interval",
            RefreshPolicySetting::Manual => "manual",
        };
        settings_repo.upsert(&ConnectionProfileSettingDto::new(
            profile_id.to_string(),
            "overrides.refresh_policy".to_string(),
            Some(v.to_string()),
        ))?;
    }
    if let Some(secs) = ov.refresh_interval_secs {
        settings_repo.upsert(&ConnectionProfileSettingDto::new(
            profile_id.to_string(),
            "overrides.refresh_interval_secs".to_string(),
            Some(secs.to_string()),
        ))?;
    }
    if let Some(v) = ov.confirm_dangerous {
        settings_repo.upsert(&ConnectionProfileSettingDto::new(
            profile_id.to_string(),
            "overrides.confirm_dangerous".to_string(),
            Some(v.to_string()),
        ))?;
    }
    if let Some(v) = ov.requires_where {
        settings_repo.upsert(&ConnectionProfileSettingDto::new(
            profile_id.to_string(),
            "overrides.requires_where".to_string(),
            Some(v.to_string()),
        ))?;
    }
    if let Some(v) = ov.requires_preview {
        settings_repo.upsert(&ConnectionProfileSettingDto::new(
            profile_id.to_string(),
            "overrides.requires_preview".to_string(),
            Some(v.to_string()),
        ))?;
    }
    Ok(())
}

fn save_connection_hooks(
    hooks_repo: &datatab_storage::repositories::connection_profile_hooks::ConnectionProfileHooksRepository,
    hook_args_repo: &datatab_storage::repositories::connection_profile_hook_args::ConnectionProfileHookArgsRepository,
    hook_envs_repo: &datatab_storage::repositories::connection_profile_hook_envs::ConnectionProfileHookEnvsRepository,
    profile_id: &str,
    hooks: &ConnectionHooks,
) -> Result<(), datatab_storage::error::StorageError> {
    let phases = [
        (HookPhase::PreConnect, "pre_connect"),
        (HookPhase::PostConnect, "post_connect"),
        (HookPhase::PreDisconnect, "pre_disconnect"),
        (HookPhase::PostDisconnect, "post_disconnect"),
    ];

    for (phase, phase_str) in &phases {
        for (i, hook) in hooks.phase_hooks(*phase).iter().enumerate() {
            let hook_dto = connection_hook_to_dto(profile_id, phase_str, i as i32, hook);
            let hook_id = hook_dto.id.clone();
            hooks_repo.insert(&hook_dto)?;

            // args
            if let HookKind::Command { ref args, .. } = hook.kind {
                hook_args_repo.insert_batch(&hook_id, args)?;
            }

            // env
            hook_envs_repo.insert_batch(&hook_id, &hook.env)?;
        }
    }

    Ok(())
}

fn connection_hook_to_dto(
    profile_id: &str,
    phase: &str,
    order_index: i32,
    hook: &ConnectionHook,
) -> ConnectionProfileHookDto {
    let execution_mode = match hook.execution_mode {
        HookExecutionMode::Blocking => "blocking",
        HookExecutionMode::Detached => "detached",
    };
    let on_failure = match hook.on_failure {
        HookFailureMode::Disconnect => "disconnect",
        HookFailureMode::Warn => "warn",
        HookFailureMode::Ignore => "ignore",
    };

    let mut dto = ConnectionProfileHookDto {
        id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile_id.to_string(),
        phase: phase.to_string(),
        order_index,
        enabled: hook.enabled,
        hook_kind: String::new(),
        command: None,
        script_language: None,
        script_source_type: None,
        script_content: None,
        script_path: None,
        script_interpreter: None,
        lua_source_type: None,
        lua_content: None,
        lua_path: None,
        lua_log: true,
        lua_env_read: true,
        lua_conn_metadata: true,
        lua_process_run: false,
        cwd: hook.cwd.as_ref().map(|p| p.to_string_lossy().to_string()),
        inherit_env: hook.inherit_env,
        timeout_ms: hook.timeout_ms.map(|v| v as i64),
        execution_mode: execution_mode.to_string(),
        ready_signal: hook.ready_signal.clone(),
        on_failure: on_failure.to_string(),
        env_denylist: hook.env_denylist.clone(),
    };

    match &hook.kind {
        HookKind::Command { command, .. } => {
            dto.hook_kind = "command".to_string();
            dto.command = Some(command.clone());
        }
        HookKind::Script {
            language,
            source,
            interpreter,
        } => {
            dto.hook_kind = "script".to_string();
            dto.script_language = Some(match language {
                ScriptLanguage::Bash => "bash".to_string(),
                ScriptLanguage::Python => "python".to_string(),
            });
            dto.script_interpreter = interpreter.clone();
            match source {
                ScriptSource::Inline { content } => {
                    dto.script_source_type = Some("inline".to_string());
                    dto.script_content = Some(content.clone());
                }
                ScriptSource::File { path } => {
                    dto.script_source_type = Some("file".to_string());
                    dto.script_path = Some(path.to_string_lossy().to_string());
                }
            }
        }
        HookKind::Lua {
            source,
            capabilities,
        } => {
            dto.hook_kind = "lua".to_string();
            dto.lua_log = capabilities.logging;
            dto.lua_env_read = capabilities.env_read;
            dto.lua_conn_metadata = capabilities.connection_metadata;
            dto.lua_process_run = capabilities.process_run;
            match source {
                ScriptSource::Inline { content } => {
                    dto.lua_source_type = Some("inline".to_string());
                    dto.lua_content = Some(content.clone());
                }
                ScriptSource::File { path } => {
                    dto.lua_source_type = Some("file".to_string());
                    dto.lua_path = Some(path.to_string_lossy().to_string());
                }
            }
        }
    }

    dto
}

fn save_hook_bindings(
    bindings_repo: &datatab_storage::repositories::connection_profile_hook_bindings::ConnectionProfileHookBindingsRepository,
    profile_id: &str,
    bindings: &ConnectionHookBindings,
) -> Result<(), datatab_storage::error::StorageError> {
    use datatab_storage::repositories::connection_profile_hook_bindings::ConnectionProfileHookBindingDto;

    let phases = [
        (HookPhase::PreConnect, "pre_connect"),
        (HookPhase::PostConnect, "post_connect"),
        (HookPhase::PreDisconnect, "pre_disconnect"),
        (HookPhase::PostDisconnect, "post_disconnect"),
    ];

    for (phase, phase_str) in &phases {
        for (i, hook_id) in bindings.phase_bindings(*phase).iter().enumerate() {
            let dto = ConnectionProfileHookBindingDto::new(
                profile_id.to_string(),
                hook_id.clone(),
                phase_str.to_string(),
                i as i32,
            );
            bindings_repo.insert(&dto)?;
        }
    }

    Ok(())
}

fn value_ref_to_dto(
    profile_id: &str,
    key: &str,
    value_ref: &ValueRef,
) -> ConnectionProfileValueRefDto {
    match value_ref {
        ValueRef::Literal { value } => ConnectionProfileValueRefDto::new_literal(
            profile_id.to_string(),
            key.to_string(),
            value.clone(),
        ),
        ValueRef::Env { key: env_key } => ConnectionProfileValueRefDto::new_env(
            profile_id.to_string(),
            key.to_string(),
            env_key.clone(),
        ),
        ValueRef::Dotenv {
            path,
            key: dotenv_key,
        } => ConnectionProfileValueRefDto::new_dotenv(
            profile_id.to_string(),
            key.to_string(),
            path.clone(),
            dotenv_key.clone(),
        ),
        ValueRef::File { path, json_key } => ConnectionProfileValueRefDto::new_file(
            profile_id.to_string(),
            key.to_string(),
            path.clone(),
            json_key.clone(),
        ),
        ValueRef::Secret {
            provider,
            locator,
            json_key,
        } => ConnectionProfileValueRefDto::new_secret(
            profile_id.to_string(),
            key.to_string(),
            provider.clone(),
            locator.clone(),
            json_key.clone(),
        ),
        ValueRef::Auth { field } => ConnectionProfileValueRefDto::new_auth(
            profile_id.to_string(),
            key.to_string(),
            field.clone(),
        ),
    }
}

pub fn save_auth_profiles(
    runtime: &StorageRuntime,
    profiles: &[datatab_core::AuthProfile],
) -> Result<(), datatab_storage::error::StorageError> {
    let repo = runtime.auth_profiles();

    // Propagate read errors from the repository.
    let existing_rows = repo.all()?;
    let existing_ids: std::collections::HashSet<_> =
        existing_rows.iter().map(|d| d.id.clone()).collect();

    // Build the full set of IDs present in the desired state.
    let desired_ids: std::collections::HashSet<_> =
        profiles.iter().map(|p| p.id.to_string()).collect();

    for profile in profiles {
        let dto = datatab_storage::repositories::auth_profiles::AuthProfileDto {
            id: profile.id.to_string(),
            name: profile.name.clone(),
            provider_id: profile.provider_id.clone(),
            enabled: profile.enabled,
            created_at: String::new(),
            updated_at: String::new(),
            dangling_origin: None,
        };

        // Secret-kind fields are persisted as keyring-reference markers only;
        // the values themselves are written to the keyring by the caller
        // (AppState), never to SQLite. `fields` already excludes them.
        let secret_refs: std::collections::HashMap<String, String> = profile
            .secret_fields
            .keys()
            .map(|key| {
                (
                    key.clone(),
                    datatab_core::auth_field_secret_ref(&profile.id, key),
                )
            })
            .collect();

        if existing_ids.contains(&dto.id) {
            repo.update(&dto)?;
        } else {
            repo.insert(&dto)?;
        }

        repo.set_fields_and_secrets(&dto.id, &profile.fields, &secret_refs)?;
    }

    // Delete profiles that are in DB but not in the desired state. Rows with an
    // invalid ID are never loaded, so their absence from the desired state does
    // not mean they were deleted.
    for row in &existing_rows {
        if uuid::Uuid::parse_str(&row.id).is_err() {
            continue;
        }
        if !desired_ids.contains(&row.id) {
            repo.delete(&row.id)?;
        }
    }

    Ok(())
}

pub fn save_proxy_profiles(
    runtime: &StorageRuntime,
    profiles: &[ProxyProfile],
) -> Result<(), datatab_storage::error::StorageError> {
    let repo = runtime.proxy_profiles();

    for profile in profiles {
        let kind_str = match profile.kind {
            datatab_core::ProxyKind::Http => "Http",
            datatab_core::ProxyKind::Https => "Https",
            datatab_core::ProxyKind::Socks5 => "Socks5",
        };

        let dto = datatab_storage::repositories::proxy_profiles::ProxyProfileDto {
            id: profile.id.to_string(),
            name: profile.name.clone(),
            kind: kind_str.to_string(),
            host: profile.host.clone(),
            port: profile.port as i32,
            auth_kind: match &profile.auth {
                datatab_core::ProxyAuth::None => "none".to_string(),
                datatab_core::ProxyAuth::Basic { .. } => "basic".to_string(),
            },
            no_proxy: profile.no_proxy.clone(),
            enabled: profile.enabled,
            save_secret: profile.save_secret,
            created_at: String::new(),
            updated_at: String::new(),
        };

        // Convert ProxyAuth to ProxyAuthDto for child table
        let auth_dto = match &profile.auth {
            datatab_core::ProxyAuth::Basic { username } => {
                Some(datatab_storage::repositories::proxy_auth::ProxyAuthDto {
                    proxy_profile_id: profile.id.to_string(),
                    username: Some(username.clone()),
                    domain: None,
                    password_secret_ref: None,
                })
            }
            datatab_core::ProxyAuth::None => None,
        };

        repo.upsert(&dto, auth_dto.as_ref())?;
    }

    Ok(())
}

pub fn save_ssh_tunnels(
    runtime: &StorageRuntime,
    tunnels: &[SshTunnelProfile],
) -> Result<(), datatab_storage::error::StorageError> {
    let repo = runtime.ssh_tunnels();

    for tunnel in tunnels {
        let auth_method_str = match &tunnel.config.auth_method {
            datatab_core::SshAuthMethod::PrivateKey { .. } => "key",
            datatab_core::SshAuthMethod::Password => "password",
        };

        let dto = datatab_storage::repositories::ssh_tunnel_profiles::SshTunnelProfileDto {
            id: tunnel.id.to_string(),
            name: tunnel.name.clone(),
            host: tunnel.config.host.clone(),
            port: tunnel.config.port as i32,
            user: tunnel.config.user.clone(),
            auth_method: auth_method_str.to_string(),
            key_path: None,
            passphrase_secret_ref: None,
            password_secret_ref: None,
            save_secret: tunnel.save_secret,
            ssh_config_host: tunnel.config.ssh_config_host.clone(),
            created_at: String::new(),
            updated_at: String::new(),
        };

        // Convert SshAuthMethod to SshTunnelAuthDto for child table
        let auth_dto = match &tunnel.config.auth_method {
            datatab_core::SshAuthMethod::PrivateKey { key_path } => Some(
                datatab_storage::repositories::ssh_tunnel_auth::SshTunnelAuthDto {
                    ssh_tunnel_profile_id: tunnel.id.to_string(),
                    key_path: key_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                    password_secret_ref: None,
                    passphrase_secret_ref: None,
                },
            ),
            datatab_core::SshAuthMethod::Password => Some(
                datatab_storage::repositories::ssh_tunnel_auth::SshTunnelAuthDto {
                    ssh_tunnel_profile_id: tunnel.id.to_string(),
                    key_path: None,
                    password_secret_ref: Some(
                        "datatab:secret:ssh:password:placeholder".to_string(),
                    ),
                    passphrase_secret_ref: None,
                },
            ),
        };

        repo.upsert(&dto, auth_dto.as_ref())?;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Configuration loading (read path - already migrated)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookLoadDiagnostic {
    pub row_id: String,
    pub row_name: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedHookRow {
    pub row_id: String,
    pub row_name: Option<String>,
}

/// Loaded durable configuration from `datatab.db`.
pub struct LoadedConfig {
    pub general_settings: GeneralSettings,
    pub driver_overrides: HashMap<DriverKey, GlobalOverrides>,
    pub driver_settings: HashMap<DriverKey, FormValues>,
    pub hook_definitions: HashMap<String, EditableGlobalHook>,
    pub hook_load_diagnostics: Vec<HookLoadDiagnostic>,
    pub protected_hook_rows: Vec<ProtectedHookRow>,
    pub services: Vec<ServiceConfig>,
    pub profiles: Vec<ConnectionProfile>,
    pub value_ref_diagnostics: ProfileValueRefDiagnostics,
    pub auth_profiles: Vec<datatab_core::AuthProfile>,
    pub proxy_profiles: Vec<ProxyProfile>,
    pub ssh_tunnels: Vec<SshTunnelProfile>,
}

/// Loads all durable config domains from `datatab.db`.
///
/// Uses sensible defaults when repositories are empty (fresh install).
/// This function is the single entry point for loading all covered durable config
/// domains from SQLite storage.
pub fn load_config(
    runtime: &StorageRuntime,
) -> Result<LoadedConfig, datatab_storage::error::StorageError> {
    let profiles_repo = runtime.connection_profiles();
    let auth_repo = runtime.auth_profiles();
    let proxy_repo = runtime.proxy_profiles();
    let ssh_repo = runtime.ssh_tunnels();
    let hooks_repo = runtime.hook_definitions();
    let general_settings = load_general_settings(&runtime.general_settings())
        .map_err(|error| error.reading("general settings"))?;
    let (driver_overrides, driver_settings) = load_driver_maps(
        &runtime.driver_overrides(),
        &runtime.driver_setting_values(),
    )?;
    let (hook_definitions, hook_load_diagnostics, protected_hook_rows) =
        load_hook_definitions(&hooks_repo).map_err(|error| error.reading("hook definitions"))?;
    let services = datatab_storage::try_load_service_configs(runtime)
        .map_err(|error| error.reading("services"))?;
    // Read errors propagate instead of loading as empty lists: the save paths
    // rewrite or delete rows from the in-memory state, so a partial load followed
    // by any edit would destroy the rows that failed to read.
    let (profiles, value_ref_diagnostics) =
        load_profiles(&profiles_repo).map_err(|error| error.reading("connection profiles"))?;
    let auth_profiles =
        load_auth_profiles(&auth_repo).map_err(|error| error.reading("auth profiles"))?;
    let proxy_profiles = load_proxy_profiles(&proxy_repo, &proxy_repo.auth_repo())
        .map_err(|error| error.reading("proxy profiles"))?;
    let ssh_tunnels =
        load_ssh_tunnels(&ssh_repo).map_err(|error| error.reading("SSH tunnel profiles"))?;

    Ok(LoadedConfig {
        general_settings,
        driver_overrides,
        driver_settings,
        hook_definitions,
        hook_load_diagnostics,
        protected_hook_rows,
        services,
        profiles,
        value_ref_diagnostics,
        auth_profiles,
        proxy_profiles,
        ssh_tunnels,
    })
}

// ---------------------------------------------------------------------------
// General Settings helpers
// ---------------------------------------------------------------------------

fn load_general_settings(
    repo: &datatab_storage::repositories::general_settings::GeneralSettingsRepository,
) -> Result<GeneralSettings, datatab_storage::error::StorageError> {
    let dto = match repo.get()? {
        Some(dto) => dto,
        // No settings yet, use defaults.
        None => return Ok(GeneralSettings::default()),
    };

    Ok(GeneralSettings {
        theme: theme_setting_from_storage(&dto.theme),
        style: app_style_from_storage(&dto.style),
        restore_session_on_startup: dto.restore_session_on_startup != 0,
        reopen_last_connections: dto.reopen_last_connections != 0,
        default_focus_on_startup: match dto.default_focus_on_startup.as_str() {
            "last_tab" => datatab_core::StartupFocus::LastTab,
            _ => datatab_core::StartupFocus::Sidebar,
        },
        max_history_entries: dto.max_history_entries as usize,
        auto_save_interval_ms: dto.auto_save_interval_ms as u64,
        default_refresh_policy: match dto.default_refresh_policy.as_str() {
            "interval" => datatab_core::RefreshPolicySetting::Interval,
            _ => datatab_core::RefreshPolicySetting::Manual,
        },
        default_refresh_interval_secs: dto.default_refresh_interval_secs as u32,
        max_concurrent_background_tasks: dto.max_concurrent_background_tasks as usize,
        auto_refresh_pause_on_error: dto.auto_refresh_pause_on_error != 0,
        auto_refresh_only_if_visible: dto.auto_refresh_only_if_visible != 0,
        confirm_dangerous_queries: dto.confirm_dangerous_queries != 0,
        dangerous_requires_where: dto.dangerous_requires_where != 0,
        dangerous_requires_preview: dto.dangerous_requires_preview != 0,
        workspace_inspector_width_px: inspector_width_from_storage(
            dto.workspace_inspector_width_px,
        ),
        schema_snapshot_retention: dto.schema_snapshot_retention as usize,
        object_preview_size_limit_mib: dto.object_preview_size_limit_mib as u64,
        language: language_setting_from_storage(&dto.language),
        key_value_size_limit_mib: dto.key_value_size_limit_mib as u64,
        vim_mode: dto.vim_mode != 0,
        table_alias_completion: dto.table_alias_completion != 0,
        table_alias_use_as: dto.table_alias_use_as != 0,
        editor_row_limit: usize::try_from(dto.editor_row_limit)
            .ok()
            .filter(|value| *value > 0)
            .unwrap_or(10_000),
        vim_leader: dto.vim_leader,
        ui_font_family: GeneralSettings::normalize_font_family(dto.ui_font_family),
        ui_font_size: font_size_from_storage(
            dto.ui_font_size,
            GeneralSettings::DEFAULT_UI_FONT_SIZE,
        ),
        editor_font_family: GeneralSettings::normalize_font_family(dto.editor_font_family),
        editor_font_size: font_size_from_storage(
            dto.editor_font_size,
            GeneralSettings::DEFAULT_EDITOR_FONT_SIZE,
        ),
        grid_font_family: GeneralSettings::normalize_font_family(dto.grid_font_family),
        grid_font_size: font_size_from_storage(
            dto.grid_font_size,
            GeneralSettings::DEFAULT_GRID_FONT_SIZE,
        ),
        toast_auto_dismiss_secs: u32::try_from(dto.toast_auto_dismiss_secs)
            .unwrap_or(GeneralSettings::DEFAULT_TOAST_AUTO_DISMISS_SECS),
        grid_fk_labels: dto.grid_fk_labels != 0,
        scrollbar_visibility: scrollbar_visibility_from_storage(&dto.scrollbar_visibility),
        send_error_reports: dto.send_error_reports != 0,
    })
}

/// Converts a stored inspector width to the `f32` the settings carry. A
/// width that is not a positive finite `f32` falls back to the default.
fn inspector_width_from_storage(width: Option<f64>) -> Option<f32> {
    width
        .map(|width| width as f32)
        .filter(|width| width.is_finite() && *width > 0.0)
}

/// Converts a stored font size to the clamped `f32` the settings carry.
/// Values beyond `f32` range become infinite and fall back to `default`.
fn font_size_from_storage(size: f64, default: f32) -> f32 {
    GeneralSettings::clamp_font_size(size as f32, default)
}

fn general_settings_theme_to_storage(theme: datatab_core::ThemeSetting) -> &'static str {
    match theme {
        datatab_core::ThemeSetting::System => "system",
        datatab_core::ThemeSetting::Dark => "dark",
        datatab_core::ThemeSetting::Light => "light",
    }
}

fn theme_setting_from_storage(theme: &str) -> datatab_core::ThemeSetting {
    match theme {
        "system" => datatab_core::ThemeSetting::System,
        "light" => datatab_core::ThemeSetting::Light,
        _ => datatab_core::ThemeSetting::Dark,
    }
}

/// Maps a storage `language` string to a `GeneralSettings::language` value.
///
/// The value passes through unvalidated on purpose: the supported set of
/// languages is derived from the translation catalogs in `datatab_i18n`, and
/// this app/core layer must not duplicate it. `datatab_i18n::resolve` treats
/// any unrecognized value as "follow the system locale", so a stale or
/// not-yet-shipped language code degrades safely instead of being erased
/// here and losing the user's choice across an upgrade cycle.
fn language_setting_from_storage(language: &str) -> String {
    language.to_string()
}

/// Maps a storage `style` string to `AppStyle`.
///
/// Unknown values (including future variants from a newer binary) fall back to
/// `AppStyle::Default` so the user always gets a usable UI.
fn app_style_from_storage(style: &str) -> datatab_core::AppStyle {
    match style {
        "compact" => datatab_core::AppStyle::Compact,
        _ => datatab_core::AppStyle::Default,
    }
}

fn scrollbar_visibility_to_storage(visibility: datatab_core::ScrollbarVisibility) -> &'static str {
    match visibility {
        datatab_core::ScrollbarVisibility::WhileScrolling => "while_scrolling",
        datatab_core::ScrollbarVisibility::OnHover => "on_hover",
        datatab_core::ScrollbarVisibility::Always => "always",
    }
}

/// Maps a storage `scrollbar_visibility` string to `ScrollbarVisibility`.
///
/// Unknown values fall back to `WhileScrolling`, the behavior before the
/// setting existed.
fn scrollbar_visibility_from_storage(visibility: &str) -> datatab_core::ScrollbarVisibility {
    match visibility {
        "on_hover" => datatab_core::ScrollbarVisibility::OnHover,
        "always" => datatab_core::ScrollbarVisibility::Always,
        _ => datatab_core::ScrollbarVisibility::WhileScrolling,
    }
}

// ---------------------------------------------------------------------------
// Hook Definitions helpers
// ---------------------------------------------------------------------------
// Driver Maps helpers
// ---------------------------------------------------------------------------

type LoadedDriverMaps = (
    HashMap<DriverKey, GlobalOverrides>,
    HashMap<DriverKey, FormValues>,
);

fn load_driver_maps(
    overrides_repo: &datatab_storage::repositories::driver_overrides::DriverOverridesRepository,
    values_repo: &datatab_storage::repositories::driver_setting_values::DriverSettingValuesRepository,
) -> Result<LoadedDriverMaps, datatab_storage::error::StorageError> {
    let mut overrides = HashMap::new();
    let mut settings = HashMap::new();

    for entry in overrides_repo
        .all()
        .map_err(|error| error.reading("driver overrides"))?
    {
        let key = entry.driver_key.clone();
        let refresh_policy = entry.refresh_policy.as_ref().map(|rp| match rp.as_str() {
            "interval" => datatab_core::RefreshPolicySetting::Interval,
            _ => datatab_core::RefreshPolicySetting::Manual,
        });

        let ov = GlobalOverrides {
            refresh_policy,
            refresh_interval_secs: entry.refresh_interval_secs.map(|v| v as u32),
            confirm_dangerous: entry.confirm_dangerous.map(|v| v != 0),
            requires_where: entry.requires_where.map(|v| v != 0),
            requires_preview: entry.requires_preview.map(|v| v != 0),
        };

        if !ov.is_empty() {
            overrides.insert(key.clone(), ov);
        }

        let values = values_repo
            .get_for_driver(&key)
            .map_err(|error| error.reading("driver settings"))?;
        let mut form_values = FormValues::new();
        for v in values {
            if let Some(val) = v.setting_value {
                form_values.insert(v.setting_key, val);
            }
        }
        if !form_values.is_empty() {
            settings.insert(key, form_values);
        }
    }

    Ok((overrides, settings))
}

// ---------------------------------------------------------------------------
// Hook Definitions helpers
// ---------------------------------------------------------------------------

type LoadedHookDefinitions = (
    HashMap<String, EditableGlobalHook>,
    Vec<HookLoadDiagnostic>,
    Vec<ProtectedHookRow>,
);

fn load_hook_definitions(
    repo: &datatab_storage::repositories::hook_definitions::HookDefinitionRepository,
) -> Result<LoadedHookDefinitions, datatab_storage::error::StorageError> {
    let mut map = HashMap::new();
    let mut diagnostics = Vec::new();
    let mut protected_rows = Vec::new();

    for dto in repo.all()? {
        let row_name = Some(dto.name.clone());
        let kind = match dto.kind_json.as_deref() {
            Some(kind_json) => match serde_json::from_str(kind_json) {
                Ok(kind) => kind,
                Err(error) => {
                    diagnostics.push(HookLoadDiagnostic {
                        row_id: dto.id.clone(),
                        row_name: row_name.clone(),
                        message: format!("Invalid canonical hook payload: {error}"),
                    });
                    protected_rows.push(ProtectedHookRow {
                        row_id: dto.id,
                        row_name,
                    });
                    continue;
                }
            },
            None => match dto.script_ref.clone() {
                Some(command) => datatab_core::HookKind::Command {
                    command,
                    args: Vec::new(),
                },
                None => {
                    diagnostics.push(HookLoadDiagnostic {
                        row_id: dto.id.clone(),
                        row_name: row_name.clone(),
                        message: "Legacy hook row has no unambiguous payload".to_string(),
                    });
                    protected_rows.push(ProtectedHookRow {
                        row_id: dto.id,
                        row_name,
                    });
                    continue;
                }
            },
        };

        let env = match repo.get_env(&dto.id) {
            Ok(env) => env,
            Err(error) => {
                diagnostics.push(HookLoadDiagnostic {
                    row_id: dto.id.clone(),
                    row_name: row_name.clone(),
                    message: format!("Unable to load hook environment: {error}"),
                });
                protected_rows.push(ProtectedHookRow {
                    row_id: dto.id,
                    row_name,
                });
                continue;
            }
        };

        let execution_mode = match dto.execution_mode.as_str() {
            "Detached" => datatab_core::HookExecutionMode::Detached,
            _ => datatab_core::HookExecutionMode::Blocking,
        };
        let on_failure = match dto.on_failure.as_str() {
            "Disconnect" => datatab_core::HookFailureMode::Disconnect,
            "Ignore" => datatab_core::HookFailureMode::Ignore,
            _ => datatab_core::HookFailureMode::Warn,
        };
        let hook = datatab_core::ConnectionHook {
            enabled: dto.enabled,
            kind,
            cwd: dto.cwd.as_ref().map(std::path::PathBuf::from),
            env,
            inherit_env: dto.inherit_env,
            env_denylist: dto.env_denylist.clone(),
            timeout_ms: dto.timeout_ms.map(|v| v as u64),
            execution_mode,
            ready_signal: dto.ready_signal.clone(),
            on_failure,
        };

        map.insert(
            dto.name,
            EditableGlobalHook {
                id: Some(dto.id),
                hook,
            },
        );
    }

    Ok((map, diagnostics, protected_rows))
}

// ---------------------------------------------------------------------------
// Services helpers
// ---------------------------------------------------------------------------

fn rpc_service_kind_to_storage(kind: RpcServiceKind) -> &'static str {
    match kind {
        RpcServiceKind::Driver => "driver",
        RpcServiceKind::AuthProvider => "auth_provider",
        RpcServiceKind::SecretProvider => "secret_provider",
    }
}

// ---------------------------------------------------------------------------
// Profile helpers
// ---------------------------------------------------------------------------

/// Loads settings_overrides and connection_settings from profile settings DTOs.
fn load_profile_settings(
    settings: &[ConnectionProfileSettingDto],
) -> (Option<GlobalOverrides>, Option<FormValues>) {
    let mut settings_overrides = GlobalOverrides::default();
    let mut connection_settings = FormValues::default();
    let mut has_overrides = false;
    let mut has_conn_settings = false;

    for setting in settings {
        let key = &setting.setting_key;
        let value = setting.setting_value.as_ref();

        if key.starts_with("overrides.") {
            has_overrides = true;
            match key.as_str() {
                "overrides.refresh_policy" => {
                    if let Some(v) = value {
                        settings_overrides.refresh_policy = match v.as_str() {
                            "interval" => Some(datatab_core::RefreshPolicySetting::Interval),
                            "manual" => Some(datatab_core::RefreshPolicySetting::Manual),
                            _ => None,
                        };
                    }
                }
                "overrides.refresh_interval_secs" => {
                    if let Some(v) = value {
                        settings_overrides.refresh_interval_secs = v.parse().ok();
                    }
                }
                "overrides.confirm_dangerous" => {
                    if let Some(v) = value {
                        settings_overrides.confirm_dangerous = v.parse().ok();
                    }
                }
                "overrides.requires_where" => {
                    if let Some(v) = value {
                        settings_overrides.requires_where = v.parse().ok();
                    }
                }
                "overrides.requires_preview" => {
                    if let Some(v) = value {
                        settings_overrides.requires_preview = v.parse().ok();
                    }
                }
                _ => {}
            }
        } else if key.starts_with("conn.") {
            has_conn_settings = true;
            let conn_key = key.trim_start_matches("conn.").to_string();
            if let Some(v) = value {
                connection_settings.insert(conn_key, v.clone());
            }
        }
    }

    let settings_overrides = if has_overrides {
        Some(settings_overrides)
    } else {
        None
    };
    let connection_settings = if has_conn_settings {
        Some(connection_settings)
    } else {
        None
    };

    (settings_overrides, connection_settings)
}

/// Loads ConnectionHooks from hook DTOs.
fn load_connection_hooks_from_dtos(
    hooks: &[ConnectionProfileHookDto],
    hook_args_repo: &datatab_storage::repositories::connection_profile_hook_args::ConnectionProfileHookArgsRepository,
    hook_envs_repo: &datatab_storage::repositories::connection_profile_hook_envs::ConnectionProfileHookEnvsRepository,
) -> Result<ConnectionHooks, datatab_storage::error::StorageError> {
    let mut result = ConnectionHooks::default();

    for hook_dto in hooks {
        let phase = match hook_dto.phase.as_str() {
            "pre_connect" => HookPhase::PreConnect,
            "post_connect" => HookPhase::PostConnect,
            "pre_disconnect" => HookPhase::PreDisconnect,
            "post_disconnect" => HookPhase::PostDisconnect,
            _ => continue,
        };

        let execution_mode = match hook_dto.execution_mode.as_str() {
            "detached" => HookExecutionMode::Detached,
            _ => HookExecutionMode::Blocking,
        };

        let on_failure = match hook_dto.on_failure.as_str() {
            "disconnect" => HookFailureMode::Disconnect,
            "ignore" => HookFailureMode::Ignore,
            _ => HookFailureMode::Warn,
        };

        let kind = match hook_dto.hook_kind.as_str() {
            "command" => HookKind::Command {
                command: hook_dto.command.clone().unwrap_or_default(),
                args: vec![],
            },
            "script" => {
                let language = match hook_dto.script_language.as_deref() {
                    Some("python") => ScriptLanguage::Python,
                    Some("bash") | Some("sh") => ScriptLanguage::Bash,
                    _ => continue,
                };
                let source = match hook_dto.script_source_type.as_deref() {
                    Some("file") => match hook_dto.script_path.as_ref() {
                        Some(path) => ScriptSource::File { path: path.into() },
                        None => continue,
                    },
                    _ => ScriptSource::Inline {
                        content: hook_dto.script_content.clone().unwrap_or_default(),
                    },
                };

                HookKind::Script {
                    language,
                    source,
                    interpreter: hook_dto.script_interpreter.clone(),
                }
            }
            "lua" => {
                let source = match hook_dto.lua_source_type.as_deref() {
                    Some("file") => match hook_dto.lua_path.as_ref() {
                        Some(path) => ScriptSource::File { path: path.into() },
                        None => continue,
                    },
                    _ => ScriptSource::Inline {
                        content: hook_dto.lua_content.clone().unwrap_or_default(),
                    },
                };

                HookKind::Lua {
                    source,
                    capabilities: datatab_core::LuaCapabilities {
                        logging: hook_dto.lua_log,
                        env_read: hook_dto.lua_env_read,
                        connection_metadata: hook_dto.lua_conn_metadata,
                        process_run: hook_dto.lua_process_run,
                    },
                }
            }
            _ => continue,
        };

        let kind = match kind {
            HookKind::Command { command, .. } => HookKind::Command {
                command,
                args: hook_args_repo
                    .get_for_hook(&hook_dto.id)?
                    .into_iter()
                    .map(|arg| arg.value)
                    .collect(),
            },
            other => other,
        };

        let hook = ConnectionHook {
            enabled: hook_dto.enabled,
            kind,
            cwd: hook_dto.cwd.as_ref().map(std::path::PathBuf::from),
            env: hook_envs_repo
                .get_for_hook(&hook_dto.id)?
                .into_iter()
                .map(|env| (env.key, env.value))
                .collect(),
            inherit_env: hook_dto.inherit_env,
            env_denylist: hook_dto.env_denylist.clone(),
            timeout_ms: hook_dto.timeout_ms.map(|v| v as u64),
            execution_mode,
            ready_signal: hook_dto.ready_signal.clone(),
            on_failure,
        };

        result.phase_hooks_mut(phase).push(hook);
    }

    Ok(result)
}

/// Loads ConnectionHookBindings from binding DTOs.
fn load_hook_bindings_from_dtos(
    bindings: &[ConnectionProfileHookBindingDto],
) -> ConnectionHookBindings {
    use std::collections::HashMap;

    // Group by phase and sort by order_index
    let mut by_phase: HashMap<String, Vec<(i32, String)>> = HashMap::new();
    for b in bindings {
        by_phase
            .entry(b.phase.clone())
            .or_default()
            .push((b.order_index, b.hook_id.clone()));
    }

    // Sort each phase's bindings by order_index and extract hook names
    let mut result = ConnectionHookBindings::default();
    for (phase, mut items) in by_phase {
        items.sort_by_key(|k| k.0);
        let hook_names: Vec<String> = items.into_iter().map(|(_, name)| name).collect();
        match phase.as_str() {
            "pre_connect" => result.pre_connect = hook_names,
            "post_connect" => result.post_connect = hook_names,
            "pre_disconnect" => result.pre_disconnect = hook_names,
            "post_disconnect" => result.post_disconnect = hook_names,
            _ => {}
        }
    }

    result
}

fn warn_dropped_value_ref(profile_id: &str, diagnostic: &ValueRefLoadDiagnostic) {
    log::warn!(
        "Skipping value reference of connection profile {profile_id}: {}",
        diagnostic.message()
    );
}

fn load_profiles(
    repo: &datatab_storage::repositories::connection_profiles::ConnectionProfileRepository,
) -> Result<
    (Vec<ConnectionProfile>, ProfileValueRefDiagnostics),
    datatab_storage::error::StorageError,
> {
    let mut profiles = Vec::new();
    let mut diagnostics = ProfileValueRefDiagnostics::new();

    for dto in repo.all()? {
        let profile_id = dto.id.clone();
        match load_profile(repo, dto, &mut diagnostics) {
            Ok(Some(profile)) => profiles.push(profile),
            Ok(None) => {}
            // Leaving the profile out of memory keeps its rows intact:
            // save_profiles only writes the profiles it is given.
            Err((list, error)) => {
                log::warn!(
                    "Skipping connection profile {profile_id}: could not read its {list}: {error}"
                );
            }
        }
    }

    Ok((profiles, diagnostics))
}

/// Builds one profile from its row and child rows. `Ok(None)` skips a row that
/// cannot be represented; a failed child read is an error, never an empty list.
fn load_profile(
    repo: &datatab_storage::repositories::connection_profiles::ConnectionProfileRepository,
    dto: ConnectionProfileDto,
    diagnostics: &mut ProfileValueRefDiagnostics,
) -> Result<Option<ConnectionProfile>, (&'static str, datatab_storage::error::StorageError)> {
    let profile_id = dto.id.clone();
    let Ok(id) = uuid::Uuid::parse_str(&profile_id) else {
        return Ok(None);
    };

    // Load DbConfig from connection_driver_configs (native columns)
    let driver_configs_repo = repo.driver_configs();
    let driver_dto = driver_configs_repo
        .get_for_profile(&profile_id)
        .map_err(|error| ("driver config", error))?;
    let Some(config) = driver_dto.and_then(|d| d.to_db_config()).or_else(|| {
        // Fallback: construct default config based on kind if driver config is missing
        dto.kind.as_ref().and_then(|kind_str| {
            let kind = str_to_db_kind(kind_str)?;
            default_db_config_for_kind(kind)
        })
    }) else {
        log::warn!(
            "Dropping stored connection profile {profile_id}: it is missing a valid driver config"
        );
        return Ok(None);
    };

    // Load settings overrides and connection settings from connection_profile_settings
    let settings = repo
        .settings()
        .get_for_profile(&profile_id)
        .map_err(|error| ("settings", error))?;
    let (settings_overrides, connection_settings) = load_profile_settings(&settings);

    // Load value refs from connection_profile_value_refs
    let value_refs = repo
        .value_refs()
        .get_for_profile(&profile_id)
        .map_err(|error| ("value references", error))?;
    let value_refs_map = value_refs
        .into_iter()
        .filter_map(|vr| {
            let kind = match vr.load_kind() {
                Ok(kind) => kind,
                Err(diagnostic) => {
                    warn_dropped_value_ref(&profile_id, &diagnostic);
                    diagnostics.entry(id).or_default().push(diagnostic);
                    return None;
                }
            };
            let value_ref = match kind {
                datatab_storage::repositories::connection_profile_value_refs::RefKind::Literal => {
                    ValueRef::Literal {
                        value: vr.literal_value.unwrap_or(vr.ref_value),
                    }
                }
                datatab_storage::repositories::connection_profile_value_refs::RefKind::Env => {
                    ValueRef::Env {
                        key: vr.env_key.unwrap_or(vr.ref_value),
                    }
                }
                datatab_storage::repositories::connection_profile_value_refs::RefKind::Dotenv => {
                    let key = vr.env_key?;
                    ValueRef::Dotenv {
                        path: vr.ref_value,
                        key,
                    }
                }
                datatab_storage::repositories::connection_profile_value_refs::RefKind::File => {
                    ValueRef::File {
                        path: vr.ref_value,
                        json_key: vr.ref_json_key,
                    }
                }
                datatab_storage::repositories::connection_profile_value_refs::RefKind::Secret => {
                    let provider = vr.ref_provider?;
                    ValueRef::Secret {
                        locator: vr.secret_locator.unwrap_or(vr.ref_value),
                        provider,
                        json_key: vr.ref_json_key,
                    }
                }
                datatab_storage::repositories::connection_profile_value_refs::RefKind::Auth => {
                    ValueRef::Auth {
                        field: vr.auth_field.unwrap_or(vr.ref_value),
                    }
                }
            };
            Some((vr.ref_key, value_ref))
        })
        .collect();

    // Load access_kind from connection_profile_access_params
    let access_params = repo
        .access_params()
        .get_for_profile(&profile_id)
        .map_err(|error| ("access parameters", error))?;
    let access_kind = if dto.access_kind.as_deref() == Some("direct") {
        Some(AccessKind::Direct)
    } else if dto.access_kind.as_deref() == Some("ssh") {
        dto.ssh_tunnel_profile_id.as_ref().and_then(|s| {
            uuid::Uuid::parse_str(s).ok().map(|id| AccessKind::Ssh {
                ssh_tunnel_profile_id: id,
            })
        })
    } else if dto.access_kind.as_deref() == Some("proxy") {
        dto.proxy_profile_id.as_ref().and_then(|s| {
            uuid::Uuid::parse_str(s).ok().map(|id| AccessKind::Proxy {
                proxy_profile_id: id,
            })
        })
    } else if dto.access_kind.as_deref() == Some("managed") {
        let params = access_params
            .into_iter()
            .map(|p| (p.param_key, p.param_value))
            .collect();
        Some(AccessKind::Managed {
            provider: dto.access_provider.unwrap_or_default(),
            params,
        })
    } else {
        None
    };

    // Load hooks from connection_profile_hooks
    let hooks_dtos = repo
        .hooks()
        .get_for_profile(&profile_id)
        .map_err(|error| ("hooks", error))?;
    let hooks = if hooks_dtos.is_empty() {
        None
    } else {
        Some(
            load_connection_hooks_from_dtos(&hooks_dtos, &repo.hook_args(), &repo.hook_envs())
                .map_err(|error| ("hook arguments or environment", error))?,
        )
    };

    // Load hook bindings from connection_profile_hook_bindings
    let bindings = repo
        .hook_bindings()
        .get_for_profile(&profile_id)
        .map_err(|error| ("hook bindings", error))?;
    let hook_bindings = if bindings.is_empty() {
        None
    } else {
        Some(load_hook_bindings_from_dtos(&bindings))
    };

    // Load mcp_governance from connection_profile_governance
    let gov_enabled = repo
        .governance()
        .get_for_profile(&profile_id)
        .map_err(|error| ("MCP governance", error))?
        .into_iter()
        .find(|e| e.governance_key == "enabled")
        .and_then(|e| e.governance_value.and_then(|v| v.parse().ok()));
    let gov_bindings = repo
        .governance_bindings()
        .get_for_profile(&profile_id)
        .map_err(|error| ("MCP governance bindings", error))?;
    let mcp_governance = if gov_enabled.is_some() || !gov_bindings.is_empty() {
        let mut policy_bindings = Vec::new();
        for binding in &gov_bindings {
            let role_ids = repo
                .governance_binding_roles()
                .get_for_binding(&binding.id)
                .map_err(|error| ("MCP governance binding roles", error))?
                .into_iter()
                .map(|r| r.role_id)
                .collect();
            let policy_ids = repo
                .governance_binding_policies()
                .get_for_binding(&binding.id)
                .map_err(|error| ("MCP governance binding policies", error))?
                .into_iter()
                .map(|p| p.policy_id)
                .collect();
            policy_bindings.push(ConnectionMcpPolicyBinding {
                actor_id: binding.actor_id.clone(),
                role_ids,
                policy_ids,
            });
        }
        Some(ConnectionMcpGovernance {
            enabled: gov_enabled.unwrap_or(false),
            policy_bindings,
        })
    } else {
        None
    };

    Ok(Some(ConnectionProfile {
        id,
        name: dto.name,
        kind: dto.kind.as_ref().and_then(|k| str_to_db_kind(k)),
        driver_id: dto.driver_id,
        config,
        save_password: dto.save_password,
        settings_overrides,
        connection_settings,
        hooks,
        hook_bindings,
        proxy_profile_id: dto
            .proxy_profile_id
            .as_ref()
            .and_then(|s| uuid::Uuid::parse_str(s).ok()),
        auth_profile_id: dto
            .auth_profile_id
            .as_ref()
            .and_then(|s| uuid::Uuid::parse_str(s).ok()),
        value_refs: value_refs_map,
        access_kind,
        mcp_governance,
        read_only_flag: dto.read_only,
        environment: dto
            .environment
            .as_deref()
            .and_then(datatab_core::ConnectionEnvironment::from_id),
        navigator_view: datatab_core::NavigatorView::from_storage_str(&dto.navigator_view),
        show_all_databases: dto.show_all_databases,
        keyring_secret_fields: parse_keyring_secret_fields(dto.keyring_secret_fields.as_deref()),
    }))
}

// ---------------------------------------------------------------------------
// Auth Profile helpers
// ---------------------------------------------------------------------------

fn load_auth_profiles(
    repo: &datatab_storage::repositories::auth_profiles::AuthProfileRepository,
) -> Result<Vec<datatab_core::AuthProfile>, datatab_storage::error::StorageError> {
    let mut profiles = Vec::new();

    for dto in repo.all()? {
        // A row with an invalid ID is skipped before its fields are read, so
        // its field read cannot stop startup; `save_auth_profiles` leaves such
        // rows alone.
        let Ok(id) = uuid::Uuid::parse_str(&dto.id) else {
            log::warn!("Skipping auth profile with invalid ID '{}'", dto.id);
            continue;
        };
        // A row whose fields fail to read cannot be skipped: `save_auth_profiles`
        // deletes every stored row that is not in memory, so the next auth
        // profile edit would delete it.
        let fields = repo.get_fields(&dto.id)?;
        profiles.push(datatab_core::AuthProfile {
            id,
            name: dto.name,
            provider_id: dto.provider_id,
            fields,
            // Re-hydrated from the keyring by AppState after load, where
            // the auth-provider registry is available to identify which
            // fields are secret-kind.
            secret_fields: std::collections::HashMap::new(),
            enabled: dto.enabled,
        });
    }

    Ok(profiles)
}

// ---------------------------------------------------------------------------
// Proxy Profile helpers
// ---------------------------------------------------------------------------

fn load_proxy_profiles(
    repo: &datatab_storage::repositories::proxy_profiles::ProxyProfileRepository,
    auth_repo: &datatab_storage::repositories::proxy_auth::ProxyAuthRepository,
) -> Result<Vec<ProxyProfile>, datatab_storage::error::StorageError> {
    let mut profiles = Vec::new();

    for dto in repo.all()? {
        let Ok(id) = uuid::Uuid::parse_str(&dto.id) else {
            continue;
        };
        let auth = match dto.auth_kind.as_str() {
            "basic" => match auth_repo.get(&dto.id) {
                Ok(Some(auth_dto)) => datatab_core::ProxyAuth::Basic {
                    username: auth_dto.username.unwrap_or_default(),
                },
                Ok(None) => datatab_core::ProxyAuth::None,
                // Leaving the proxy out of memory keeps its rows intact:
                // save_proxy_profiles only upserts the profiles it is given.
                Err(error) => {
                    log::warn!(
                        "Skipping proxy profile {}: could not read its credentials: {error}",
                        dto.id
                    );
                    continue;
                }
            },
            _ => datatab_core::ProxyAuth::None,
        };
        let kind = match dto.kind.to_lowercase().as_str() {
            "http" => datatab_core::ProxyKind::Http,
            "https" => datatab_core::ProxyKind::Https,
            "socks5" | "socks" => datatab_core::ProxyKind::Socks5,
            _ => datatab_core::ProxyKind::Http,
        };
        profiles.push(ProxyProfile {
            id,
            name: dto.name,
            kind,
            host: dto.host,
            port: dto.port as u16,
            auth,
            no_proxy: dto.no_proxy,
            enabled: dto.enabled,
            save_secret: dto.save_secret,
        });
    }

    Ok(profiles)
}

// ---------------------------------------------------------------------------
// SSH Tunnel helpers
// ---------------------------------------------------------------------------

fn load_ssh_tunnels(
    repo: &datatab_storage::repositories::ssh_tunnel_profiles::SshTunnelProfileRepository,
) -> Result<Vec<SshTunnelProfile>, datatab_storage::error::StorageError> {
    let mut tunnels = Vec::new();

    for dto in repo.all()? {
        let Ok(id) = uuid::Uuid::parse_str(&dto.id) else {
            continue;
        };
        let auth_method = match dto.auth_method.as_str() {
            "key" => match repo.get_auth(&dto.id) {
                Ok(Some(auth_dto)) => datatab_core::SshAuthMethod::PrivateKey {
                    key_path: auth_dto.key_path.map(std::path::PathBuf::from),
                },
                Ok(None) => datatab_core::SshAuthMethod::PrivateKey { key_path: None },
                // Leaving the tunnel out of memory keeps its rows intact:
                // save_ssh_tunnels only upserts the profiles it is given.
                Err(error) => {
                    log::warn!(
                        "Skipping SSH tunnel profile {}: could not read its credentials: {error}",
                        dto.id
                    );
                    continue;
                }
            },
            _ => datatab_core::SshAuthMethod::Password,
        };
        let config = datatab_core::SshTunnelConfig {
            host: dto.host,
            port: dto.port as u16,
            user: dto.user,
            auth_method,
            ssh_config_host: dto.ssh_config_host,
        };
        tunnels.push(SshTunnelProfile {
            id,
            name: dto.name,
            config,
            save_secret: dto.save_secret,
        });
    }

    Ok(tunnels)
}

#[cfg(test)]
mod tests {
    mod unknown_form_guard;

    use super::{
        HookDefinitionSave, db_kind_to_str, default_db_config_for_kind,
        general_settings_theme_to_storage, load_config, save_hook_definitions, save_profiles,
        save_services, save_ssh_tunnels, str_to_db_kind, theme_setting_from_storage,
    };
    use datatab_core::{
        AccessKind, ConnectionHook, ConnectionHookBindings, ConnectionHooks, ConnectionProfile,
        DbConfig, DbKind, FormValues, GeneralSettings, GlobalOverrides, HookExecutionMode,
        HookFailureMode, HookKind, LuaCapabilities, RefreshPolicySetting, RpcServiceKind,
        ScriptLanguage, ScriptSource, ServiceConfig, SshAuthMethod, SshTunnelConfig,
        SshTunnelProfile, ThemeSetting,
    };
    use datatab_storage::bootstrap::StorageRuntime;
    use datatab_storage::repositories::connection_profiles::ConnectionProfileDto;
    use datatab_storage::repositories::general_settings::GeneralSettingsDto;
    use uuid::Uuid;

    #[test]
    fn preserving_value_refs_refuses_new_literals_before_any_write() {
        for replace_stored in [false, true] {
            let runtime = StorageRuntime::in_memory().expect("SQLite store");
            let mut stored = ConnectionProfile::new(
                "unknown form",
                DbConfig::External {
                    kind: DbKind::SQLite,
                    values: Default::default(),
                },
            );
            stored.value_refs.insert(
                "password".into(),
                datatab_core::ValueRef::literal("stored-literal"),
            );
            save_profiles(
                &runtime,
                std::slice::from_ref(&stored),
                &std::collections::HashSet::new(),
            )
            .expect("seed stored profile");
            let before = serde_json::to_value(
                runtime
                    .connection_profiles()
                    .value_refs()
                    .get_for_profile(&stored.id.to_string())
                    .expect("stored refs"),
            )
            .expect("rows");
            let mut edited = stored.clone();
            edited.name = "refused edit".into();
            edited.value_refs.insert(
                if replace_stored {
                    "password"
                } else {
                    "new_field"
                }
                .into(),
                datatab_core::ValueRef::literal("new-literal-436"),
            );
            let other = ConnectionProfile::new("must not be written", DbConfig::default_postgres());
            let preservation = [(stored.id, Vec::new())].into_iter().collect();

            let result = super::save_profiles_preserving_value_refs(
                &runtime,
                &[other, edited],
                &preservation,
                &[stored.id].into_iter().collect(),
            );

            assert!(
                result.is_err(),
                "the write seam must refuse a new literal on a preserved profile"
            );
            let loaded = load_config(&runtime).expect("reload");
            assert_eq!(loaded.profiles.len(), 1, "refuse before any profile write");
            assert_eq!(loaded.profiles[0].name, stored.name);
            assert_eq!(
                serde_json::to_value(
                    runtime
                        .connection_profiles()
                        .value_refs()
                        .get_for_profile(&stored.id.to_string())
                        .expect("stored refs")
                )
                .expect("rows"),
                before
            );
        }
    }

    #[test]
    fn preserving_value_refs_keeps_legacy_literals_and_accepts_nonliteral_edits() {
        let runtime = StorageRuntime::in_memory().expect("SQLite store");
        let mut stored = ConnectionProfile::new(
            "unknown form",
            DbConfig::External {
                kind: DbKind::SQLite,
                values: Default::default(),
            },
        );
        stored.value_refs.insert(
            "password".into(),
            datatab_core::ValueRef::literal("stored-literal"),
        );
        save_profiles(
            &runtime,
            std::slice::from_ref(&stored),
            &std::collections::HashSet::new(),
        )
        .expect("seed stored profile");
        runtime
            .open_datatab_db()
            .expect("database")
            .execute(
                "UPDATE cfg_connection_profile_value_refs SET literal_value = NULL",
                [],
            )
            .expect("legacy literal column");
        let before = serde_json::to_value(
            runtime
                .connection_profiles()
                .value_refs()
                .get_for_profile(&stored.id.to_string())
                .expect("stored refs"),
        )
        .expect("rows");
        let preservation = [(stored.id, Vec::new())].into_iter().collect();
        for keep_literal in [true, false] {
            let mut edited = stored.clone();
            edited.name = "renamed".into();
            if !keep_literal {
                edited.value_refs.clear();
            }
            edited
                .value_refs
                .insert("host".into(), datatab_core::ValueRef::env("UNUSED_HOST"));
            super::save_profiles_preserving_value_refs(
                &runtime,
                &[edited],
                &preservation,
                &[stored.id].into_iter().collect(),
            )
            .expect("safe save");
            assert_eq!(
                load_config(&runtime).expect("reload").profiles[0].name,
                "renamed"
            );
            assert_eq!(
                serde_json::to_value(
                    runtime
                        .connection_profiles()
                        .value_refs()
                        .get_for_profile(&stored.id.to_string())
                        .expect("stored refs")
                )
                .expect("rows"),
                before
            );
        }
    }

    #[test]
    fn preserving_value_refs_keeps_reserved_kind_refusal_precedence() {
        let runtime = StorageRuntime::in_memory().expect("SQLite store");
        let mut profile = ConnectionProfile::new(
            "reserved",
            DbConfig::External {
                kind: DbKind::ReservedDynamoDb,
                values: Default::default(),
            },
        );
        profile.value_refs.insert(
            "password".into(),
            datatab_core::ValueRef::literal("new-literal-436"),
        );
        let expected = save_profiles(
            &runtime,
            std::slice::from_ref(&profile),
            &std::collections::HashSet::new(),
        )
        .expect_err("reserved kind")
        .to_string();
        let preservation = [(profile.id, Vec::new())].into_iter().collect();
        let unknown_form_ids = [profile.id].into_iter().collect();
        let actual = super::save_profiles_preserving_value_refs(
            &runtime,
            &[profile],
            &preservation,
            &unknown_form_ids,
        )
        .expect_err("reserved kind")
        .to_string();
        assert_eq!(actual, expected, "keep the existing reserved-kind refusal");
        assert!(
            runtime
                .connection_profiles()
                .all()
                .expect("profiles")
                .is_empty()
        );
    }

    fn command_hook(command: &str) -> ConnectionHook {
        ConnectionHook {
            enabled: true,
            kind: HookKind::Command {
                command: command.to_string(),
                args: vec!["--quiet".to_string()],
            },
            cwd: None,
            env: [("MODE".to_string(), "test".to_string())].into(),
            inherit_env: true,
            env_denylist: vec![],
            timeout_ms: Some(1_000),
            execution_mode: HookExecutionMode::Blocking,
            ready_signal: None,
            on_failure: HookFailureMode::Warn,
        }
    }

    #[test]
    fn load_and_save_hook_definitions_preserve_loaded_and_generated_ids() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let existing = HookDefinitionSave {
            id: None,
            name: "existing".to_string(),
            hook: command_hook("echo existing"),
        };
        let saved = save_hook_definitions(&runtime, &[existing], &[]).expect("save existing hook");
        let existing_id = saved["existing"].id.clone().expect("generated existing ID");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.hook_definitions["existing"].id.as_deref(),
            Some(existing_id.as_str())
        );

        let new = HookDefinitionSave {
            id: None,
            name: "new".to_string(),
            hook: command_hook("echo new"),
        };
        let existing = HookDefinitionSave {
            id: Some(existing_id.clone()),
            name: "existing".to_string(),
            hook: command_hook("echo existing"),
        };
        let saved = save_hook_definitions(&runtime, &[existing, new], &[]).expect("save new hook");
        assert!(saved["new"].id.is_some());
        assert_ne!(saved["new"].id, saved["existing"].id);
    }

    #[test]
    fn global_hook_kinds_and_shared_fields_round_trip_losslessly() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let shared = |kind| ConnectionHook {
            enabled: false,
            kind,
            cwd: Some("/tmp/global-hooks".into()),
            env: [("GLOBAL_ENV".to_string(), "value".to_string())].into(),
            inherit_env: false,
            env_denylist: vec!["GLOBAL_SECRET".to_string()],
            timeout_ms: Some(3_000),
            execution_mode: HookExecutionMode::Detached,
            ready_signal: Some("global-ready".to_string()),
            on_failure: HookFailureMode::Ignore,
        };
        let definitions = vec![
            HookDefinitionSave {
                id: None,
                name: "command".to_string(),
                hook: shared(HookKind::Command {
                    command: "global-command".to_string(),
                    args: vec!["--global".to_string()],
                }),
            },
            HookDefinitionSave {
                id: None,
                name: "script".to_string(),
                hook: shared(HookKind::Script {
                    language: ScriptLanguage::Python,
                    source: ScriptSource::File {
                        path: "/tmp/global.py".into(),
                    },
                    interpreter: Some("python3.12".to_string()),
                }),
            },
            HookDefinitionSave {
                id: None,
                name: "lua".to_string(),
                hook: shared(HookKind::Lua {
                    source: ScriptSource::Inline {
                        content: "print('global lua')".to_string(),
                    },
                    capabilities: LuaCapabilities {
                        logging: false,
                        env_read: true,
                        connection_metadata: false,
                        process_run: true,
                    },
                }),
            },
        ];

        let saved = save_hook_definitions(&runtime, &definitions, &[])
            .expect("save global hook definitions");
        let loaded = load_config(&runtime).expect("load configuration");

        for definition in definitions {
            let persisted = loaded
                .hook_definitions
                .get(&definition.name)
                .expect("reloaded global hook");
            assert_eq!(persisted.hook, definition.hook);
            assert_eq!(persisted.id, saved[&definition.name].id);
        }
    }

    #[test]
    fn global_and_profile_hooks_preserve_empty_and_omitted_values() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let empty_hook = ConnectionHook {
            enabled: true,
            kind: HookKind::Command {
                command: "echo empty".to_string(),
                args: Vec::new(),
            },
            cwd: None,
            env: Default::default(),
            inherit_env: true,
            env_denylist: Vec::new(),
            timeout_ms: None,
            execution_mode: HookExecutionMode::Blocking,
            ready_signal: None,
            on_failure: HookFailureMode::Warn,
        };
        let defaulted_hook = ConnectionHook {
            timeout_ms: Some(0),
            ready_signal: Some(String::new()),
            ..empty_hook.clone()
        };

        save_hook_definitions(
            &runtime,
            &[
                HookDefinitionSave {
                    id: None,
                    name: "empty-global".to_string(),
                    hook: empty_hook.clone(),
                },
                HookDefinitionSave {
                    id: None,
                    name: "defaulted-global".to_string(),
                    hook: defaulted_hook.clone(),
                },
            ],
            &[],
        )
        .expect("save global hooks");

        let mut profile = ConnectionProfile::new("empty-profile", DbConfig::default_postgres());
        profile.hooks = Some(ConnectionHooks {
            pre_connect: vec![empty_hook.clone()],
            post_connect: vec![defaulted_hook.clone()],
            pre_disconnect: Vec::new(),
            post_disconnect: Vec::new(),
        });
        save_profiles(
            &runtime,
            &[profile.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profile hooks");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.hook_definitions["empty-global"].hook, empty_hook);
        assert_eq!(
            loaded.hook_definitions["defaulted-global"].hook,
            defaulted_hook
        );

        let loaded_profile = loaded
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("load profile");
        assert_eq!(loaded_profile.hooks, profile.hooks);
    }

    #[test]
    fn load_config_protects_malformed_canonical_rows_without_mutating_them() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let saved = save_hook_definitions(
            &runtime,
            &[HookDefinitionSave {
                id: None,
                name: "broken".to_string(),
                hook: command_hook("echo broken"),
            }],
            &[],
        )
        .expect("save hook");
        let row_id = saved["broken"].id.clone().expect("generated ID");

        let repo = runtime.hook_definitions();
        let mut dto = repo.get(&row_id).expect("load row").expect("saved row");
        dto.kind_json = Some("{not valid json".to_string());
        repo.update(&dto).expect("corrupt canonical payload");

        let loaded = load_config(&runtime).expect("load configuration");

        assert!(!loaded.hook_definitions.contains_key("broken"));
        assert_eq!(loaded.protected_hook_rows.len(), 1);
        assert_eq!(loaded.protected_hook_rows[0].row_id, row_id);
        assert_eq!(
            loaded.protected_hook_rows[0].row_name.as_deref(),
            Some("broken")
        );
        assert_eq!(loaded.hook_load_diagnostics.len(), 1);
        assert_eq!(
            runtime
                .hook_definitions()
                .get(&row_id)
                .expect("load row")
                .expect("row")
                .kind_json,
            Some("{not valid json".to_string())
        );
    }

    #[test]
    fn load_config_recovers_unambiguous_legacy_command_without_diagnostic() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let dto = datatab_storage::repositories::hook_definitions::HookDefinitionDto {
            id: "legacy-command".to_string(),
            name: "legacy".to_string(),
            execution_mode: "Detached".to_string(),
            script_ref: Some("echo legacy".to_string()),
            cwd: None,
            inherit_env: true,
            timeout_ms: None,
            ready_signal: None,
            on_failure: "Ignore".to_string(),
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
            env_denylist: Vec::new(),
            kind_json: None,
        };
        runtime
            .hook_definitions()
            .upsert(&dto)
            .expect("insert legacy command row");

        let loaded = load_config(&runtime).expect("load configuration");
        let recovered = loaded
            .hook_definitions
            .get("legacy")
            .expect("recover legacy command");

        assert_eq!(recovered.id.as_deref(), Some("legacy-command"));
        assert_eq!(
            recovered.hook.kind,
            HookKind::Command {
                command: "echo legacy".to_string(),
                args: Vec::new(),
            }
        );
        assert_eq!(recovered.hook.execution_mode, HookExecutionMode::Detached);
        assert_eq!(recovered.hook.on_failure, HookFailureMode::Ignore);
        assert!(loaded.hook_load_diagnostics.is_empty());
        assert!(loaded.protected_hook_rows.is_empty());
    }

    #[test]
    fn load_config_protects_ambiguous_legacy_rows_deterministically() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let dto = datatab_storage::repositories::hook_definitions::HookDefinitionDto {
            id: "legacy-row".to_string(),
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
            .upsert(&dto)
            .expect("insert legacy row");

        let first = load_config(&runtime).expect("first load");
        let second = load_config(&runtime).expect("second load");

        assert!(!first.hook_definitions.contains_key("legacy"));
        assert_eq!(first.protected_hook_rows, second.protected_hook_rows);
        assert_eq!(first.hook_load_diagnostics, second.hook_load_diagnostics);
        assert_eq!(first.protected_hook_rows[0].row_id, "legacy-row");
    }

    #[test]
    fn save_hook_definitions_renames_by_id_and_keeps_identity() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let saved = save_hook_definitions(
            &runtime,
            &[HookDefinitionSave {
                id: None,
                name: "before".to_string(),
                hook: command_hook("echo before"),
            }],
            &[],
        )
        .expect("save original hook");
        let id = saved["before"].id.clone();

        let saved = save_hook_definitions(
            &runtime,
            &[HookDefinitionSave {
                id: id.clone(),
                name: "after".to_string(),
                hook: command_hook("echo after"),
            }],
            &[],
        )
        .expect("rename hook");

        assert_eq!(saved["after"].id, id);
        assert!(
            runtime
                .hook_definitions()
                .all()
                .expect("load rows")
                .iter()
                .all(|row| row.name != "before")
        );
    }

    #[test]
    fn profile_hook_kinds_and_shared_fields_round_trip_losslessly() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let mut profile = ConnectionProfile::new("hooked", DbConfig::default_postgres());
        let shared = |kind| ConnectionHook {
            enabled: false,
            kind,
            cwd: Some("/tmp/hooks".into()),
            env: [("HOOK_ENV".to_string(), "value".to_string())].into(),
            inherit_env: false,
            env_denylist: vec!["SECRET_TOKEN".to_string()],
            timeout_ms: Some(2_000),
            execution_mode: HookExecutionMode::Detached,
            ready_signal: Some("ready".to_string()),
            on_failure: HookFailureMode::Ignore,
        };
        profile.hooks = Some(ConnectionHooks {
            pre_connect: vec![shared(HookKind::Command {
                command: "command".to_string(),
                args: vec!["--flag".to_string(), "value".to_string()],
            })],
            post_connect: vec![shared(HookKind::Script {
                language: ScriptLanguage::Python,
                source: ScriptSource::Inline {
                    content: "print('inline')".to_string(),
                },
                interpreter: Some("python3.12".to_string()),
            })],
            pre_disconnect: vec![shared(HookKind::Script {
                language: ScriptLanguage::Bash,
                source: ScriptSource::File {
                    path: "/tmp/hook.sh".into(),
                },
                interpreter: Some("bash".to_string()),
            })],
            post_disconnect: vec![
                shared(HookKind::Lua {
                    source: ScriptSource::Inline {
                        content: "print('lua inline')".to_string(),
                    },
                    capabilities: LuaCapabilities {
                        logging: false,
                        env_read: true,
                        connection_metadata: false,
                        process_run: true,
                    },
                }),
                shared(HookKind::Lua {
                    source: ScriptSource::File {
                        path: "/tmp/hook.lua".into(),
                    },
                    capabilities: LuaCapabilities::all_enabled(),
                }),
            ],
        });

        save_profiles(
            &runtime,
            &[profile.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profile hooks");
        let loaded = load_config(&runtime)
            .expect("load configuration")
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        assert_eq!(loaded.hooks, profile.hooks);
    }

    #[test]
    fn profile_hook_binding_references_definition_id_and_round_trips() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let saved = save_hook_definitions(
            &runtime,
            &[HookDefinitionSave {
                id: None,
                name: "seed-db".to_string(),
                hook: command_hook("echo seed"),
            }],
            &[],
        )
        .expect("save hook definition");
        let definition_id = saved["seed-db"]
            .id
            .clone()
            .expect("generated definition id");

        let mut profile = ConnectionProfile::new("bound", DbConfig::default_postgres());
        profile.hook_bindings = Some(ConnectionHookBindings {
            pre_connect: vec![definition_id.clone()],
            post_connect: Vec::new(),
            pre_disconnect: Vec::new(),
            post_disconnect: Vec::new(),
        });

        save_profiles(
            &runtime,
            &[profile.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profile with hook binding");

        let loaded = load_config(&runtime)
            .expect("load configuration")
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        let bindings = loaded
            .hook_bindings
            .expect("hook bindings must survive reload");

        assert_eq!(bindings.pre_connect, vec![definition_id]);
        assert!(bindings.post_connect.is_empty());
        assert!(bindings.pre_disconnect.is_empty());
        assert!(bindings.post_disconnect.is_empty());
    }

    #[test]
    fn profile_environment_round_trips_and_defaults_to_none() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut production = ConnectionProfile::new("prod", DbConfig::default_postgres());
        production.environment = Some(datatab_core::ConnectionEnvironment::Production);
        let unset = ConnectionProfile::new("unset", DbConfig::default_postgres());

        save_profiles(
            &runtime,
            &[production.clone(), unset.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profiles with environment");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let find = |id| {
            loaded
                .iter()
                .find(|candidate| candidate.id == id)
                .expect("reloaded profile")
        };

        assert_eq!(
            find(production.id).environment(),
            Some(datatab_core::ConnectionEnvironment::Production)
        );
        assert_eq!(find(unset.id).environment(), None);
    }

    #[test]
    fn profile_sidebar_options_round_trip_and_default_to_advanced_with_all_databases() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut simple = ConnectionProfile::new("simple", DbConfig::default_postgres());
        simple.navigator_view = datatab_core::NavigatorView::Simple;
        simple.show_all_databases = false;
        let mut compact = ConnectionProfile::new("compact", DbConfig::default_postgres());
        compact.navigator_view = datatab_core::NavigatorView::Compact;
        let unset = ConnectionProfile::new("unset", DbConfig::default_postgres());

        save_profiles(
            &runtime,
            &[simple.clone(), compact.clone(), unset.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profiles with navigator view");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let find = |id| {
            loaded
                .iter()
                .find(|candidate| candidate.id == id)
                .expect("reloaded profile")
        };

        assert_eq!(
            find(simple.id).navigator_view,
            datatab_core::NavigatorView::Simple
        );
        assert_eq!(
            find(compact.id).navigator_view,
            datatab_core::NavigatorView::Compact
        );
        assert_eq!(
            find(unset.id).navigator_view,
            datatab_core::NavigatorView::Advanced
        );
        assert!(!find(simple.id).show_all_databases);
        assert!(find(unset.id).show_all_databases);
    }

    #[test]
    fn profile_read_only_flag_round_trips_and_defaults_to_writable() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut locked = ConnectionProfile::new("locked", DbConfig::default_postgres());
        locked.read_only_flag = true;
        let writable = ConnectionProfile::new("writable", DbConfig::default_postgres());

        save_profiles(
            &runtime,
            &[locked.clone(), writable.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profiles with read-only flag");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let find = |id| {
            loaded
                .iter()
                .find(|candidate| candidate.id == id)
                .expect("reloaded profile")
        };

        assert!(find(locked.id).read_only_flag);
        assert!(!find(writable.id).read_only_flag);
    }

    #[test]
    fn clickhouse_tls_config_round_trips_and_preserves_legacy_mode() {
        let runtime = StorageRuntime::in_memory().expect("scratch storage");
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
                database: "default".into(),
                request_timeout_seconds: None,
                allow_insecure_http_password: false,
                ssl_mode: mode.map(str::to_string),
                ssl_root_cert_path: Some("/test-ca.pem".into()),
                ssl_client_cert_path: Some("/test-client.pem".into()),
                ssl_client_key_path: Some("/test-key.pem".into()),
            };
            let profile = ConnectionProfile::new("TLS", config.clone());
            save_profiles(
                &runtime,
                std::slice::from_ref(&profile),
                &std::collections::HashSet::new(),
            )
            .expect("save TLS paths");
            let loaded = load_config(&runtime).expect("load TLS paths").profiles;
            let restored = loaded
                .iter()
                .find(|candidate| candidate.id == profile.id)
                .expect("profile");
            assert_eq!(
                serde_json::to_value(&restored.config).unwrap(),
                serde_json::to_value(config).unwrap()
            );
        }
    }

    #[test]
    fn clickhouse_insecure_http_opt_in_round_trips_and_defaults_to_off() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let clickhouse = |allow_insecure_http_password| DbConfig::ClickHouse {
            url: "http://clickhouse.example.com:8123".to_string(),
            user: "analytics".to_string(),
            database: "events".to_string(),
            request_timeout_seconds: None,
            allow_insecure_http_password,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
        };
        let opted_in = ConnectionProfile::new("opted-in", clickhouse(true));
        let default = ConnectionProfile::new("default", clickhouse(false));

        save_profiles(
            &runtime,
            &[opted_in.clone(), default.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save clickhouse profiles");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let allows_insecure_http = |id| {
            let profile = loaded
                .iter()
                .find(|candidate| candidate.id == id)
                .expect("reloaded profile");
            matches!(
                profile.config,
                DbConfig::ClickHouse {
                    allow_insecure_http_password: true,
                    ..
                }
            )
        };

        assert!(allows_insecure_http(opted_in.id));
        assert!(!allows_insecure_http(default.id));
    }

    #[test]
    fn env_and_dotenv_value_refs_round_trip() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut profile = ConnectionProfile::new("sourced", DbConfig::default_postgres());
        profile.value_refs.insert(
            "password".to_string(),
            datatab_core::ValueRef::dotenv("~/.config/datatab/prod.env", "DB_PASSWORD"),
        );
        profile
            .value_refs
            .insert("user".to_string(), datatab_core::ValueRef::env("DB_USER"));

        save_profiles(
            &runtime,
            std::slice::from_ref(&profile),
            &std::collections::HashSet::new(),
        )
        .expect("save sourced profile");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let reloaded = loaded
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        assert!(matches!(
            reloaded.value_refs.get("password"),
            Some(datatab_core::ValueRef::Dotenv { path, key })
                if path == "~/.config/datatab/prod.env" && key == "DB_PASSWORD"
        ));
        assert!(matches!(
            reloaded.value_refs.get("user"),
            Some(datatab_core::ValueRef::Env { key }) if key == "DB_USER"
        ));
    }

    #[test]
    fn file_value_refs_round_trip_with_and_without_a_json_key() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut profile = ConnectionProfile::new("file-sourced", DbConfig::default_postgres());
        profile.value_refs.insert(
            "password".to_string(),
            datatab_core::ValueRef::file("/run/user/1000/credentials/db-password", None),
        );
        profile.value_refs.insert(
            "user".to_string(),
            datatab_core::ValueRef::file("~/.config/datatab/db.json", Some("user".to_string())),
        );

        save_profiles(
            &runtime,
            std::slice::from_ref(&profile),
            &std::collections::HashSet::new(),
        )
        .expect("save file profile");

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let reloaded = loaded
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        assert!(matches!(
            reloaded.value_refs.get("password"),
            Some(datatab_core::ValueRef::File { path, json_key: None })
                if path == "/run/user/1000/credentials/db-password"
        ));
        assert!(matches!(
            reloaded.value_refs.get("user"),
            Some(datatab_core::ValueRef::File { path, json_key: Some(json_key) })
                if path == "~/.config/datatab/db.json" && json_key == "user"
        ));
    }

    #[test]
    fn dotenv_value_ref_without_a_key_is_skipped_and_the_profile_still_loads() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut profile = ConnectionProfile::new("sourced", DbConfig::default_postgres());
        profile.value_refs.insert(
            "password".to_string(),
            datatab_core::ValueRef::dotenv("~/.config/datatab/prod.env", "DB_PASSWORD"),
        );
        profile
            .value_refs
            .insert("user".to_string(), datatab_core::ValueRef::env("DB_USER"));
        save_profiles(
            &runtime,
            std::slice::from_ref(&profile),
            &std::collections::HashSet::new(),
        )
        .expect("save sourced profile");

        let conn = runtime.open_datatab_db().expect("open runtime database");
        let updated = conn
            .execute(
                "UPDATE cfg_connection_profile_value_refs SET env_key = NULL WHERE profile_id = ?1 AND ref_key = 'password'",
                [profile.id.to_string()],
            )
            .expect("corrupt the dotenv row");
        assert_eq!(updated, 1);

        let loaded = load_config(&runtime).expect("load configuration").profiles;
        let reloaded = loaded
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("profile still loads");

        assert!(!reloaded.value_refs.contains_key("password"));
        assert!(matches!(
            reloaded.value_refs.get("user"),
            Some(datatab_core::ValueRef::Env { key }) if key == "DB_USER"
        ));
    }

    #[test]
    fn profile_hook_with_empty_command_round_trips_as_command_not_dropped() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let mut profile = ConnectionProfile::new("empty-command", DbConfig::default_postgres());

        let empty_command_hook = ConnectionHook {
            enabled: true,
            kind: HookKind::Command {
                command: String::new(),
                args: Vec::new(),
            },
            cwd: None,
            env: std::collections::HashMap::new(),
            inherit_env: true,
            env_denylist: Vec::new(),
            timeout_ms: None,
            execution_mode: HookExecutionMode::Blocking,
            ready_signal: None,
            on_failure: HookFailureMode::Disconnect,
        };

        profile.hooks = Some(ConnectionHooks {
            pre_connect: vec![empty_command_hook.clone()],
            post_connect: Vec::new(),
            pre_disconnect: Vec::new(),
            post_disconnect: Vec::new(),
        });

        save_profiles(
            &runtime,
            &[profile.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save profile hooks");
        let loaded = load_config(&runtime)
            .expect("load configuration")
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        let reloaded_hook = loaded
            .hooks
            .as_ref()
            .and_then(|hooks| hooks.pre_connect.first())
            .expect("empty-command hook must survive reload");

        assert_eq!(reloaded_hook.kind, empty_command_hook.kind);
        assert!(matches!(
            reloaded_hook.kind,
            HookKind::Command { ref command, .. } if command.is_empty()
        ));
    }

    #[test]
    fn default_db_config_for_kind_maps_mariadb_to_mysql_config() {
        assert!(matches!(
            default_db_config_for_kind(DbKind::MariaDB),
            Some(DbConfig::MySQL { .. })
        ));
        assert!(matches!(
            default_db_config_for_kind(DbKind::MySQL),
            Some(DbConfig::MySQL { .. })
        ));
    }

    #[test]
    fn default_db_config_for_kind_maps_influxdb_to_influx_config() {
        assert!(matches!(
            default_db_config_for_kind(DbKind::InfluxDB),
            Some(DbConfig::InfluxDB { .. })
        ));
    }

    #[test]
    fn clickhouse_kind_and_default_config_use_canonical_storage_name() {
        assert_eq!(db_kind_to_str(DbKind::ClickHouse), "ClickHouse");
        assert_eq!(str_to_db_kind("ClickHouse"), Some(DbKind::ClickHouse));
        assert!(matches!(
            default_db_config_for_kind(DbKind::ClickHouse),
            Some(DbConfig::ClickHouse {
                ref url,
                ref user,
                ref database,
                request_timeout_seconds: None,
                allow_insecure_http_password: false,
                ssl_mode: None,
                ..
            }) if url == "http://localhost:8123" && user == "default" && database == "default"
        ));
        let runtime = StorageRuntime::in_memory().expect("scratch storage");
        let id = uuid::Uuid::new_v4();
        let mut profile = ConnectionProfileDto::new(id, "legacy ClickHouse".into());
        profile.kind = Some("ClickHouse".into());
        runtime
            .connection_profiles()
            .insert(&profile)
            .expect("save profile without driver config");
        let loaded = load_config(&runtime).expect("load legacy profile");
        assert_eq!(loaded.profiles.len(), 1);
        assert_eq!(loaded.profiles[0].id, id);
        let DbConfig::ClickHouse { ssl_mode, .. } = &loaded.profiles[0].config else {
            panic!("expected ClickHouse config");
        };
        assert_eq!(
            ssl_mode, &None,
            "missing config keeps legacy TLS verification"
        );
        assert!(
            runtime
                .connection_profiles()
                .driver_configs()
                .get_for_profile(&id.to_string())
                .expect("read driver config")
                .is_none(),
            "loading must not create a driver-config row"
        );
    }

    #[test]
    fn theme_setting_storage_round_trip_supports_system_dark_and_light() {
        assert_eq!(
            general_settings_theme_to_storage(ThemeSetting::System),
            "system"
        );
        assert_eq!(
            general_settings_theme_to_storage(ThemeSetting::Dark),
            "dark"
        );
        assert_eq!(
            general_settings_theme_to_storage(ThemeSetting::Light),
            "light"
        );

        assert_eq!(theme_setting_from_storage("system"), ThemeSetting::System);
        assert_eq!(theme_setting_from_storage("dark"), ThemeSetting::Dark);
        assert_eq!(theme_setting_from_storage("light"), ThemeSetting::Light);
    }

    #[test]
    fn legacy_mirage_theme_storage_value_reads_back_as_dark() {
        assert_eq!(theme_setting_from_storage("mirage"), ThemeSetting::Dark);
    }

    #[test]
    fn invalid_theme_storage_value_falls_back_to_dark_without_touching_other_settings() {
        let dto = GeneralSettingsDto {
            id: 1,
            theme: "twilight".to_string(),
            restore_session_on_startup: 0,
            reopen_last_connections: 1,
            default_focus_on_startup: "last_tab".to_string(),
            max_history_entries: 222,
            auto_save_interval_ms: 999,
            default_refresh_policy: "interval".to_string(),
            default_refresh_interval_secs: 15,
            max_concurrent_background_tasks: 4,
            auto_refresh_pause_on_error: 0,
            auto_refresh_only_if_visible: 1,
            confirm_dangerous_queries: 0,
            dangerous_requires_where: 0,
            dangerous_requires_preview: 1,
            style: "default".to_string(),
            schema_snapshot_retention: 10,
            object_preview_size_limit_mib: 10,
            language: String::new(),
            key_value_size_limit_mib: 10,
            vim_mode: 0,
            editor_row_limit: 10_000,
            vim_leader: "space".to_string(),
            ui_font_family: None,
            ui_font_size: 13.0,
            editor_font_family: None,
            editor_font_size: 13.0,
            grid_font_family: None,
            grid_font_size: 12.5,
            toast_auto_dismiss_secs: 8,
            table_alias_completion: 1,
            table_alias_use_as: 0,
            grid_fk_labels: 0,
            scrollbar_visibility: "while_scrolling".to_string(),
            workspace_inspector_width_px: None,
            send_error_reports: 1,
            updated_at: String::new(),
        };

        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        runtime
            .general_settings()
            .upsert(&dto)
            .expect("save general settings dto");

        let loaded = load_config(&runtime).expect("load configuration");

        assert_eq!(loaded.general_settings.theme, ThemeSetting::Dark);
        assert!(!loaded.general_settings.restore_session_on_startup);
        assert!(loaded.general_settings.reopen_last_connections);
        assert_eq!(
            loaded.general_settings.default_focus_on_startup,
            datatab_core::StartupFocus::LastTab
        );
        assert_eq!(loaded.general_settings.max_history_entries, 222);
        assert_eq!(loaded.general_settings.auto_save_interval_ms, 999);
        assert_eq!(
            loaded.general_settings.default_refresh_policy,
            datatab_core::RefreshPolicySetting::Interval
        );
        assert_eq!(loaded.general_settings.default_refresh_interval_secs, 15);
        assert_eq!(loaded.general_settings.max_concurrent_background_tasks, 4);
        assert!(!loaded.general_settings.auto_refresh_pause_on_error);
        assert!(loaded.general_settings.auto_refresh_only_if_visible);
        assert!(!loaded.general_settings.confirm_dangerous_queries);
        assert!(!loaded.general_settings.dangerous_requires_where);
        assert!(loaded.general_settings.dangerous_requires_preview);
    }

    fn shipped_locale_ids() -> Vec<String> {
        let locales_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../datatab_i18n/locales");
        let entries = std::fs::read_dir(&locales_dir).unwrap_or_else(|error| {
            panic!(
                "failed to read shipped locales from {}: {error}",
                locales_dir.display()
            )
        });
        let mut locale_ids = Vec::new();
        for entry in entries {
            let path = entry
                .expect("locale directory entry must be readable")
                .path();
            if path.extension().and_then(std::ffi::OsStr::to_str) == Some("yml") {
                locale_ids.push(
                    path.file_stem()
                        .and_then(std::ffi::OsStr::to_str)
                        .expect("locale filename must be valid UTF-8")
                        .to_string(),
                );
            }
        }
        locale_ids.sort();
        locale_ids
    }

    #[test]
    fn unrecognized_language_storage_value_survives_load_and_save_unchanged() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let dto = GeneralSettingsDto {
            id: 1,
            theme: "dark".to_string(),
            restore_session_on_startup: 1,
            reopen_last_connections: 0,
            default_focus_on_startup: "sidebar".to_string(),
            max_history_entries: 1000,
            auto_save_interval_ms: 2000,
            default_refresh_policy: "manual".to_string(),
            default_refresh_interval_secs: 5,
            max_concurrent_background_tasks: 8,
            auto_refresh_pause_on_error: 1,
            auto_refresh_only_if_visible: 0,
            confirm_dangerous_queries: 1,
            dangerous_requires_where: 1,
            dangerous_requires_preview: 0,
            style: "default".to_string(),
            schema_snapshot_retention: 10,
            object_preview_size_limit_mib: 10,
            language: "de".to_string(),
            key_value_size_limit_mib: 10,
            vim_mode: 0,
            editor_row_limit: 10_000,
            vim_leader: "space".to_string(),
            ui_font_family: None,
            ui_font_size: 13.0,
            editor_font_family: None,
            editor_font_size: 13.0,
            grid_font_family: None,
            grid_font_size: 12.5,
            toast_auto_dismiss_secs: 8,
            table_alias_completion: 1,
            table_alias_use_as: 0,
            grid_fk_labels: 0,
            scrollbar_visibility: "while_scrolling".to_string(),
            workspace_inspector_width_px: None,
            send_error_reports: 1,
            updated_at: String::new(),
        };
        runtime
            .general_settings()
            .upsert(&dto)
            .expect("save general settings dto");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.language, "de",
            "an unrecognized language code must survive the load; datatab_i18n::resolve \
             degrades it to System without erasing the stored choice"
        );

        super::save_general_settings(&runtime, &loaded.general_settings)
            .expect("save loaded general settings");
        let saved = runtime
            .general_settings()
            .get()
            .expect("load re-saved dto")
            .expect("general settings row");
        assert_eq!(saved.language, "de");
    }

    #[test]
    fn every_shipped_language_round_trips_through_save_and_load() {
        let locale_ids = shipped_locale_ids();
        assert!(!locale_ids.is_empty(), "at least one locale must ship");

        for locale_id in locale_ids {
            let settings = GeneralSettings {
                language: locale_id.clone(),
                ..Default::default()
            };
            let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
            super::save_general_settings(&runtime, &settings).expect("save general settings");

            let dto = runtime
                .general_settings()
                .get()
                .expect("load saved dto")
                .expect("general settings row");
            assert_eq!(dto.language, locale_id);

            let loaded = load_config(&runtime).expect("load configuration");
            assert_eq!(loaded.general_settings.language, locale_id);
        }
    }

    #[test]
    fn editor_row_limit_survives_general_settings_storage_round_trip() {
        let mut value = serde_json::to_value(GeneralSettings::default())
            .expect("serialize default general settings");
        value["editor_row_limit"] = serde_json::json!(321);
        let settings: GeneralSettings =
            serde_json::from_value(value).expect("deserialize general settings");
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        super::save_general_settings(&runtime, &settings).expect("save general settings");
        let loaded = super::load_general_settings(&runtime.general_settings())
            .expect("load general settings");
        let loaded_value = serde_json::to_value(loaded).expect("serialize loaded settings");
        assert_eq!(loaded_value["editor_row_limit"], serde_json::json!(321));
    }

    #[test]
    fn editor_row_limit_overflow_rejects_save_before_upsert() {
        if usize::BITS <= 63 {
            return;
        }

        let settings = GeneralSettings {
            editor_row_limit: usize::MAX,
            ..GeneralSettings::default()
        };
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        assert!(
            super::save_general_settings(&runtime, &settings).is_err(),
            "a row limit above SQLite's i64 maximum must fail instead of being clamped"
        );
        assert_eq!(
            super::load_general_settings(&runtime.general_settings())
                .expect("load general settings")
                .editor_row_limit,
            10_000,
            "an invalid save must not upsert settings"
        );
    }

    #[test]
    fn editor_row_limit_rejects_zero() {
        let mut value = serde_json::to_value(GeneralSettings::default())
            .expect("serialize default general settings");
        value["editor_row_limit"] = serde_json::json!(0);

        assert!(
            serde_json::from_value::<GeneralSettings>(value).is_err(),
            "zero must not be accepted as an editor row limit"
        );
    }

    #[test]
    fn save_general_settings_persists_system_without_mutating_fonts_or_other_fields() {
        let settings = GeneralSettings {
            theme: ThemeSetting::System,
            max_history_entries: 77,
            auto_save_interval_ms: 1234,
            ..Default::default()
        };

        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        super::save_general_settings(&runtime, &settings).expect("save general settings");

        let dto = runtime
            .general_settings()
            .get()
            .expect("load saved dto")
            .expect("general settings row");

        assert_eq!(dto.theme, "system");
        assert_eq!(dto.max_history_entries, 77);
        assert_eq!(dto.auto_save_interval_ms, 1234);
    }

    #[test]
    fn inspector_width_round_trips_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let loaded = load_config(&runtime).expect("load default configuration");
        assert_eq!(loaded.general_settings.workspace_inspector_width_px, None);

        let settings = GeneralSettings {
            workspace_inspector_width_px: Some(420.5),
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save inspector width");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.workspace_inspector_width_px,
            Some(420.5)
        );

        let settings = GeneralSettings {
            workspace_inspector_width_px: None,
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("clear inspector width");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.workspace_inspector_width_px, None);
    }

    #[test]
    fn inspector_width_from_storage_rejects_unusable_widths() {
        assert_eq!(super::inspector_width_from_storage(None), None);
        assert_eq!(super::inspector_width_from_storage(Some(0.0)), None);
        assert_eq!(super::inspector_width_from_storage(Some(-5.0)), None);
        assert_eq!(super::inspector_width_from_storage(Some(f64::NAN)), None);
        assert_eq!(super::inspector_width_from_storage(Some(f64::MAX)), None);
        assert_eq!(
            super::inspector_width_from_storage(Some(420.5)),
            Some(420.5)
        );
    }

    #[test]
    fn scrollbar_visibility_round_trips_through_save_and_load() {
        use datatab_core::ScrollbarVisibility;

        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let loaded = load_config(&runtime).expect("load default configuration");
        assert_eq!(
            loaded.general_settings.scrollbar_visibility,
            ScrollbarVisibility::WhileScrolling
        );

        for (visibility, stored) in [
            (ScrollbarVisibility::OnHover, "on_hover"),
            (ScrollbarVisibility::Always, "always"),
            (ScrollbarVisibility::WhileScrolling, "while_scrolling"),
        ] {
            let settings = GeneralSettings {
                scrollbar_visibility: visibility,
                ..Default::default()
            };
            super::save_general_settings(&runtime, &settings).expect("save visibility");

            let dto = runtime
                .general_settings()
                .get()
                .expect("load saved dto")
                .expect("general settings row");
            assert_eq!(dto.scrollbar_visibility, stored);

            let loaded = load_config(&runtime).expect("load configuration");
            assert_eq!(loaded.general_settings.scrollbar_visibility, visibility);
        }

        assert_eq!(
            super::scrollbar_visibility_from_storage("unknown"),
            ScrollbarVisibility::WhileScrolling
        );
    }

    #[test]
    fn send_error_reports_round_trips_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let default_config = load_config(&runtime).expect("load default configuration");
        assert!(
            default_config.general_settings.send_error_reports,
            "the report offer is on until the user turns it off"
        );

        for enabled in [false, true] {
            let settings = GeneralSettings {
                send_error_reports: enabled,
                ..Default::default()
            };
            super::save_general_settings(&runtime, &settings).expect("save the switch");

            let dto = runtime
                .general_settings()
                .get()
                .expect("load saved dto")
                .expect("general settings row");
            assert_eq!(dto.send_error_reports, i32::from(enabled));

            let loaded = load_config(&runtime).expect("load configuration");
            assert_eq!(loaded.general_settings.send_error_reports, enabled);
        }
    }

    #[test]
    fn app_style_round_trips_through_save_and_load() {
        use datatab_core::AppStyle;

        // Compact round-trip
        let mut settings = GeneralSettings {
            style: AppStyle::Compact,
            ..Default::default()
        };

        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        super::save_general_settings(&runtime, &settings).expect("save compact style");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.style,
            AppStyle::Compact,
            "compact style should survive save/load"
        );

        // Default round-trip
        settings.style = AppStyle::Default;
        super::save_general_settings(&runtime, &settings).expect("save default style");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.style,
            AppStyle::Default,
            "default style should survive save/load"
        );
    }

    #[test]
    fn vim_mode_is_off_by_default_and_round_trips_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let loaded = load_config(&runtime).expect("load configuration");
        assert!(
            !loaded.general_settings.vim_mode,
            "a fresh install must not enable Vim mode"
        );

        let mut settings = GeneralSettings {
            vim_mode: true,
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save with vim mode on");
        let loaded = load_config(&runtime).expect("load configuration");
        assert!(loaded.general_settings.vim_mode);

        settings.vim_mode = false;
        super::save_general_settings(&runtime, &settings).expect("save with vim mode off");
        let loaded = load_config(&runtime).expect("load configuration");
        assert!(!loaded.general_settings.vim_mode);
    }

    #[test]
    fn vim_leader_is_space_by_default_and_round_trips_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.vim_leader, "space");

        let settings = GeneralSettings {
            vim_leader: ",".to_string(),
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save with a comma leader");
        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.vim_leader, ",");
    }

    #[test]
    fn fonts_default_to_bundled_and_round_trip_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.ui_font_family, None);
        assert_eq!(loaded.general_settings.ui_font_size, 13.0);
        assert_eq!(loaded.general_settings.editor_font_family, None);
        assert_eq!(loaded.general_settings.editor_font_size, 13.0);
        assert_eq!(loaded.general_settings.grid_font_family, None);
        assert_eq!(loaded.general_settings.grid_font_size, 12.5);

        let settings = GeneralSettings {
            ui_font_family: Some("Inter".to_string()),
            ui_font_size: 15.0,
            editor_font_family: Some("JetBrains Mono".to_string()),
            editor_font_size: 18.0,
            grid_font_family: Some("Fira Code".to_string()),
            grid_font_size: 14.5,
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save font settings");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.ui_font_family.as_deref(),
            Some("Inter")
        );
        assert_eq!(loaded.general_settings.ui_font_size, 15.0);
        assert_eq!(
            loaded.general_settings.editor_font_family.as_deref(),
            Some("JetBrains Mono")
        );
        assert_eq!(loaded.general_settings.editor_font_size, 18.0);
        assert_eq!(
            loaded.general_settings.grid_font_family.as_deref(),
            Some("Fira Code")
        );
        assert_eq!(loaded.general_settings.grid_font_size, 14.5);
    }

    #[test]
    fn toast_auto_dismiss_defaults_to_eight_and_round_trips_through_save_and_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.toast_auto_dismiss_secs, 8);

        let settings = GeneralSettings {
            toast_auto_dismiss_secs: 0,
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save toast timeout");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.toast_auto_dismiss_secs, 0,
            "zero means the stack never closes a toast on its own"
        );
    }

    #[test]
    fn table_alias_settings_default_on_without_as_and_round_trip() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let loaded = load_config(&runtime).expect("load configuration");
        assert!(loaded.general_settings.table_alias_completion);
        assert!(!loaded.general_settings.table_alias_use_as);

        let settings = GeneralSettings {
            table_alias_completion: false,
            table_alias_use_as: true,
            ..Default::default()
        };
        super::save_general_settings(&runtime, &settings).expect("save table alias settings");

        let loaded = load_config(&runtime).expect("load configuration");
        assert!(!loaded.general_settings.table_alias_completion);
        assert!(loaded.general_settings.table_alias_use_as);
    }

    #[test]
    fn out_of_range_font_sizes_and_blank_families_are_normalized_on_load() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut dto = runtime
            .general_settings()
            .get()
            .expect("load dto")
            .expect("general settings row");
        dto.ui_font_family = Some("   ".to_string());
        dto.ui_font_size = 2.0;
        dto.editor_font_family = Some("  JetBrains Mono  ".to_string());
        dto.editor_font_size = 99.0;
        dto.grid_font_family = Some(String::new());
        dto.grid_font_size = f64::INFINITY;
        runtime
            .general_settings()
            .upsert(&dto)
            .expect("upsert out-of-range fonts");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.general_settings.ui_font_family, None);
        assert_eq!(loaded.general_settings.ui_font_size, 8.0);
        assert_eq!(
            loaded.general_settings.editor_font_family.as_deref(),
            Some("JetBrains Mono")
        );
        assert_eq!(loaded.general_settings.editor_font_size, 32.0);
        assert_eq!(loaded.general_settings.grid_font_family, None);
        assert_eq!(loaded.general_settings.grid_font_size, 12.5);
    }

    #[test]
    fn unknown_style_string_in_db_falls_back_to_default() {
        use datatab_core::AppStyle;

        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        // Directly write an unknown style value into the DB.
        let dto = GeneralSettingsDto {
            id: 1,
            theme: "dark".to_string(),
            restore_session_on_startup: 1,
            reopen_last_connections: 0,
            default_focus_on_startup: "sidebar".to_string(),
            max_history_entries: 1000,
            auto_save_interval_ms: 2000,
            default_refresh_policy: "manual".to_string(),
            default_refresh_interval_secs: 5,
            max_concurrent_background_tasks: 8,
            auto_refresh_pause_on_error: 1,
            auto_refresh_only_if_visible: 0,
            confirm_dangerous_queries: 1,
            dangerous_requires_where: 1,
            dangerous_requires_preview: 0,
            style: "ultracompact".to_string(), // unknown value
            schema_snapshot_retention: 10,
            object_preview_size_limit_mib: 10,
            language: String::new(),
            key_value_size_limit_mib: 10,
            vim_mode: 0,
            editor_row_limit: 10_000,
            vim_leader: "space".to_string(),
            ui_font_family: None,
            ui_font_size: 13.0,
            editor_font_family: None,
            editor_font_size: 13.0,
            grid_font_family: None,
            grid_font_size: 12.5,
            toast_auto_dismiss_secs: 8,
            table_alias_completion: 1,
            table_alias_use_as: 0,
            grid_fk_labels: 0,
            scrollbar_visibility: "while_scrolling".to_string(),
            workspace_inspector_width_px: None,
            send_error_reports: 1,
            updated_at: String::new(),
        };
        runtime
            .general_settings()
            .upsert(&dto)
            .expect("upsert with unknown style");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(
            loaded.general_settings.style,
            AppStyle::Default,
            "unknown style string should fall back to Default"
        );
    }

    #[test]
    fn failed_service_child_read_fails_the_load_and_keeps_stored_rows() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let stored = ServiceConfig {
            socket_id: "stored.sock".to_string(),
            enabled: true,
            command: Some("stored-host".to_string()),
            args: vec!["--stored-arg".to_string()],
            env: [("STORED_KEY".to_string(), "stored-value".to_string())].into(),
            startup_timeout_ms: Some(5_000),
            kind: RpcServiceKind::Driver,
            api_contract: None,
        };
        save_services(&runtime, std::slice::from_ref(&stored)).expect("save stored service");
        let before = serde_json::to_value(
            load_config(&runtime)
                .expect("load stored service")
                .services
                .into_iter()
                .find(|service| service.socket_id == stored.socket_id)
                .expect("stored service loads"),
        )
        .expect("stored service JSON");

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch("ALTER TABLE cfg_service_args RENAME TO broken_service_args")
            .expect("break the service args table");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "unreadable service args must fail the load, not load as an empty list that \
                 the next save_services would turn into a delete"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("services"),
            "the error must name the list that failed: {error}"
        );

        conn.execute_batch("ALTER TABLE broken_service_args RENAME TO cfg_service_args")
            .expect("restore the service args table");

        let reloaded = load_config(&runtime).expect("reload configuration");
        save_services(&runtime, &reloaded.services).expect("save the loaded services");

        let after = serde_json::to_value(
            load_config(&runtime)
                .expect("reload after saving")
                .services
                .into_iter()
                .find(|service| service.socket_id == stored.socket_id)
                .expect("the stored service survives the next save"),
        )
        .expect("stored service JSON");
        assert_eq!(after, before, "no stored row of the service may change");
    }

    #[test]
    fn failed_connection_list_read_fails_the_load_and_keeps_stored_rows() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut stored = ConnectionProfile::new("stored", DbConfig::default_postgres());
        stored.value_refs.insert(
            "password".into(),
            datatab_core::ValueRef::literal("stored-literal"),
        );
        stored.hooks = Some(ConnectionHooks {
            pre_connect: vec![command_hook("echo stored")],
            ..ConnectionHooks::default()
        });
        save_profiles(
            &runtime,
            std::slice::from_ref(&stored),
            &std::collections::HashSet::new(),
        )
        .expect("save stored profile");
        let before = serde_json::to_value(
            load_config(&runtime)
                .expect("load stored profile")
                .profiles
                .into_iter()
                .find(|profile| profile.id == stored.id)
                .expect("stored profile loads"),
        )
        .expect("stored profile JSON");

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch(
            "ALTER TABLE cfg_connection_profiles RENAME TO broken_connection_profiles",
        )
        .expect("break the connection list");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "an unreadable connection list must fail the load, not load as an empty list \
                 that a later save would write back"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("connection profiles"),
            "the error must name the list that failed: {error}"
        );

        conn.execute_batch(
            "ALTER TABLE broken_connection_profiles RENAME TO cfg_connection_profiles",
        )
        .expect("restore the connection list");

        let other = ConnectionProfile::new("other", DbConfig::default_postgres());
        save_profiles(&runtime, &[other], &std::collections::HashSet::new())
            .expect("save another profile");

        let after = serde_json::to_value(
            load_config(&runtime)
                .expect("reload configuration")
                .profiles
                .into_iter()
                .find(|profile| profile.id == stored.id)
                .expect("the stored profile survives the save of another profile"),
        )
        .expect("stored profile JSON");
        assert_eq!(after, before, "no stored row of the profile may change");
    }

    #[test]
    fn failed_auth_profile_list_read_fails_the_load_and_deletes_nothing_on_save() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let stored = datatab_core::AuthProfile {
            id: Uuid::new_v4(),
            name: "stored".to_string(),
            provider_id: "aws-sso".to_string(),
            fields: [("region".to_string(), "eu-west-1".to_string())].into(),
            secret_fields: std::collections::HashMap::new(),
            enabled: true,
        };
        super::save_auth_profiles(&runtime, std::slice::from_ref(&stored))
            .expect("save stored auth profile");

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch("ALTER TABLE cfg_auth_profiles RENAME TO broken_auth_profiles")
            .expect("break the auth profile list");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "an unreadable auth profile list must fail the load, not load as an empty list \
                 that the next save_auth_profiles would turn into a delete"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("auth profiles"),
            "the error must name the list that failed: {error}"
        );

        let other = datatab_core::AuthProfile {
            id: Uuid::new_v4(),
            name: "other".to_string(),
            provider_id: "aws-sso".to_string(),
            fields: std::collections::HashMap::new(),
            secret_fields: std::collections::HashMap::new(),
            enabled: true,
        };
        assert!(
            super::save_auth_profiles(&runtime, std::slice::from_ref(&other)).is_err(),
            "a save cannot read the list either, so it must delete nothing"
        );

        conn.execute_batch("ALTER TABLE broken_auth_profiles RENAME TO cfg_auth_profiles")
            .expect("restore the auth profile list");

        let reloaded = load_config(&runtime).expect("reload configuration");
        assert!(
            reloaded
                .auth_profiles
                .iter()
                .any(|profile| profile.id == stored.id),
            "the stored auth profile must survive the failed read and the save"
        );
    }

    #[test]
    fn saving_auth_profiles_keeps_rows_with_an_invalid_id() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute(
            "INSERT INTO cfg_auth_profiles (id, name, provider_id, enabled) \
             VALUES ('not-a-uuid', 'legacy', 'aws-sso', 1)",
            [],
        )
        .expect("insert invalid-id row");

        let loaded = load_config(&runtime).expect("load configuration");
        assert!(
            loaded.auth_profiles.is_empty(),
            "an invalid ID is skipped, not an error"
        );

        super::save_auth_profiles(&runtime, &loaded.auth_profiles).expect("save auth profiles");

        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM cfg_auth_profiles WHERE id = 'not-a-uuid'",
                [],
                |row| row.get(0),
            )
            .expect("count rows");
        assert_eq!(remaining, 1, "the skipped row must survive the save");
    }

    #[test]
    fn profile_with_unreadable_hooks_is_skipped_and_keeps_its_rows_after_the_next_save() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut stored = ConnectionProfile::new("with-hooks", DbConfig::default_postgres());
        stored.hooks = Some(ConnectionHooks {
            pre_connect: vec![command_hook("echo stored")],
            ..ConnectionHooks::default()
        });
        save_profiles(
            &runtime,
            std::slice::from_ref(&stored),
            &std::collections::HashSet::new(),
        )
        .expect("save stored profile");

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch("ALTER TABLE cfg_connection_profile_hooks RENAME TO broken_hooks")
            .expect("break the hooks table");

        let loaded =
            load_config(&runtime).expect("a failed child read skips the profile, not the load");
        assert!(
            loaded
                .profiles
                .iter()
                .all(|profile| profile.id != stored.id),
            "the profile whose hooks cannot be read must be left out of memory"
        );

        conn.execute_batch("ALTER TABLE broken_hooks RENAME TO cfg_connection_profile_hooks")
            .expect("restore the hooks table");

        let other = ConnectionProfile::new("other", DbConfig::default_postgres());
        save_profiles(&runtime, &[other], &std::collections::HashSet::new())
            .expect("save another profile");

        let reloaded = load_config(&runtime).expect("reload configuration");
        let reloaded_profile = reloaded
            .profiles
            .iter()
            .find(|profile| profile.id == stored.id)
            .expect("the skipped profile is still stored");
        assert_eq!(
            reloaded_profile.hooks, stored.hooks,
            "the stored hooks must survive the next save"
        );
    }

    fn stored_driver_settings() -> (
        std::collections::HashMap<datatab_core::DriverKey, GlobalOverrides>,
        std::collections::HashMap<datatab_core::DriverKey, FormValues>,
    ) {
        let overrides = [(
            "postgres".to_string(),
            GlobalOverrides {
                refresh_policy: Some(RefreshPolicySetting::Interval),
                refresh_interval_secs: Some(30),
                confirm_dangerous: Some(true),
                requires_where: Some(true),
                requires_preview: Some(false),
            },
        )]
        .into_iter()
        .collect();
        let settings = [(
            "postgres".to_string(),
            [("host".to_string(), "stored-host".to_string())]
                .into_iter()
                .collect(),
        )]
        .into_iter()
        .collect();
        (overrides, settings)
    }

    #[test]
    fn failed_general_settings_read_fails_the_load_and_keeps_stored_values() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let stored = GeneralSettings {
            theme: ThemeSetting::System,
            max_history_entries: 222,
            ..GeneralSettings::default()
        };
        super::save_general_settings(&runtime, &stored).expect("save stored general settings");
        let before = load_config(&runtime)
            .expect("load stored general settings")
            .general_settings;
        assert_eq!(before, stored);

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch("ALTER TABLE cfg_general_settings RENAME TO broken_general_settings")
            .expect("break the general settings table");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "an unreadable general settings row must fail the load, not load as defaults \
                 that a later save would write over the stored values"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("general settings"),
            "the error must name the list that failed: {error}"
        );

        conn.execute_batch("ALTER TABLE broken_general_settings RENAME TO cfg_general_settings")
            .expect("restore the general settings table");

        let reloaded = load_config(&runtime).expect("reload configuration");
        super::save_general_settings(&runtime, &reloaded.general_settings)
            .expect("save the loaded general settings");
        let after = load_config(&runtime)
            .expect("reload after saving")
            .general_settings;
        assert_eq!(after, before, "no stored general setting may change");
    }

    #[test]
    fn failed_driver_overrides_read_fails_the_load_and_keeps_stored_values() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let (overrides, settings) = stored_driver_settings();
        super::save_driver_settings(&runtime, &overrides, &settings)
            .expect("save stored driver settings");
        let before = load_config(&runtime).expect("load stored driver settings");
        let before_overrides = before.driver_overrides;
        let before_settings = before.driver_settings;

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch("ALTER TABLE cfg_driver_overrides RENAME TO broken_driver_overrides")
            .expect("break the driver overrides table");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "an unreadable driver overrides list must fail the load, not load as an empty \
                 list that a later save would turn into a delete"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("driver overrides"),
            "the error must name the list that failed: {error}"
        );
        assert!(
            super::save_driver_settings(
                &runtime,
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
            )
            .is_err(),
            "a save that cannot read the existing overrides must fail, not delete them"
        );

        conn.execute_batch("ALTER TABLE broken_driver_overrides RENAME TO cfg_driver_overrides")
            .expect("restore the driver overrides table");

        let reloaded = load_config(&runtime).expect("reload configuration");
        super::save_driver_settings(
            &runtime,
            &reloaded.driver_overrides,
            &reloaded.driver_settings,
        )
        .expect("save the loaded driver settings");
        let after = load_config(&runtime).expect("reload after saving");
        assert_eq!(
            after.driver_overrides, before_overrides,
            "no stored driver override may change"
        );
        assert_eq!(
            after.driver_settings, before_settings,
            "no stored driver setting may change"
        );
    }

    #[test]
    fn failed_driver_setting_values_read_fails_the_load_and_keeps_stored_values() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let (overrides, settings) = stored_driver_settings();
        super::save_driver_settings(&runtime, &overrides, &settings)
            .expect("save stored driver settings");
        let before = load_config(&runtime).expect("load stored driver settings");
        let before_overrides = before.driver_overrides;
        let before_settings = before.driver_settings;

        let conn = runtime.open_datatab_db().expect("open runtime database");
        conn.execute_batch(
            "ALTER TABLE cfg_driver_setting_values RENAME TO broken_driver_setting_values",
        )
        .expect("break the driver setting values table");

        let error = match load_config(&runtime) {
            Ok(_) => panic!(
                "an unreadable driver setting values list must fail the load, not load as an \
                 empty list that a later save would turn into a delete"
            ),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("driver settings"),
            "the error must name the list that failed: {error}"
        );
        assert!(
            super::save_driver_settings(&runtime, &overrides, &settings).is_err(),
            "a save cannot replace values it cannot read; it must fail, not drop them"
        );

        conn.execute_batch(
            "ALTER TABLE broken_driver_setting_values RENAME TO cfg_driver_setting_values",
        )
        .expect("restore the driver setting values table");

        let reloaded = load_config(&runtime).expect("reload configuration");
        super::save_driver_settings(
            &runtime,
            &reloaded.driver_overrides,
            &reloaded.driver_settings,
        )
        .expect("save the loaded driver settings");
        let after = load_config(&runtime).expect("reload after saving");
        assert_eq!(
            after.driver_overrides, before_overrides,
            "no stored driver override may change"
        );
        assert_eq!(
            after.driver_settings, before_settings,
            "no stored driver setting may change"
        );
    }

    #[test]
    fn save_and_reload_preserves_ssh_tunnel_profile_reference() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let ssh_tunnel = SshTunnelProfile {
            id: Uuid::new_v4(),
            name: "bastion".to_string(),
            config: SshTunnelConfig {
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "deploy".to_string(),
                auth_method: SshAuthMethod::PrivateKey {
                    key_path: Some("/tmp/bastion-key".into()),
                },
                ssh_config_host: None,
            },
            save_secret: false,
        };

        save_ssh_tunnels(&runtime, std::slice::from_ref(&ssh_tunnel))
            .expect("save ssh tunnel profile");

        let mut profile = ConnectionProfile::new("pg-with-ssh", DbConfig::default_postgres());
        profile.access_kind = Some(AccessKind::Ssh {
            ssh_tunnel_profile_id: ssh_tunnel.id,
        });

        if let DbConfig::Postgres {
            ssh_tunnel: inline_ssh_tunnel,
            ssh_tunnel_profile_id,
            ..
        } = &mut profile.config
        {
            *inline_ssh_tunnel = None;
            *ssh_tunnel_profile_id = Some(ssh_tunnel.id);
        }

        save_profiles(
            &runtime,
            &[profile.clone()],
            &std::collections::HashSet::new(),
        )
        .expect("save connection profile");

        let loaded = load_config(&runtime).expect("load configuration");
        let reloaded = loaded
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        match reloaded.access_kind {
            Some(AccessKind::Ssh {
                ssh_tunnel_profile_id,
            }) => assert_eq!(ssh_tunnel_profile_id, ssh_tunnel.id),
            other => panic!("expected ssh access kind, got {:?}", other),
        }

        match reloaded.config {
            DbConfig::Postgres {
                ssh_tunnel,
                ssh_tunnel_profile_id,
                ..
            } => {
                assert!(
                    ssh_tunnel.is_none(),
                    "saved tunnel profiles must not reload as inline SSH fields"
                );
                assert!(
                    ssh_tunnel_profile_id.is_none(),
                    "driver config storage should stay empty when the connection references a saved SSH tunnel profile"
                );
            }
            other => panic!("expected postgres config, got {:?}", other),
        }
    }

    #[test]
    fn load_config_defaults_legacy_service_rows_to_driver_kind() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let conn = runtime.open_datatab_db().expect("open runtime database");

        conn.execute(
            "INSERT INTO cfg_services (socket_id, enabled, command, startup_timeout_ms) VALUES (?1, ?2, ?3, ?4)",
            [
                "legacy-socket",
                "1",
                "datatab-driver-host",
                "5000",
            ],
        )
            .expect("insert legacy service row");

        let loaded = load_config(&runtime).expect("load configuration");

        assert_eq!(loaded.services.len(), 1);
        assert_eq!(loaded.services[0].socket_id, "legacy-socket");
        assert_eq!(loaded.services[0].kind, RpcServiceKind::Driver);
    }

    #[test]
    fn save_services_persists_secret_provider_kind_for_roundtrip() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let services = vec![ServiceConfig {
            socket_id: "secret-socket".to_string(),
            enabled: true,
            command: Some("datatab-secret-host".to_string()),
            args: Vec::new(),
            env: std::collections::HashMap::new(),
            startup_timeout_ms: None,
            kind: RpcServiceKind::SecretProvider,
            api_contract: None,
        }];

        save_services(&runtime, &services).expect("save services");

        let dto = runtime
            .services()
            .get("secret-socket")
            .expect("load service dto")
            .expect("service row");

        assert_eq!(dto.service_kind, "secret_provider");

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.services.len(), 1);
        assert_eq!(loaded.services[0].kind, RpcServiceKind::SecretProvider);
        assert_eq!(
            loaded.services[0].resolved_api_contract(),
            datatab_core::ServiceRpcApiContract::new("secret_provider_rpc", 1, 0)
        );
    }

    #[test]
    fn save_services_persists_service_kind_for_roundtrip() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let services = vec![ServiceConfig {
            socket_id: "auth-socket".to_string(),
            enabled: true,
            command: Some("datatab-driver-host".to_string()),
            args: vec!["--stdio".to_string()],
            env: std::collections::HashMap::new(),
            startup_timeout_ms: Some(5_000),
            kind: RpcServiceKind::AuthProvider,
            api_contract: Some(datatab_core::ServiceRpcApiContract::new(
                "auth_provider_rpc",
                1,
                0,
            )),
        }];

        save_services(&runtime, &services).expect("save services");

        let dto = runtime
            .services()
            .get("auth-socket")
            .expect("load service dto")
            .expect("service row");

        assert_eq!(dto.service_kind, "auth_provider");
        assert_eq!(dto.api_family.as_deref(), Some("auth_provider_rpc"));
        assert_eq!(dto.api_major, Some(1));
        assert_eq!(dto.api_minor, Some(0));

        let loaded = load_config(&runtime).expect("load configuration");
        assert_eq!(loaded.services.len(), 1);
        assert_eq!(loaded.services[0].kind, RpcServiceKind::AuthProvider);
        assert_eq!(
            loaded.services[0].resolved_api_contract(),
            datatab_core::ServiceRpcApiContract::new("auth_provider_rpc", 1, 0)
        );
    }

    #[test]
    fn load_config_defaults_unknown_service_kind_to_driver() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let conn = runtime.open_datatab_db().expect("open runtime database");

        conn.execute(
            "INSERT INTO cfg_services (socket_id, enabled, command, startup_timeout_ms, service_kind) VALUES (?1, ?2, ?3, ?4, ?5)",
            [
                "unknown-socket",
                "1",
                "datatab-driver-host",
                "5000",
                "mystery_kind",
            ],
        )
        .expect("insert unknown-kind service row");

        let loaded = load_config(&runtime).expect("load configuration");

        assert_eq!(loaded.services.len(), 1);
        assert_eq!(loaded.services[0].kind, RpcServiceKind::Driver);
    }

    #[test]
    fn load_config_defaults_missing_api_contract_to_driver_rpc_baseline() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let conn = runtime.open_datatab_db().expect("open runtime database");

        conn.execute(
            "INSERT INTO cfg_services (socket_id, enabled, command, startup_timeout_ms, service_kind) VALUES (?1, ?2, ?3, ?4, ?5)",
            [
                "driver-socket",
                "1",
                "datatab-driver-host",
                "5000",
                "driver",
            ],
        )
        .expect("insert driver service row");

        let loaded = load_config(&runtime).expect("load configuration");

        assert_eq!(loaded.services.len(), 1);
        assert_eq!(
            loaded.services[0].resolved_api_contract(),
            datatab_core::ServiceRpcApiContract::new("driver_rpc", 1, 1)
        );
    }

    #[test]
    fn load_config_ignores_out_of_range_api_contract_versions() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");
        let conn = runtime.open_datatab_db().expect("open runtime database");

        conn.execute(
            &format!(
                "INSERT INTO cfg_services (socket_id, enabled, command, startup_timeout_ms, service_kind, api_family, api_major, api_minor) VALUES ('driver-socket', 1, 'datatab-driver-host', 5000, 'driver', 'driver_rpc', {}, -1)",
                i64::from(u16::MAX) + 1,
            ),
            [],
        )
        .expect("insert malformed api contract row");

        let loaded = load_config(&runtime).expect("load configuration");

        assert_eq!(loaded.services.len(), 1);
        assert_eq!(loaded.services[0].api_contract, None);
        assert_eq!(
            loaded.services[0].resolved_api_contract(),
            datatab_core::ServiceRpcApiContract::new("driver_rpc", 1, 1)
        );
    }

    #[test]
    fn turso_kind_maps_to_an_empty_url_default_config() {
        assert_eq!(db_kind_to_str(DbKind::Turso), "Turso");
        assert_eq!(str_to_db_kind("Turso"), Some(DbKind::Turso));
        assert!(matches!(
            default_db_config_for_kind(DbKind::Turso),
            Some(DbConfig::Turso { ref url }) if url.is_empty()
        ));
    }
    #[test]
    fn external_rpc_profile_reloads_as_external_without_a_registered_driver() {
        let runtime = StorageRuntime::in_memory().expect("in-memory storage runtime");

        let mut values = datatab_core::FormValues::new();
        values.insert("host".to_string(), "rpc.internal".to_string());
        let mut profile = ConnectionProfile::new(
            "rpc",
            DbConfig::External {
                kind: DbKind::Postgres,
                values: values.clone(),
            },
        );
        profile.set_driver_id("rpc:sock-1");

        save_profiles(
            &runtime,
            std::slice::from_ref(&profile),
            &std::collections::HashSet::new(),
        )
        .expect("save profile");

        let loaded = load_config(&runtime)
            .expect("load configuration")
            .profiles
            .into_iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("reloaded profile");

        assert_eq!(loaded.driver_id(), "rpc:sock-1");
        match loaded.config {
            DbConfig::External {
                kind,
                values: restored,
            } => {
                assert_eq!(kind, DbKind::Postgres);
                assert_eq!(restored, values);
            }
            other => panic!("reloaded as {other:?}"),
        }
    }
}
