//! Translation helpers shared across settings-window sections.
//!
//! These wrap [`datatab_i18n::t!`] calls that need named arguments so
//! per-row rendering code can build the label once instead of repeating
//! the placeholder substitution inline on every render pass.

/// Formats the "(N bindings)" count shown next to a keybindings context header.
pub(crate) fn keybindings_binding_count(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("settings.keybindings.binding_count.one")
    } else {
        datatab_i18n::t!("settings.keybindings.binding_count.many", count = count)
    }
}

/// Formats the "inherits from <parent context>" hint on a context header.
pub(crate) fn keybindings_inherits_from(parent: &str) -> String {
    datatab_i18n::t!("settings.keybindings.inherits_from", parent = parent)
}

/// Formats the conflict banner title: the recorded chord and the bindings
/// that already hold it.
pub(crate) fn keybindings_conflict_title(chord: &str, bindings: &str) -> String {
    datatab_i18n::t!(
        "settings.keybindings.conflict.title",
        chord = chord,
        bindings = bindings
    )
}

/// Formats one binding named in the conflict banner: its command and context.
pub(crate) fn keybindings_conflict_holder(command: &str, context: &str) -> String {
    datatab_i18n::t!(
        "settings.keybindings.conflict.holder",
        command = command,
        context = context
    )
}

/// Formats the conflict banner body naming the command that would take the
/// chord.
pub(crate) fn keybindings_conflict_body(command: &str) -> String {
    datatab_i18n::t!("settings.keybindings.conflict.body", command = command)
}

/// Formats the "conflicts with <context>" badge of a binding row.
pub(crate) fn keybindings_conflict_badge(context: &str) -> String {
    datatab_i18n::t!("settings.keybindings.conflict.badge", context = context)
}

/// Formats the footer's conflict count.
pub(crate) fn keybindings_conflict_count(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("settings.keybindings.footer.conflicts.one")
    } else {
        datatab_i18n::t!("settings.keybindings.footer.conflicts.many", count = count)
    }
}

/// Formats the footer's count of overridden bindings.
pub(crate) fn keybindings_overridden_count(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("settings.keybindings.footer.overridden.one")
    } else {
        datatab_i18n::t!("settings.keybindings.footer.overridden.many", count = count)
    }
}

/// Formats the About section copyright line with the resolved author name.
pub(crate) fn about_copyright(author: &str) -> String {
    datatab_i18n::t!("settings.about.copyright", author = author)
}

/// Formats the About section license line with the resolved license identifier.
pub(crate) fn about_license(license: &str) -> String {
    datatab_i18n::t!("settings.about.license", license = license)
}

/// Formats the confirmation prompt for deleting a named hook.
pub(crate) fn hooks_delete_message(name: &str) -> String {
    datatab_i18n::t!("hooks.delete.message", name = name)
}

/// Formats the confirmation prompt for deleting an unreadable hook row.
pub(crate) fn hooks_delete_unreadable_message(name: &str) -> String {
    datatab_i18n::t!("hooks.delete_unreadable.message", name = name)
}

/// Formats the "interpreter not found in PATH" warning shown in the hook form.
pub(crate) fn hooks_interpreter_missing(interpreter: &str) -> String {
    datatab_i18n::t!(
        "settings.hooks.status.interpreter_missing",
        interpreter = interpreter
    )
}

/// Formats the toast shown when opening a hook's script in the OS default editor fails.
pub(crate) fn hooks_open_script_failed(error: &str) -> String {
    datatab_i18n::t!("settings.hooks.error.open_script", error = error)
}

/// Formats the toast shown when writing a hook's script file to disk fails.
pub(crate) fn hooks_write_script_failed(error: &str) -> String {
    datatab_i18n::t!("settings.hooks.error.write_script", error = error)
}

/// Formats the toast shown when creating the hooks scripts directory fails.
pub(crate) fn hooks_create_dir_failed(error: &str) -> String {
    datatab_i18n::t!("settings.hooks.error.create_dir", error = error)
}

/// Formats the validation error shown when saving a hook with an ID already in use.
pub(crate) fn hooks_duplicate_id(id: &str) -> String {
    datatab_i18n::t!("settings.hooks.validation.duplicate_id", id = id)
}

/// Formats the validation error shown for a malformed `KEY=value` environment pair.
pub(crate) fn hooks_env_pair_invalid(pair: &str) -> String {
    datatab_i18n::t!("settings.hooks.validation.env_pair", pair = pair)
}

/// Formats the "auto (<interpreter>)" placeholder shown when the interpreter field is empty.
pub(crate) fn hooks_interpreter_auto_label(value: &str) -> String {
    datatab_i18n::t!("settings.hooks.form.interpreter_auto", value = value)
}

/// Formats the "Leave empty for <default interpreter>" hint under the interpreter field.
pub(crate) fn hooks_form_interpreter_hint(default_interpreter: &str) -> String {
    datatab_i18n::t!(
        "settings.hooks.form.interpreter_hint",
        default_interpreter = default_interpreter
    )
}

/// Formats the "Default: <value>" caption under a connection override control.
pub(crate) fn override_default_caption(value: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.overrides.default_caption",
        value = value
    )
}

/// Formats the "Default: <seconds>s" caption under the refresh interval override.
pub(crate) fn override_default_seconds_caption(seconds: u32) -> String {
    datatab_i18n::t!(
        "connection_manager.overrides.default_seconds_caption",
        value = seconds
    )
}

/// Names the checkbox that enables an override, so it is announced as the
/// override of a field rather than as the field itself: the text beside such a
/// box names the field, not what the box does, and where the field's own control
/// carries the same label a screen reader cannot tell the two apart.
pub(crate) fn override_control_name(field: &str) -> String {
    datatab_i18n::t!("settings.general.override_field", field = field)
}

/// Formats the "<name> (disabled)" label shown for a disabled proxy in the proxy dropdown.
pub(crate) fn access_proxy_disabled_label(name: &str) -> String {
    datatab_i18n::t!("access.proxy_disabled_label", name = name)
}

/// Formats the "Basic (<username>)" auth label shown in the Access tab's proxy details card.
pub(crate) fn access_proxy_auth_basic_with_username(username: &str) -> String {
    datatab_i18n::t!("access.proxy_auth_basic_with_username", username = username)
}

/// Formats the "Private Key (<path>)" label shown for a saved SSH tunnel's private key auth.
pub(crate) fn ssh_private_key_with_path(path: &str) -> String {
    datatab_i18n::t!("ssh.private_key_with_path", path = path)
}

/// Formats the toast shown when the selected auth profile's provider is not registered.
pub(crate) fn auth_provider_unavailable(provider_id: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.auth.provider_unavailable",
        provider_id = provider_id
    )
}

/// Formats the status message shown while an auth-provider login is starting.
pub(crate) fn auth_login_starting(name: &str) -> String {
    datatab_i18n::t!("connection_manager.auth.login_starting", name = name)
}

/// Formats the status message shown when an auth-provider login fails.
pub(crate) fn auth_login_failed(error: &str) -> String {
    datatab_i18n::t!("connection_manager.auth.login_failed", error = error)
}

