use super::SettingsSection;
use super::SettingsSectionId;
use super::confirmation::{ConfirmAction, Confirmation};
use super::form_section::{FormLoad, FormLoadFocus, FormSection, form_discard_confirmation};
use super::section_trait::SectionFocusEvent;
use datatab_app::keymap::Modifiers;
use datatab_components::controls::InputState;
use datatab_core::{RpcServiceKind, ServiceConfig};
use datatab_ui_base::AppStateEntity;
use datatab_ui_base::keymap::key_chord_from_gpui;
use datatab_ui_base::user_error::{ErrorKind, UserFacingError, report_error};
use gpui::prelude::*;
use gpui::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum ServiceFocus {
    List,
    Form,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum ServiceFormRow {
    SocketId,
    Command,
    Timeout,
    Kind,
    Enabled,
    Arg(usize),
    #[allow(dead_code)]
    ArgDelete(usize),
    AddArg,
    EnvKey(usize),
    #[allow(dead_code)]
    EnvValue(usize),
    #[allow(dead_code)]
    EnvDelete(usize),
    AddEnv,
    DeleteButton,
    SaveButton,
}

pub(super) struct ServicesSection {
    pub(super) app_state: Entity<AppStateEntity>,
    pub(super) svc_services: Vec<ServiceConfig>,
    /// Set when the initial read of the stored services failed: `svc_services`
    /// is then empty rather than the stored list, so saving it would delete
    /// every stored service.
    pub(super) svc_load_failed: bool,

    pub(super) svc_focus: ServiceFocus,
    pub(super) svc_selected_idx: Option<usize>,
    pub(super) svc_list_scroll_handle: ScrollHandle,
    pub(super) svc_pending_scroll_idx: Option<usize>,
    pub(super) svc_form_cursor: usize,
    pub(super) svc_env_col: usize,
    pub(super) svc_editing_field: bool,
    pub(super) switching_input: bool,

    pub(super) input_socket_id: Entity<InputState>,
    pub(super) input_svc_command: Entity<InputState>,
    pub(super) input_svc_timeout: Entity<InputState>,
    pub(super) svc_kind: RpcServiceKind,
    pub(super) svc_enabled: bool,

    pub(super) svc_arg_inputs: Vec<Entity<InputState>>,
    pub(super) svc_env_key_inputs: Vec<Entity<InputState>>,
    pub(super) svc_env_value_inputs: Vec<Entity<InputState>>,

    pub(super) editing_svc_idx: Option<usize>,
    pub(super) pending_delete_svc_idx: Option<usize>,
    pub(super) pending_form_load: Option<FormLoad<usize>>,
    pub(super) content_focused: bool,
}

impl EventEmitter<SectionFocusEvent> for ServicesSection {}

impl ServicesSection {
    pub(super) fn new(
        app_state: Entity<AppStateEntity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_socket_id =
            cx.new(|cx| InputState::new(window, cx).placeholder("my-driver.sock"));
        let input_svc_command =
            cx.new(|cx| InputState::new(window, cx).placeholder("datatab-driver-host"));
        let input_svc_timeout = cx.new(|cx| InputState::new(window, cx).placeholder("5000"));

        let mut section = Self {
            app_state,
            svc_services: Vec::new(),
            svc_load_failed: false,
            svc_focus: ServiceFocus::List,
            svc_selected_idx: None,
            svc_list_scroll_handle: ScrollHandle::new(),
            svc_pending_scroll_idx: None,
            svc_form_cursor: 0,
            svc_env_col: 0,
            svc_editing_field: false,
            switching_input: false,
            input_socket_id,
            input_svc_command,
            input_svc_timeout,
            svc_kind: RpcServiceKind::Driver,
            svc_enabled: true,
            svc_arg_inputs: Vec::new(),
            svc_env_key_inputs: Vec::new(),
            svc_env_value_inputs: Vec::new(),
            editing_svc_idx: None,
            pending_delete_svc_idx: None,
            pending_form_load: None,
            content_focused: false,
        };

        let runtime = section.app_state.read(cx).storage_runtime();
        if let Err(error) = section.load_services(runtime) {
            report_error(
                UserFacingError::new(
                    ErrorKind::Storage,
                    datatab_i18n::t!("settings.rpc_services.error.load_failed", error = error),
                ),
                cx,
            );
        }
        section
    }
}

impl SettingsSection for ServicesSection {
    fn section_id(&self) -> SettingsSectionId {
        SettingsSectionId::Services
    }

    fn handle_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_delete_svc_idx.is_some()
            || self.pending_form_load.is_some()
            || !self.content_focused
        {
            return;
        }

        if self.handle_editing_keys(event, window, cx) {
            return;
        }

        let chord = key_chord_from_gpui(&event.keystroke);

        match self.svc_focus {
            ServiceFocus::List => match (chord.key.as_str(), chord.modifiers) {
                ("j", modifiers) | ("down", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_request_list_move(1, window, cx);
                    self.svc_pending_scroll_idx = self.svc_selected_idx;
                    cx.notify();
                }
                ("k", modifiers) | ("up", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_request_list_move(-1, window, cx);
                    self.svc_pending_scroll_idx = self.svc_selected_idx;
                    cx.notify();
                }
                ("l", modifiers) | ("right", modifiers) | ("enter", modifiers)
                    if modifiers == Modifiers::none() =>
                {
                    self.svc_enter_form(window, cx);
                    cx.notify();
                }
                ("d", modifiers) if modifiers == Modifiers::none() => {
                    if let Some(idx) = self.svc_selected_idx {
                        self.request_delete_service(idx, cx);
                    }
                }
                ("n", modifiers) if modifiers == Modifiers::none() => {
                    self.request_form_load(FormLoad::new_form(FormLoadFocus::Form), window, cx);
                    cx.notify();
                }
                ("g", modifiers) if modifiers == Modifiers::none() => {
                    self.request_form_load(FormLoad::new_form(FormLoadFocus::List), window, cx);
                    cx.notify();
                }
                ("g", modifiers) if modifiers == Modifiers::shift() => {
                    self.svc_request_last(window, cx);
                    cx.notify();
                }
                _ => {}
            },
            ServiceFocus::Form => match (chord.key.as_str(), chord.modifiers) {
                ("escape", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_exit_form(window, cx);
                    cx.notify();
                }
                ("j", modifiers) | ("down", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_move_down();
                    cx.notify();
                }
                ("k", modifiers) | ("up", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_move_up();
                    cx.notify();
                }
                ("h", modifiers) if modifiers == Modifiers::none() => {
                    self.exit_form(window, cx);
                    cx.notify();
                }
                ("left", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_move_left();
                    cx.notify();
                }
                ("l", modifiers) | ("right", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_move_right();
                    cx.notify();
                }
                ("enter", modifiers) | ("space", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_activate_current_field(window, cx);
                    cx.notify();
                }
                ("tab", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_tab_next();
                    cx.notify();
                }
                ("tab", modifiers) if modifiers == Modifiers::shift() => {
                    self.svc_tab_prev();
                    cx.notify();
                }
                ("g", modifiers) if modifiers == Modifiers::none() => {
                    self.svc_move_first();
                    cx.notify();
                }
                ("g", modifiers) if modifiers == Modifiers::shift() => {
                    self.svc_move_last();
                    cx.notify();
                }
                _ => {}
            },
        }
    }

    fn focus_in(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = true;
        cx.notify();
    }

    fn focus_out(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = false;
        self.svc_editing_field = false;
        cx.notify();
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.has_unsaved_svc_changes(cx)
    }

    fn render_footer_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.render_service_footer_actions(cx))
    }

    fn render_footer_leading_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_service_footer_leading_actions(cx)
    }

    fn save_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_service(window, cx);
    }
}

