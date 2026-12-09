use super::confirmation::Confirmation;
use super::form_section::{
    FormLoad, FormLoadFocus, FormSection, create_blur_subscription, form_discard_confirmation,
};
use super::section_trait::SectionFocusEvent;
use super::{SettingsSection, SettingsSectionId, layout};
use crate::labels::{mcp_policy_tools_classes_summary, mcp_role_policy_count};
use crate::tokens::{FormMetrics, PolicyNoteMetrics, SettingsMetrics};
use datatab_app::keymap::Modifiers;
use datatab_components::components::multi_select::MultiSelect;
use datatab_components::composites::{
    MasterDetailAction, MasterDetailActionKind, MasterDetailItem, MasterDetailListConfig,
    render_master_detail_list,
};
use datatab_components::controls::DropdownItem;
use datatab_components::controls::InputState;
use datatab_components::controls::{Button, Checkbox, Input};
use datatab_components::icons::AppIcon;
use datatab_components::primitives::BadgeTone;
use datatab_components::primitives::{
    BannerBlock, BannerVariant, Icon as FluxIcon, SegmentedControl, SegmentedItem, Text,
};
use datatab_components::tokens::{Spacing, Widths};
use datatab_mcp::{MUTATING_CLASS_IDS, PolicyRoleDto, ToolPolicyDto, TrustedClientDto};
use datatab_policy::ClassDecision;
use datatab_ui_base::keymap::key_chord_from_gpui;
use datatab_ui_base::toast::{Toast, copy_action, now_hms};
use datatab_ui_base::user_error::{ErrorKind, UserFacingError, report_error};
use datatab_ui_base::{AppStateChanged, AppStateEntity, McpRuntimeEventRaised};
use gpui::prelude::*;
use gpui::*;
use gpui_component::ActiveTheme;
use gpui_component::scroll::ScrollableElement;
use std::collections::HashSet;

/// Tool ids in their stable display order. Each id doubles as the catalog key
/// segment for its translated name and description: `settings.mcp.tool.<id>.name`
/// and `settings.mcp.tool.<id>.description`.
const TOOL_IDS: &[&str] = &[
    "list_connections",
    "get_connection",
    "get_connection_metadata",
    "list_databases",
    "list_schemas",
    "list_tables",
    "list_collections",
    "describe_object",
    "read_query",
    "explain_query",
    "preview_mutation",
    "list_scripts",
    "get_script",
    "create_script",
    "update_script",
    "delete_script",
    "run_script",
    "request_execution",
    "list_pending_executions",
    "get_pending_execution",
    "query_audit_logs",
    "get_audit_entry",
    "export_audit_logs",
];

/// Resolves the tool display metadata for the active locale: (id, translated
/// name, translated description). Call once per render and reuse the result
/// across the tool checkbox rows instead of re-resolving per row.
fn tool_meta() -> Vec<(&'static str, String, String)> {
    TOOL_IDS
        .iter()
        .map(|&id| {
            let name = datatab_i18n::t!(&format!("settings.mcp.tool.{id}.name"));
            let description = datatab_i18n::t!(&format!("settings.mcp.tool.{id}.description"));
            (id, name, description)
        })
        .collect()
}

/// Execution class ids in their stable display order. Each id doubles as the
/// catalog key segment for its translated label and description:
/// `settings.mcp.class.<id>.label` and `settings.mcp.class.<id>.description`.
const CLASS_IDS: &[&str] = &[
    "metadata",
    "read",
    "write",
    "destructive",
    "admin_safe",
    "admin",
    "admin_destructive",
];

/// Segment ids of the per-class Allow / Ask / Deny control.
const DECISION_ALLOW: &str = "allow";
const DECISION_ASK: &str = "ask";
const DECISION_DENY: &str = "deny";

fn decision_id(decision: ClassDecision) -> &'static str {
    match decision {
        ClassDecision::Allow => DECISION_ALLOW,
        ClassDecision::Ask => DECISION_ASK,
        ClassDecision::Deny => DECISION_DENY,
    }
}

fn decision_from_id(id: &str) -> Option<ClassDecision> {
    match id {
        DECISION_ALLOW => Some(ClassDecision::Allow),
        DECISION_ASK => Some(ClassDecision::Ask),
        DECISION_DENY => Some(ClassDecision::Deny),
        _ => None,
    }
}

/// The decision `enter` moves a focused class row to.
pub(super) fn next_class_decision(decision: ClassDecision) -> ClassDecision {
    match decision {
        ClassDecision::Allow => ClassDecision::Ask,
        ClassDecision::Ask => ClassDecision::Deny,
        ClassDecision::Deny => ClassDecision::Allow,
    }
}

/// Per-class decisions of the policy being edited: a class in `allowed` is
/// Allow, a class in `approval` is Ask, and a class in neither is Deny.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PolicyClassDraft {
    allowed: HashSet<String>,
    approval: HashSet<String>,
}

/// A new policy reads without asking (`metadata`, `read`) and sends every
/// mutating class to approval, matching the built-in policies.
impl Default for PolicyClassDraft {
    fn default() -> Self {
        let mut draft = Self {
            allowed: HashSet::new(),
            approval: HashSet::new(),
        };

        for class in CLASS_IDS {
            let decision = if MUTATING_CLASS_IDS.contains(class) {
                ClassDecision::Ask
            } else {
                ClassDecision::Allow
            };
            draft.set(class, decision);
        }

        draft
    }
}

impl PolicyClassDraft {
    pub(super) fn from_policy(policy: &ToolPolicyDto) -> Self {
        Self {
            allowed: policy.allowed_classes.iter().cloned().collect(),
            approval: policy.approval_classes.iter().cloned().collect(),
        }
    }

    pub(super) fn decision(&self, class: &str) -> ClassDecision {
        if self.approval.contains(class) {
            ClassDecision::Ask
        } else if self.allowed.contains(class) {
            ClassDecision::Allow
        } else {
            ClassDecision::Deny
        }
    }

    pub(super) fn set(&mut self, class: &str, decision: ClassDecision) {
        self.allowed.remove(class);
        self.approval.remove(class);

        match decision {
            ClassDecision::Allow => {
                self.allowed.insert(class.to_string());
            }
            ClassDecision::Ask => {
                self.approval.insert(class.to_string());
            }
            ClassDecision::Deny => {}
        }
    }

    /// Lets every mutating class run without approval: the explicit opt-in
    /// behind "Allow all without approval".
    pub(super) fn allow_all_mutating(&mut self) {
        for class in MUTATING_CLASS_IDS {
            self.set(class, ClassDecision::Allow);
        }
    }

    /// Whether the agent can run every mutating class without asking.
    pub(super) fn allows_all_mutating(&self) -> bool {
        MUTATING_CLASS_IDS
            .iter()
            .all(|class| self.decision(class) == ClassDecision::Allow)
    }

    /// Number of classes the policy can run at all (Allow or Ask).
    pub(super) fn usable_count(&self) -> usize {
        self.allowed.union(&self.approval).count()
    }

    /// Sorted (allowed, approval) class lists for a `ToolPolicyDto`.
    pub(super) fn into_lists(self) -> (Vec<String>, Vec<String>) {
        let mut allowed: Vec<String> = self.allowed.into_iter().collect();
        let mut approval: Vec<String> = self.approval.into_iter().collect();
        allowed.sort();
        approval.sort();
        (allowed, approval)
    }

    pub(super) fn reset_to_new_policy(&mut self) {
        *self = Self::default();
    }
}

/// Resolves the execution class display metadata for the active locale:
/// (id, translated label, translated description). Call once per render and
/// reuse the result across the class checkbox rows.
fn class_meta() -> Vec<(&'static str, String, String)> {
    CLASS_IDS
        .iter()
        .map(|&id| {
            let label = datatab_i18n::t!(&format!("settings.mcp.class.{id}.label"));
            let description = datatab_i18n::t!(&format!("settings.mcp.class.{id}.description"));
            (id, label, description)
        })
        .collect()
}

/// Tool groups for the Policies form checkboxes. Each group id doubles as the
/// catalog key segment for its translated name: `settings.mcp.group.<id>`.
const TOOL_GROUPS: &[(&str, &[&str])] = &[
    (
        "discovery",
        &[
            "list_connections",
            "get_connection",
            "get_connection_metadata",
        ],
    ),
    (
        "schema",
        &[
            "list_databases",
            "list_schemas",
            "list_tables",
            "list_collections",
            "describe_object",
        ],
    ),
    (
        "query",
        &["read_query", "explain_query", "preview_mutation"],
    ),
    (
        "scripts",
        &[
            "list_scripts",
            "get_script",
            "create_script",
            "update_script",
            "delete_script",
            "run_script",
        ],
    ),
    (
        "approval",
        &[
            "request_execution",
            "list_pending_executions",
            "get_pending_execution",
        ],
    ),
    (
        "audit",
        &["query_audit_logs", "get_audit_entry", "export_audit_logs"],
    ),
];

/// Resolves the translated display name for a tool group id.
fn tool_group_label(group_id: &str) -> String {
    datatab_i18n::t!(&format!("settings.mcp.group.{group_id}"))
}