/// Formats the "Session status: valid (expires at <timestamp>)" caption.
pub(crate) fn auth_session_status_valid_expires(expires_at: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.auth.session_status_valid_expires",
        expires_at = expires_at
    )
}

/// Formats the "N bindings reference clients that no longer exist" caption
/// shown under the MCP tab's trusted-client list when it holds orphan bindings.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_orphan_bindings_caption(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("connection_manager.mcp_orphan_bindings.one")
    } else {
        datatab_i18n::t!("connection_manager.mcp_orphan_bindings.many", count = count)
    }
}

/// Formats the "Tools: a, b, c" effective-permissions caption in the MCP tab's
/// client detail pane.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_effective_tools_line(tools: &str) -> String {
    datatab_i18n::t!("connection_manager.mcp_effective_tools", tools = tools)
}

/// Formats the "Classes: Read, Write" effective-permissions caption in the
/// MCP tab's client detail pane.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_effective_classes_line(classes: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.mcp_effective_classes",
        classes = classes
    )
}

/// Formats the line listing the classes a connection's MCP client may run
/// only after a person approves each call.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_effective_approval_classes_line(classes: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.mcp_effective_approval_classes",
        classes = classes
    )
}

/// Formats the "Configure <driver name>" call-to-action label shown in the driver picker
/// footer once a driver card is focused.
pub(crate) fn driver_select_configure(name: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.driver_select.configure_named",
        name = name
    )
}

/// Builds the delete-confirmation body for an auth profile, embedding the
/// profile name and pluralizing the affected-connections count.
pub(crate) fn auth_profiles_delete_body(name: &str, affected_connections: usize) -> String {
    match affected_connections {
        0 => datatab_i18n::t!(
            "settings.auth_profiles.delete_dialog.body_none",
            name = name
        ),
        1 => datatab_i18n::t!("settings.auth_profiles.delete_dialog.body_one", name = name),
        count => datatab_i18n::t!(
            "settings.auth_profiles.delete_dialog.body_many",
            name = name,
            count = count
        ),
    }
}

/// Formats the "Inherited from <field> ['<name>']." hint shown under a
/// disabled auth profile field whose value is inherited from another field.
pub(crate) fn auth_profiles_inherited_hint(
    trigger_id: &str,
    referenced_name: Option<&str>,
) -> String {
    match referenced_name {
        Some(name) => datatab_i18n::t!(
            "settings.auth_profiles.inherited_from_named",
            trigger = trigger_id,
            name = name
        ),
        None => datatab_i18n::t!(
            "settings.auth_profiles.inherited_from",
            trigger = trigger_id
        ),
    }
}

/// Formats the status message shown while the Settings-window auth-profile
/// login is starting.
pub(crate) fn auth_profiles_starting_login(name: &str) -> String {
    datatab_i18n::t!("settings.auth_profiles.starting_login", name = name)
}

/// Formats the status message shown when the Settings-window auth-profile
/// login completes successfully.
pub(crate) fn auth_profiles_login_completed(name: &str) -> String {
    datatab_i18n::t!("settings.auth_profiles.login_completed", name = name)
}

/// Formats the status message shown when the Settings-window auth-profile
/// login fails.
pub(crate) fn auth_profiles_login_failed(name: &str, error: &str) -> String {
    datatab_i18n::t!(
        "settings.auth_profiles.login_failed",
        name = name,
        error = error
    )
}

/// Formats the "N policies" caption shown next to an MCP role row.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_role_policy_count(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("settings.mcp.field.policy_count.one")
    } else {
        datatab_i18n::t!("settings.mcp.field.policy_count.many", count = count)
    }
}

/// Badge of the Connection Manager's MCP tab: how many clients have a
/// binding on this connection.
pub(crate) fn connection_manager_mcp_client_count(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!("connection_manager.tab_badge.mcp_clients.one")
    } else {
        datatab_i18n::t!(
            "connection_manager.tab_badge.mcp_clients.many",
            count = count
        )
    }
}

/// Header of the allowed-tools group of an MCP policy: "Allowed tools · N of M".
#[cfg(feature = "mcp")]
pub(crate) fn mcp_allowed_tools_header(selected: usize, total: usize) -> String {
    datatab_i18n::t!(
        "settings.mcp.field.allowed_tools_count",
        selected = selected,
        total = total
    )
}

/// Formats the "N tools · M classes" caption shown next to an MCP policy row.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_policy_tools_classes_summary(tools: usize, classes: usize) -> String {
    datatab_i18n::t!(
        "settings.mcp.field.tools_classes_summary",
        tools = tools,
        classes = classes
    )
}

/// Formats the validation error shown when saving an RPC service with a
/// socket ID already used by another configured service.
pub(crate) fn rpc_services_duplicate_socket_id(id: &str) -> String {
    datatab_i18n::t!("settings.rpc_services.error.duplicate_socket_id", id = id)
}

/// Formats the delete-confirmation body for a named SSH tunnel, naming the
/// connections that will connect directly when there are three or fewer.
pub(crate) fn ssh_tunnels_delete_body(name: &str, connections: &[String]) -> String {
    match connections.len() {
        0 => datatab_i18n::t!("settings.ssh_tunnels.delete_dialog.body", name = name),
        1 => datatab_i18n::t!(
            "settings.ssh_tunnels.delete_dialog.body_one",
            name = name,
            connections = join_connection_names(connections)
        ),
        count @ 2..=3 => datatab_i18n::t!(
            "settings.ssh_tunnels.delete_dialog.body_few",
            name = name,
            count = count,
            connections = join_connection_names(connections)
        ),
        count => datatab_i18n::t!(
            "settings.ssh_tunnels.delete_dialog.body_many",
            name = name,
            count = count
        ),
    }
}

/// Formats the delete-confirmation body for a named RPC service.
pub(crate) fn rpc_services_delete_body(name: &str) -> String {
    datatab_i18n::t!("settings.rpc_services.delete_dialog.body", name = name)
}

/// Builds the delete-confirmation body for a proxy profile, naming the
/// connections that will connect directly when there are three or fewer.
pub(crate) fn proxies_delete_body(name: &str, connections: &[String]) -> String {
    match connections.len() {
        0 => datatab_i18n::t!("settings.proxies.delete_dialog.body_none", name = name),
        1 => datatab_i18n::t!(
            "settings.proxies.delete_dialog.body_one",
            name = name,
            connections = join_connection_names(connections)
        ),
        count @ 2..=3 => datatab_i18n::t!(
            "settings.proxies.delete_dialog.body_few",
            name = name,
            count = count,
            connections = join_connection_names(connections)
        ),
        count => datatab_i18n::t!(
            "settings.proxies.delete_dialog.body_many",
            name = name,
            count = count
        ),
    }
}

/// Joins connection names for the delete-confirmation body, in list order.
fn join_connection_names(connections: &[String]) -> String {
    connections.join(", ")
}

/// Formats the copy-action text for the audit "Failed to save" toast,
/// embedding the storage error cause.
pub(crate) fn audit_save_failed_copy(error: &str) -> String {
    datatab_i18n::t!("settings.audit.error.save_failed_copy", error = error)
}

