use super::*;
use auth_profiles_section::AuthProfilesSectionEvent;
use datatab_app::keymap::{Command, ContextId, Modifiers};
use datatab_components::components::tree_nav::TreeNavAction;
use datatab_ui_base::keymap::{SETTINGS_WINDOW_KEY_CONTEXT, key_chord_from_gpui, root_key_context};
#[cfg(feature = "mcp")]
use datatab_ui_base::user_error::{ErrorKind, UserFacingError, report_error};
use section_trait::{SectionFocusEvent, SectionPortabilityEvent};

impl SettingsCoordinator {
    pub fn new(
        app_state: Entity<AppStateEntity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_section(app_state, SettingsSectionId::General, window, cx)
    }

    pub fn new_with_section(
        app_state: Entity<AppStateEntity>,
        initial_section: SettingsSectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active_section = initial_section;
        let mut sidebar_tree = Self::build_sidebar_tree("");
        sidebar_tree.select_by_id(Self::tree_id_for_section(active_section));

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let (active_section_entity, section_subscription) =
            Self::new_section_entity(active_section, app_state.clone(), window, cx);
        let active_section_view = active_section_entity.as_view();

        let export_modal = cx.new(|cx| ExportBundleModal::new(app_state.clone(), window, cx));
        let import_panel = cx.new(|cx| ImportConnectionsPanel::new(app_state.clone(), window, cx));

        let nav_search = cx.new(|cx| {
            datatab_components::controls::InputState::new(window, cx)
                .placeholder(datatab_i18n::t!("settings.nav.search_placeholder"))
        });
        let nav_search_sub = cx.subscribe_in(
            &nav_search,
            window,
            |this, _, event: &datatab_components::controls::InputEvent, window, cx| match event {
                datatab_components::controls::InputEvent::Change => {
                    this.apply_nav_search(cx);
                }
                datatab_components::controls::InputEvent::PressEnter { .. } => {
                    this.focus_handle.focus(window, cx);
                    this.activate_sidebar_cursor(window, cx);
                }
                _ => {}
            },
        );

        let import_sub = cx.subscribe(
            &import_panel,
            |this, _, event: &ImportConnectionsPanelEvent, cx| match event {
                ImportConnectionsPanelEvent::Cancelled | ImportConnectionsPanelEvent::Completed => {
                    this.import_visible = false;
                    cx.notify();
                }
            },
        );

        let settings = Self {
            app_state,
            sidebar_tree,
            nav_search,
            focus_area: SettingsFocus::Sidebar,
            focus_handle,
            active_section,
            active_section_entity,
            active_section_view,
            pending_section_confirm: None,
            pending_close_confirm: false,
            pending_quit_close: false,
            quit_discard: None,
            confirmation_focus: super::confirmation::ConfirmationFocus::new(cx),
            pending_focus_return: false,
            sidebar_width: scaled_default_sidebar_width(cx),
            sidebar_user_resized: false,
            sidebar_is_resizing: false,
            sidebar_resize_start_x: None,
            sidebar_resize_start_width: None,
            export_modal,
            import_panel,
            import_visible: false,
            pending_export_target: None,
            pending_import_open: false,
            _subscriptions: section_subscription,
            _portability_subscriptions: vec![import_sub, nav_search_sub],
        };

        // The window's own close (the compositor's request) asks like the
        // Close button before an unsaved change is dropped.
        let settings_for_close = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            settings_for_close
                .update(cx, |settings, cx| settings.should_close_window(window, cx))
                .unwrap_or(true)
        });

        settings
    }

    /// Subscribe to a profile section's portability events, deferring the actual
    /// overlay open to `render` (where a `Window` is in scope).
    fn subscribe_portability<S>(section: &Entity<S>, cx: &mut Context<Self>) -> Subscription
    where
        S: EventEmitter<SectionPortabilityEvent> + 'static,
    {
        cx.subscribe(section, |this, _, event: &SectionPortabilityEvent, cx| {
            match event {
                SectionPortabilityEvent::OpenExport(target) => {
                    this.pending_export_target = Some(*target);
                }
                SectionPortabilityEvent::OpenImport => {
                    this.pending_import_open = true;
                }
            }
            cx.notify();
        })
    }

    fn new_section_entity(
        section_id: SettingsSectionId,
        app_state: Entity<AppStateEntity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (ActiveSettingsSection, Vec<Subscription>) {
        match section_id {
            SettingsSectionId::General => {
                let section = cx.new(|cx| GeneralSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::General(section), vec![focus_sub])
            }
            SettingsSectionId::Audit => {
                let section = cx.new(|cx| AuditSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::Audit(section), vec![focus_sub])
            }
            SettingsSectionId::Keybindings => {
                let section = cx.new(|cx| KeybindingsSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::Keybindings(section), vec![focus_sub])
            }
            #[cfg(feature = "mcp")]
            SettingsSectionId::McpClients => {
                let section =
                    cx.new(|cx| McpSection::new(app_state, McpSectionVariant::Clients, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::McpClients(section), vec![focus_sub])
            }
            #[cfg(feature = "mcp")]
            SettingsSectionId::McpRoles => {
                let section =
                    cx.new(|cx| McpSection::new(app_state, McpSectionVariant::Roles, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::McpRoles(section), vec![focus_sub])
            }
            #[cfg(feature = "mcp")]
            SettingsSectionId::McpPolicies => {
                let section = cx
                    .new(|cx| McpSection::new(app_state, McpSectionVariant::Policies, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::McpPolicies(section), vec![focus_sub])
            }

            SettingsSectionId::Proxies => {
                let section = cx.new(|cx| ProxiesSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                let portability_sub = Self::subscribe_portability(&section, cx);
                (
                    ActiveSettingsSection::Proxies(section),
                    vec![focus_sub, portability_sub],
                )
            }
            SettingsSectionId::AuthProfiles => {
                let section = cx.new(|cx| AuthProfilesSection::new(app_state, window, cx));

                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });

                // Forward login-URL events from the auth profiles section up to
                // the workspace, which owns the login modal.
                let login_sub = cx.subscribe(
                    &section,
                    |this, section, event: &AuthProfilesSectionEvent, cx| {
                        match event {
                            AuthProfilesSectionEvent::OpenLoginModal {
                                provider_name,
                                profile_name,
                                url,
                                generation,
                            } => {
                                cx.emit(SettingsEvent::OpenLoginModal {
                                    provider_name: provider_name.clone(),
                                    profile_name: profile_name.clone(),
                                    url: url.clone(),
                                    login: SettingsLoginHandle::new(
                                        section.downgrade(),
                                        *generation,
                                    ),
                                });
                                let _ = this;
                            }
                            // The holder of the `SettingsLoginHandle` hears
                            // this from the section itself.
                            AuthProfilesSectionEvent::LoginEnded { .. } => {}
                        }
                    },
                );

                let portability_sub = Self::subscribe_portability(&section, cx);
                (
                    ActiveSettingsSection::AuthProfiles(section),
                    vec![focus_sub, login_sub, portability_sub],
                )
            }
            SettingsSectionId::SshTunnels => {
                let section = cx.new(|cx| SshTunnelsSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                let portability_sub = Self::subscribe_portability(&section, cx);
                (
                    ActiveSettingsSection::SshTunnels(section),
                    vec![focus_sub, portability_sub],
                )
            }
            SettingsSectionId::Services => {
                let section = cx.new(|cx| ServicesSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::Services(section), vec![focus_sub])
            }
            SettingsSectionId::Hooks => {
                let section = cx.new(|cx| HooksSection::new(app_state, window, cx));
                let subscription = cx.subscribe(&section, |this, _, event: &SettingsEvent, cx| {
                    cx.emit(event.clone());
                    this.focus_area = SettingsFocus::Content;
                    cx.notify();
                });
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (
                    ActiveSettingsSection::Hooks(section),
                    vec![subscription, focus_sub],
                )
            }
            SettingsSectionId::Drivers => {
                let section = cx.new(|cx| DriversSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::Drivers(section), vec![focus_sub])
            }
            SettingsSectionId::Updates => {
                let section = cx.new(|cx| UpdatesSection::new(app_state, window, cx));
                let focus_sub = cx.subscribe(&section, |this, _, event: &SectionFocusEvent, cx| {
                    if matches!(event, SectionFocusEvent::RequestFocusReturn) {
                        this.pending_focus_return = true;
                        cx.notify();
                    }
                });
                (ActiveSettingsSection::Updates(section), vec![focus_sub])
            }
            SettingsSectionId::About => {
                let section_app_state = app_state.clone();
                (
                    ActiveSettingsSection::About(
                        cx.new(|cx| AboutSection::new(section_app_state, cx)),
                    ),
                    vec![],
                )
            }
        }
    }

    pub(super) fn set_active_section(
        &mut self,
        section: SettingsSectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_section == section {
            return;
        }

        self.active_section_entity.focus_out(window, cx);
        self.active_section = section;
        let (next_section_entity, section_subscription) =
            Self::new_section_entity(section, self.app_state.clone(), window, cx);
        self.active_section_entity = next_section_entity;
        self.active_section_view = self.active_section_entity.as_view();
        self._subscriptions = section_subscription;

        if self.focus_area == SettingsFocus::Content {
            self.active_section_entity.focus_in(window, cx);
        }

        self.sidebar_tree
            .select_by_id(Self::tree_id_for_section(section));
        self.pending_section_confirm = None;
        self.pending_close_confirm = false;
        self.pending_quit_close = false;
        self.quit_discard = None;

        #[cfg(feature = "mcp")]
        self.app_state.update(cx, |state, cx| {
            if let Err(e) = state.persist_mcp_governance() {
                report_error(
                    UserFacingError::new(
                        ErrorKind::Config,
                        datatab_i18n::t!("settings.mcp_governance.persist_error", error = e),
                    ),
                    cx,
                );
            }
            cx.emit(datatab_ui_base::McpRuntimeEventRaised {
                event: datatab_mcp::McpRuntimeEvent::TrustedClientsUpdated,
            });
        });
    }

    pub(super) fn request_section_transition(
        &mut self,
        section: SettingsSectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if section == self.active_section {
            self.focus_area = SettingsFocus::Content;
            self.active_section_entity.focus_in(window, cx);
            cx.notify();
            return;
        }

        if self.active_section_entity.is_dirty(cx)
            || self.active_section_entity.has_unsaved_close_draft(cx)
        {
            self.pending_section_confirm = Some(section);
            cx.notify();
            return;
        }

        self.focus_area = SettingsFocus::Content;
        self.set_active_section(section, window, cx);
        cx.notify();
    }

    pub(super) fn confirm_section_transition(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(section) = self.pending_section_confirm.take() else {
            return;
        };

        self.focus_area = SettingsFocus::Content;
        self.set_active_section(section, window, cx);
        cx.notify();
    }

    pub(super) fn cancel_section_transition(&mut self, cx: &mut Context<Self>) {
        self.pending_section_confirm = None;
        self.sidebar_tree
            .select_by_id(Self::tree_id_for_section(self.active_section));
        cx.notify();
    }

    pub(super) fn try_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close_waits(cx) {
            window.remove_window();
        }
    }

    /// Whether closing must wait: a dialog already owns the window, or an
    /// unsaved change opens the same discard dialog as the section switch and
    /// waits for the answer.
    fn close_waits(&mut self, cx: &mut Context<Self>) -> bool {
        if self.confirmation_blocks_keys(cx) {
            return true;
        }

        if self.active_section_entity.is_dirty(cx)
            || self.active_section_entity.has_unsaved_close_draft(cx)
        {
            self.pending_close_confirm = true;
            cx.notify();
            return true;
        }

        false
    }

    /// The window's own close (the compositor's request): returns whether it
    /// may close now.
    fn should_close_window(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.close_waits(cx)
    }

    /// Whether a quit must wait: another dialog already owns the window, or an
    /// unsaved change opens the same discard dialog the Close button opens.
    /// Discard then goes on quitting as well as closing the window.
    pub fn request_quit_guard(
        &mut self,
        on_discard: QuitDiscardHandler,
        cx: &mut Context<Self>,
    ) -> bool {
        // A Close dialog already asks. Its Discard then finishes this quit
        // too, instead of only closing the window.
        if self.pending_close_confirm {
            self.pending_quit_close = true;
            self.quit_discard = Some(on_discard);
            return true;
        }

        if self.confirmation_blocks_keys(cx) {
            return true;
        }

        if self.active_section_entity.is_dirty(cx)
            || self.active_section_entity.has_unsaved_close_draft(cx)
        {
            self.pending_quit_close = true;
            self.pending_close_confirm = true;
            self.quit_discard = Some(on_discard);
            cx.notify();
            return true;
        }

        false
    }

    /// Discard of the close prompt: the change is dropped with the window. A
    /// quit the prompt guarded goes on quitting.
    pub(super) fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let quit = self.pending_quit_close;
        self.pending_close_confirm = false;
        self.pending_quit_close = false;
        let on_discard = self.quit_discard.take();

        window.remove_window();

        if quit && let Some(on_discard) = on_discard {
            on_discard(cx);
        }
    }

    /// Cancel of the close prompt: the window stays open with the change.
    pub(super) fn cancel_close(&mut self, cx: &mut Context<Self>) {
        self.pending_close_confirm = false;
        self.pending_quit_close = false;
        self.quit_discard = None;
        cx.notify();
    }

    fn dispatch_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chord = key_chord_from_gpui(&event.keystroke);

        if self.nav_search_focused(window, cx) {
            self.handle_nav_search_key(&chord, window, cx);
            return;
        }

        if self.focus_area != SettingsFocus::Sidebar {
            self.active_section_entity
                .handle_key_event(event, window, cx);
            return;
        }

        match (chord.key.as_str(), chord.modifiers) {
            ("j", modifiers) | ("down", modifiers) if modifiers == Modifiers::none() => {
                self.sidebar_tree.move_next_selectable();
                cx.notify();
            }
            ("k", modifiers) | ("up", modifiers) if modifiers == Modifiers::none() => {
                self.sidebar_tree.move_prev_selectable();
                cx.notify();
            }
            ("left", modifiers) if modifiers == Modifiers::none() => {
                self.collapse_sidebar_group(cx);
            }
            ("right", modifiers) if modifiers == Modifiers::none() => {
                self.expand_sidebar_group(cx);
            }
            ("enter", modifiers) | ("space", modifiers) if modifiers == Modifiers::none() => {
                self.activate_sidebar_cursor(window, cx);
            }
            ("/", modifiers) if modifiers == Modifiers::none() => {
                self.focus_nav_search(window, cx);
            }
            _ => {}
        }
    }

    /// The key context of the settings window root: `SettingsWindow`, the
    /// `Settings` context of the window-level keys, `FormNavigation` for the
    /// navigation and section keys, the active section and whether the
    /// navigation or the section has the keyboard.
    pub(super) fn root_key_context(&self) -> gpui::KeyContext {
        let focus = match self.focus_area {
            SettingsFocus::Sidebar => "navigation",
            SettingsFocus::Content => "section",
        };

        let mut key_context = root_key_context(
            SETTINGS_WINDOW_KEY_CONTEXT,
            ContextId::FormNavigation,
            &[
                (
                    "section".into(),
                    Self::tree_id_for_section(self.active_section).into(),
                ),
                ("focus".into(), focus.into()),
            ],
        );
        key_context.add(ContextId::Settings.as_gpui_context());
        key_context
    }

    /// Runs a keymap command in the settings window: a window command, or a
    /// FormNavigation or section command, which reaches the navigation or the
    /// active section as the key their handlers take for it (see
    /// [`section_key`]). Returns whether the command applied.
    pub(super) fn handle_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.confirmation_blocks_keys(cx) || self.handle_window_command(command, window, cx) {
            return true;
        }

        let Some(keystroke) = section_key(command) else {
            return false;
        };

        let event = KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        };
        self.dispatch_key_event(&event, window, cx);
        true
    }

    /// A key typed while the settings window root itself holds focus (no
    /// field is being edited). The keys the keymap's FormNavigation and
    /// Settings contexts bind by default arrive as commands instead (see
    /// [`Self::handle_command`]); one the user unbound is ignored here, so
    /// removing it in the keybindings editor really removes it.
    pub(super) fn handle_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirmation_blocks_keys(cx) {
            return;
        }

        // A text field with the keyboard receives typed characters itself. The
        // section's letter shortcuts must not also run, however the field got
        // the keyboard (#712). Escape, Enter, Tab and the arrows are not
        // typed text, so the form keeps leaving and moving between fields.
        if text_field_has_keyboard(window) && is_typed_text(&key_chord_from_gpui(&event.keystroke))
        {
            return;
        }

        let root_focused = self.focus_handle.is_focused(window);

        if root_focused && is_section_key_default(&key_chord_from_gpui(&event.keystroke)) {
            return;
        }

        self.dispatch_key_event(event, window, cx);
    }

    /// Runs a command of the keymap's `Settings` context.
    pub(super) fn handle_window_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match command {
            Command::CloseWindow => {
                self.try_close(window, cx);
                true
            }
            Command::SaveQuery => {
                self.active_section_entity.save_from_shortcut(window, cx);
                cx.notify();
                true
            }
            Command::FocusLeft => {
                if self.focus_area == SettingsFocus::Content {
                    self.focus_area = SettingsFocus::Sidebar;
                    self.active_section_entity.focus_out(window, cx);
                    self.sidebar_tree
                        .select_by_id(Self::tree_id_for_section(self.active_section));
                    cx.notify();
                }
                true
            }
            Command::FocusRight => {
                if self.focus_area == SettingsFocus::Sidebar {
                    self.focus_area = SettingsFocus::Content;
                    self.active_section_entity.focus_in(window, cx);
                    cx.notify();
                }
                true
            }
            _ => false,
        }
    }

    fn nav_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.nav_search
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    }

    pub(super) fn focus_nav_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_area == SettingsFocus::Content {
            self.active_section_entity.focus_out(window, cx);
        }

        self.focus_area = SettingsFocus::Sidebar;
        self.nav_search
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Keys typed while the navigation search holds focus: the input edits
    /// the text itself; Escape and the arrows hand focus back to the tree.
    /// Enter arrives as `InputEvent::PressEnter` and opens the entry under the
    /// tree cursor.
    fn handle_nav_search_key(
        &mut self,
        chord: &datatab_app::keymap::KeyChord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (chord.key.as_str(), chord.modifiers) {
            ("escape", modifiers) if modifiers == Modifiers::none() => {
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            ("down", modifiers) if modifiers == Modifiers::none() => {
                self.sidebar_tree.move_next_selectable();
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            ("up", modifiers) if modifiers == Modifiers::none() => {
                self.sidebar_tree.move_prev_selectable();
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Rebuilds the navigation tree for the current search text, keeping the
    /// active section under the cursor when it is still listed, else the
    /// first entry.
    pub(super) fn apply_nav_search(&mut self, cx: &mut Context<Self>) {
        let query = self.nav_search.read(cx).value().to_string();
        self.sidebar_tree = Self::build_sidebar_tree(&query);

        let active_id = Self::tree_id_for_section(self.active_section);
        let active_listed = self
            .sidebar_tree
            .rows()
            .iter()
            .any(|row| row.id.as_ref() == active_id);

        if active_listed {
            self.sidebar_tree.select_by_id(active_id);
        } else if let Some(first_leaf) = self
            .sidebar_tree
            .rows()
            .iter()
            .find(|row| row.selectable)
            .map(|row| row.id.clone())
        {
            self.sidebar_tree.select_by_id(first_leaf.as_ref());
        }

        cx.notify();
    }

    pub(super) fn activate_sidebar_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sidebar_tree.activate() {
            TreeNavAction::Selected(id) => {
                if let Some(section) = Self::section_for_tree_id(id.as_ref()) {
                    self.request_section_transition(section, window, cx);
                }
            }
            TreeNavAction::Toggled { .. } => {
                cx.notify();
            }
            TreeNavAction::None => {}
        }
    }

    fn collapse_sidebar_group(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.sidebar_tree.cursor_item() else {
            return;
        };

        if !row.has_children || row.selectable || !row.expanded {
            return;
        }

        let _ = self.sidebar_tree.activate();
        cx.notify();
    }

    fn expand_sidebar_group(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.sidebar_tree.cursor_item() else {
            return;
        };

        if !row.has_children || row.selectable || row.expanded {
            return;
        }

        let _ = self.sidebar_tree.activate();
        cx.notify();
    }
}

/// The key the settings navigation and sections handle for a FormNavigation
/// or section command. Their handlers were written against keys; this is the
/// one place that maps the keymap's commands onto them.
fn section_key(command: Command) -> Option<gpui::Keystroke> {
    let key = match command {
        Command::SelectNext => "down",
        Command::SelectPrev => "up",
        Command::FocusLeft => "h",
        Command::ColumnLeft => "left",
        Command::FocusRight => "l",
        Command::ColumnRight => "right",
        Command::SelectFirst => "g",
        Command::SelectLast => "shift-g",
        Command::CycleFocusForward => "tab",
        Command::CycleFocusBackward => "shift-tab",
        Command::ExpandCollapse => "space",
        Command::Execute => "enter",
        Command::Cancel => "escape",
        Command::FocusSearch => "/",
        Command::AddItem => "n",
        Command::Delete => "d",
        Command::ImportItems => "i",
        Command::ResetBinding => "r",
        Command::ResetAllBindings => "shift-r",
        Command::EditBindingContext => "p",
        Command::FilterByContext => "c",
        _ => return None,
    };

    gpui::Keystroke::parse(key).ok()
}

/// Whether the focused element is a text field: a section input, the
/// navigation search, a dropdown search box, a textarea or the code editor.
/// `Input` is the key context the keymap's own `!Input` predicates use.
fn text_field_has_keyboard(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains("Input"))
}

/// Whether `chord` is a key a focused text field receives as typed text: a
/// bare printable character or Space, with no Ctrl, Alt or platform modifier.
/// The arrows, Enter, Tab, the function keys and every modified chord are not
/// typed text.
fn is_typed_text(chord: &datatab_app::keymap::KeyChord) -> bool {
    let bare = !chord.modifiers.ctrl && !chord.modifiers.alt && !chord.modifiers.platform;

    bare && (chord.key == "space" || chord.key.chars().count() == 1)
}

/// Whether `chord` is one of the keys the FormNavigation or Settings context
/// binds by default to a section command, which the settings window only
/// takes as commands.
fn is_section_key_default(chord: &datatab_app::keymap::KeyChord) -> bool {
    let keymap = datatab_ui_base::keymap::default_keymap();

    [ContextId::FormNavigation, ContextId::Settings]
        .into_iter()
        .filter_map(|context| keymap.layer(context))
        .any(|layer| {
            layer.ordered_bindings().any(|(keys, command)| {
                keys.is_single() && keys.first() == chord && section_key(command).is_some()
            })
        })
}