fn tool_label(meta: &[(&'static str, String, String)], id: &str) -> String {
    meta.iter()
        .find(|(t, _, _)| *t == id)
        .map(|(_, name, _)| name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn tool_description(meta: &[(&'static str, String, String)], id: &str) -> String {
    meta.iter()
        .find(|(t, _, _)| *t == id)
        .map(|(_, _, description)| description.clone())
        .unwrap_or_default()
}

use datatab_mcp::builtin_display_name;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum McpSectionVariant {
    Clients,
    Roles,
    Policies,
}

/// One focusable form field across the three MCP variants. `PolicyClass`/
/// `PolicyTool` carry the row index into `mcp_policy_class_ids()` /
/// `mcp_policy_tool_ids()`, keeping the field enum `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum McpFormField {
    ClientId,
    ClientName,
    ClientIssuer,
    ClientActive,
    ClientToggleActive,
    RoleId,
    RolePolicies,
    PolicyId,
    PolicyClass(usize),
    PolicyAllowAll,
    PolicyTool(usize),
    DeleteButton,
    SaveButton,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum McpFocus {
    List,
    Form,
}

/// The ordered ids `PolicyClass(index)` refers to; the render layout and this
/// row table must stay in the same order.
pub(super) fn mcp_policy_class_ids() -> Vec<&'static str> {
    CLASS_IDS.to_vec()
}

/// The ordered ids `PolicyTool(index)` refers to: `TOOL_GROUPS` flattened in
/// display order, which is the same order as `TOOL_IDS`.
pub(super) fn mcp_policy_tool_ids() -> Vec<&'static str> {
    TOOL_GROUPS
        .iter()
        .flat_map(|(_, tools)| tools.iter().copied())
        .collect()
}

/// The row table a `McpSection` form walks with `j`/`k`/`tab`. Builtin roles
/// and policies drop the save/delete button row and the "Allow all without
/// approval" action so a stale field cursor can never land on a mutating
/// control for a read-only item. Each execution class has its own row, the
/// way the class rows are drawn.
pub(super) fn mcp_form_rows(
    variant: McpSectionVariant,
    is_builtin: bool,
    class_count: usize,
    tool_count: usize,
) -> Vec<Vec<McpFormField>> {
    match variant {
        McpSectionVariant::Clients => vec![
            vec![McpFormField::ClientId],
            vec![McpFormField::ClientName],
            vec![McpFormField::ClientIssuer],
            vec![McpFormField::ClientActive],
            vec![
                McpFormField::ClientToggleActive,
                McpFormField::DeleteButton,
                McpFormField::SaveButton,
            ],
        ],
        McpSectionVariant::Roles => {
            let mut rows = vec![vec![McpFormField::RoleId], vec![McpFormField::RolePolicies]];
            if !is_builtin {
                rows.push(vec![McpFormField::DeleteButton, McpFormField::SaveButton]);
            }
            rows
        }
        McpSectionVariant::Policies => {
            let mut rows = vec![vec![McpFormField::PolicyId]];
            rows.extend((0..class_count).map(|i| vec![McpFormField::PolicyClass(i)]));
            if !is_builtin {
                rows.push(vec![McpFormField::PolicyAllowAll]);
            }
            rows.extend((0..tool_count).map(|i| vec![McpFormField::PolicyTool(i)]));
            if !is_builtin {
                rows.push(vec![McpFormField::DeleteButton, McpFormField::SaveButton]);
            }
            rows
        }
    }
}

/// Whether `field` is a text input that `focus_current_field` should move
/// keyboard focus into (as opposed to a checkbox, button, or multiselect).
pub(super) fn mcp_is_input_field(field: McpFormField) -> bool {
    matches!(
        field,
        McpFormField::ClientId
            | McpFormField::ClientName
            | McpFormField::ClientIssuer
            | McpFormField::RoleId
            | McpFormField::PolicyId
    )
}

pub(super) struct McpSection {
    app_state: Entity<AppStateEntity>,
    variant: McpSectionVariant,

    // Client tab
    input_client_id: Entity<InputState>,
    input_client_name: Entity<InputState>,
    input_client_issuer: Entity<InputState>,
    selected_client_id: Option<String>,
    draft_active: bool,

    // Role tab
    input_role_id: Entity<InputState>,
    role_policies_multiselect: Entity<MultiSelect>,
    selected_role_id: Option<String>,

    // Policy tab
    input_policy_id: Entity<InputState>,
    draft_policy_classes: PolicyClassDraft,
    draft_policy_tools: HashSet<String>,
    selected_policy_id: Option<String>,

    // Common
    mcp_focus: McpFocus,
    mcp_form_field: McpFormField,
    editing_field: bool,
    list_scroll_handle: ScrollHandle,
    content_focused: bool,
    switching_input: bool,
    pending_form_load: Option<FormLoad<String>>,
    pending_sync_from_state: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SectionFocusEvent> for McpSection {}

impl McpSection {
    fn section_header_copy(&self) -> (String, String) {
        match self.variant {
            McpSectionVariant::Clients => (
                datatab_i18n::t!("settings.mcp.trusted_clients_title"),
                datatab_i18n::t!("settings.mcp.trusted_clients_description"),
            ),
            McpSectionVariant::Roles => (
                datatab_i18n::t!("settings.mcp.roles_title"),
                datatab_i18n::t!("settings.mcp.roles_description"),
            ),
            McpSectionVariant::Policies => (
                datatab_i18n::t!("settings.mcp.policies_title"),
                datatab_i18n::t!("settings.mcp.policies_description"),
            ),
        }
    }

    pub(super) fn new(
        app_state: Entity<AppStateEntity>,
        variant: McpSectionVariant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_client_id = cx.new(|cx| InputState::new(window, cx).placeholder("client-id"));
        let input_client_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(datatab_i18n::t!("settings.mcp.placeholder.client_name"))
        });
        let input_client_issuer = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(datatab_i18n::t!("settings.mcp.field.issuer_optional"))
        });
        let input_role_id = cx.new(|cx| InputState::new(window, cx).placeholder("role-id"));
        let initial_policy_items = {
            let policies = app_state.read(cx).list_mcp_policies().unwrap_or_default();
            Self::build_policy_multiselect_items(&policies)
        };
        let role_policies_multiselect = cx.new(|cx| {
            let mut ms = MultiSelect::new("mcp-role-policies").placeholder(datatab_i18n::t!(
                "settings.mcp.placeholder.no_policies_selected"
            ));
            ms.set_items(initial_policy_items, cx);
            ms
        });
        let input_policy_id = cx.new(|cx| InputState::new(window, cx).placeholder("policy-id"));

        let state_sub = cx.subscribe(&app_state, |this, _, _: &AppStateChanged, cx| {
            this.pending_sync_from_state = true;
            cx.notify();
        });

        let subs = vec![
            state_sub,
            create_blur_subscription(cx, &input_client_id),
            create_blur_subscription(cx, &input_client_name),
            create_blur_subscription(cx, &input_client_issuer),
            create_blur_subscription(cx, &input_role_id),
            create_blur_subscription(cx, &input_policy_id),
        ];

        Self {
            app_state,
            variant,

            input_client_id,
            input_client_name,
            input_client_issuer,
            selected_client_id: None,
            draft_active: true,

            input_role_id,
            role_policies_multiselect,
            selected_role_id: None,

            input_policy_id,
            draft_policy_classes: PolicyClassDraft::default(),
            draft_policy_tools: HashSet::new(),
            selected_policy_id: None,

            mcp_focus: McpFocus::List,
            mcp_form_field: Self::first_field_for(variant),
            editing_field: false,
            list_scroll_handle: ScrollHandle::new(),
            content_focused: false,
            switching_input: false,
            pending_form_load: None,
            pending_sync_from_state: true,
            _subscriptions: subs,
        }
    }

    fn first_field_for(variant: McpSectionVariant) -> McpFormField {
        match variant {
            McpSectionVariant::Clients => McpFormField::ClientId,
            McpSectionVariant::Roles => McpFormField::RoleId,
            McpSectionVariant::Policies => McpFormField::PolicyId,
        }
    }

    fn role_is_builtin(&self) -> bool {
        self.selected_role_id
            .as_deref()
            .map(datatab_mcp::is_builtin)
            .unwrap_or(false)
    }

    fn policy_is_builtin(&self) -> bool {
        self.selected_policy_id
            .as_deref()
            .map(datatab_mcp::is_builtin)
            .unwrap_or(false)
    }

    // ─── Client helpers ──────────────────────────────────────────────────────

    fn trusted_clients(&self, cx: &App) -> Vec<TrustedClientDto> {
        self.app_state
            .read(cx)
            .list_mcp_trusted_clients()
            .unwrap_or_default()
    }

    fn select_client(&mut self, client_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self
            .trusted_clients(cx)
            .into_iter()
            .find(|item| item.id == client_id)
        else {
            return;
        };

        self.selected_client_id = Some(client.id.clone());
        self.draft_active = client.active;
        self.input_client_id
            .update(cx, |i, cx| i.set_value(client.id, window, cx));
        self.input_client_name
            .update(cx, |i, cx| i.set_value(client.name, window, cx));
        self.input_client_issuer.update(cx, |i, cx| {
            i.set_value(client.issuer.unwrap_or_default(), window, cx)
        });
    }

    fn clear_client_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_client_id = None;
        self.draft_active = true;
        self.input_client_id
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.input_client_name
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.input_client_issuer
            .update(cx, |i, cx| i.set_value("", window, cx));
    }

    fn draft_client(&self, cx: &App) -> TrustedClientDto {
        let id = self.input_client_id.read(cx).value().trim().to_string();
        let name = self.input_client_name.read(cx).value().trim().to_string();
        let issuer = self.input_client_issuer.read(cx).value().trim().to_string();

        TrustedClientDto {
            id,
            name,
            issuer: (!issuer.is_empty()).then_some(issuer),
            active: self.draft_active,
        }
    }

    fn selected_client(&self, cx: &App) -> Option<TrustedClientDto> {
        let id = self.selected_client_id.as_ref()?;
        self.trusted_clients(cx).into_iter().find(|c| &c.id == id)
    }

    fn client_has_unsaved_changes(&self, cx: &App) -> bool {
        let draft = self.draft_client(cx);
        match self.selected_client(cx) {
            Some(existing) => existing != draft,
            None => {
                !draft.id.is_empty()
                    || !draft.name.is_empty()
                    || draft.issuer.is_some()
                    || !draft.active
            }
        }
    }

    /// The role or policy form holds a draft `is_dirty` does not report;
    /// closing the window must ask before it is dropped.
    pub(super) fn has_unsaved_form_draft(&self, cx: &App) -> bool {
        match self.variant {
            McpSectionVariant::Clients => false,
            McpSectionVariant::Roles => self.role_has_unsaved_changes(cx),
            McpSectionVariant::Policies => self.policy_has_unsaved_changes(cx),
        }
    }

    pub(super) fn confirmation(&self, entity: &Entity<Self>) -> Option<Confirmation> {
        form_discard_confirmation(entity, self)
    }

    /// The loaded id and the field the leave-form tests edit.
    #[cfg(test)]
    pub(super) fn leave_form_state(&self, cx: &App) -> (Option<String>, String) {
        let input = self.leave_form_input();
        let text = input.read(cx).value().to_string();
        let selected = match self.variant {
            McpSectionVariant::Clients => self.selected_client_id.clone(),
            McpSectionVariant::Roles => self.selected_role_id.clone(),
            McpSectionVariant::Policies => self.selected_policy_id.clone(),
        };
        (selected, text)
    }

    #[cfg(test)]
    pub(super) fn leave_form_input(&self) -> Entity<InputState> {
        match self.variant {
            McpSectionVariant::Clients => self.input_client_name.clone(),
            McpSectionVariant::Roles => self.input_role_id.clone(),
            McpSectionVariant::Policies => self.input_policy_id.clone(),
        }
    }

    /// Empties the three client fields, as a user clearing a loaded client.
    #[cfg(test)]
    pub(super) fn clear_client_fields_for_test(&self, window: &mut Window, cx: &mut App) {
        for input in [
            &self.input_client_id,
            &self.input_client_name,
            &self.input_client_issuer,
        ] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn role_has_unsaved_changes(&self, cx: &App) -> bool {
        let id = self.input_role_id.read(cx).value().trim().to_string();
        let mut policy_ids = self.collect_role_policy_ids(cx);
        policy_ids.sort_unstable();

        let Some(selected) = self
            .selected_role_id
            .as_ref()
            .and_then(|selected| self.roles(cx).into_iter().find(|role| &role.id == selected))
        else {
            return !id.is_empty() || !policy_ids.is_empty();
        };

        if id != selected.id {
            return true;
        }

        let mut saved = selected.policy_ids.clone();
        saved.sort_unstable();
        policy_ids != saved
    }

    fn policy_has_unsaved_changes(&self, cx: &App) -> bool {
        let id = self.input_policy_id.read(cx).value().trim().to_string();
        let mut tools: Vec<String> = self.draft_policy_tools.iter().cloned().collect();
        tools.sort_unstable();

        let Some(selected) = self.selected_policy_id.as_ref().and_then(|selected| {
            self.policies(cx)
                .into_iter()
                .find(|policy| &policy.id == selected)
        }) else {
            return !id.is_empty()
                || !tools.is_empty()
                || self.draft_policy_classes != PolicyClassDraft::default();
        };

        if id != selected.id {
            return true;
        }

        let mut saved_tools = selected.allowed_tools.clone();
        saved_tools.sort_unstable();
        let (allowed, approval) = self.draft_policy_classes.clone().into_lists();

        let mut saved_allowed = selected.allowed_classes.clone();
        saved_allowed.sort_unstable();
        let mut saved_approval = selected.approval_classes.clone();
        saved_approval.sort_unstable();

        tools != saved_tools || allowed != saved_allowed || approval != saved_approval
    }

    fn save_client(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_client(cx);
        if draft.id.is_empty() || draft.name.is_empty() {
            let msg = datatab_i18n::t!("settings.mcp.error.client_id_name_required");
            Toast::error(msg.clone())
                .meta_right(now_hms())
                .action(copy_action(msg))
                .push(cx);
            return;
        }

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.upsert_mcp_trusted_client(draft.clone()) {
                log::warn!("failed to upsert trusted client '{}': {}", draft.id, e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        self.selected_client_id = Some(draft.id);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.client_saved"))
            .meta_right(now_hms())
            .push(cx);
    }

    fn delete_selected_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client_id) = self.selected_client_id.clone() else {
            Toast::warning(datatab_i18n::t!("settings.mcp.toast.select_client_first"))
                .meta_right(now_hms())
                .push(cx);
            return;
        };

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.delete_mcp_trusted_client(&client_id) {
                log::warn!("failed to delete trusted client '{}': {}", client_id, e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        self.clear_client_form(window, cx);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.client_deleted"))
            .meta_right(now_hms())
            .push(cx);
    }

    fn toggle_selected_client_active(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut selected) = self.selected_client(cx) else {
            Toast::warning(datatab_i18n::t!("settings.mcp.toast.select_client_first"))
                .meta_right(now_hms())
                .push(cx);
            return;
        };

        selected.active = !selected.active;
        self.draft_active = selected.active;

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.upsert_mcp_trusted_client(selected.clone()) {
                log::warn!("failed to toggle trusted client: {}", e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        let msg = if selected.active {
            datatab_i18n::t!("settings.mcp.toast.client_activated")
        } else {
            datatab_i18n::t!("settings.mcp.toast.client_deactivated")
        };
        Toast::info(msg).meta_right(now_hms()).push(cx);
    }

    // ─── Role helpers ─────────────────────────────────────────────────────────

    fn roles(&self, cx: &App) -> Vec<PolicyRoleDto> {
        self.app_state.read(cx).list_mcp_roles().unwrap_or_default()
    }

    fn select_role(&mut self, role_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(role) = self.roles(cx).into_iter().find(|r| r.id == role_id) else {
            return;
        };

        self.selected_role_id = Some(role.id.clone());
        self.input_role_id
            .update(cx, |i, cx| i.set_value(role.id.clone(), window, cx));

        let policy_items = Self::build_policy_multiselect_items(&self.policies(cx));
        self.role_policies_multiselect.update(cx, |ms, cx| {
            ms.set_items(policy_items, cx);
            ms.set_selected_values(&role.policy_ids, cx);
        });

        self.validate_form_field();
    }

    fn clear_role_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_role_id = None;
        self.input_role_id
            .update(cx, |i, cx| i.set_value("", window, cx));

        let policy_items = Self::build_policy_multiselect_items(&self.policies(cx));
        self.role_policies_multiselect.update(cx, |ms, cx| {
            ms.set_items(policy_items, cx);
            ms.clear_selection(cx);
        });
    }

    fn collect_role_policy_ids(&self, cx: &App) -> Vec<String> {
        self.role_policies_multiselect
            .read(cx)
            .selected_values()
            .iter()
            .map(|v| v.to_string())
            .collect()
    }

    fn save_role(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let id = self.input_role_id.read(cx).value().trim().to_string();
        if id.is_empty() {
            let msg = datatab_i18n::t!("settings.mcp.error.role_id_required");
            Toast::error(msg.clone())
                .meta_right(now_hms())
                .action(copy_action(msg))
                .push(cx);
            return;
        }
        if datatab_mcp::is_builtin(&id) {
            let msg = datatab_i18n::t!("settings.mcp.error.builtin_role_readonly");
            Toast::error(msg.clone())
                .meta_right(now_hms())
                .action(copy_action(msg))
                .push(cx);
            return;
        }

        let policy_ids = self.collect_role_policy_ids(cx);
        let dto = PolicyRoleDto {
            id: id.clone(),
            policy_ids,
        };

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.upsert_mcp_role(dto) {
                log::warn!("failed to upsert role '{}': {}", id, e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        self.selected_role_id = Some(id);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.role_saved"))
            .meta_right(now_hms())
            .push(cx);
    }

    fn delete_selected_role(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(role_id) = self.selected_role_id.clone() else {
            Toast::warning(datatab_i18n::t!("settings.mcp.toast.select_role_first"))
                .meta_right(now_hms())
                .push(cx);
            return;
        };

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.delete_mcp_role(&role_id) {
                log::warn!("failed to delete role '{}': {}", role_id, e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        self.clear_role_form(window, cx);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.role_deleted"))
            .meta_right(now_hms())
            .push(cx);
    }

    fn build_policy_multiselect_items(policies: &[ToolPolicyDto]) -> Vec<DropdownItem> {
        policies
            .iter()
            .map(|p| {
                let label = builtin_display_name(&p.id)
                    .unwrap_or(p.id.as_str())
                    .to_string();
                DropdownItem::with_value(label, p.id.clone())
            })
            .collect()
    }

    // ─── Policy helpers ───────────────────────────────────────────────────────

    fn policies(&self, cx: &App) -> Vec<ToolPolicyDto> {
        self.app_state
            .read(cx)
            .list_mcp_policies()
            .unwrap_or_default()
    }

    fn select_policy(&mut self, policy_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let policies: Vec<ToolPolicyDto> = self
            .app_state
            .read(cx)
            .list_mcp_policies()
            .unwrap_or_default();

        let Some(policy) = policies.into_iter().find(|p| p.id == policy_id) else {
            return;
        };

        self.selected_policy_id = Some(policy.id.clone());
        self.input_policy_id
            .update(cx, |i, cx| i.set_value(policy.id.clone(), window, cx));
        self.draft_policy_classes = PolicyClassDraft::from_policy(&policy);
        self.draft_policy_tools = policy.allowed_tools.into_iter().collect();

        self.validate_form_field();
    }

    fn clear_policy_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_policy_id = None;
        self.input_policy_id
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.draft_policy_classes.reset_to_new_policy();
        self.draft_policy_tools.clear();
    }

    fn save_policy(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let id = self.input_policy_id.read(cx).value().trim().to_string();
        if id.is_empty() {
            let msg = datatab_i18n::t!("settings.mcp.error.policy_id_required");
            Toast::error(msg.clone())
                .meta_right(now_hms())
                .action(copy_action(msg))
                .push(cx);
            return;
        }
        if datatab_mcp::is_builtin(&id) {
            let msg = datatab_i18n::t!("settings.mcp.error.builtin_policy_readonly");
            Toast::error(msg.clone())
                .meta_right(now_hms())
                .action(copy_action(msg))
                .push(cx);
            return;
        }

        let mut tools: Vec<String> = self.draft_policy_tools.iter().cloned().collect();
        tools.sort();
        let (allowed_classes, approval_classes) = self.draft_policy_classes.clone().into_lists();

        let dto = ToolPolicyDto {
            id: id.clone(),
            allowed_tools: tools,
            allowed_classes,
            approval_classes,
        };

        let saved = self.app_state.update(cx, |state, cx| {
            let result = state.upsert_mcp_policy(dto);
            if result.is_ok() {
                for event in state.drain_mcp_runtime_events() {
                    cx.emit(McpRuntimeEventRaised { event });
                }
                cx.emit(AppStateChanged);
            }
            result
        });

        if let Err(error) = saved {
            report_error(UserFacingError::new(ErrorKind::Config, error), cx);
            return;
        }

        self.selected_policy_id = Some(id);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.policy_saved"))
            .meta_right(now_hms())
            .push(cx);
    }

    fn delete_selected_policy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(policy_id) = self.selected_policy_id.clone() else {
            Toast::warning(datatab_i18n::t!("settings.mcp.toast.select_policy_first"))
                .meta_right(now_hms())
                .push(cx);
            return;
        };

        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.delete_mcp_policy(&policy_id) {
                log::warn!("failed to delete policy '{}': {}", policy_id, e);
                return;
            }
            for event in state.drain_mcp_runtime_events() {
                cx.emit(McpRuntimeEventRaised { event });
            }
            cx.emit(AppStateChanged);
        });

        self.clear_policy_form(window, cx);
        Toast::info(datatab_i18n::t!("settings.mcp.toast.policy_deleted"))
            .meta_right(now_hms())
            .push(cx);
    }

    // ─── Render helpers ───────────────────────────────────────────────────────

    fn render_clients_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let clients = self.trusted_clients(cx);
        let selected = self.selected_client_id.clone();
        let is_list_focused = self.mcp_focus == McpFocus::List;

        let ids: Vec<String> = clients.iter().map(|c| c.id.clone()).collect();
        let items: Vec<MasterDetailItem> = clients
            .iter()
            .map(|client| {
                let is_selected = selected.as_deref() == Some(client.id.as_str());
                MasterDetailItem {
                    id: SharedString::from(client.id.clone()),
                    icon: Some(AppIcon::Bot),
                    label: SharedString::from(client.name.clone()),
                    detail: Some(SharedString::from(client.id.clone())),
                    badge: Some(if client.active {
                        (
                            SharedString::from(datatab_i18n::t!("settings.mcp.badge.active")),
                            BadgeTone::Success,
                        )
                    } else {
                        (
                            SharedString::from(datatab_i18n::t!("settings.mcp.badge.inactive")),
                            BadgeTone::Neutral,
                        )
                    }),
                    selected: is_selected,
                    focused: is_list_focused && is_selected,
                }
            })
            .collect();

        let config = MasterDetailListConfig {
            id: SharedString::from("mcp-clients-list"),
            width: Widths::SETTINGS_LIST_PANEL,
            new_action: Some(MasterDetailAction {
                label: SharedString::from(datatab_i18n::t!("settings.mcp.new_client")),
                enabled: true,
                focused: is_list_focused && selected.is_none(),
            }),
            secondary_action: None,
            empty_message: Some(SharedString::from(datatab_i18n::t!(
                "settings.mcp.empty.clients"
            ))),
        };

        let entity = cx.entity();
        let entity_for_action = entity.clone();

        let active_checkbox = layout::cursor_ring(
            self.mcp_focus == McpFocus::Form && self.mcp_form_field == McpFormField::ClientActive,
            Checkbox::new("mcp-client-active")
                .checked(self.draft_active)
                .label(datatab_i18n::t!("settings.mcp.field.active"))
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.draft_active = *checked;
                    cx.notify();
                })),
            cx,
        );

        let form = self.render_mcp_detail(
            datatab_components::composites::section_header(
                datatab_i18n::t!("settings.mcp.group.client"),
                Some(AppIcon::Bot.into()),
                cx,
            ),
            div()
                .flex()
                .flex_col()
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.client_id"),
                    self.render_mcp_input_field(
                        &self.input_client_id,
                        McpFormField::ClientId,
                        datatab_i18n::t!("settings.mcp.field.client_id"),
                        true,
                        cx,
                    ),
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.name"),
                    self.render_mcp_input_field(
                        &self.input_client_name,
                        McpFormField::ClientName,
                        datatab_i18n::t!("settings.mcp.field.name"),
                        false,
                        cx,
                    ),
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.issuer_optional"),
                    self.render_mcp_input_field(
                        &self.input_client_issuer,
                        McpFormField::ClientIssuer,
                        datatab_i18n::t!("settings.mcp.field.issuer_optional"),
                        true,
                        cx,
                    ),
                    None,
                ))
                .child(layout::check_row(active_checkbox, None)),
        );

        let list = render_master_detail_list(
            &config,
            &items,
            &self.list_scroll_handle,
            move |index: usize, window: &mut Window, cx: &mut App| {
                let Some(id) = ids.get(index).cloned() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    this.request_form_load(FormLoad::entry(id, FormLoadFocus::Form), window, cx);
                });
            },
            move |_kind: MasterDetailActionKind, window: &mut Window, cx: &mut App| {
                entity_for_action.update(cx, |this, cx| this.new_current_item(window, cx));
            },
            cx,
        );
        let list = list_with_keyboard(
            list,
            cx.listener(|this, _, window, cx| this.focus_list_on_press(window, cx)),
        );

        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .child(list)
            .child(form)
    }

    /// Text field of an MCP form, framed for the keyboard cursor.
    fn render_mcp_input_field(
        &self,
        input: &Entity<InputState>,
        field: McpFormField,
        label: String,
        mono: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_focused = self.mcp_focus == McpFocus::Form && self.mcp_form_field == field;

        layout::field_frame(
            is_focused,
            Some(SettingsMetrics::TEXT_FIELD_WIDTH),
            mono,
            Input::new(input).aria_label(label),
            cx,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.switching_input = true;
                this.mcp_focus = McpFocus::Form;
                this.mcp_form_field = field;
                this.mcp_focus_current_field(window, cx);
                cx.notify();
            }),
        )
    }

    /// Detail pane of an MCP page: `header` and `body` scrolling together
    /// inside the page margins.
    fn render_mcp_detail(&self, header: impl IntoElement, body: impl IntoElement) -> Div {
        div().flex_1().min_w_0().h_full().flex().flex_col().child(
            div()
                .flex_1()
                .min_h_0()
                .px(SettingsMetrics::BODY_PADDING_X)
                .pt(SettingsMetrics::DETAIL_PADDING_TOP)
                .pb(Spacing::XL)
                .flex()
                .flex_col()
                .child(header)
                .child(body)
                .overflow_y_scrollbar()
                .id("mcp-detail-scroll"),
        )
    }

    fn render_roles_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let roles = self.roles(cx);
        let selected = self.selected_role_id.clone();
        let is_list_focused = self.mcp_focus == McpFocus::List;

        let ids: Vec<String> = roles.iter().map(|r| r.id.clone()).collect();
        let items: Vec<MasterDetailItem> = roles
            .iter()
            .map(|role| {
                let is_selected = selected.as_deref() == Some(role.id.as_str());
                let label = builtin_display_name(&role.id)
                    .unwrap_or(role.id.as_str())
                    .to_string();
                let badge = if datatab_mcp::is_builtin(&role.id) {
                    Some((
                        SharedString::from(datatab_i18n::t!("settings.mcp.field.builtin_badge")),
                        BadgeTone::Neutral,
                    ))
                } else {
                    None
                };
                MasterDetailItem {
                    id: SharedString::from(role.id.clone()),
                    icon: Some(AppIcon::Layers),
                    label: SharedString::from(label),
                    detail: Some(SharedString::from(mcp_role_policy_count(
                        role.policy_ids.len(),
                    ))),
                    badge,
                    selected: is_selected,
                    focused: is_list_focused && is_selected,
                }
            })
            .collect();

        let config = MasterDetailListConfig {
            id: SharedString::from("mcp-roles-list"),
            width: Widths::SETTINGS_LIST_PANEL,
            new_action: Some(MasterDetailAction {
                label: SharedString::from(datatab_i18n::t!("settings.mcp.new_role")),
                enabled: true,
                focused: is_list_focused && selected.is_none(),
            }),
            secondary_action: None,
            empty_message: Some(SharedString::from(datatab_i18n::t!(
                "settings.mcp.empty.roles"
            ))),
        };

        let entity = cx.entity();
        let entity_for_action = entity.clone();

        let role_policies_focused =
            self.mcp_focus == McpFocus::Form && self.mcp_form_field == McpFormField::RolePolicies;

        let form = self.render_mcp_detail(
            datatab_components::composites::section_header(
                datatab_i18n::t!("settings.mcp.group.role"),
                Some(AppIcon::Layers.into()),
                cx,
            ),
            div()
                .flex()
                .flex_col()
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.role_id"),
                    self.render_mcp_input_field(
                        &self.input_role_id,
                        McpFormField::RoleId,
                        datatab_i18n::t!("settings.mcp.field.role_id"),
                        true,
                        cx,
                    ),
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.policies"),
                    layout::cursor_ring(
                        role_policies_focused,
                        div()
                            .w(SettingsMetrics::TEXT_FIELD_WIDTH)
                            .child(self.role_policies_multiselect.clone()),
                        cx,
                    )
                    .w(SettingsMetrics::TEXT_FIELD_WIDTH),
                    Some(datatab_i18n::t!("settings.mcp.hint.select_policies").into()),
                )),
        );

        let list = render_master_detail_list(
            &config,
            &items,
            &self.list_scroll_handle,
            move |index: usize, window: &mut Window, cx: &mut App| {
                let Some(id) = ids.get(index).cloned() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    this.request_form_load(FormLoad::entry(id, FormLoadFocus::Form), window, cx);
                });
            },
            move |_kind: MasterDetailActionKind, window: &mut Window, cx: &mut App| {
                entity_for_action.update(cx, |this, cx| this.new_current_item(window, cx));
            },
            cx,
        );
        let list = list_with_keyboard(
            list,
            cx.listener(|this, _, window, cx| this.focus_list_on_press(window, cx)),
        );

        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .child(list)
            .child(form)
    }

    fn render_policies_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tool_meta = tool_meta();
        let class_meta = class_meta();
        let policies: Vec<ToolPolicyDto> = self
            .app_state
            .read(cx)
            .list_mcp_policies()
            .unwrap_or_default();
        let selected = self.selected_policy_id.clone();
        let is_list_focused = self.mcp_focus == McpFocus::List;
        let is_form_focused = self.mcp_focus == McpFocus::Form;
        let field = self.mcp_form_field;

        let ids: Vec<String> = policies.iter().map(|p| p.id.clone()).collect();
        let items: Vec<MasterDetailItem> = policies
            .iter()
            .map(|policy| {
                let is_selected = selected.as_deref() == Some(policy.id.as_str());
                let label = builtin_display_name(&policy.id)
                    .unwrap_or(policy.id.as_str())
                    .to_string();
                let badge = if datatab_mcp::is_builtin(&policy.id) {
                    Some((
                        SharedString::from(datatab_i18n::t!("settings.mcp.field.builtin_badge")),
                        BadgeTone::Neutral,
                    ))
                } else {
                    None
                };
                MasterDetailItem {
                    id: SharedString::from(policy.id.clone()),
                    icon: Some(AppIcon::Scale),
                    label: SharedString::from(label),
                    detail: Some(SharedString::from(mcp_policy_tools_classes_summary(
                        policy.allowed_tools.len(),
                        PolicyClassDraft::from_policy(policy).usable_count(),
                    ))),
                    badge,
                    selected: is_selected,
                    focused: is_list_focused && is_selected,
                }
            })
            .collect();

        let config = MasterDetailListConfig {
            id: SharedString::from("mcp-policies-list"),
            width: Widths::SETTINGS_LIST_PANEL,
            new_action: Some(MasterDetailAction {
                label: SharedString::from(datatab_i18n::t!("settings.mcp.new_policy")),
                enabled: true,
                focused: is_list_focused && selected.is_none(),
            }),
            secondary_action: None,
            empty_message: Some(SharedString::from(datatab_i18n::t!(
                "settings.mcp.empty.policies"
            ))),
        };

        let entity = cx.entity();
        let entity_for_action = entity.clone();

        let mut tool_index = 0usize;

        let is_builtin = self.policy_is_builtin();

        let class_rows: Vec<Div> = class_meta
            .iter()
            .enumerate()
            .map(|(index, (class, label, description))| {
                let decision = self.draft_policy_classes.decision(class);
                let is_focused = is_form_focused && field == McpFormField::PolicyClass(index);

                self.render_policy_class_row(
                    class,
                    label.clone(),
                    description.clone(),
                    decision,
                    is_focused,
                    cx,
                )
            })
            .collect();

        let allow_all_row = (!is_builtin).then(|| {
            self.render_allow_all_row(is_form_focused && field == McpFormField::PolicyAllowAll, cx)
        });

        let tool_groups: Vec<Div> = TOOL_GROUPS
            .iter()
            .map(|(group_id, tools)| {
                let rows: Vec<Div> = tools
                    .iter()
                    .map(|&tool| {
                        let index = tool_index;
                        tool_index += 1;
                        let checked = self.draft_policy_tools.contains(tool);
                        let label = tool_label(&tool_meta, tool);
                        let description = tool_description(&tool_meta, tool);
                        let is_focused =
                            is_form_focused && field == McpFormField::PolicyTool(index);

                        self.render_policy_check_row(
                            SharedString::from(format!("policy-tool-{}", tool)),
                            label,
                            description,
                            checked,
                            is_focused,
                            move |this, checked| {
                                if checked {
                                    this.draft_policy_tools.insert(tool.to_string());
                                } else {
                                    this.draft_policy_tools.remove(tool);
                                }
                            },
                            cx,
                        )
                    })
                    .collect();

                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .pt(FormMetrics::ROW_GAP)
                            .pb(FormMetrics::HELP_GAP)
                            .child(Text::label(tool_group_label(group_id))),
                    )
                    .children(rows)
            })
            .collect();

        let allowed_tool_count = self.draft_policy_tools.len();

        let form = self.render_mcp_detail(
            datatab_components::composites::section_header(
                datatab_i18n::t!("settings.mcp.group.policy"),
                Some(AppIcon::Scale.into()),
                cx,
            ),
            div()
                .flex()
                .flex_col()
                .child(layout::form_row(
                    datatab_i18n::t!("settings.mcp.field.policy_id"),
                    self.render_mcp_input_field(
                        &self.input_policy_id,
                        McpFormField::PolicyId,
                        datatab_i18n::t!("settings.mcp.field.policy_id"),
                        true,
                        cx,
                    ),
                    None,
                ))
                .child(datatab_components::composites::section_header(
                    datatab_i18n::t!("settings.mcp.field.execution_classes"),
                    Some(AppIcon::Layers.into()),
                    cx,
                ))
                .children(class_rows)
                .child(Self::render_policy_defaults_note(cx))
                .children(allow_all_row)
                .child(datatab_components::composites::section_header(
                    crate::labels::mcp_allowed_tools_header(
                        allowed_tool_count,
                        mcp_policy_tool_ids().len(),
                    ),
                    Some(AppIcon::Bot.into()),
                    cx,
                ))
                .children(tool_groups),
        );

        let list = render_master_detail_list(
            &config,
            &items,
            &self.list_scroll_handle,
            move |index: usize, window: &mut Window, cx: &mut App| {
                let Some(id) = ids.get(index).cloned() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    this.request_form_load(FormLoad::entry(id, FormLoadFocus::Form), window, cx);
                });
            },
            move |_kind: MasterDetailActionKind, window: &mut Window, cx: &mut App| {
                entity_for_action.update(cx, |this, cx| this.new_current_item(window, cx));
            },
            cx,
        );
        let list = list_with_keyboard(
            list,
            cx.listener(|this, _, window, cx| this.focus_list_on_press(window, cx)),
        );

        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .child(list)
            .child(form)
    }

    /// One execution-class row of the policy form: the class name, its muted
    /// description, and the Allow / Ask / Deny control.
    fn render_policy_class_row(
        &self,
        class: &'static str,
        label: String,
        description: String,
        decision: ClassDecision,
        is_focused: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let entity = cx.entity();
        let items = vec![
            SegmentedItem::new(
                DECISION_ALLOW,
                datatab_i18n::t!("settings.mcp.decision.allow"),
            ),
            SegmentedItem::new(DECISION_ASK, datatab_i18n::t!("settings.mcp.decision.ask")),
            SegmentedItem::new(
                DECISION_DENY,
                datatab_i18n::t!("settings.mcp.decision.deny"),
            ),
        ];

        let control =
            SegmentedControl::new(items, decision_id(decision), move |selected, _, cx| {
                let Some(decision) = decision_from_id(selected.as_ref()) else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    if this.policy_is_builtin() {
                        return;
                    }
                    this.draft_policy_classes.set(class, decision);
                    cx.notify();
                });
            })
            .group(format!("policy-class-{class}"))
            .focused(is_focused);

        div()
            .flex()
            .items_center()
            .gap(FormMetrics::ROW_GAP)
            .py(FormMetrics::ROW_PADDING_Y)
            .border_b_1()
            .border_color(cx.theme().table_row_border)
            .child(
                div()
                    .w(SettingsMetrics::FORM_LABEL_WIDTH)
                    .flex_shrink_0()
                    .child(Text::body(label)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(layout::help_text(description)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("policy-class-{class}")))
                    .flex_none()
                    .child(control),
            )
    }

    /// The note that states the default decisions of a new policy.
    fn render_policy_defaults_note(cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(PolicyNoteMetrics::GAP)
            .pt(PolicyNoteMetrics::PADDING_TOP)
            .pb(PolicyNoteMetrics::PADDING_BOTTOM)
            .child(
                FluxIcon::new(AppIcon::Info)
                    .size(PolicyNoteMetrics::ICON)
                    .color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(layout::help_text(datatab_i18n::t!(
                        "settings.mcp.policies_defaults_hint"
                    ))),
            )
    }

    /// The danger banner that turns every Ask of the policy into Allow,
    /// warning that the agent could then run DROP DATABASE unasked.
    fn render_allow_all_row(&self, is_focused: bool, cx: &mut Context<Self>) -> Div {
        let already_allowed = self.draft_policy_classes.allows_all_mutating();

        div().mt(PolicyNoteMetrics::BANNER_MARGIN_TOP).child(
            BannerBlock::new(
                BannerVariant::Danger,
                datatab_i18n::t!("settings.mcp.action.allow_all_without_approval"),
            )
            .with_body(datatab_i18n::t!(
                "settings.mcp.warning.allow_all_without_approval"
            ))
            .with_actions(
                Button::new(
                    "mcp-policy-allow-all",
                    datatab_i18n::t!("settings.mcp.action.allow_all"),
                )
                .danger()
                .icon(AppIcon::TriangleAlert)
                .focused(is_focused)
                .disabled(already_allowed)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.allow_all_without_approval(cx);
                })),
            ),
        )
    }

    fn allow_all_without_approval(&mut self, cx: &mut Context<Self>) {
        if self.policy_is_builtin() {
            return;
        }

        self.draft_policy_classes.allow_all_mutating();
        cx.notify();
    }

    /// One checkbox row of the policy form: the checkbox and its name, and
    /// the muted description in a second column.
    #[allow(clippy::too_many_arguments)]
    fn render_policy_check_row(
        &self,
        id: SharedString,
        label: String,
        description: String,
        checked: bool,
        is_focused: bool,
        setter: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(FormMetrics::ROW_GAP)
            .py(FormMetrics::ROW_PADDING_Y)
            .border_b_1()
            .border_color(cx.theme().table_row_border)
            .child(
                div()
                    .w(SettingsMetrics::FORM_LABEL_WIDTH)
                    .flex_shrink_0()
                    .child(layout::cursor_ring(
                        is_focused,
                        Checkbox::new(id)
                            .checked(checked)
                            .label(label)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                setter(this, *checked);
                                cx.notify();
                            })),
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(layout::help_text(description)),
            )
    }

    /// Activate/deactivate and Delete, on the left of the footer, for a
    /// saved client.
    fn render_clients_footer_leading_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_form_focused = self.mcp_focus == McpFocus::Form;
        let field = self.mcp_form_field;
        let has_client = self.selected_client(cx).is_some();
        let active_label = if self.draft_active {
            datatab_i18n::t!("settings.mcp.action.deactivate")
        } else {
            datatab_i18n::t!("settings.mcp.action.activate")
        };

        layout::inline_controls()
            .child(
                Button::new("mcp-client-toggle-active", active_label)
                    .secondary()
                    .icon(AppIcon::Power)
                    .focused(is_form_focused && field == McpFormField::ClientToggleActive)
                    .disabled(!has_client)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_selected_client_active(window, cx);
                    })),
            )
            .child(
                Button::new(
                    "mcp-client-delete",
                    datatab_i18n::t!("settings.mcp.action.delete"),
                )
                .danger()
                .icon(AppIcon::Delete)
                .focused(is_form_focused && field == McpFormField::DeleteButton)
                .disabled(!has_client)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.delete_selected_client(window, cx);
                })),
            )
            .into_any_element()
    }

    fn render_clients_footer_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_form_focused = self.mcp_focus == McpFocus::Form;
        let field = self.mcp_form_field;
        let save_label = if self.selected_client(cx).is_some() {
            datatab_i18n::t!("settings.mcp.action.update_client")
        } else {
            datatab_i18n::t!("settings.mcp.action.create_client")
        };

        Button::new("mcp-client-save", save_label)
            .primary()
            .icon(AppIcon::Check)
            .when_some(crate::settings::save_shortcut(), Button::kbd)
            .focused(is_form_focused && field == McpFormField::SaveButton)
            .on_click(cx.listener(|this, _, window, cx| {
                this.save_client(window, cx);
            }))
            .into_any_element()
    }

    /// Delete, or the read-only notice of a built-in item, on the left of the
    /// footer for roles and policies.
    fn render_builtin_or_delete(
        &self,
        builtin: bool,
        has_selection: bool,
        builtin_notice: String,
        delete_id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if builtin {
            return layout::help_text(builtin_notice).into_any_element();
        }

        let is_focused =
            self.mcp_focus == McpFocus::Form && self.mcp_form_field == McpFormField::DeleteButton;

        Button::new(delete_id, datatab_i18n::t!("settings.mcp.action.delete"))
            .danger()
            .icon(AppIcon::Delete)
            .focused(is_focused)
            .disabled(!has_selection)
            .on_click(cx.listener(|this, _, window, cx| match this.variant {
                McpSectionVariant::Roles => this.delete_selected_role(window, cx),
                McpSectionVariant::Policies => this.delete_selected_policy(window, cx),
                McpSectionVariant::Clients => this.delete_selected_client(window, cx),
            }))
            .into_any_element()
    }

    fn render_roles_footer_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_form_focused = self.mcp_focus == McpFocus::Form;
        let field = self.mcp_form_field;
        let role_is_builtin = self
            .selected_role_id
            .as_deref()
            .map(datatab_mcp::is_builtin)
            .unwrap_or(false);
        let save_label = if self.selected_role_id.is_some() {
            datatab_i18n::t!("settings.mcp.action.update_role")
        } else {
            datatab_i18n::t!("settings.mcp.action.create_role")
        };

        Button::new("mcp-role-save", save_label)
            .primary()
            .icon(AppIcon::Check)
            .when_some(crate::settings::save_shortcut(), Button::kbd)
            .focused(is_form_focused && field == McpFormField::SaveButton)
            .disabled(role_is_builtin)
            .on_click(cx.listener(|this, _, window, cx| {
                this.save_role(window, cx);
            }))
            .into_any_element()
    }

    fn render_policies_footer_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_form_focused = self.mcp_focus == McpFocus::Form;
        let field = self.mcp_form_field;
        let policy_is_builtin = self
            .selected_policy_id
            .as_deref()
            .map(datatab_mcp::is_builtin)
            .unwrap_or(false);
        let save_label = if self.selected_policy_id.is_some() {
            datatab_i18n::t!("settings.mcp.action.update_policy")
        } else {
            datatab_i18n::t!("settings.mcp.action.create_policy")
        };

        Button::new("mcp-policy-save", save_label)
            .primary()
            .icon(AppIcon::Check)
            .when_some(crate::settings::save_shortcut(), Button::kbd)
            .focused(is_form_focused && field == McpFormField::SaveButton)
            .disabled(policy_is_builtin)
            .on_click(cx.listener(|this, _, window, cx| {
                this.save_policy(window, cx);
            }))
            .into_any_element()
    }

    /// Leading footer actions of the active page.
    fn render_mcp_footer_leading_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.variant {
            McpSectionVariant::Clients => self.render_clients_footer_leading_actions(cx),
            McpSectionVariant::Roles => {
                let builtin = self
                    .selected_role_id
                    .as_deref()
                    .map(datatab_mcp::is_builtin)
                    .unwrap_or(false);

                self.render_builtin_or_delete(
                    builtin,
                    self.selected_role_id.is_some(),
                    datatab_i18n::t!("settings.mcp.error.builtin_role_readonly"),
                    "mcp-role-delete",
                    cx,
                )
            }
            McpSectionVariant::Policies => {
                let builtin = self
                    .selected_policy_id
                    .as_deref()
                    .map(datatab_mcp::is_builtin)
                    .unwrap_or(false);

                self.render_builtin_or_delete(
                    builtin,
                    self.selected_policy_id.is_some(),
                    datatab_i18n::t!("settings.mcp.error.builtin_policy_readonly"),
                    "mcp-policy-delete",
                    cx,
                )
            }
        }
    }

    /// Saves the page's current item for the Ctrl+S shortcut. Built-in roles
    /// and policies are read-only and ignore it.
    fn save_current_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => self.save_client(window, cx),
            McpSectionVariant::Roles => {
                let builtin = self
                    .selected_role_id
                    .as_deref()
                    .map(datatab_mcp::is_builtin)
                    .unwrap_or(false);

                if !builtin {
                    self.save_role(window, cx);
                }
            }
            McpSectionVariant::Policies => {
                let builtin = self
                    .selected_policy_id
                    .as_deref()
                    .map(datatab_mcp::is_builtin)
                    .unwrap_or(false);

                if !builtin {
                    self.save_policy(window, cx);
                }
            }
        }
    }

    // ─── Keyboard navigation ──────────────────────────────────────────────────

    fn select_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => {
                let clients = self.trusted_clients(cx);
                let next_id = match &self.selected_client_id {
                    None => clients.first().map(|c| c.id.clone()),
                    Some(current) => {
                        let idx = clients.iter().position(|c| &c.id == current);
                        idx.and_then(|i| clients.get(i + 1))
                            .or_else(|| clients.first())
                            .map(|c| c.id.clone())
                    }
                };
                if let Some(id) = next_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Roles => {
                let roles = self.roles(cx);
                let next_id = match &self.selected_role_id {
                    None => roles.first().map(|r| r.id.clone()),
                    Some(current) => {
                        let idx = roles.iter().position(|r| &r.id == current);
                        idx.and_then(|i| roles.get(i + 1))
                            .or_else(|| roles.first())
                            .map(|r| r.id.clone())
                    }
                };
                if let Some(id) = next_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Policies => {
                let policies = self.policies(cx);
                let next_id = match &self.selected_policy_id {
                    None => policies.first().map(|p| p.id.clone()),
                    Some(current) => {
                        let idx = policies.iter().position(|p| &p.id == current);
                        idx.and_then(|i| policies.get(i + 1))
                            .or_else(|| policies.first())
                            .map(|p| p.id.clone())
                    }
                };
                if let Some(id) = next_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
        }
    }

    fn select_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => {
                let clients = self.trusted_clients(cx);
                let prev_id = match &self.selected_client_id {
                    None => clients.last().map(|c| c.id.clone()),
                    Some(current) => {
                        let idx = clients.iter().position(|c| &c.id == current);
                        idx.and_then(|i| i.checked_sub(1).and_then(|i| clients.get(i)))
                            .or_else(|| clients.last())
                            .map(|c| c.id.clone())
                    }
                };
                if let Some(id) = prev_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Roles => {
                let roles = self.roles(cx);
                let prev_id = match &self.selected_role_id {
                    None => roles.last().map(|r| r.id.clone()),
                    Some(current) => {
                        let idx = roles.iter().position(|r| &r.id == current);
                        idx.and_then(|i| i.checked_sub(1).and_then(|i| roles.get(i)))
                            .or_else(|| roles.last())
                            .map(|r| r.id.clone())
                    }
                };
                if let Some(id) = prev_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Policies => {
                let policies = self.policies(cx);
                let prev_id = match &self.selected_policy_id {
                    None => policies.last().map(|p| p.id.clone()),
                    Some(current) => {
                        let idx = policies.iter().position(|p| &p.id == current);
                        idx.and_then(|i| i.checked_sub(1).and_then(|i| policies.get(i)))
                            .or_else(|| policies.last())
                            .map(|p| p.id.clone())
                    }
                };
                if let Some(id) = prev_id {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
        }
    }

    fn select_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => {
                if let Some(id) = self.trusted_clients(cx).first().map(|c| c.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Roles => {
                if let Some(id) = self.roles(cx).first().map(|r| r.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Policies => {
                if let Some(id) = self.policies(cx).first().map(|p| p.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
        }
    }

    fn select_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => {
                if let Some(id) = self.trusted_clients(cx).last().map(|c| c.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Roles => {
                if let Some(id) = self.roles(cx).last().map(|r| r.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
            McpSectionVariant::Policies => {
                if let Some(id) = self.policies(cx).last().map(|p| p.id.clone()) {
                    self.request_form_load(FormLoad::entry(id, FormLoadFocus::Keep), window, cx);
                }
            }
        }
    }

    fn delete_current_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.variant {
            McpSectionVariant::Clients => self.delete_selected_client(window, cx),
            McpSectionVariant::Roles if !self.role_is_builtin() => {
                self.delete_selected_role(window, cx);
            }
            McpSectionVariant::Policies if !self.policy_is_builtin() => {
                self.delete_selected_policy(window, cx);
            }
            McpSectionVariant::Roles | McpSectionVariant::Policies => {}
        }
    }

    fn new_current_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_form_load(FormLoad::new_form(FormLoadFocus::Form), window, cx);
    }

    fn mcp_focus_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_field = true;

        match self.mcp_form_field {
            McpFormField::ClientId => {
                self.input_client_id
                    .update(cx, |state, cx| state.focus(window, cx));
            }
            McpFormField::ClientName => {
                self.input_client_name
                    .update(cx, |state, cx| state.focus(window, cx));
            }
            McpFormField::ClientIssuer => {
                self.input_client_issuer
                    .update(cx, |state, cx| state.focus(window, cx));
            }
            McpFormField::RoleId => {
                self.input_role_id
                    .update(cx, |state, cx| state.focus(window, cx));
            }
            McpFormField::PolicyId => {
                self.input_policy_id
                    .update(cx, |state, cx| state.focus(window, cx));
            }
            _ => {
                self.editing_field = false;
            }
        }
    }

    fn mcp_activate_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = match self.variant {
            McpSectionVariant::Roles => self.role_is_builtin(),
            McpSectionVariant::Policies => self.policy_is_builtin(),
            McpSectionVariant::Clients => false,
        };

        // A built-in role/policy stays inspectable (the field cursor and its
        // value ring still move over it) but never enters edit mode: a stale
        // cursor can outlive a selection change, so this guard is checked
        // again here even though `mcp_form_rows` already drops the button
        // row for builtin items.
        if blocked {
            return;
        }

        match self.mcp_form_field {
            McpFormField::ClientActive => {
                self.draft_active = !self.draft_active;
                cx.notify();
            }
            McpFormField::ClientToggleActive => {
                self.toggle_selected_client_active(window, cx);
            }
            McpFormField::RolePolicies => {
                self.role_policies_multiselect
                    .update(cx, |ms, cx| ms.toggle_open(cx));
            }
            McpFormField::PolicyClass(index) => {
                if let Some(&id) = mcp_policy_class_ids().get(index) {
                    let next = next_class_decision(self.draft_policy_classes.decision(id));
                    self.draft_policy_classes.set(id, next);
                    cx.notify();
                }
            }
            McpFormField::PolicyAllowAll => {
                self.allow_all_without_approval(cx);
            }
            McpFormField::PolicyTool(index) => {
                if let Some(&id) = mcp_policy_tool_ids().get(index) {
                    if self.draft_policy_tools.contains(id) {
                        self.draft_policy_tools.remove(id);
                    } else {
                        self.draft_policy_tools.insert(id.to_string());
                    }
                    cx.notify();
                }
            }
            McpFormField::SaveButton => match self.variant {
                McpSectionVariant::Clients => self.save_client(window, cx),
                McpSectionVariant::Roles => self.save_role(window, cx),
                McpSectionVariant::Policies => self.save_policy(window, cx),
            },
            McpFormField::DeleteButton => self.delete_current_selection(window, cx),
            field if mcp_is_input_field(field) => {
                self.mcp_focus_current_field(window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn handle_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_form_load.is_some() {
            return;
        }

        if !self.content_focused() && !self.editing_field() {
            return;
        }

        if self.handle_editing_keys(event, window, cx) {
            return;
        }

        let chord = key_chord_from_gpui(&event.keystroke);

        match self.mcp_focus {
            McpFocus::List => match (chord.key.as_str(), chord.modifiers) {
                ("j", m) | ("down", m) if m == Modifiers::none() => {
                    self.select_next(window, cx);
                    cx.notify();
                }
                ("k", m) | ("up", m) if m == Modifiers::none() => {
                    self.select_prev(window, cx);
                    cx.notify();
                }
                ("l", m) | ("right", m) | ("enter", m) if m == Modifiers::none() => {
                    self.enter_form(window, cx);
                    cx.notify();
                }
                ("n", m) if m == Modifiers::none() => {
                    self.new_current_item(window, cx);
                    cx.notify();
                }
                ("d", m) if m == Modifiers::none() => {
                    self.delete_current_selection(window, cx);
                    cx.notify();
                }
                ("g", m) if m == Modifiers::none() => {
                    self.select_first(window, cx);
                    cx.notify();
                }
                // `G` arrives as `g` with Shift, not as an uppercase key.
                ("g", m) if m == Modifiers::shift() => {
                    self.select_last(window, cx);
                    cx.notify();
                }
                ("escape", m) if m == Modifiers::none() => {
                    let has_selection = match self.variant {
                        McpSectionVariant::Clients => self.selected_client_id.is_some(),
                        McpSectionVariant::Roles => self.selected_role_id.is_some(),
                        McpSectionVariant::Policies => self.selected_policy_id.is_some(),
                    };
                    if has_selection {
                        self.request_form_load(FormLoad::new_form(FormLoadFocus::Keep), window, cx);
                    } else {
                        cx.emit(SectionFocusEvent::RequestFocusReturn);
                    }
                }
                _ => {}
            },
            McpFocus::Form => match (chord.key.as_str(), chord.modifiers) {
                ("escape", m) | ("h", m) if m == Modifiers::none() => {
                    self.exit_form(window, cx);
                    cx.notify();
                }
                ("j", m) | ("down", m) if m == Modifiers::none() => {
                    self.move_down();
                    cx.notify();
                }
                ("k", m) | ("up", m) if m == Modifiers::none() => {
                    self.move_up();
                    cx.notify();
                }
                ("left", m) if m == Modifiers::none() => {
                    self.move_left();
                    cx.notify();
                }
                ("l", m) | ("right", m) if m == Modifiers::none() => {
                    self.move_right();
                    cx.notify();
                }
                ("enter", m) if m == Modifiers::none() => {
                    self.activate_current_field(window, cx);
                    cx.notify();
                }
                ("tab", m) if m == Modifiers::none() => {
                    self.tab_next();
                    cx.notify();
                }
                ("tab", m) if m == Modifiers::shift() => {
                    self.tab_prev();
                    cx.notify();
                }
                ("g", m) if m == Modifiers::none() => {
                    self.move_first();
                    cx.notify();
                }
                // `G` arrives as `g` with Shift, not as an uppercase key.
                ("g", m) if m == Modifiers::shift() => {
                    self.move_last();
                    cx.notify();
                }
                _ => {}
            },
        }
    }
}

impl FormSection for McpSection {
    type Focus = McpFocus;
    type FormField = McpFormField;
    type Entry = String;

    fn focus_area(&self) -> Self::Focus {
        self.mcp_focus
    }

    fn set_focus_area(&mut self, focus: Self::Focus) {
        self.mcp_focus = focus;
    }

    fn form_field(&self) -> Self::FormField {
        self.mcp_form_field
    }

    fn set_form_field(&mut self, field: Self::FormField) {
        self.mcp_form_field = field;
    }

    fn editing_field(&self) -> bool {
        self.editing_field
    }

    fn set_editing_field(&mut self, editing: bool) {
        self.editing_field = editing;
    }

    fn switching_input(&self) -> bool {
        self.switching_input
    }

    fn set_switching_input(&mut self, switching: bool) {
        self.switching_input = switching;
    }

    fn content_focused(&self) -> bool {
        self.content_focused
    }

    fn list_focus() -> Self::Focus {
        McpFocus::List
    }

    fn form_focus() -> Self::Focus {
        McpFocus::Form
    }

    fn first_form_field() -> Self::FormField {
        McpFormField::ClientId
    }

    fn form_rows(&self) -> Vec<Vec<Self::FormField>> {
        let is_builtin = match self.variant {
            McpSectionVariant::Roles => self.role_is_builtin(),
            McpSectionVariant::Policies => self.policy_is_builtin(),
            McpSectionVariant::Clients => false,
        };
        mcp_form_rows(
            self.variant,
            is_builtin,
            mcp_policy_class_ids().len(),
            mcp_policy_tool_ids().len(),
        )
    }

    fn is_input_field(field: Self::FormField) -> bool {
        mcp_is_input_field(field)
    }

    fn loaded_entry(&self) -> Option<Self::Entry> {
        match self.variant {
            McpSectionVariant::Clients => self.selected_client_id.clone(),
            McpSectionVariant::Roles => self.selected_role_id.clone(),
            McpSectionVariant::Policies => self.selected_policy_id.clone(),
        }
    }

    fn has_unsaved_form_changes(&self, cx: &App) -> bool {
        match self.variant {
            McpSectionVariant::Clients => self.client_has_unsaved_changes(cx),
            McpSectionVariant::Roles => self.role_has_unsaved_changes(cx),
            McpSectionVariant::Policies => self.policy_has_unsaved_changes(cx),
        }
    }

    fn load_form_entry(
        &mut self,
        entry: Option<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clear_form = entry.is_none();
        match (self.variant, entry) {
            (McpSectionVariant::Clients, Some(client_id)) => {
                self.select_client(&client_id, window, cx);
            }
            (McpSectionVariant::Clients, None) => self.clear_client_form(window, cx),
            (McpSectionVariant::Roles, Some(role_id)) => {
                self.select_role(&role_id, window, cx);
            }
            (McpSectionVariant::Roles, None) => self.clear_role_form(window, cx),
            (McpSectionVariant::Policies, Some(policy_id)) => {
                self.select_policy(&policy_id, window, cx);
            }
            (McpSectionVariant::Policies, None) => self.clear_policy_form(window, cx),
        }

        if clear_form {
            self.mcp_form_field = Self::first_field_for(self.variant);
            self.editing_field = false;
        }
    }

    fn discard_dialog_title(&self) -> &'static str {
        "settings.mcp.discard_dialog_title"
    }

    fn discard_dialog_body(&self) -> &'static str {
        "settings.mcp.discard_dialog.body"
    }

    fn pending_form_load(&self) -> Option<&FormLoad<Self::Entry>> {
        self.pending_form_load.as_ref()
    }

    fn set_pending_form_load(&mut self, load: Option<FormLoad<Self::Entry>>) {
        self.pending_form_load = load;
    }

    fn focus_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        McpSection::mcp_focus_current_field(self, window, cx);
    }

    fn activate_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        McpSection::mcp_activate_current_field(self, window, cx);
    }

    fn enter_form(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.mcp_focus = McpFocus::Form;
        self.mcp_form_field = Self::first_field_for(self.variant);
        self.editing_field = false;
    }

    /// Selecting a builtin role or policy drops the button row, so a cursor
    /// left on Save or Delete must fall back to the variant's first field.
    fn validate_form_field(&mut self) {
        let current = self.mcp_form_field;

        if self.form_rows().iter().any(|row| row.contains(&current)) {
            return;
        }

        self.mcp_form_field = Self::first_field_for(self.variant);
    }
}

impl SettingsSection for McpSection {
    fn section_id(&self) -> SettingsSectionId {
        match self.variant {
            McpSectionVariant::Clients => SettingsSectionId::McpClients,
            McpSectionVariant::Roles => SettingsSectionId::McpRoles,
            McpSectionVariant::Policies => SettingsSectionId::McpPolicies,
        }
    }

    fn handle_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        McpSection::handle_key_event(self, event, window, cx);
    }

    fn focus_in(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = true;
        cx.notify();
    }

    fn focus_out(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = false;
        self.editing_field = false;
        cx.notify();
    }

    fn is_dirty(&self, cx: &App) -> bool {
        match self.variant {
            McpSectionVariant::Clients => self.client_has_unsaved_changes(cx),
            _ => false,
        }
    }

    fn render_footer_actions(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(match self.variant {
            McpSectionVariant::Clients => self.render_clients_footer_actions(window, cx),
            McpSectionVariant::Roles => self.render_roles_footer_actions(window, cx),
            McpSectionVariant::Policies => self.render_policies_footer_actions(window, cx),
        })
    }

    fn render_footer_leading_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.render_mcp_footer_leading_actions(cx))
    }

    fn save_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_current_item(window, cx);
    }
}