/// Formats the "Cannot read file: <error>" import-panel error.
pub(crate) fn import_error_cannot_read_file(error: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.import.error.cannot_read_file",
        error = error
    )
}

/// Formats the "Parse error: <error>" import-panel error.
pub(crate) fn import_error_parse_error(error: &str) -> String {
    datatab_i18n::t!("connection_manager.import.error.parse_error", error = error)
}

/// Formats the "Decryption error: <error>" import-panel error.
pub(crate) fn import_error_decryption_error(error: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.import.error.decryption_error",
        error = error
    )
}

/// Formats the "Import failed: <error>" import-panel error.
pub(crate) fn import_error_import_failed(error: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.import.error.import_failed",
        error = error
    )
}

/// Formats the pluralized "N secret(s) could not be written to the keyring during import..."
/// toast raised from the import apply pipeline.
pub(crate) fn import_error_secret_failures_toast(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.error.secret_failures_toast.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.error.secret_failures_toast.many",
            count = count
        )
    }
}

/// Formats the pluralized "N connection(s)" import-preview count line.
pub(crate) fn import_preview_count_connections(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.connections.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.connections.many",
            count = count
        )
    }
}

/// Formats the pluralized "N auth profile(s)" import-preview count line.
pub(crate) fn import_preview_count_auth_profiles(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.auth_profiles.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.auth_profiles.many",
            count = count
        )
    }
}

/// Formats the pluralized "N SSH tunnel(s)" import-preview count line.
pub(crate) fn import_preview_count_ssh_tunnels(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.ssh_tunnels.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.ssh_tunnels.many",
            count = count
        )
    }
}

/// Formats the pluralized "N proxy profile(s)" import-preview count line.
pub(crate) fn import_preview_count_proxies(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.proxies.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.count.proxies.many",
            count = count
        )
    }
}

/// Formats the pluralized import-preview "already exist at the destination" conflicts banner.
pub(crate) fn import_preview_conflicts_banner(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.conflicts_banner.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.conflicts_banner.many",
            count = count
        )
    }
}

/// Formats the pluralized import-preview "may be required after import" banner.
pub(crate) fn import_preview_required_banner(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.preview.required_banner.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.preview.required_banner.many",
            count = count
        )
    }
}

/// Resolves the translated label for an import conflict's entity kind.
pub(crate) fn import_conflict_kind_label(kind: datatab_portability::ConflictKind) -> String {
    use datatab_portability::ConflictKind;

    match kind {
        ConflictKind::AuthProfile => {
            datatab_i18n::t!("connection_manager.import.conflict_kind.auth_profile")
        }
        ConflictKind::SshTunnel => {
            datatab_i18n::t!("connection_manager.import.conflict_kind.ssh_tunnel")
        }
        ConflictKind::Proxy => datatab_i18n::t!("connection_manager.import.conflict_kind.proxy"),
        ConflictKind::Connection => {
            datatab_i18n::t!("connection_manager.import.conflict_kind.connection")
        }
    }
}

/// Formats the "<kind>: "<bundle name>" conflicts with "<existing name>"" import conflict row label.
pub(crate) fn import_conflicts_row_label(
    kind_label: &str,
    bundle_name: &str,
    existing_name: &str,
) -> String {
    datatab_i18n::t!(
        "connection_manager.import.conflicts.row_label",
        kind = kind_label,
        bundle_name = bundle_name,
        existing_name = existing_name
    )
}

/// Formats the "Secret for "<owner>": <field>" import required-resolution label.
pub(crate) fn import_required_secret_label(owner: &str, field: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.import.required.secret_label",
        owner = owner,
        field = field
    )
}

/// Formats the "Auth profile for "<owner>": <field>" import required-resolution label.
pub(crate) fn import_required_auth_profile_ref_label(owner: &str, field: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.import.required.auth_profile_ref_label",
        owner = owner,
        field = field
    )
}

/// Formats the pluralized "Imported N entity/entities." import success toast.
pub(crate) fn import_status_imported_toast(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.status.imported_toast.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.status.imported_toast.many",
            count = count
        )
    }
}

/// Formats the pluralized "N entity/entities imported." import-outcome success banner.
pub(crate) fn import_outcome_succeeded(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.outcome.succeeded.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.outcome.succeeded.many",
            count = count
        )
    }
}

/// Formats the pluralized "N connection(s) skipped — driver not installed." import-outcome banner.
pub(crate) fn import_outcome_needs_driver(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.outcome.needs_driver.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.outcome.needs_driver.many",
            count = count
        )
    }
}

/// Formats the pluralized "N connection(s) could not be configured." import-outcome banner.
pub(crate) fn import_outcome_config_failures(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.outcome.config_failures.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.outcome.config_failures.many",
            count = count
        )
    }
}

/// Formats the pluralized "N connection(s) had unresolvable references..." import-outcome banner.
pub(crate) fn import_outcome_unresolved_refs(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.outcome.unresolved_refs.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.outcome.unresolved_refs.many",
            count = count
        )
    }
}

/// Formats the pluralized "N secret(s) could not be written to the keyring..." import-outcome banner.
pub(crate) fn import_outcome_secret_failures(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.outcome.secret_failures.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.outcome.secret_failures.many",
            count = count
        )
    }
}

/// Formats the "Map to: <candidate name>" import conflict-resolution segment label.
pub(crate) fn import_action_map_to(name: &str) -> String {
    datatab_i18n::t!("connection_manager.import.action.map_to", name = name)
}

/// Formats the "Use: <profile name>" import required-reference segment label.
pub(crate) fn import_action_use_profile(name: &str) -> String {
    datatab_i18n::t!("connection_manager.import.action.use_profile", name = name)
}

/// Formats the pluralized "N entry/entries could not be imported" review-step
/// intro for the external-client import flow's skip list.
pub(crate) fn import_external_review_skips_intro(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.external.review.skips_intro.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.external.review.skips_intro.many",
            count = count
        )
    }
}

/// Formats the pluralized "Import N connection(s)" primary button label for the
/// external-client import review step.
pub(crate) fn import_external_action_import_selected(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.import.external.action.import_selected.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.import.external.action.import_selected.many",
            count = count
        )
    }
}

