use super::SettingsSection;
use super::SettingsSectionId;
use super::confirmation::{ConfirmAction, Confirmation};
use super::form_section::{
    FormLoad, FormLoadFocus, FormSection, create_blur_subscription, form_discard_confirmation,
};
use super::layout;
use super::section_trait::{SectionFocusEvent, SectionPortabilityEvent};
use super::ssh_tunnels::SshFormNav;
use crate::connection_manager::ExportTarget;
use crate::labels::ssh_tunnels_delete_body;
use crate::ssh_host_picker::{SshHostPicker, SshHostsLoaded, SshPickerStatus};
use crate::ssh_shared::SshAuthSelection;
use crate::tokens::{FormMetrics, SettingsMetrics};
use datatab_components::controls::{Button, Checkbox, DropdownSelectionChanged, Input, InputState};
use datatab_components::icons::AppIcon;
use datatab_components::primitives::{
    BannerBlock, BannerVariant, SegmentedControl, SegmentedItem, Text,
};
use datatab_core::SshTunnelProfile;
use datatab_ui_base::{AppStateChanged, AppStateEntity};
use gpui::prelude::*;
use gpui::*;
use gpui_component::ActiveTheme;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum SshFocus {
    ProfileList,
    Form,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum SshFormField {
    Name,
    SshConfigHost,
    Host,
    Port,
    User,
    AuthPrivateKey,
    AuthPassword,
    KeyPath,
    KeyBrowse,
    Passphrase,
    Password,
    SaveSecret,
    ExportButton,
    DeleteButton,
    TestButton,
    SaveButton,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SshTestStatus {
    None,
    Testing,
    Success,
    Failed,
}

/// Manual host/port/user the user had typed before picking an SSH config
/// host, restored when the alias is cleared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SshManualValues {
    pub(super) host: String,
    pub(super) port: String,
    pub(super) user: String,
}

pub(super) struct SshTunnelsSection {
    pub(super) app_state: Entity<AppStateEntity>,
    pub(super) editing_tunnel_id: Option<Uuid>,
    pub(super) input_tunnel_name: Entity<InputState>,
    pub(super) input_ssh_host: Entity<InputState>,
    pub(super) input_ssh_port: Entity<InputState>,
    pub(super) input_ssh_user: Entity<InputState>,
    pub(super) input_ssh_key_path: Entity<InputState>,
    pub(super) input_ssh_key_passphrase: Entity<InputState>,
    pub(super) input_ssh_password: Entity<InputState>,
    pub(super) ssh_auth_method: SshAuthSelection,
    pub(super) form_save_secret: bool,
    pub(super) show_ssh_passphrase: bool,
    pub(super) show_ssh_password: bool,
    pub(super) ssh_focus: SshFocus,
    pub(super) ssh_selected_idx: Option<usize>,
    pub(super) ssh_form_field: SshFormField,
    pub(super) ssh_editing_field: bool,
    pub(super) ssh_test_status: SshTestStatus,
    pub(super) ssh_test_error: Option<String>,
    pub(super) content_focused: bool,
    pub(super) switching_input: bool,
    pub(super) pending_ssh_key_path: Option<String>,
    pub(super) pending_delete_tunnel_id: Option<Uuid>,
    pub(super) pending_form_load: Option<FormLoad<Uuid>>,
    pub(super) pending_sync_from_app_state: bool,
    pub(super) ssh_host_picker: Entity<SshHostPicker>,
    pub(super) ssh_manual_backup: Option<SshManualValues>,
    /// Dropdown selection drained in `render`, where a `Window` is
    /// available (the selection subscription has none).
    pub(super) pending_ssh_config_host_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SectionFocusEvent> for SshTunnelsSection {}
impl EventEmitter<SectionPortabilityEvent> for SshTunnelsSection {}

impl SshTunnelsSection {
    /// Ask the coordinator to export the SSH tunnel currently loaded in the form.
    pub(super) fn request_export(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.editing_tunnel_id {
            cx.emit(SectionPortabilityEvent::OpenExport(
                ExportTarget::SshTunnel(id),
            ));
        }
    }

    /// Ask the coordinator to open the import wizard.
    pub(super) fn request_import(&mut self, cx: &mut Context<Self>) {
        cx.emit(SectionPortabilityEvent::OpenImport);
    }
}

impl FormSection for SshTunnelsSection {
    type Focus = SshFocus;
    type FormField = SshFormField;
    type Entry = Uuid;

    fn focus_area(&self) -> Self::Focus {
        self.ssh_focus
    }

    fn set_focus_area(&mut self, focus: Self::Focus) {
        self.ssh_focus = focus;
    }

    fn form_field(&self) -> Self::FormField {
        self.ssh_form_field
    }

    fn set_form_field(&mut self, field: Self::FormField) {
        self.ssh_form_field = field;
    }

    fn editing_field(&self) -> bool {
        self.ssh_editing_field
    }

    fn set_editing_field(&mut self, editing: bool) {
        self.ssh_editing_field = editing;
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
        SshFocus::ProfileList
    }

    fn form_focus() -> Self::Focus {
        SshFocus::Form
    }

    fn first_form_field() -> Self::FormField {
        SshFormField::Name
    }

    fn form_rows(&self) -> Vec<Vec<Self::FormField>> {
        let nav = SshFormNav::new(
            self.ssh_auth_method,
            self.editing_tunnel_id,
            self.ssh_form_field,
        );
        nav.form_rows()
    }

    fn is_input_field(field: Self::FormField) -> bool {
        SshFormNav::is_input_field(field)
    }

    fn loaded_entry(&self) -> Option<Self::Entry> {
        self.editing_tunnel_id
    }

    fn has_unsaved_form_changes(&self, cx: &App) -> bool {
        self.has_unsaved_ssh_changes(cx)
    }

    fn load_form_entry(
        &mut self,
        entry: Option<Self::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match entry {
            Some(tunnel_id) => {
                let tunnels = self.app_state.read(cx).ssh_tunnels().to_vec();
                if let Some(idx) = tunnels.iter().position(|tunnel| tunnel.id == tunnel_id) {
                    let Some(tunnel) = tunnels.get(idx).cloned() else {
                        return;
                    };
                    self.ssh_selected_idx = Some(idx);
                    self.edit_tunnel(&tunnel, window, cx);
                }
            }
            None => {
                self.ssh_selected_idx = None;
                self.clear_form(window, cx);
            }
        }
    }

    fn discard_dialog_title(&self) -> &'static str {
        "settings.ssh_tunnels.discard_dialog_title"
    }

    fn discard_dialog_body(&self) -> &'static str {
        "settings.ssh_tunnels.discard_dialog.body"
    }

    fn pending_form_load(&self) -> Option<&FormLoad<Self::Entry>> {
        self.pending_form_load.as_ref()
    }

    fn set_pending_form_load(&mut self, load: Option<FormLoad<Self::Entry>>) {
        self.pending_form_load = load;
    }

    fn validate_form_field(&mut self) {
        self.validate_ssh_form_field();
    }

    fn focus_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ssh_editing_field = true;

        match self.ssh_form_field {
            SshFormField::Name => {
                self.input_tunnel_name
                    .update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::SshConfigHost => {
                self.ssh_editing_field = false;
                let dropdown = self.ssh_host_picker.read(cx).dropdown().clone();
                dropdown.update(cx, |dropdown, cx| dropdown.focus(window, cx));
            }
            SshFormField::Host => {
                self.input_ssh_host.update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::Port => {
                self.input_ssh_port.update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::User => {
                self.input_ssh_user.update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::KeyPath => {
                self.input_ssh_key_path
                    .update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::Passphrase => {
                self.input_ssh_key_passphrase
                    .update(cx, |s, cx| s.focus(window, cx));
            }
            SshFormField::Password => {
                self.input_ssh_password
                    .update(cx, |s, cx| s.focus(window, cx));
            }
            _ => {
                self.ssh_editing_field = false;
            }
        }
    }

    fn activate_current_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.ssh_form_field {
            SshFormField::SshConfigHost => {
                let dropdown = self.ssh_host_picker.read(cx).dropdown().clone();
                dropdown.update(cx, |dropdown, cx| dropdown.toggle_open(cx));
            }
            SshFormField::AuthPrivateKey => {
                self.ssh_auth_method = SshAuthSelection::PrivateKey;
                self.validate_form_field();
            }
            SshFormField::AuthPassword => {
                self.ssh_auth_method = SshAuthSelection::Password;
                self.validate_form_field();
            }
            SshFormField::KeyBrowse => {
                self.browse_ssh_key(window, cx);
            }
            SshFormField::SaveSecret => {
                self.form_save_secret = !self.form_save_secret;
            }
            SshFormField::SaveButton => {
                self.save_tunnel(window, cx);
            }
            SshFormField::TestButton => {
                self.test_ssh_tunnel(cx);
            }
            SshFormField::DeleteButton => {
                if let Some(id) = self.editing_tunnel_id {
                    self.request_delete_tunnel(id, cx);
                }
            }
            SshFormField::ExportButton => {
                self.request_export(cx);
            }
            field if Self::is_input_field(field) => {
                self.focus_current_field(window, cx);
            }
            _ => {}
        }

        cx.notify();
    }
}

impl SshTunnelsSection {
    pub(super) fn new(
        app_state: Entity<AppStateEntity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_tunnel_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(datatab_i18n::t!("settings.ssh_tunnels.placeholder_name"))
        });
        let input_ssh_host =
            cx.new(|cx| InputState::new(window, cx).placeholder("bastion.example.com"));
        let input_ssh_port = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("22")
                .default_value("22")
        });
        let input_ssh_user = cx.new(|cx| InputState::new(window, cx).placeholder("ec2-user"));
        let input_ssh_key_path =
            cx.new(|cx| InputState::new(window, cx).placeholder("~/.ssh/id_rsa"));
        let input_ssh_key_passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(datatab_i18n::t!(
                    "settings.ssh_tunnels.placeholder_passphrase"
                ))
                .masked(true)
        });
        let input_ssh_password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(datatab_i18n::t!(
                    "settings.ssh_tunnels.placeholder_password"
                ))
                .masked(true)
        });

        let subscription = cx.subscribe(&app_state, |this, _, _: &AppStateChanged, cx| {
            this.pending_sync_from_app_state = true;
            cx.notify();
        });

        let blur_tunnel_name = create_blur_subscription(cx, &input_tunnel_name);
        let blur_ssh_host = create_blur_subscription(cx, &input_ssh_host);
        let blur_ssh_port = create_blur_subscription(cx, &input_ssh_port);
        let blur_ssh_user = create_blur_subscription(cx, &input_ssh_user);
        let blur_ssh_key_path = create_blur_subscription(cx, &input_ssh_key_path);
        let blur_ssh_key_passphrase = create_blur_subscription(cx, &input_ssh_key_passphrase);
        let blur_ssh_password = create_blur_subscription(cx, &input_ssh_password);

        let ssh_host_picker = SshHostPicker::load_default(cx);
        let picker_loaded_subscription =
            cx.subscribe(&ssh_host_picker, |_this, _, _: &SshHostsLoaded, cx| {
                cx.notify();
            });
        let picker_dropdown = ssh_host_picker.read(cx).dropdown().clone();
        let picker_subscription = cx.subscribe(
            &picker_dropdown,
            |this, _, event: &DropdownSelectionChanged, cx| {
                this.pending_ssh_config_host_index = Some(event.index);
                cx.notify();
            },
        );

        Self {
            app_state,
            editing_tunnel_id: None,
            input_tunnel_name,
            input_ssh_host,
            input_ssh_port,
            input_ssh_user,
            input_ssh_key_path,
            input_ssh_key_passphrase,
            input_ssh_password,
            ssh_auth_method: SshAuthSelection::PrivateKey,
            form_save_secret: true,
            show_ssh_passphrase: false,
            show_ssh_password: false,
            ssh_focus: SshFocus::ProfileList,
            ssh_selected_idx: None,
            ssh_form_field: SshFormField::Name,
            ssh_editing_field: false,
            ssh_test_status: SshTestStatus::None,
            ssh_test_error: None,
            content_focused: false,
            switching_input: false,
            pending_ssh_key_path: None,
            pending_delete_tunnel_id: None,
            pending_form_load: None,
            pending_sync_from_app_state: false,
            ssh_host_picker,
            ssh_manual_backup: None,
            pending_ssh_config_host_index: None,
            _subscriptions: vec![
                subscription,
                blur_tunnel_name,
                blur_ssh_host,
                blur_ssh_port,
                blur_ssh_user,
                blur_ssh_key_path,
                blur_ssh_key_passphrase,
                blur_ssh_password,
                picker_loaded_subscription,
                picker_subscription,
            ],
        }
    }

    /// Eye button inside a secret field that shows or hides its value.
    fn render_password_toggle(
        show: bool,
        toggle_id: &'static str,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let (icon, label) = if show {
            (
                AppIcon::EyeOff,
                datatab_i18n::t!("settings.field.hide_secret"),
            )
        } else {
            (AppIcon::Eye, datatab_i18n::t!("settings.field.show_secret"))
        };

        Button::new(toggle_id, label)
            .ghost()
            .inline()
            .icon(icon)
            .icon_only()
            .tab_stop(false)
            .on_click(on_toggle)
    }

    fn is_cursor_on(&self, field: SshFormField) -> bool {
        self.content_focused
            && self.ssh_focus == SshFocus::Form
            && self.ssh_form_field == field
            && !self.ssh_editing_field
    }

    /// Whether the form currently references an SSH config host: the manual
    /// host/port/user inputs are then cleared and disabled (A7).
    fn ssh_alias_active(&self, cx: &App) -> bool {
        self.ssh_host_picker.read(cx).selected_alias().is_some()
    }

    /// The shared SSH config host dropdown with its status lines (resolved
    /// target, load error, resolver diagnostics).
    fn render_ssh_config_host_picker(&self, cx: &Context<Self>) -> Div {
        let (dropdown, statuses) = {
            let picker = self.ssh_host_picker.read(cx);
            (picker.dropdown().clone(), picker.statuses())
        };

        let mut column =
            div()
                .flex()
                .flex_col()
                .gap(FormMetrics::HELP_GAP)
                .child(layout::cursor_ring(
                    self.is_cursor_on(SshFormField::SshConfigHost),
                    dropdown,
                    cx,
                ));

        for status in statuses {
            let text = match &status {
                SshPickerStatus::Resolved(text) => Text::caption(text.clone()),
                SshPickerStatus::Warning(text) => Text::caption(text.clone()).warning(),
                SshPickerStatus::Error(text) => Text::caption(text.clone()).danger(),
            };
            column = column.child(text);
        }

        column
    }

    fn select_field(&mut self, field: SshFormField, window: &mut Window, cx: &mut Context<Self>) {
        self.switching_input = true;
        self.ssh_focus = SshFocus::Form;
        self.ssh_form_field = field;
        self.focus_current_field(window, cx);
        cx.notify();
    }

    /// Text field of the detail form, framed for the keyboard cursor.
    #[allow(clippy::too_many_arguments)]
    fn render_ssh_input(
        &self,
        input: &Entity<InputState>,
        field: SshFormField,
        label: String,
        width: Option<Rems>,
        mono: bool,
        suffix: Option<AnyElement>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_secret = matches!(field, SshFormField::Passphrase | SshFormField::Password);
        let element_id = format!("ssh-tunnel-{}", ssh_field_id(field));

        let mut control = Input::new(input)
            .id(SharedString::from(element_id))
            .aria_label(label)
            .secret(is_secret)
            .disabled(disabled);

        if let Some(suffix) = suffix {
            control = control.suffix(suffix);
        }

        layout::field_frame(self.is_cursor_on(field), width, mono, control, cx).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.select_field(field, window, cx);
            }),
        )
    }

    fn render_ssh_auth_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let active = match self.ssh_auth_method {
            SshAuthSelection::PrivateKey => "private-key",
            SshAuthSelection::Password => "password",
        };

        let control = SegmentedControl::new(
            vec![
                SegmentedItem::new("private-key", datatab_i18n::t!("ssh.private_key_short"))
                    .icon(AppIcon::KeyRound),
                SegmentedItem::new(
                    "password",
                    datatab_i18n::t!("settings.ssh_tunnels.field.password"),
                )
                .icon(AppIcon::Lock),
            ],
            active,
            move |selected: &SharedString, _window, cx| {
                let (method, field) = if selected.as_ref() == "password" {
                    (SshAuthSelection::Password, SshFormField::AuthPassword)
                } else {
                    (SshAuthSelection::PrivateKey, SshFormField::AuthPrivateKey)
                };

                entity.update(cx, |this, cx| {
                    this.ssh_focus = SshFocus::Form;
                    this.ssh_form_field = field;
                    this.ssh_auth_method = method;
                    this.validate_ssh_form_field();
                    cx.notify();
                });
            },
        );

        let cursor_item = if self.is_cursor_on(SshFormField::AuthPrivateKey) {
            Some("private-key")
        } else if self.is_cursor_on(SshFormField::AuthPassword) {
            Some("password")
        } else {
            None
        };

        let control = control
            .focused(cursor_item.is_some())
            .when_some(cursor_item, |control, id| control.focused_item(id));

        layout::form_row(
            datatab_i18n::t!("settings.ssh_tunnels.field.method"),
            div().flex().child(control),
            None,
        )
    }

    fn render_save_secret_checkbox(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let checkbox = Checkbox::new("ssh-save-secret")
            .checked(self.form_save_secret)
            .label(datatab_i18n::t!(
                "settings.ssh_tunnels.field.keep_in_keyring"
            ))
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.ssh_focus = SshFocus::Form;
                this.ssh_form_field = SshFormField::SaveSecret;
                this.form_save_secret = *checked;
                cx.notify();
            }));

        layout::cursor_ring(self.is_cursor_on(SshFormField::SaveSecret), checkbox, cx)
    }

    fn render_private_key_fields(
        &self,
        keyring_available: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let passphrase_toggle = Self::render_password_toggle(
            self.show_ssh_passphrase,
            "toggle-ssh-passphrase",
            cx.listener(|this, _, _, cx| {
                this.show_ssh_passphrase = !this.show_ssh_passphrase;
                cx.notify();
            }),
        )
        .into_any_element();

        let key_file = layout::inline_controls()
            .child(self.render_ssh_input(
                &self.input_ssh_key_path,
                SshFormField::KeyPath,
                datatab_i18n::t!("settings.ssh_tunnels.field.key_file"),
                None,
                true,
                None,
                false,
                cx,
            ))
            .child(
                Button::new("browse-ssh-key", datatab_i18n::t!("ssh.browse"))
                    .secondary()
                    .icon(AppIcon::Folder)
                    .focused(self.is_cursor_on(SshFormField::KeyBrowse))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ssh_focus = SshFocus::Form;
                        this.ssh_form_field = SshFormField::KeyBrowse;
                        this.browse_ssh_key(window, cx);
                    })),
            );

        let passphrase = layout::inline_controls()
            .gap(FormMetrics::ROW_GAP)
            .child(self.render_ssh_input(
                &self.input_ssh_key_passphrase,
                SshFormField::Passphrase,
                datatab_i18n::t!("settings.ssh_tunnels.field.passphrase"),
                Some(SettingsMetrics::SELECT_WIDTH),
                false,
                Some(passphrase_toggle),
                false,
                cx,
            ))
            .when(keyring_available, |row| {
                row.child(self.render_save_secret_checkbox(cx))
            });

        div()
            .flex()
            .flex_col()
            .child(layout::form_row(
                datatab_i18n::t!("settings.ssh_tunnels.field.key_file"),
                key_file,
                Some(datatab_i18n::t!("ssh.private_key_hint").into()),
            ))
            .child(layout::form_row(
                datatab_i18n::t!("settings.ssh_tunnels.field.passphrase"),
                passphrase,
                Some(datatab_i18n::t!("ssh.passphrase_hint").into()),
            ))
    }

    fn render_password_fields(
        &self,
        keyring_available: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let password_toggle = Self::render_password_toggle(
            self.show_ssh_password,
            "toggle-ssh-password",
            cx.listener(|this, _, _, cx| {
                this.show_ssh_password = !this.show_ssh_password;
                cx.notify();
            }),
        )
        .into_any_element();

        let password = layout::inline_controls()
            .gap(FormMetrics::ROW_GAP)
            .child(self.render_ssh_input(
                &self.input_ssh_password,
                SshFormField::Password,
                datatab_i18n::t!("settings.ssh_tunnels.field.password"),
                Some(SettingsMetrics::SELECT_WIDTH),
                false,
                Some(password_toggle),
                false,
                cx,
            ))
            .when(keyring_available, |row| {
                row.child(self.render_save_secret_checkbox(cx))
            });

        layout::form_row(
            datatab_i18n::t!("settings.ssh_tunnels.field.password"),
            password,
            None,
        )
    }

    fn render_ssh_list(
        &self,
        tunnels: &[SshTunnelProfile],
        editing_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_list_focused = self.content_focused && self.ssh_focus == SshFocus::ProfileList;
        let is_new_button_focused = is_list_focused && self.ssh_selected_idx.is_none();

        let toolbar = layout::master_list_toolbar(vec![
            Button::new(
                "new-ssh-tunnel",
                datatab_i18n::t!("settings.ssh_tunnels.new"),
            )
            .primary()
            .icon(AppIcon::Plus)
            .focused(is_new_button_focused)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request_form_load(FormLoad::new_form(FormLoadFocus::Form), window, cx);
            }))
            .into_any_element(),
            Button::new(
                "import-ssh-tunnel",
                datatab_i18n::t!("settings.ssh_tunnels.action.import"),
            )
            .secondary()
            .icon(AppIcon::Download)
            .on_click(cx.listener(|this, _, _, cx| {
                this.request_import(cx);
            }))
            .into_any_element(),
        ]);

        let rows: Vec<AnyElement> = tunnels
            .iter()
            .enumerate()
            .map(|(idx, tunnel)| {
                let tunnel_id = tunnel.id;
                let is_selected = editing_id == Some(tunnel_id);
                let is_focused = is_list_focused && self.ssh_selected_idx == Some(idx);
                let auth_label = match tunnel.config.auth_method {
                    datatab_core::SshAuthMethod::PrivateKey { .. } => {
                        datatab_i18n::t!("settings.ssh_tunnels.list.key")
                    }
                    datatab_core::SshAuthMethod::Password => {
                        datatab_i18n::t!("settings.ssh_tunnels.list.password")
                    }
                };
                let detail = format!(
                    "{}@{}:{} · {}",
                    tunnel.config.user, tunnel.config.host, tunnel.config.port, auth_label
                );

                layout::master_list_row(
                    SharedString::from(format!("ssh-tunnel-item-{}", tunnel_id)),
                    layout::MasterRow {
                        icon: Some(AppIcon::Lock),
                        title: tunnel.name.clone().into(),
                        detail: Some(detail.into()),
                        trailing: None,
                    },
                    is_selected,
                    is_focused,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.request_form_load(
                        FormLoad::entry(tunnel_id, FormLoadFocus::Form),
                        window,
                        cx,
                    );
                }))
                .into_any_element()
            })
            .collect();

        let body = if rows.is_empty() {
            layout::master_list_empty(datatab_i18n::t!("settings.ssh_tunnels.empty"))
                .into_any_element()
        } else {
            div().flex().flex_col().children(rows).into_any_element()
        };

        layout::master_list_panel(
            "ssh-tunnel-list",
            toolbar,
            body,
            cx.listener(|this, _, window, cx| this.focus_list_on_press(window, cx)),
            cx,
        )
    }

    fn render_test_status(&self) -> Option<AnyElement> {
        let banner = match self.ssh_test_status {
            SshTestStatus::None => return None,
            SshTestStatus::Testing => {
                BannerBlock::new(BannerVariant::Info, datatab_i18n::t!("access.testing_ssh"))
            }
            SshTestStatus::Success => BannerBlock::new(
                BannerVariant::Success,
                datatab_i18n::t!("access.ssh_success"),
            ),
            SshTestStatus::Failed => {
                BannerBlock::new(BannerVariant::Danger, datatab_i18n::t!("access.ssh_failed"))
                    .with_body(self.ssh_test_error.clone().unwrap_or_default())
            }
        };

        Some(
            div()
                .mt(FormMetrics::ROW_GAP)
                .child(banner)
                .into_any_element(),
        )
    }

    fn render_ssh_form(&self, keyring_available: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let alias_active = self.ssh_alias_active(cx);

        let host_port = layout::inline_controls()
            .child(self.render_ssh_input(
                &self.input_ssh_host,
                SshFormField::Host,
                datatab_i18n::t!("ssh.host"),
                None,
                true,
                None,
                alias_active,
                cx,
            ))
            .child(self.render_ssh_input(
                &self.input_ssh_port,
                SshFormField::Port,
                datatab_i18n::t!("ssh.port"),
                Some(SettingsMetrics::PORT_FIELD_WIDTH),
                true,
                None,
                alias_active,
                cx,
            ));

        layout::sticky_form_shell(
            datatab_components::composites::section_header(
                datatab_i18n::t!("settings.ssh_tunnels.group.tunnel"),
                Some(AppIcon::Lock.into()),
                cx,
            ),
            div()
                .flex()
                .flex_col()
                .child(layout::form_row(
                    datatab_i18n::t!("settings.ssh_tunnels.field.name"),
                    self.render_ssh_input(
                        &self.input_tunnel_name,
                        SshFormField::Name,
                        datatab_i18n::t!("settings.ssh_tunnels.field.name"),
                        Some(SettingsMetrics::TEXT_FIELD_WIDTH),
                        false,
                        None,
                        false,
                        cx,
                    ),
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("ssh.config_host.label"),
                    self.render_ssh_config_host_picker(cx),
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("settings.ssh_tunnels.field.host_port"),
                    host_port,
                    None,
                ))
                .child(layout::form_row(
                    datatab_i18n::t!("settings.ssh_tunnels.field.user"),
                    self.render_ssh_input(
                        &self.input_ssh_user,
                        SshFormField::User,
                        datatab_i18n::t!("ssh.username"),
                        Some(SettingsMetrics::TEXT_FIELD_WIDTH),
                        true,
                        None,
                        alias_active,
                        cx,
                    ),
                    None,
                ))
                .child(datatab_components::composites::section_header(
                    datatab_i18n::t!("settings.ssh_tunnels.group.authentication"),
                    Some(AppIcon::KeyRound.into()),
                    cx,
                ))
                .child(self.render_ssh_auth_selector(cx))
                .child(match self.ssh_auth_method {
                    SshAuthSelection::PrivateKey => self
                        .render_private_key_fields(keyring_available, cx)
                        .into_any_element(),
                    SshAuthSelection::Password => self
                        .render_password_fields(keyring_available, cx)
                        .into_any_element(),
                })
                .children(self.render_test_status()),
            None,
            &theme,
        )
    }

    /// Export and Delete, on the left of the footer, for a saved tunnel.
    fn render_section_footer_leading_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tunnel_id = self.editing_tunnel_id?;

        Some(
            layout::inline_controls()
                .child(
                    Button::new(
                        "export-ssh-tunnel",
                        datatab_i18n::t!("settings.ssh_tunnels.action.export"),
                    )
                    .secondary()
                    .icon(AppIcon::ExternalLink)
                    .focused(self.is_cursor_on(SshFormField::ExportButton))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request_export(cx);
                    })),
                )
                .child(
                    Button::new(
                        "delete-ssh-tunnel",
                        datatab_i18n::t!("settings.ssh_tunnels.action.delete"),
                    )
                    .danger()
                    .icon(AppIcon::Delete)
                    .focused(self.is_cursor_on(SshFormField::DeleteButton))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_tunnel(tunnel_id, cx);
                    })),
                )
                .into_any_element(),
        )
    }

    /// Test and Save, on the right of the footer.
    fn render_section_footer_actions(
        &self,
        editing_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        layout::inline_controls()
            .child(
                Button::new(
                    "test-ssh-tunnel",
                    datatab_i18n::t!("settings.ssh_tunnels.action.test"),
                )
                .secondary()
                .icon(AppIcon::Plug)
                .focused(self.is_cursor_on(SshFormField::TestButton))
                .disabled(self.ssh_test_status == SshTestStatus::Testing)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.test_ssh_tunnel(cx);
                })),
            )
            .child(
                Button::new(
                    "save-ssh-tunnel",
                    if editing_id.is_some() {
                        datatab_i18n::t!("ssh.update")
                    } else {
                        datatab_i18n::t!("ssh.create")
                    },
                )
                .primary()
                .icon(AppIcon::Check)
                .when_some(crate::settings::save_shortcut(), Button::kbd)
                .focused(self.is_cursor_on(SshFormField::SaveButton))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.save_tunnel(window, cx);
                })),
            )
            .into_any_element()
    }
}