/// A master-detail list that takes the keyboard when its background is
/// pressed: a row or a button still does its own thing (the button prevents
/// the default; the row handles the click).
fn list_with_keyboard(
    list: impl IntoElement,
    on_press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w(Widths::SETTINGS_LIST_PANEL)
        .h_full()
        .flex_shrink_0()
        .on_mouse_down(MouseButton::Left, on_press)
        .child(list)
}

impl Render for McpSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_sync_from_state {
            self.pending_sync_from_state = false;

            if let Some(id) = self.selected_client_id.clone() {
                self.select_client(&id, window, cx);
            }

            // Refresh items first so select_role sees a current list.
            let policy_items = Self::build_policy_multiselect_items(&self.policies(cx));
            self.role_policies_multiselect
                .update(cx, |ms, cx| ms.set_items(policy_items, cx));

            if let Some(id) = self.selected_role_id.clone() {
                self.select_role(&id, window, cx);
            }

            if let Some(id) = self.selected_policy_id.clone() {
                self.select_policy(&id, window, cx);
            }
        }

        let content: AnyElement = match self.variant {
            McpSectionVariant::Clients => self.render_clients_content(cx).into_any_element(),
            McpSectionVariant::Roles => self.render_roles_content(cx).into_any_element(),
            McpSectionVariant::Policies => self.render_policies_content(cx).into_any_element(),
        };

        let (title, description) = self.section_header_copy();

        div()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .pb(SettingsMetrics::PAGE_HEAD_PADDING_BOTTOM - Spacing::SM)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(datatab_components::composites::page_header(
                        title,
                        description,
                        cx,
                    )),
            )
            .child(div().flex_1().min_h_0().overflow_hidden().child(content))
    }
}