impl FormSection for ServicesSection {
    type Focus = ServiceFocus;
    type FormField = ServiceFormRow;
    type Entry = usize;

    fn focus_area(&self) -> Self::Focus {
        self.svc_focus
    }

    fn set_focus_area(&mut self, focus: Self::Focus) {
        self.svc_focus = focus;
    }

    fn form_field(&self) -> Self::FormField {
        self.current_form_row().unwrap_or(ServiceFormRow::SocketId)
    }

    fn set_form_field(&mut self, field: Self::FormField) {
        let rows = self.svc_form_rows();
        if let Some(pos) = rows.iter().position(|f| *f == field) {
            self.svc_form_cursor = pos;
            self.svc_env_col = 0;
        }
    }

    fn editing_field(&self) -> bool {
        self.svc_editing_field
    }

    fn set_editing_field(&mut self, editing: bool) {
        self.svc_editing_field = editing;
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
        ServiceFocus::List
    }

    fn form_focus() -> Self::Focus {
        ServiceFocus::Form
    }

    fn first_form_field() -> Self::FormField {
        ServiceFormRow::SocketId
    }

    fn form_rows(&self) -> Vec<Vec<Self::FormField>> {
        self.svc_form_rows().into_iter().map(|f| vec![f]).collect()
    }

    fn is_input_field(field: Self::FormField) -> bool {
        matches!(
            field,
            ServiceFormRow::SocketId
                | ServiceFormRow::Command
                | ServiceFormRow::Timeout
                | ServiceFormRow::Arg(_)
                | ServiceFormRow::EnvKey(_)
                | ServiceFormRow::EnvValue(_)
        )
    }