/// Element-id suffix of a detail form field.
fn ssh_field_id(field: SshFormField) -> &'static str {
    match field {
        SshFormField::Name => "name",
        SshFormField::SshConfigHost => "config-host",
        SshFormField::Host => "host",
        SshFormField::Port => "port",
        SshFormField::User => "user",
        SshFormField::KeyPath => "key-path",
        SshFormField::Passphrase => "passphrase",
        SshFormField::Password => "password",
        _ => "control",
    }
}

impl SettingsSection for SshTunnelsSection {
    fn section_id(&self) -> SettingsSectionId {
        SettingsSectionId::SshTunnels
    }

    fn handle_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        SshTunnelsSection::handle_key_event(self, event, window, cx);
    }

    fn focus_in(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = true;
        cx.notify();
    }

    fn focus_out(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.content_focused = false;
        self.set_editing_field(false);
        cx.notify();
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.has_unsaved_ssh_changes(cx)
    }

    fn render_footer_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.render_section_footer_actions(self.editing_tunnel_id, cx))
    }

    fn render_footer_leading_actions(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_section_footer_leading_actions(cx)
    }

    fn save_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_tunnel(window, cx);
    }
}

impl Render for SshTunnelsSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_sync_from_app_state {
            self.pending_sync_from_app_state = false;
            self.sync_from_app_state(window, cx);
        }

        if let Some(index) = self.pending_ssh_config_host_index.take() {
            self.apply_ssh_config_host_index(index, window, cx);
        }

        if let Some(key_path) = self.pending_ssh_key_path.take() {
            self.input_ssh_key_path.update(cx, |state, cx| {
                state.set_value(key_path, window, cx);
            });
            self.ssh_focus = SshFocus::Form;
            self.ssh_form_field = SshFormField::KeyPath;
        }

        let show_ssh_passphrase = self.show_ssh_passphrase;
        self.input_ssh_key_passphrase.update(cx, |state, cx| {
            state.set_masked(!show_ssh_passphrase, window, cx);
        });

        let show_ssh_password = self.show_ssh_password;
        self.input_ssh_password.update(cx, |state, cx| {
            state.set_masked(!show_ssh_password, window, cx);
        });

        let (tunnels, keyring_available) = {
            let state = self.app_state.read(cx);
            (state.ssh_tunnels().to_vec(), state.secret_store_available())
        };

        let editing_id = self.editing_tunnel_id;
        layout::split_section_shell(
            cx.theme().border,
            datatab_components::composites::page_header(
                datatab_i18n::t!("settings.ssh_tunnels.section_title"),
                datatab_i18n::t!("settings.ssh_tunnels.section_description"),
                cx,
            ),
            self.render_ssh_list(&tunnels, editing_id, cx),
            self.render_ssh_form(keyring_available, cx),
        )
    }
}