#[cfg(test)]
mod form_row_tests {
    use super::{
        CLASS_IDS, McpFormField, McpSectionVariant, PolicyClassDraft, mcp_form_rows,
        mcp_is_input_field, mcp_policy_class_ids, mcp_policy_tool_ids, next_class_decision,
    };
    use datatab_mcp::{MUTATING_CLASS_IDS, ToolPolicyDto};
    use datatab_policy::ClassDecision;

    fn all_fields(rows: &[Vec<McpFormField>]) -> Vec<McpFormField> {
        rows.iter().flatten().copied().collect()
    }

    #[test]
    fn clients_rows_always_include_the_button_row() {
        let rows = mcp_form_rows(McpSectionVariant::Clients, false, 0, 0);
        let fields = all_fields(&rows);

        assert!(fields.contains(&McpFormField::ClientId));
        assert!(fields.contains(&McpFormField::ClientName));
        assert!(fields.contains(&McpFormField::ClientIssuer));
        assert!(fields.contains(&McpFormField::ClientActive));
        assert!(fields.contains(&McpFormField::ClientToggleActive));
        assert!(fields.contains(&McpFormField::DeleteButton));
        assert!(fields.contains(&McpFormField::SaveButton));
        assert_eq!(rows[0], vec![McpFormField::ClientId]);
    }