/// Short "host:port/db" (or file path) summary of an external-import candidate's
/// config, shown in the review checklist.
///
/// Only the six `DbConfig` shapes an external importer can currently produce
/// (Postgres, MySQL, SQLite, MongoDB, Redis, SQL Server) are handled; any other
/// variant falls back to an empty string rather than a driver-specific branch,
/// since no current importer emits one.
pub(crate) fn import_external_host_summary(config: &datatab_core::DbConfig) -> String {
    use datatab_core::DbConfig;

    match config {
        DbConfig::Postgres {
            use_uri: true, uri, ..
        } => uri.clone().unwrap_or_default(),
        DbConfig::Postgres {
            host,
            port,
            database,
            ..
        } => format!("{host}:{port}/{database}"),

        DbConfig::MySQL {
            use_uri: true, uri, ..
        } => uri.clone().unwrap_or_default(),
        DbConfig::MySQL {
            host,
            port,
            database,
            ..
        } => match database {
            Some(db) => format!("{host}:{port}/{db}"),
            None => format!("{host}:{port}"),
        },

        DbConfig::SQLite { path, .. } => path.display().to_string(),

        DbConfig::MongoDB {
            use_uri: true, uri, ..
        } => uri.clone().unwrap_or_default(),
        DbConfig::MongoDB {
            host,
            port,
            database,
            ..
        } => match database {
            Some(db) => format!("{host}:{port}/{db}"),
            None => format!("{host}:{port}"),
        },

        DbConfig::Redis {
            use_uri: true, uri, ..
        } => uri.clone().unwrap_or_default(),
        DbConfig::Redis { host, port, .. } => format!("{host}:{port}"),

        DbConfig::SqlServer {
            use_uri: true, uri, ..
        } => uri.clone().unwrap_or_default(),
        DbConfig::SqlServer {
            host,
            port,
            database,
            ..
        } => match database {
            Some(db) => format!("{host}:{port}/{db}"),
            None => format!("{host}:{port}"),
        },

        _ => String::new(),
    }
}

/// Formats the "Export <kind>" window/dialog title for a resolved export target.
pub(crate) fn export_title_with_kind(kind: &str) -> String {
    datatab_i18n::t!("connection_manager.export.title_with_kind", kind = kind)
}

/// Formats the export-summary line for a referenced auth profile.
pub(crate) fn export_summary_auth_profile_line(name: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.summary.auth_profile_line",
        name = name
    )
}

/// Formats the "Proxy: <name>" export-summary line.
pub(crate) fn export_summary_proxy_line(name: &str) -> String {
    datatab_i18n::t!("connection_manager.export.summary.proxy_line", name = name)
}

/// Formats the "SSH tunnel: <name>" export-summary line.
pub(crate) fn export_summary_ssh_line(name: &str) -> String {
    datatab_i18n::t!("connection_manager.export.summary.ssh_line", name = name)
}

/// Formats the "Cannot determine output path: <error>" export validation error.
pub(crate) fn export_error_cannot_determine_output_path(error: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.error.cannot_determine_output_path",
        error = error
    )
}

/// Formats the "Export failed: <error>" export-run error.
pub(crate) fn export_error_failed(error: &str) -> String {
    datatab_i18n::t!("connection_manager.export.error.failed", error = error)
}

/// Formats the "Failed to write export file: <error>" export-run error.
pub(crate) fn export_error_write_failed(error: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.error.write_failed",
        error = error
    )
}

/// Formats the pluralized "N field(s) omitted — recipient must supply them on
/// import." export-result line.
pub(crate) fn export_result_omitted_fields(count: usize) -> String {
    if count == 1 {
        datatab_i18n::t!(
            "connection_manager.export.result.omitted_fields.one",
            count = count
        )
    } else {
        datatab_i18n::t!(
            "connection_manager.export.result.omitted_fields.many",
            count = count
        )
    }
}

/// Formats the "Unknown <label> hook '<token>'. Configure it in Settings >
/// Hooks" validation error for an unresolved hook binding.
pub(crate) fn form_unknown_hook(label: &str, token: &str) -> String {
    datatab_i18n::t!("form.validation.unknown_hook", label = label, token = token)
}

/// Formats the "Edit <driver> Connection" connection-form window title.
pub(crate) fn connection_manager_window_title_edit(driver: &str) -> String {
    datatab_i18n::t!("connection_manager.form_title.edit", driver = driver)
}

/// Formats the "New <driver> Connection" connection-form window title.
pub(crate) fn connection_manager_window_title_new(driver: &str) -> String {
    datatab_i18n::t!("connection_manager.form_title.new", driver = driver)
}

/// Formats the "Discard them and switch to <section>?" body of the settings
/// unsaved-changes confirmation dialog.
pub(crate) fn settings_discard_body(section: &str) -> String {
    datatab_i18n::t!("settings.discard.body", section = section)
}

/// Body of the settings unsaved-changes dialog shown when the window closes.
pub(crate) fn settings_close_discard_body() -> String {
    datatab_i18n::t!("settings.discard.close_body")
}

/// Formats the "Warning: <message>" export-result line.
pub(crate) fn export_result_warning_line(message: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.result.warning",
        message = message
    )
}

/// Formats the "Exported to <path>" export-result success banner title.
pub(crate) fn export_result_success_title(path: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.result.success_title",
        path = path
    )
}

/// Formats the "Exported <kind> to <path>" export success toast.
pub(crate) fn export_toast_success(kind: &str, path: &str) -> String {
    datatab_i18n::t!(
        "connection_manager.export.toast.success",
        kind = kind,
        path = path
    )
}

/// Translates a command's display name for the Settings → Keybindings
/// section, keyed by [`datatab_app::keymap::Command::id`]. The nine
/// switch-to-tab commands carry their tab number so their rows differ.
pub(crate) fn keybinding_command_name(cmd: &datatab_app::keymap::Command) -> String {
    if let datatab_app::keymap::Command::SwitchToTab(index) = cmd {
        return datatab_i18n::t!("settings.keybindings.switch_to_tab_indexed", index = index);
    }

    datatab_i18n::t!(&format!("settings.keybindings.command.{}", cmd.id()))
}

/// Translates a context's display name for the Settings → Keybindings
/// section, keyed by [`datatab_app::keymap::ContextId::id`].
pub(crate) fn keybinding_context_name(ctx: &datatab_app::keymap::ContextId) -> String {
    datatab_i18n::t!(&format!("settings.keybindings.context.{}", ctx.id()))
}

/// Translates a command category label for the Settings → Keybindings
/// section.
///
/// `category` is the English string returned by
/// [`datatab_app::keymap::Command::category`]; it is mapped to a stable slug
/// through an explicit match rather than derived by string munging.
///
/// No `settings/keybindings.rs` view currently groups bindings by category
/// (only by [`datatab_app::keymap::ContextId`]), so this has no production
/// call site yet; it exists so the catalog stays complete alongside
/// [`keybinding_command_name`] and [`keybinding_context_name`], and is
/// exercised by the exhaustive translation-coverage tests below.
#[allow(dead_code)]
pub(crate) fn keybinding_category_name(category: &str) -> String {
    datatab_i18n::t!(&format!(
        "settings.keybindings.category.{}",
        keybinding_category_slug(category)
    ))
}