impl SshTunnelsSection {
    pub(super) fn confirmation(&self, entity: &Entity<Self>, cx: &App) -> Option<Confirmation> {
        if let Some(tunnel_id) = self.pending_delete_tunnel_id {
            let name = self
                .app_state
                .read(cx)
                .ssh_tunnels()
                .iter()
                .find(|tunnel| tunnel.id == tunnel_id)
                .map(|tunnel| tunnel.name.as_str())
                .unwrap_or_default();
            let connections = self
                .app_state
                .read(cx)
                .connections_using_ssh_tunnel(tunnel_id);
            return Some(Confirmation::new(
                entity,
                datatab_i18n::t!("settings.ssh_tunnels.delete_dialog_title"),
                ssh_tunnels_delete_body(name, &connections),
                ConfirmAction::Delete,
                Self::confirm_delete_tunnel,
                Self::cancel_delete_tunnel,
            ));
        }

        self.pending_form_load.as_ref()?;
        form_discard_confirmation(entity, self)
    }
}

#[cfg(test)]
mod tests {
    const SSH_TUNNELS_KEYS: &[&str] = &[
        "settings.ssh_tunnels.placeholder_name",
        "settings.ssh_tunnels.placeholder_password",
        "settings.ssh_tunnels.placeholder_passphrase",
        "settings.ssh_tunnels.section_title",
        "settings.ssh_tunnels.section_description",
        "settings.ssh_tunnels.empty",
        "settings.ssh_tunnels.new",
        "settings.ssh_tunnels.field.name",
        "settings.ssh_tunnels.delete_dialog_title",
        "settings.ssh_tunnels.delete_dialog.body",
        "settings.ssh_tunnels.delete_dialog.body_one",
        "settings.ssh_tunnels.delete_dialog.body_few",
        "settings.ssh_tunnels.delete_dialog.body_many",
        "settings.ssh_tunnels.discard_dialog_title",
        "settings.ssh_tunnels.discard_dialog.body",
        "settings.ssh_tunnels.action.import",
        "settings.ssh_tunnels.action.export",
        "settings.ssh_tunnels.action.delete",
        "settings.ssh_tunnels.error.host_and_user_required",
    ];