    #[test]
    fn roles_drop_button_row_when_builtin() {
        let editable = mcp_form_rows(McpSectionVariant::Roles, false, 0, 0);
        let builtin = mcp_form_rows(McpSectionVariant::Roles, true, 0, 0);

        assert!(all_fields(&editable).contains(&McpFormField::SaveButton));
        assert!(all_fields(&editable).contains(&McpFormField::DeleteButton));
        assert!(!all_fields(&builtin).contains(&McpFormField::SaveButton));
        assert!(!all_fields(&builtin).contains(&McpFormField::DeleteButton));
        assert_eq!(editable[0], vec![McpFormField::RoleId]);
    }

    #[test]
    fn policies_have_one_row_per_class_followed_by_allow_all() {
        let rows = mcp_form_rows(McpSectionVariant::Policies, false, 7, 0);

        for index in 0..7 {
            assert_eq!(rows[1 + index], vec![McpFormField::PolicyClass(index)]);
        }
        assert_eq!(rows[8], vec![McpFormField::PolicyAllowAll]);
    }

    #[test]
    fn builtin_policies_drop_the_allow_all_action() {
        let builtin = mcp_form_rows(McpSectionVariant::Policies, true, 7, 3);

        assert!(!all_fields(&builtin).contains(&McpFormField::PolicyAllowAll));
    }