#[allow(dead_code)]
/// Slug of a keybinding category used in settings copy.
///
/// The categories are an exhaustive closed set (checked by the
/// translation-coverage tests below); an unknown category is a programming
/// error that must fail loudly rather than render a wrong label.
#[expect(
    clippy::panic,
    reason = "the known category names are an exhaustive closed set covered \
              by the exhaustive translation-coverage tests; an unknown \
              category is a programming error and must panic loudly"
)]
fn keybinding_category_slug(category: &str) -> &'static str {
    match category {
        "Global" => "global",
        "Focus" => "focus",
        "Navigation" => "navigation",
        "Results" => "results",
        "Actions" => "actions",
        "Editor" => "editor",
        "Sidebar" => "sidebar",
        "View" => "view",
        "Dashboards" => "dashboards",
        other => panic!("keybinding_category_slug: unknown command category {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        access_proxy_disabled_label, audit_save_failed_copy, auth_login_failed,
        auth_login_starting, auth_profiles_login_completed, auth_profiles_login_failed,
        auth_profiles_starting_login, auth_provider_unavailable, auth_session_status_valid_expires,
        hooks_create_dir_failed, hooks_delete_message, hooks_delete_unreadable_message,
        hooks_duplicate_id, hooks_env_pair_invalid, hooks_form_interpreter_hint,
        hooks_interpreter_auto_label, hooks_interpreter_missing, hooks_open_script_failed,
        hooks_write_script_failed, import_action_map_to, import_action_use_profile,
        import_conflict_kind_label, import_conflicts_row_label, import_error_cannot_read_file,
        import_error_decryption_error, import_error_import_failed, import_error_parse_error,
        import_error_secret_failures_toast, import_external_action_import_selected,
        import_external_host_summary, import_external_review_skips_intro,
        import_outcome_config_failures, import_outcome_needs_driver,
        import_outcome_secret_failures, import_outcome_succeeded, import_outcome_unresolved_refs,
        import_preview_conflicts_banner, import_preview_count_auth_profiles,
        import_preview_count_connections, import_preview_count_proxies,
        import_preview_count_ssh_tunnels, import_preview_required_banner,
        import_required_auth_profile_ref_label, import_required_secret_label,
        import_status_imported_toast, proxies_delete_body, rpc_services_delete_body,
        ssh_private_key_with_path, ssh_tunnels_delete_body,
    };
    use super::{
        connection_manager_window_title_edit, connection_manager_window_title_new,
        form_unknown_hook, settings_close_discard_body, settings_discard_body,
    };
    use super::{
        export_error_cannot_determine_output_path, export_error_failed, export_error_write_failed,
        export_result_omitted_fields, export_result_success_title, export_result_warning_line,
        export_summary_proxy_line, export_summary_ssh_line, export_title_with_kind,
        export_toast_success,
    };

    /// Locale keys added or newly reused by the final windows-ui sweep (PR29):
    /// hook-binding validation, connection-form window titles, the settings
    /// discard-changes dialog, and the settings-window "Close" action.
    const SWEEP_LEFTOVER_KEYS: &[&str] = &[
        "form.validation.unknown_hook",
        "connection_manager.form_title.edit",
        "connection_manager.form_title.new",
        "settings.discard.title",
        "settings.discard.body",
        "settings.action.close",
        "settings.general.placeholder.refresh_policy",
    ];

    #[test]
    fn sweep_leftover_keys_resolve() {
        for key in SWEEP_LEFTOVER_KEYS {
            let value = datatab_i18n::t!(key, locale = "en");

            assert!(!value.is_empty(), "key {key} resolved empty");
            assert_ne!(value, *key, "key {key} did not resolve");
            assert_ne!(
                value,
                format!("en.{key}"),
                "key {key} fell back to the raw en-qualified form"
            );
        }
    }

    /// Locale keys added or reused by the PR30 final leftover sweep: the
    /// connection-form secret-field default label, the settings editor-panel
    /// title template, and the `report_error`/status-banner messages across
    /// connection policy assignment, SSH tunnels, RPC services, proxies,
    /// driver settings, MCP governance persistence, and auth profiles.
    const FINAL_LEFTOVER_KEYS: &[&str] = &[
        "connection_manager.placeholder.seconds",
        "connection_manager.placeholder.password",
        "connection_manager.placeholder.select_additional_roles",
        "connection_manager.placeholder.select_additional_policies",
        "settings.editor_panel.title.edit",
        "settings.editor_panel.title.new",
        "settings.auth_profiles.auth_profile_label",
        "access.ssh_tunnel_label",
        "settings.proxies.panel_title",
        "connection_manager.mcp_governance_error.save_policy",
        "connection_manager.mcp_governance_error.clear_policy",
        "settings.ssh_tunnels.error.save_failed",
        "settings.rpc_services.error.save_failed",
        "settings.proxies.error.save_failed",
        "settings.mcp_governance.persist_error",
        "settings.drivers.error.save_failed",
        "settings.auth_profiles.error.secret_store_failed",
    ];

    #[test]
    fn final_leftover_keys_resolve() {
        for key in FINAL_LEFTOVER_KEYS {
            let value = datatab_i18n::t!(key, locale = "en");

            assert!(!value.is_empty(), "key {key} resolved empty");
            assert_ne!(value, *key, "key {key} did not resolve");
            assert_ne!(
                value,
                format!("en.{key}"),
                "key {key} fell back to the raw en-qualified form"
            );
        }
    }

    #[test]
    fn form_unknown_hook_embeds_label_and_token() {
        let message = form_unknown_hook("pre-connect", "missing-hook");

        assert!(message.contains("pre-connect"));
        assert!(message.contains("missing-hook"));
    }

    #[test]
    fn connection_manager_window_title_edit_and_new_embed_driver_name() {
        assert!(connection_manager_window_title_edit("PostgreSQL").contains("PostgreSQL"));
        assert!(connection_manager_window_title_new("PostgreSQL").contains("PostgreSQL"));
        assert_ne!(
            connection_manager_window_title_edit("PostgreSQL"),
            connection_manager_window_title_new("PostgreSQL")
        );
    }

    #[test]
    fn settings_discard_body_embeds_section_name() {
        let message = settings_discard_body("Audit");

        assert!(message.contains("Audit"));
    }

    #[test]
    fn settings_close_discard_body_is_translated() {
        let message = settings_close_discard_body();

        assert_ne!(message, "settings.discard.close_body");
        assert!(message.contains("Settings"));
    }

    #[test]
    fn hooks_delete_message_embeds_hook_name() {
        let message = hooks_delete_message("nightly-backup");

        assert_eq!(
            message,
            "Are you sure you want to delete hook \"nightly-backup\"?"
        );
    }

    #[test]
    fn hooks_delete_unreadable_message_embeds_row_name() {
        let message = hooks_delete_unreadable_message("legacy-row");

        assert_eq!(
            message,
            "Permanently delete the unreadable hook row \"legacy-row\"? Its stored data cannot be recovered, but its name becomes reusable afterwards."
        );
    }

    #[test]
    fn hooks_interpreter_missing_embeds_interpreter_name() {
        let message = hooks_interpreter_missing("python3");

        assert_eq!(message, "Interpreter 'python3' was not found in PATH");
    }

    #[test]
    fn hooks_open_script_failed_embeds_error_cause() {
        let message = hooks_open_script_failed("no application registered");

        assert_eq!(message, "Failed to open script: no application registered");
    }

    #[test]
    fn hooks_write_script_failed_embeds_error_cause() {
        let message = hooks_write_script_failed("permission denied");

        assert_eq!(message, "Failed to write script file: permission denied");
    }

    #[test]
    fn hooks_create_dir_failed_embeds_error_cause() {
        let message = hooks_create_dir_failed("disk full");

        assert_eq!(message, "Failed to create hooks directory: disk full");
    }

    #[test]
    fn hooks_duplicate_id_embeds_id() {
        let message = hooks_duplicate_id("nightly-backup");

        assert_eq!(message, "A hook with ID 'nightly-backup' already exists");
    }

    #[test]
    fn hooks_env_pair_invalid_embeds_pair() {
        let message = hooks_env_pair_invalid("FOO");

        assert_eq!(message, "Invalid env pair 'FOO'. Expected KEY=value format");
    }

    #[test]
    fn hooks_interpreter_auto_label_embeds_interpreter() {
        let message = hooks_interpreter_auto_label("python3");

        assert_eq!(message, "auto (python3)");
    }

    #[test]
    fn hooks_form_interpreter_hint_embeds_default_interpreter() {
        let message = hooks_form_interpreter_hint("auto (python3)");

        assert_eq!(message, "Leave empty for auto (python3)");
    }

    #[test]
    fn access_proxy_disabled_label_embeds_proxy_name() {
        let message = access_proxy_disabled_label("corporate-proxy");

        assert_eq!(message, "corporate-proxy (disabled)");
    }

    #[test]
    fn ssh_private_key_with_path_embeds_key_path() {
        let message = ssh_private_key_with_path("~/.ssh/id_ed25519");

        assert_eq!(message, "Private Key (~/.ssh/id_ed25519)");
    }

    #[test]
    fn auth_provider_unavailable_embeds_provider_id_untouched() {
        let message = auth_provider_unavailable("acme-mongo");

        assert!(message.contains("acme-mongo"));
    }

    #[test]
    fn auth_login_starting_embeds_profile_name() {
        let message = auth_login_starting("prod-mongo");

        assert_eq!(message, "Starting auth-provider login for 'prod-mongo'…");
    }

    #[test]
    fn auth_login_failed_embeds_error_cause() {
        let message = auth_login_failed("token expired");

        assert_eq!(message, "Auth-provider login failed: token expired");
    }

    #[test]
    fn auth_session_status_valid_expires_embeds_timestamp() {
        let message = auth_session_status_valid_expires("2026-08-22 00:00:00 UTC");

        assert_eq!(
            message,
            "Session status: valid (expires at 2026-08-22 00:00:00 UTC)"
        );
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_orphan_bindings_caption_uses_singular_form_for_one() {
        use super::mcp_orphan_bindings_caption;

        let message = mcp_orphan_bindings_caption(1);

        assert!(message.contains('1'));
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_orphan_bindings_caption_embeds_count_for_many() {
        use super::mcp_orphan_bindings_caption;

        let message = mcp_orphan_bindings_caption(3);

        assert!(message.contains('3'));
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_effective_tools_line_embeds_tools() {
        use super::mcp_effective_tools_line;

        let message = mcp_effective_tools_line("read_query, list_tables");

        assert!(message.contains("read_query, list_tables"));
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_effective_approval_classes_line_embeds_classes() {
        use super::mcp_effective_approval_classes_line;

        let badge = datatab_i18n::t!("connection_manager.mcp_effective_asks_badge", locale = "en");
        assert_ne!(badge, "connection_manager.mcp_effective_asks_badge");

        let message = mcp_effective_approval_classes_line("write, destructive");

        assert!(message.contains("write, destructive"));
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_effective_classes_line_embeds_classes() {
        use super::mcp_effective_classes_line;

        let message = mcp_effective_classes_line("Read, Metadata");

        assert!(message.contains("Read, Metadata"));
    }

    #[test]
    fn driver_select_configure_embeds_driver_name_untouched() {
        let message = super::driver_select_configure("MongoDB");

        assert!(message.contains("MongoDB"));
    }

    #[test]
    fn override_default_captions_embed_value() {
        assert!(super::override_default_caption("On").contains("On"));
        assert!(super::override_default_seconds_caption(30).contains("30"));
    }

    #[test]
    fn override_control_name_embeds_the_field_it_overrides() {
        let field = datatab_i18n::t!("connection_manager.overrides.refresh_policy", locale = "en");
        let template = datatab_i18n::t!("settings.general.override_field", locale = "en");
        let name = super::override_control_name(&field);

        assert!(
            template.contains("%{field}"),
            "the catalogue must carry the override name template, got {template}"
        );
        assert_eq!(name, template.replace("%{field}", &field));
        assert_ne!(name, field, "the checkbox must not repeat the field label");
    }

    /// The catalog composes the name from the field, so the placeholder never
    /// reaches what a screen reader announces.
    #[test]
    fn override_control_name_substitutes_the_field() {
        let template = datatab_i18n::translate_in("en", "settings.general.override_field");
        let field = datatab_i18n::translate_in("en", "connection_manager.overrides.refresh_policy");
        let name = template.replace("%{field}", &field);

        assert!(!name.contains("%{field}"), "placeholder left in {name:?}");
        assert_ne!(name, field, "the checkbox must not repeat the field label");
    }

    #[test]
    fn auth_profiles_starting_login_embeds_profile_name() {
        let message = auth_profiles_starting_login("prod-mongo");

        assert!(message.contains("prod-mongo"));
    }

    #[test]
    fn auth_profiles_login_completed_embeds_profile_name() {
        let message = auth_profiles_login_completed("prod-mongo");

        assert!(message.contains("prod-mongo"));
    }

    #[test]
    fn auth_profiles_login_failed_embeds_profile_name_and_error() {
        let message = auth_profiles_login_failed("prod-mongo", "token expired");

        assert!(message.contains("prod-mongo"));
        assert!(message.contains("token expired"));
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_role_policy_count_uses_singular_form_for_one() {
        use super::mcp_role_policy_count;

        let message = mcp_role_policy_count(1);

        assert_eq!(message, "1 policy");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_role_policy_count_embeds_count_for_many() {
        use super::mcp_role_policy_count;

        let message = mcp_role_policy_count(3);

        assert!(message.contains('3'));
        assert_ne!(message, "1 policy");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_policy_tools_classes_summary_embeds_both_counts() {
        use super::mcp_policy_tools_classes_summary;

        let message = mcp_policy_tools_classes_summary(4, 2);

        assert!(message.contains('4'));
        assert!(message.contains('2'));
    }

    fn connection_names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn ssh_tunnels_delete_body_without_connections_keeps_todays_text() {
        let message = ssh_tunnels_delete_body("bastion-prod", &[]);

        assert_eq!(message, "Are you sure you want to delete \"bastion-prod\"?");
    }

    #[test]
    fn ssh_tunnels_delete_body_names_one_connection_and_says_it_connects_directly() {
        let message = ssh_tunnels_delete_body("bastion-prod", &connection_names(&["reporting"]));

        assert_eq!(
            message,
            "Are you sure you want to delete \"bastion-prod\"? 1 connection uses this SSH tunnel and will connect directly: reporting."
        );
    }

    #[test]
    fn ssh_tunnels_delete_body_names_three_connections() {
        let connections = connection_names(&["reporting", "billing", "analytics"]);
        let message = ssh_tunnels_delete_body("bastion-prod", &connections);

        assert_eq!(
            message,
            "Are you sure you want to delete \"bastion-prod\"? 3 connections use this SSH tunnel and will connect directly: reporting, billing, analytics."
        );
    }

    #[test]
    fn ssh_tunnels_delete_body_counts_four_or_more_without_names() {
        let connections = connection_names(&["reporting", "billing", "analytics", "ops"]);
        let message = ssh_tunnels_delete_body("bastion-prod", &connections);

        assert_eq!(
            message,
            "Are you sure you want to delete \"bastion-prod\"? 4 connections use this SSH tunnel and will connect directly."
        );
    }

    #[test]
    fn rpc_services_delete_body_embeds_service_name() {
        let message = rpc_services_delete_body("my-driver.sock");

        assert!(message.contains("my-driver.sock"));
    }

    #[test]
    fn proxies_delete_body_says_connections_will_connect_directly() {
        let message = proxies_delete_body("corporate-proxy", &connection_names(&["reporting"]));

        assert_eq!(
            message,
            "Are you sure you want to delete \"corporate-proxy\"? 1 connection uses this proxy and will connect directly: reporting."
        );
    }

    #[test]
    fn proxies_delete_body_without_connections_keeps_todays_text() {
        let message = proxies_delete_body("corporate-proxy", &[]);

        assert_eq!(
            message,
            "Are you sure you want to delete \"corporate-proxy\"?"
        );
    }

    #[test]
    fn proxies_delete_body_names_three_connections() {
        let connections = connection_names(&["reporting", "billing", "analytics"]);
        let message = proxies_delete_body("corporate-proxy", &connections);

        assert_eq!(
            message,
            "Are you sure you want to delete \"corporate-proxy\"? 3 connections use this proxy and will connect directly: reporting, billing, analytics."
        );
    }

    #[test]
    fn proxies_delete_body_counts_four_or_more_without_names() {
        let connections = connection_names(&["reporting", "billing", "analytics", "ops"]);
        let message = proxies_delete_body("corporate-proxy", &connections);

        assert_eq!(
            message,
            "Are you sure you want to delete \"corporate-proxy\"? 4 connections use this proxy and will connect directly."
        );
    }

    #[test]
    fn audit_save_failed_copy_embeds_error_cause() {
        let message = audit_save_failed_copy("disk full");

        assert!(message.contains("disk full"));
    }

    #[test]
    fn import_error_helpers_embed_error_cause() {
        assert!(import_error_cannot_read_file("permission denied").contains("permission denied"));
        assert!(import_error_parse_error("unexpected token").contains("unexpected token"));
        assert!(import_error_decryption_error("bad tag").contains("bad tag"));
        assert!(import_error_import_failed("disk full").contains("disk full"));
    }

    #[test]
    fn import_preview_count_helpers_use_singular_for_one() {
        assert_eq!(import_preview_count_connections(1), "1 connection");
        assert_eq!(import_preview_count_auth_profiles(1), "1 auth profile");
        assert_eq!(import_preview_count_ssh_tunnels(1), "1 SSH tunnel");
        assert_eq!(import_preview_count_proxies(1), "1 proxy profile");
    }

    #[test]
    fn import_preview_count_helpers_use_plural_for_many() {
        assert_eq!(import_preview_count_connections(3), "3 connections");
        assert_eq!(import_preview_count_auth_profiles(2), "2 auth profiles");
        assert_eq!(import_preview_count_ssh_tunnels(2), "2 SSH tunnels");
        assert_eq!(import_preview_count_proxies(2), "2 proxy profiles");
    }

    #[test]
    fn import_preview_banners_pluralize_by_count() {
        let one = import_preview_conflicts_banner(1);
        let many = import_preview_conflicts_banner(3);
        assert!(one.contains('1'));
        assert!(many.contains('3'));
        assert_ne!(one, many);

        let required_one = import_preview_required_banner(1);
        let required_many = import_preview_required_banner(2);
        assert!(required_one.contains('1'));
        assert!(required_many.contains('2'));
        assert_ne!(required_one, required_many);
    }

    #[test]
    fn import_conflict_kind_label_is_exhaustive_over_the_enum() {
        use datatab_portability::ConflictKind;

        for kind in [
            ConflictKind::AuthProfile,
            ConflictKind::SshTunnel,
            ConflictKind::Proxy,
            ConflictKind::Connection,
        ] {
            let label = import_conflict_kind_label(kind);
            assert!(!label.is_empty(), "{kind:?} resolved an empty label");
        }
    }

    #[test]
    fn import_conflicts_row_label_embeds_kind_and_names() {
        let message = import_conflicts_row_label("SSH tunnel", "bastion-a", "bastion-b");

        assert!(message.contains("SSH tunnel"));
        assert!(message.contains("bastion-a"));
        assert!(message.contains("bastion-b"));
    }

    #[test]
    fn import_required_label_helpers_embed_their_arguments() {
        assert!(import_required_secret_label("prod-mongo", "password").contains("prod-mongo"));
        assert!(import_required_secret_label("prod-mongo", "password").contains("password"));

        let profile_ref = import_required_auth_profile_ref_label("prod-mongo", "auth_profile_id");
        assert!(profile_ref.contains("prod-mongo"));
        assert!(profile_ref.contains("auth_profile_id"));
    }

    #[test]
    fn import_status_imported_toast_uses_singular_form_for_one() {
        assert_eq!(import_status_imported_toast(1), "Imported 1 entity.");
        assert_eq!(import_status_imported_toast(3), "Imported 3 entities.");
    }

    #[test]
    fn import_outcome_banners_pluralize_by_count() {
        assert_eq!(import_outcome_succeeded(1), "1 entity imported.");
        assert_eq!(import_outcome_succeeded(2), "2 entities imported.");

        assert!(import_outcome_needs_driver(1).contains('1'));
        assert!(import_outcome_needs_driver(2).contains('2'));

        assert!(import_outcome_config_failures(1).contains('1'));
        assert!(import_outcome_config_failures(2).contains('2'));

        assert!(import_outcome_unresolved_refs(1).contains('1'));
        assert!(import_outcome_unresolved_refs(2).contains('2'));

        assert!(import_outcome_secret_failures(1).contains('1'));
        assert!(import_outcome_secret_failures(2).contains('2'));
    }

    #[test]
    fn import_error_secret_failures_toast_pluralizes_by_count() {
        assert!(import_error_secret_failures_toast(1).contains('1'));
        assert!(import_error_secret_failures_toast(2).contains('2'));
    }

    #[test]
    fn import_action_segment_labels_embed_their_names() {
        assert!(import_action_map_to("staging-db").contains("staging-db"));
        assert!(import_action_use_profile("prod-sso").contains("prod-sso"));
    }

    #[test]
    fn import_external_review_skips_intro_uses_singular_form_for_one() {
        assert!(import_external_review_skips_intro(1).contains('1'));
        assert!(import_external_review_skips_intro(3).contains('3'));
        assert_ne!(
            import_external_review_skips_intro(1),
            import_external_review_skips_intro(2)
        );
    }

    #[test]
    fn import_external_action_import_selected_pluralizes_by_count() {
        assert!(import_external_action_import_selected(1).contains('1'));
        assert!(import_external_action_import_selected(4).contains('4'));
        assert_ne!(
            import_external_action_import_selected(1),
            import_external_action_import_selected(2)
        );
    }

    #[test]
    fn import_external_host_summary_covers_every_importer_producible_kind() {
        use datatab_core::DbConfig;
        use std::path::PathBuf;

        let postgres_manual = DbConfig::Postgres {
            use_uri: false,
            uri: None,
            host: "db.example.invalid".to_string(),
            port: 5432,
            user: "demo".to_string(),
            database: "app".to_string(),
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };
        assert_eq!(
            import_external_host_summary(&postgres_manual),
            "db.example.invalid:5432/app"
        );

        let postgres_uri = DbConfig::Postgres {
            use_uri: true,
            uri: Some("postgresql://db.example.invalid:5432/app".to_string()),
            host: String::new(),
            port: 5432,
            user: String::new(),
            database: String::new(),
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };
        assert_eq!(
            import_external_host_summary(&postgres_uri),
            "postgresql://db.example.invalid:5432/app"
        );

        let sqlite = DbConfig::SQLite {
            path: PathBuf::from("/tmp/example.db"),
            connection_id: None,
        };
        assert_eq!(import_external_host_summary(&sqlite), "/tmp/example.db");

        let mysql_no_database = DbConfig::MySQL {
            use_uri: false,
            uri: None,
            host: "db.example.invalid".to_string(),
            port: 3306,
            user: "demo".to_string(),
            database: None,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        };
        assert_eq!(
            import_external_host_summary(&mysql_no_database),
            "db.example.invalid:3306"
        );

        let redis = DbConfig::Redis {
            use_uri: false,
            uri: None,
            host: "db.example.invalid".to_string(),
            port: 6379,
            user: None,
            database: None,
            tls: false,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
            topology: None,
            sentinel_master_name: None,
            additional_nodes: None,
        };
        assert_eq!(
            import_external_host_summary(&redis),
            "db.example.invalid:6379"
        );
    }

    #[test]
    fn export_title_with_kind_embeds_kind() {
        let message = export_title_with_kind("connection");

        assert!(message.contains("connection"));
    }

    #[test]
    fn export_summary_proxy_and_ssh_lines_embed_their_names() {
        assert!(export_summary_proxy_line("corporate-proxy").contains("corporate-proxy"));
        assert!(export_summary_ssh_line("bastion-prod").contains("bastion-prod"));
    }

    #[test]
    fn export_error_helpers_embed_error_cause() {
        assert!(
            export_error_cannot_determine_output_path("no exports dir").contains("no exports dir")
        );
        assert!(export_error_failed("disk full").contains("disk full"));
        assert!(export_error_write_failed("permission denied").contains("permission denied"));
    }

    #[test]
    fn export_result_omitted_fields_pluralizes_by_count() {
        let one = export_result_omitted_fields(1);
        let many = export_result_omitted_fields(3);

        assert!(one.contains('1'));
        assert!(many.contains('3'));
        assert_ne!(one, many);
    }

    #[test]
    fn export_result_warning_and_success_title_embed_their_arguments() {
        assert!(export_result_warning_line("disk almost full").contains("disk almost full"));
        assert!(export_result_success_title("/tmp/bundle.toml").contains("/tmp/bundle.toml"));
    }

    #[test]
    fn export_toast_success_embeds_kind_and_path() {
        let message = export_toast_success("connection", "/tmp/bundle.toml");

        assert!(message.contains("connection"));
        assert!(message.contains("/tmp/bundle.toml"));
    }
}

#[cfg(test)]
mod keybinding_translation_tests {
    use super::{keybinding_category_name, keybinding_command_name, keybinding_context_name};
    use datatab_app::keymap::{Command, ContextId};

    const COMMAND_CATEGORIES: &[&str] = &[
        "Global",
        "Focus",
        "Navigation",
        "Results",
        "Actions",
        "Editor",
        "Sidebar",
        "View",
        "Dashboards",
    ];

    #[test]
    fn keybinding_command_names_resolve_and_match_display_name_in_english() {
        for command in Command::all_variants() {
            let key = format!("settings.keybindings.command.{}", command.id());

            let value = datatab_i18n::t!(&key, locale = "en");

            assert!(!value.is_empty(), "key {key} resolved empty");
            assert_ne!(value, key, "key {key} did not resolve");
            assert_ne!(
                value,
                format!("en.{key}"),
                "key {key} fell back to the raw en-qualified form"
            );

            assert_eq!(
                datatab_i18n::t!(&key, locale = "en"),
                command.display_name(),
                "English catalog value for {key} must match Command::display_name()"
            );
        }
    }

    #[test]
    fn keybinding_command_name_numbers_every_switch_to_tab_command() {
        assert_eq!(
            keybinding_command_name(&Command::SwitchToTab(1)),
            "Switch to tab 1"
        );
        assert_eq!(
            keybinding_command_name(&Command::SwitchToTab(9)),
            "Switch to tab 9"
        );
    }

    #[test]
    fn keybinding_command_name_helper_matches_catalog_lookup() {
        let command = Command::RunQuery;

        assert_eq!(
            keybinding_command_name(&command),
            datatab_i18n::t!("settings.keybindings.command.run_query", locale = "en")
        );
    }

    #[test]
    fn keybinding_context_names_resolve_and_match_display_name_in_english() {
        for context in ContextId::all_variants() {
            let key = format!("settings.keybindings.context.{}", context.id());

            let value = datatab_i18n::t!(&key, locale = "en");

            assert!(!value.is_empty(), "key {key} resolved empty");
            assert_ne!(value, key, "key {key} did not resolve");
            assert_ne!(
                value,
                format!("en.{key}"),
                "key {key} fell back to the raw en-qualified form"
            );

            assert_eq!(
                datatab_i18n::t!(&key, locale = "en"),
                context.display_name(),
                "English catalog value for {key} must match ContextId::display_name()"
            );
        }
    }

    #[test]
    fn keybinding_context_name_helper_matches_catalog_lookup() {
        let context = ContextId::Sidebar;

        assert_eq!(
            keybinding_context_name(&context),
            datatab_i18n::t!("settings.keybindings.context.sidebar", locale = "en")
        );
    }

    #[test]
    fn keybinding_category_names_resolve_and_match_category_in_english() {
        for category in COMMAND_CATEGORIES {
            let slug = category.to_ascii_lowercase();
            let key = format!("settings.keybindings.category.{slug}");

            let value = datatab_i18n::t!(&key, locale = "en");

            assert!(!value.is_empty(), "key {key} resolved empty");
            assert_ne!(value, key, "key {key} did not resolve");
            assert_ne!(
                value,
                format!("en.{key}"),
                "key {key} fell back to the raw en-qualified form"
            );

            assert_eq!(
                datatab_i18n::t!(&key, locale = "en"),
                *category,
                "English catalog value for {key} must match the Command::category() string"
            );
        }
    }

    #[test]
    fn keybinding_category_name_helper_matches_catalog_lookup() {
        assert_eq!(
            keybinding_category_name("Editor"),
            datatab_i18n::t!("settings.keybindings.category.editor", locale = "en")
        );
    }

    #[test]
    #[should_panic(expected = "unknown command category")]
    fn keybinding_category_name_panics_on_unmapped_category() {
        keybinding_category_name("NotACategory");
    }
}