    // Reused from the shared `ssh.*` vocabulary (slice S10, `access_tab.rs`).
    const SSH_TUNNELS_REUSED_SSH_KEYS: &[&str] = &[
        "ssh.authentication",
        "ssh.private_key",
        "ssh.password",
        "ssh.private_key_path",
        "ssh.browse",
        "ssh.key_passphrase",
        "ssh.save",
        "ssh.passphrase_hint",
        "ssh.private_key_hint",
        "ssh.ssh_password",
        "ssh.host",
        "ssh.port",
        "ssh.username",
        "ssh.private_key_short",
        "ssh.update",
        "ssh.create",
        "ssh.test",
    ];

    // Reused from the `access.*` namespace (slice S10, `access_tab.rs`) since
    // the SSH test-status strings are identical to the Access tab's.
    const SSH_TUNNELS_REUSED_ACCESS_KEYS: &[&str] = &[
        "access.testing_ssh",
        "access.ssh_success",
        "access.ssh_failed",
        "access.ssh_tunnel_label",
    ];

    #[test]
    fn ssh_tunnels_keys_resolve() {
        for key in SSH_TUNNELS_KEYS
            .iter()
            .chain(SSH_TUNNELS_REUSED_SSH_KEYS)
            .chain(SSH_TUNNELS_REUSED_ACCESS_KEYS)
        {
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
    fn ssh_tunnels_section_title_english_text() {
        let english = datatab_i18n::t!("settings.ssh_tunnels.section_title", locale = "en");

        assert_eq!(english, "SSH tunnels");
    }

    #[test]
    fn ssh_tunnels_empty_state_english_text() {
        let english = datatab_i18n::t!("settings.ssh_tunnels.empty", locale = "en");

        assert_eq!(english, "No saved SSH tunnels");
    }
}