    #[test]
    fn policies_have_one_row_per_tool() {
        let rows = mcp_form_rows(McpSectionVariant::Policies, false, 5, 3);
        let tool_rows: Vec<_> = rows
            .iter()
            .filter(|row| matches!(row.as_slice(), [McpFormField::PolicyTool(_)]))
            .collect();

        assert_eq!(tool_rows.len(), 3);
    }

    #[test]
    fn policies_drop_button_row_when_builtin() {
        let editable = mcp_form_rows(McpSectionVariant::Policies, false, 5, 25);
        let builtin = mcp_form_rows(McpSectionVariant::Policies, true, 5, 25);

        assert!(all_fields(&editable).contains(&McpFormField::SaveButton));
        assert!(!all_fields(&builtin).contains(&McpFormField::SaveButton));
    }

    #[test]
    fn no_row_is_empty_and_no_field_repeats_within_a_variant() {
        for (variant, is_builtin) in [
            (McpSectionVariant::Clients, false),
            (McpSectionVariant::Roles, false),
            (McpSectionVariant::Roles, true),
            (McpSectionVariant::Policies, false),
            (McpSectionVariant::Policies, true),
        ] {
            let rows = mcp_form_rows(variant, is_builtin, 5, 25);

            assert!(rows.iter().all(|row| !row.is_empty()));

            let fields = all_fields(&rows);
            let mut seen = fields.clone();
            seen.sort_by_key(|f| format!("{f:?}"));
            seen.dedup();
            assert_eq!(seen.len(), fields.len());
        }
    }