    fn loaded_entry(&self) -> Option<Self::Entry> {
        self.editing_svc_idx
    }

    fn has_unsaved_form_changes(&self, cx: &App) -> bool {
        self.has_unsaved_svc_changes(cx)
    }

    fn load_form_entry(
        &mut self,
        entry: Option<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match entry {
            Some(idx) => {
                self.svc_selected_idx = Some(idx);
                self.svc_pending_scroll_idx = Some(idx);
                self.edit_service(idx, window, cx);
            }
            None => {
                self.svc_selected_idx = None;
                self.clear_svc_form(window, cx);
            }
        }
    }

    fn discard_dialog_title(&self) -> &'static str {
        "settings.rpc_services.discard_dialog_title"
    }

    fn discard_dialog_body(&self) -> &'static str {
        "settings.rpc_services.discard_dialog.body"
    }

    fn pending_form_load(&self) -> Option<&FormLoad<Self::Entry>> {
        self.pending_form_load.as_ref()
    }

    fn set_pending_form_load(&mut self, load: Option<FormLoad<Self::Entry>>) {
        self.pending_form_load = load;
    }

    fn focus_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.svc_focus_current_field(window, cx);
    }

    fn activate_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.svc_activate_current_field(window, cx);
    }

    fn move_down(&mut self) {
        self.svc_move_down();
    }

    fn move_up(&mut self) {
        self.svc_move_up();
    }

    fn move_left(&mut self) {
        self.svc_move_left();
    }

    fn move_right(&mut self) {
        self.svc_move_right();
    }

    fn move_first(&mut self) {
        self.svc_move_first();
    }

    fn move_last(&mut self) {
        self.svc_move_last();
    }

    fn tab_next(&mut self) {
        self.svc_tab_next();
    }

    fn tab_prev(&mut self) {
        self.svc_tab_prev();
    }
}

impl Render for ServicesSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.render_services_section(cx))
    }
}

impl ServicesSection {
    pub(super) fn confirmation(&self, entity: &Entity<Self>) -> Option<Confirmation> {
        if let Some(index) = self.pending_delete_svc_idx {
            let name = self
                .svc_services
                .get(index)
                .map(|service| service.socket_id.as_str())
                .unwrap_or_default();
            return Some(Confirmation::new(
                entity,
                datatab_i18n::t!("settings.rpc_services.delete_dialog_title"),
                crate::labels::rpc_services_delete_body(name),
                ConfirmAction::Delete,
                Self::confirm_delete_service,
                Self::cancel_delete_service,
            ));
        }

        self.pending_form_load.as_ref()?;
        form_discard_confirmation(entity, self)
    }
}

#[cfg(test)]
mod tests {
    const SERVICES_KEYS: &[&str] = &[
        "settings.rpc_services.delete_dialog_title",
        "settings.rpc_services.delete_dialog.body",
        "settings.rpc_services.discard_dialog_title",
        "settings.rpc_services.discard_dialog.body",
    ];

    #[test]
    fn services_keys_resolve() {
        for key in SERVICES_KEYS {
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
}