    #[test]
    fn first_form_field_lands_in_row_zero() {
        assert_eq!(
            mcp_form_rows(McpSectionVariant::Clients, false, 0, 0)[0][0],
            McpFormField::ClientId
        );
        assert_eq!(
            mcp_form_rows(McpSectionVariant::Roles, false, 0, 0)[0][0],
            McpFormField::RoleId
        );
        assert_eq!(
            mcp_form_rows(McpSectionVariant::Policies, false, 5, 25)[0][0],
            McpFormField::PolicyId
        );
    }

    #[test]
    fn policy_class_and_tool_id_lists_are_stable() {
        let classes = mcp_policy_class_ids();
        assert_eq!(
            classes,
            vec![
                "metadata",
                "read",
                "write",
                "destructive",
                "admin_safe",
                "admin",
                "admin_destructive"
            ]
        );

        let tools = mcp_policy_tool_ids();
        assert_eq!(tools.len(), 23);
        assert!(!tools.contains(&"approve_execution"));
        assert!(!tools.contains(&"reject_execution"));
        assert_eq!(tools[0], "list_connections");
        assert_eq!(tools[tools.len() - 1], "export_audit_logs");
    }

    #[test]
    fn is_input_field_covers_exactly_the_five_inputs() {
        assert!(mcp_is_input_field(McpFormField::ClientId));
        assert!(mcp_is_input_field(McpFormField::ClientName));
        assert!(mcp_is_input_field(McpFormField::ClientIssuer));
        assert!(mcp_is_input_field(McpFormField::RoleId));
        assert!(mcp_is_input_field(McpFormField::PolicyId));

        assert!(!mcp_is_input_field(McpFormField::ClientActive));
        assert!(!mcp_is_input_field(McpFormField::ClientToggleActive));
        assert!(!mcp_is_input_field(McpFormField::RolePolicies));
        assert!(!mcp_is_input_field(McpFormField::PolicyClass(0)));
        assert!(!mcp_is_input_field(McpFormField::PolicyAllowAll));
        assert!(!mcp_is_input_field(McpFormField::PolicyTool(0)));
        assert!(!mcp_is_input_field(McpFormField::DeleteButton));
        assert!(!mcp_is_input_field(McpFormField::SaveButton));
    }

    fn legacy_policy() -> ToolPolicyDto {
        ToolPolicyDto {
            id: "analyst".to_string(),
            allowed_tools: vec!["select_data".to_string()],
            allowed_classes: vec!["metadata".to_string(), "read".to_string()],
            approval_classes: vec!["write".to_string()],
        }
    }

    #[test]
    fn class_draft_reads_allow_ask_and_deny_from_a_policy() {
        let draft = PolicyClassDraft::from_policy(&legacy_policy());

        assert_eq!(draft.decision("metadata"), ClassDecision::Allow);
        assert_eq!(draft.decision("read"), ClassDecision::Allow);
        assert_eq!(draft.decision("write"), ClassDecision::Ask);
        assert_eq!(draft.decision("destructive"), ClassDecision::Deny);
        assert_eq!(draft.usable_count(), 3);
    }

    #[test]
    fn new_policy_allows_reading_and_asks_for_every_mutating_class() {
        let draft = PolicyClassDraft::default();

        assert_eq!(draft.decision("metadata"), ClassDecision::Allow);
        assert_eq!(draft.decision("read"), ClassDecision::Allow);
        for class in MUTATING_CLASS_IDS {
            assert_eq!(draft.decision(class), ClassDecision::Ask, "{class}");
        }
        for class in CLASS_IDS {
            assert_ne!(draft.decision(class), ClassDecision::Deny, "{class}");
        }
    }

    #[test]
    fn resetting_an_edited_draft_restores_the_new_policy_defaults() {
        let mut draft = PolicyClassDraft::from_policy(&legacy_policy());

        draft.reset_to_new_policy();

        assert_eq!(draft, PolicyClassDraft::default());
    }

    #[test]
    fn class_draft_set_moves_a_class_between_decisions() {
        let mut draft = PolicyClassDraft::from_policy(&legacy_policy());

        draft.set("write", ClassDecision::Allow);
        draft.set("read", ClassDecision::Deny);
        draft.set("destructive", ClassDecision::Ask);

        let (allowed, approval) = draft.into_lists();
        assert_eq!(allowed, vec!["metadata", "write"]);
        assert_eq!(approval, vec!["destructive"]);
    }

    #[test]
    fn allow_all_without_approval_allows_every_mutating_class_only() {
        let mut draft = PolicyClassDraft::from_policy(&legacy_policy());
        assert!(!draft.allows_all_mutating());

        draft.allow_all_mutating();

        assert!(draft.allows_all_mutating());
        for class in MUTATING_CLASS_IDS {
            assert_eq!(draft.decision(class), ClassDecision::Allow, "{class}");
        }
        let (_, approval) = draft.into_lists();
        assert!(approval.is_empty());
    }

    #[test]
    fn enter_cycles_allow_ask_deny() {
        assert_eq!(
            next_class_decision(ClassDecision::Allow),
            ClassDecision::Ask
        );
        assert_eq!(next_class_decision(ClassDecision::Ask), ClassDecision::Deny);
        assert_eq!(
            next_class_decision(ClassDecision::Deny),
            ClassDecision::Allow
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{class_meta, tool_meta};

    const CHROME_KEYS: &[&str] = &[
        "settings.mcp.class.metadata.label",
        "settings.mcp.class.metadata.description",
        "settings.mcp.class.read.label",
        "settings.mcp.class.read.description",
        "settings.mcp.class.write.label",
        "settings.mcp.class.write.description",
        "settings.mcp.class.destructive.label",
        "settings.mcp.class.destructive.description",
        "settings.mcp.class.admin_safe.label",
        "settings.mcp.class.admin_safe.description",
        "settings.mcp.class.admin.label",
        "settings.mcp.class.admin.description",
        "settings.mcp.class.admin_destructive.label",
        "settings.mcp.class.admin_destructive.description",
        "settings.mcp.decision.allow",
        "settings.mcp.decision.ask",
        "settings.mcp.decision.deny",
        "settings.mcp.action.allow_all_without_approval",
        "settings.mcp.action.allow_all",
        "settings.mcp.warning.allow_all_without_approval",
        "settings.mcp.policies_defaults_hint",
        "settings.mcp.group.discovery",
        "settings.mcp.group.schema",
        "settings.mcp.group.query",
        "settings.mcp.group.scripts",
        "settings.mcp.group.approval",
        "settings.mcp.group.audit",
        "settings.mcp.trusted_clients_title",
        "settings.mcp.trusted_clients_description",
        "settings.mcp.trusted_clients_form_description",
        "settings.mcp.roles_title",
        "settings.mcp.roles_description",
        "settings.mcp.roles_form_description",
        "settings.mcp.policies_title",
        "settings.mcp.policies_description",
        "settings.mcp.policies_form_description",
        "settings.mcp.new_client",
        "settings.mcp.new_role",
        "settings.mcp.new_policy",
        "settings.mcp.discard_dialog_title",
        "settings.mcp.discard_dialog.body",
        "settings.mcp.empty.clients",
        "settings.mcp.empty.roles",
        "settings.mcp.empty.policies",
        "settings.mcp.field.client_id",
        "settings.mcp.field.name",
        "settings.mcp.field.issuer_optional",
        "settings.mcp.field.active",
        "settings.mcp.field.role_id",
        "settings.mcp.field.policies",
        "settings.mcp.field.policy_id",
        "settings.mcp.field.execution_classes",
        "settings.mcp.field.allowed_tools",
        "settings.mcp.field.builtin_badge",
        "settings.mcp.placeholder.client_name",
        "settings.mcp.placeholder.no_policies_selected",
        "settings.mcp.hint.select_policies",
        "settings.mcp.error.client_id_name_required",
        "settings.mcp.error.role_id_required",
        "settings.mcp.error.builtin_role_readonly",
        "settings.mcp.error.policy_id_required",
        "settings.mcp.error.builtin_policy_readonly",
        "settings.mcp.toast.client_saved",
        "settings.mcp.toast.select_client_first",
        "settings.mcp.toast.client_deleted",
        "settings.mcp.toast.client_activated",
        "settings.mcp.toast.client_deactivated",
        "settings.mcp.toast.role_saved",
        "settings.mcp.toast.select_role_first",
        "settings.mcp.toast.role_deleted",
        "settings.mcp.toast.policy_saved",
        "settings.mcp.toast.select_policy_first",
        "settings.mcp.toast.policy_deleted",
        "settings.mcp.status.unsaved",
        "settings.mcp.status.saved",
        "settings.mcp.action.update_client",
        "settings.mcp.action.create_client",
        "settings.mcp.action.activate",
        "settings.mcp.action.deactivate",
        "settings.mcp.action.delete",
        "settings.mcp.action.update_role",
        "settings.mcp.action.create_role",
        "settings.mcp.action.update_policy",
        "settings.mcp.action.create_policy",
        "settings.mcp.badge.active",
        "settings.mcp.badge.inactive",
    ];

    const EXPECTED_CLASS_IDS: &[&str] = &[
        "metadata",
        "read",
        "write",
        "destructive",
        "admin_safe",
        "admin",
        "admin_destructive",
    ];

    #[test]
    fn mcp_chrome_keys_resolve() {
        for key in CHROME_KEYS {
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
    fn mcp_trusted_clients_title_english_text() {
        let english = datatab_i18n::t!("settings.mcp.trusted_clients_title", locale = "en");

        assert_eq!(english, "Trusted Clients");
    }

    #[test]
    fn class_meta_ids_unchanged() {
        let meta = class_meta();
        let actual_ids: Vec<&str> = meta.iter().map(|(id, _, _)| *id).collect();

        assert_eq!(actual_ids, EXPECTED_CLASS_IDS);
    }

    const EXPECTED_TOOL_IDS: &[&str] = &[
        "list_connections",
        "get_connection",
        "get_connection_metadata",
        "list_databases",
        "list_schemas",
        "list_tables",
        "list_collections",
        "describe_object",
        "read_query",
        "explain_query",
        "preview_mutation",
        "list_scripts",
        "get_script",
        "create_script",
        "update_script",
        "delete_script",
        "run_script",
        "request_execution",
        "list_pending_executions",
        "get_pending_execution",
        "query_audit_logs",
        "get_audit_entry",
        "export_audit_logs",
    ];

    #[test]
    fn mcp_tool_meta_keys_resolve() {
        for id in EXPECTED_TOOL_IDS {
            for field in ["name", "description"] {
                let key = format!("settings.mcp.tool.{id}.{field}");
                let value = datatab_i18n::t!(&key, locale = "en");

                assert!(!value.is_empty(), "key {key} resolved empty");
                assert_ne!(value, key, "key {key} did not resolve");
                assert_ne!(
                    value,
                    format!("en.{key}"),
                    "key {key} fell back to the raw en-qualified form"
                );
            }
        }
    }

    #[test]
    fn mcp_tool_meta_ids_unchanged() {
        let meta = tool_meta();
        let actual_ids: Vec<&str> = meta.iter().map(|(id, _, _)| *id).collect();

        assert_eq!(actual_ids, EXPECTED_TOOL_IDS);
    }

    #[test]
    fn mcp_tool_list_connections_name_english_text() {
        let english = datatab_i18n::t!("settings.mcp.tool.list_connections.name", locale = "en");

        assert_eq!(english, "List Connections");
    }
}

#[cfg(test)]
mod save_policy_tests {
    use datatab_policy::ClassDecision;
    use datatab_storage::bootstrap::StorageRuntime;
    use datatab_ui_base::AppStateEntity;
    use datatab_ui_base::toast::{ToastGlobal, ToastHost, ToastKind};
    use gpui::{AppContext as _, Entity, TestAppContext, WindowOptions};

    use super::{McpSection, McpSectionVariant};

    fn init_toast_host(cx: &mut TestAppContext) -> Entity<ToastHost> {
        cx.update(gpui_component::init);
        cx.update(datatab_components::theme::init);
        cx.update(|cx| {
            let host = cx.new(|_| ToastHost::new());
            cx.set_global(ToastGlobal { host: host.clone() });
            host
        })
    }

    fn test_app_state(cx: &mut TestAppContext) -> Entity<AppStateEntity> {
        cx.update(|cx| {
            cx.new(|_| {
                AppStateEntity::new_with_storage_runtime(
                    StorageRuntime::in_memory().expect("in-memory storage runtime"),
                )
                .expect("test app state")
            })
        })
    }

    /// A refused policy has to reach the person who pressed Save: an error
    /// toast that names the pair, no selection, and nothing stored. The save
    /// path used to log the refusal and carry on to the "policy saved" toast.
    #[gpui::test]
    fn a_refused_policy_shows_the_pair_and_is_not_selected(cx: &mut TestAppContext) {
        let toast_host = init_toast_host(cx);
        let app_state = test_app_state(cx);
        let window = cx
            .update(|cx| {
                cx.open_window(WindowOptions::default(), |window, cx| {
                    cx.new(|cx| {
                        McpSection::new(app_state.clone(), McpSectionVariant::Policies, window, cx)
                    })
                })
            })
            .expect("the policies section opens");

        window
            .update(cx, |section, window, cx| {
                section
                    .input_policy_id
                    .update(cx, |input, cx| input.set_value("custom", window, cx));
                // A new-policy draft asks on every mutating class, so denying
                // `destructive` asks on the classes above it (#490).
                section
                    .draft_policy_classes
                    .set("destructive", ClassDecision::Deny);

                section.save_policy(window, cx);

                assert!(
                    section.selected_policy_id.is_none(),
                    "a refused policy must not be selected as if it were saved"
                );
            })
            .expect("the policies section is open");

        toast_host.read_with(cx, |host, _| {
            assert_eq!(
                host.last_toast_kind(),
                Some(ToastKind::Error),
                "a refused save is reported as an error"
            );

            let title = host.last_toast_title().expect("a toast");
            for expected in ["custom", "AdminSafe", "Destructive"] {
                assert!(title.contains(expected), "{title} must name {expected}");
            }
        });

        let ids: Vec<String> = app_state
            .read_with(cx, |state, _| state.list_mcp_policies())
            .expect("list policies")
            .into_iter()
            .map(|policy| policy.id)
            .collect();
        assert!(
            !ids.contains(&"custom".to_string()),
            "nothing stored: {ids:?}"
        );
    }

    /// A coherent policy still saves, is selected, and says so: the refusal
    /// above must not turn every save into an error.
    #[gpui::test]
    fn a_coherent_policy_still_saves_and_says_so(cx: &mut TestAppContext) {
        let toast_host = init_toast_host(cx);
        let app_state = test_app_state(cx);
        let window = cx
            .update(|cx| {
                cx.open_window(WindowOptions::default(), |window, cx| {
                    cx.new(|cx| {
                        McpSection::new(app_state.clone(), McpSectionVariant::Policies, window, cx)
                    })
                })
            })
            .expect("the policies section opens");

        window
            .update(cx, |section, window, cx| {
                section
                    .input_policy_id
                    .update(cx, |input, cx| input.set_value("custom", window, cx));
                section
                    .draft_policy_classes
                    .set("destructive", ClassDecision::Deny);
                section
                    .draft_policy_classes
                    .set("admin_safe", ClassDecision::Deny);
                section
                    .draft_policy_classes
                    .set("admin", ClassDecision::Deny);
                section
                    .draft_policy_classes
                    .set("admin_destructive", ClassDecision::Deny);

                section.save_policy(window, cx);

                assert_eq!(section.selected_policy_id.as_deref(), Some("custom"));
            })
            .expect("the policies section is open");

        toast_host.read_with(cx, |host, _| {
            assert_eq!(host.last_toast_kind(), Some(ToastKind::Info));
        });

        let ids: Vec<String> = app_state
            .read_with(cx, |state, _| state.list_mcp_policies())
            .expect("list policies")
            .into_iter()
            .map(|policy| policy.id)
            .collect();
        assert!(ids.contains(&"custom".to_string()), "{ids:?}");
    }
}

/// The role and policy forms hold drafts the section switch does not guard;
/// the close guard must ask before they are dropped.
#[cfg(test)]
mod close_guard_tests {
    use crate::settings::confirmation::CONFIRM_ID;
    use crate::settings::keyboard_tests::open_settings;
    use crate::settings::{ActiveSettingsSection, SettingsSectionId};
    use datatab_components::accessibility::{FrameCapture, accessible_name};
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    /// Clicks the footer Close button and returns the window count before it.
    fn click_close(capture: &FrameCapture, window: &mut VisualTestContext) -> usize {
        let open_count = window.windows().len();
        let close_button = capture
            .frame(window)
            .nodes()
            .find(|(_, node)| node.id() == "settings-close")
            .expect("the Settings Close button")
            .1
            .bounds()
            .center();
        window.simulate_click(close_button, Modifiers::default());
        window.run_until_parked();
        open_count
    }

    #[gpui::test]
    fn settings_close_guard_asks_for_an_mcp_role_draft(cx: &mut TestAppContext) {
        let (settings, window) = open_settings(cx, SettingsSectionId::McpRoles);
        let capture = FrameCapture::observe(window);

        let section = window.update(|_, cx| {
            let ActiveSettingsSection::McpRoles(section) = &settings.read(cx).active_section_entity
            else {
                unreachable!("MCP Roles is open");
            };
            section.clone()
        });
        window.update(|window, cx| {
            section.update(cx, |section, cx| {
                section
                    .input_role_id
                    .update(cx, |input, cx| input.set_value("draft-role", window, cx));
            });
        });
        window.run_until_parked();
        assert!(
            !window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)),
            "the section-switch check does not count the role draft"
        );

        let open_count = click_close(&capture, window);
        assert_eq!(
            window.windows().len(),
            open_count,
            "the role draft holds the close"
        );
        assert_eq!(
            accessible_name(&capture.frame(window), CONFIRM_ID),
            Some("Discard".into())
        );

        window.simulate_keystrokes("escape");
        window.run_until_parked();

        // Back to an empty form, there is no change and the window closes.
        window.update(|window, cx| {
            section.update(cx, |section, cx| {
                section
                    .input_role_id
                    .update(cx, |input, cx| input.set_value("", window, cx));
            });
        });
        window.run_until_parked();
        let open_count = click_close(&capture, window);
        assert_eq!(
            window.windows().len(),
            open_count - 1,
            "an unchanged role form closes at once"
        );
    }

    #[gpui::test]
    fn settings_close_guard_asks_for_an_mcp_policy_draft(cx: &mut TestAppContext) {
        let (settings, window) = open_settings(cx, SettingsSectionId::McpPolicies);
        let capture = FrameCapture::observe(window);

        let section = window.update(|_, cx| {
            let ActiveSettingsSection::McpPolicies(section) =
                &settings.read(cx).active_section_entity
            else {
                unreachable!("MCP Policies is open");
            };
            section.clone()
        });
        window.update(|_, cx| {
            section.update(cx, |section, _| {
                section.draft_policy_tools.insert("draft-tool".into());
            });
        });
        window.run_until_parked();
        assert!(
            !window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)),
            "the section-switch check does not count the policy draft"
        );

        let open_count = click_close(&capture, window);
        assert_eq!(
            window.windows().len(),
            open_count,
            "the policy draft holds the close"
        );
        assert_eq!(
            accessible_name(&capture.frame(window), CONFIRM_ID),
            Some("Discard".into())
        );

        window.simulate_keystrokes("escape");
        window.run_until_parked();

        window.update(|_, cx| {
            section.update(cx, |section, _| section.draft_policy_tools.clear());
        });
        window.run_until_parked();
        let open_count = click_close(&capture, window);
        assert_eq!(
            window.windows().len(),
            open_count - 1,
            "an unchanged policy form closes at once"
        );
    }

    /// Saving the form makes it the saved state; typing afterwards is a new
    /// draft. This guards the comparison against false positives on a
    /// selected and untouched role or policy.
    #[gpui::test]
    fn a_saved_mcp_form_is_not_a_draft(cx: &mut TestAppContext) {
        let (settings, window) = open_settings(cx, SettingsSectionId::McpPolicies);
        let section = window.update(|_, cx| {
            let ActiveSettingsSection::McpPolicies(section) =
                &settings.read(cx).active_section_entity
            else {
                unreachable!("MCP Policies is open");
            };
            section.clone()
        });

        window.update(|window, cx| {
            section.update(cx, |section, cx| {
                section
                    .input_policy_id
                    .update(cx, |input, cx| input.set_value("saved-policy", window, cx));
                section.save_policy(window, cx);
                assert!(
                    !section.has_unsaved_form_draft(cx),
                    "a saved policy is not a draft"
                );

                section.draft_policy_tools.insert("new-tool".into());
                assert!(
                    section.has_unsaved_form_draft(cx),
                    "an edited policy is a draft again"
                );
            });
        });
    }

    #[gpui::test]
    fn a_saved_mcp_role_is_not_a_draft(cx: &mut TestAppContext) {
        let (settings, window) = open_settings(cx, SettingsSectionId::McpRoles);
        let section = window.update(|_, cx| {
            let ActiveSettingsSection::McpRoles(section) = &settings.read(cx).active_section_entity
            else {
                unreachable!("MCP Roles is open");
            };
            section.clone()
        });

        window.update(|window, cx| {
            section.update(cx, |section, cx| {
                section
                    .input_role_id
                    .update(cx, |input, cx| input.set_value("saved-role", window, cx));
                section.save_role(window, cx);
                assert!(
                    !section.has_unsaved_form_draft(cx),
                    "a saved role is not a draft"
                );

                section.input_role_id.update(cx, |input, cx| {
                    input.set_value("saved-role-edited", window, cx)
                });
                assert!(
                    section.has_unsaved_form_draft(cx),
                    "an edited role is a draft again"
                );
            });
        });
    }
}
