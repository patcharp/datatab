use super::{CANCEL_ID, CONFIRM_ID};
use crate::keyboard_coverage::SETTINGS;
use crate::settings::keyboard_tests::open_settings;
use crate::settings::{ActiveSettingsSection, SettingsFocus, SettingsSectionId};
use datatab_app::keymap::Command;
use datatab_components::accessibility::{FrameCapture, accessible_name};
use datatab_core::{
    ProxyKind, ProxyProfile, SshAuthMethod, SshTunnelConfig, SshTunnelProfile, ThemeSetting,
};
use datatab_ui_base::keyboard_coverage::Coverage;
use datatab_ui_base::modals::test_host::has_focus;
use gpui::{
    Focusable, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
};

fn press_enter(window: &mut VisualTestContext) {
    // The test harness sends key-down only. Button activation needs the release.
    window.simulate_keystrokes("enter");
    window.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("Enter"),
    });
}

fn settings_close_button(
    capture: &FrameCapture,
    window: &mut VisualTestContext,
) -> gpui::Point<gpui::Pixels> {
    capture
        .frame(window)
        .nodes()
        .find(|(_, node)| node.id() == "settings-close")
        .expect("the Settings Close button")
        .1
        .bounds()
        .center()
}

/// A binding with no override, so its predicate editor opens on the default
/// predicate and a typed one is a draft.
fn predicate_test_slot() -> datatab_app::keymap::BindingSlot {
    datatab_app::keymap::BindingSlot::new(
        datatab_app::keymap::ContextId::Global,
        Command::OpenAuditViewer,
        datatab_app::keymap::KeyChord::new("a", datatab_app::keymap::Modifiers::primary_shift()),
    )
}

#[gpui::test]
fn settings_confirm_dialog_has_both_buttons(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    let capture = FrameCapture::observe(window);
    let outside = window.update(|_, cx| settings.read(cx).focus_handle.clone());

    window.update(|_, cx| {
        let ActiveSettingsSection::General(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("General is open");
        };
        section.clone().update(cx, |section, _| {
            section.gen_settings.theme = match section.gen_settings.theme {
                ThemeSetting::Dark => ThemeSetting::Light,
                _ => ThemeSetting::Dark,
            };
        });
    });

    let open = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            settings.update(cx, |settings, cx| {
                settings.request_section_transition(SettingsSectionId::Keybindings, window, cx);
            });
        });
        window.run_until_parked();
    };

    open(window);
    let frame = capture.frame(window);
    assert_eq!(accessible_name(&frame, CANCEL_ID), Some("Cancel".into()));
    assert_eq!(accessible_name(&frame, CONFIRM_ID), Some("Discard".into()));
    let covered = Coverage::new(SETTINGS).assert_covered(&frame);
    assert!(covered.iter().any(|id| id == CANCEL_ID));
    assert!(covered.iter().any(|id| id == CONFIRM_ID));

    let assert_cancelled = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let settings = settings.read(cx);
            assert_eq!(settings.active_section, SettingsSectionId::General);
            assert!(settings.active_section_entity.is_dirty(cx));
            assert!(settings.pending_section_confirm.is_none());
        });
        assert!(has_focus(window, &outside));
    };

    window.simulate_keystrokes("ctrl-s");
    press_enter(window);
    assert_cancelled(window);

    open(window);
    window.simulate_keystrokes("escape");
    assert_cancelled(window);

    window.update(|window, cx| {
        let ActiveSettingsSection::General(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("General is open");
        };
        let input = section
            .read(cx)
            .input_ui_font_size
            .read(cx)
            .focus_handle(cx);
        input.focus(window, cx);
    });
    window.run_until_parked();
    open(window);
    window.simulate_keystrokes("tab");
    press_enter(window);
    assert!(
        window.update(|_, cx| settings.read(cx).active_section == SettingsSectionId::Keybindings)
    );
    assert_eq!(accessible_name(&capture.frame(window), CONFIRM_ID), None);
    window.update(|window, cx| window.simulate_next_frame(cx));
    assert!(has_focus(window, &outside));
}

#[gpui::test]
fn settings_confirm_dialog_traps_focus_and_blocks_background_actions(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let capture = FrameCapture::observe(window);
    let (app_state, section, outside) = window.update(|window, cx| {
        let settings = settings.read(cx);
        let ActiveSettingsSection::Proxies(section) = &settings.active_section_entity else {
            unreachable!("Proxies is open");
        };
        let app_state = settings.app_state.clone();
        let section = section.clone();
        let outside = section.read(cx).input_proxy_name.read(cx).focus_handle(cx);
        outside.focus(window, cx);
        (app_state, section, outside)
    });
    let proxy = ProxyProfile::new("Test proxy", ProxyKind::Http);
    let proxy_id = proxy.id;
    window.update(|_, cx| app_state.update(cx, |state, _| state.add_proxy(proxy)));

    let frame = capture.frame(window);
    let close_button = frame
        .nodes()
        .find(|(_, node)| node.id() == "settings-close")
        .expect("the Settings Close button")
        .1
        .bounds()
        .center();
    let open = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            section.update(cx, |section, cx| section.request_delete_proxy(proxy_id, cx))
        });
        window.run_until_parked();
    };
    let proxy_exists = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            app_state
                .read(cx)
                .proxies()
                .iter()
                .any(|proxy| proxy.id == proxy_id)
        })
    };

    open(window);
    assert_eq!(
        accessible_name(&capture.frame(window), CONFIRM_ID),
        Some("Delete".into())
    );
    window.simulate_click(close_button, Modifiers::default());
    window.simulate_keystrokes("ctrl-w ctrl-l down");
    window.update(|_, cx| {
        assert!(section.read(cx).pending_delete_proxy_id.is_some());
        assert!(settings.read(cx).focus_area == SettingsFocus::Sidebar);
    });
    let cancel = window.update(|_, cx| settings.read(cx).confirmation_focus.cancel.clone());
    assert!(has_focus(window, &cancel));

    // With two tab stops, forward twice returns to Cancel.
    window.simulate_keystrokes("tab tab");
    press_enter(window);
    assert!(proxy_exists(window));
    assert!(window.update(|_, cx| section.read(cx).pending_delete_proxy_id.is_none()));
    assert!(has_focus(window, &outside));

    // Shift+Tab wraps from Cancel to Delete. Enter activates the focused button.
    open(window);
    window.simulate_keystrokes("shift-tab");
    press_enter(window);
    assert!(!proxy_exists(window));
    assert!(has_focus(window, &outside));
}

#[gpui::test]
fn settings_confirm_dialog_guards_keys_before_render_and_recovers_when_cleared(
    cx: &mut TestAppContext,
) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    let capture = FrameCapture::observe(window);
    let search_focus = window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            let search_focus = settings.nav_search.read(cx).focus_handle(cx);
            search_focus.focus(window, cx);
            settings.pending_section_confirm = Some(SettingsSectionId::Keybindings);

            assert!(settings.handle_command(Command::FocusRight, window, cx));
            assert!(settings.focus_area == SettingsFocus::Sidebar);
            settings.handle_key_event(
                &KeyDownEvent {
                    keystroke: Keystroke::parse("escape").expect("Escape"),
                    is_held: false,
                    prefer_character_input: false,
                },
                window,
                cx,
            );
            assert!(search_focus.is_focused(window));
            cx.notify();
            search_focus
        })
    });
    assert!(accessible_name(&capture.frame(window), CANCEL_ID).is_some());
    assert!(!has_focus(window, &search_focus));

    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            settings.pending_section_confirm = None;
            cx.notify();
        });
    });
    assert_eq!(accessible_name(&capture.frame(window), CANCEL_ID), None);
    assert!(has_focus(window, &search_focus));
    window.simulate_keystrokes("ctrl-l");
    assert!(window.update(|_, cx| settings.read(cx).focus_area == SettingsFocus::Content));
}

fn confirm_delete(window: &mut VisualTestContext) {
    window.run_until_parked();
    window.simulate_keystrokes("tab");
    press_enter(window);
}

#[gpui::test]
fn deleting_edited_proxy_clears_the_form(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let mut edited = ProxyProfile::new("Edited proxy", ProxyKind::Socks5);
    edited.host = "proxy.example".into();
    let mut other = ProxyProfile::new("Other proxy", ProxyKind::Http);
    other.host = "other.example".into();
    let (app_state, section) = window.update(|window, cx| {
        let settings = settings.read(cx);
        let ActiveSettingsSection::Proxies(section) = &settings.active_section_entity else {
            unreachable!("Proxies is open");
        };
        let (app_state, section) = (settings.app_state.clone(), section.clone());
        app_state.update(cx, |state, _| {
            state.add_proxy(other.clone());
            state.add_proxy(edited.clone());
        });
        section.update(cx, |section, cx| {
            section.proxy_selected_idx = Some(1);
            section.edit_proxy(&edited, window, cx);
            section.request_delete_proxy(other.id, cx);
        });
        (app_state, section)
    });

    confirm_delete(window);
    window.update(|_, cx| {
        let section = section.read(cx);
        assert_eq!(section.editing_proxy_id, Some(edited.id));
        assert_eq!(section.input_proxy_host.read(cx).value(), edited.host);
        assert_eq!(section.proxy_selected_idx, Some(0));
        assert_eq!(app_state.read(cx).proxies().len(), 1);
    });

    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            section.request_delete_proxy(edited.id, cx)
        })
    });
    confirm_delete(window);
    window.update(|_, cx| {
        let section = section.read(cx);
        assert!(section.editing_proxy_id.is_none());
        assert!(section.input_proxy_name.read(cx).value().is_empty());
        assert!(section.input_proxy_host.read(cx).value().is_empty());
        assert!(!section.has_unsaved_proxy_changes(cx));
        assert!(section.proxy_selected_idx.is_none());
    });

    window.simulate_keystrokes("ctrl-s");
    assert!(window.update(|_, cx| app_state.read(cx).proxies().is_empty()));
}

#[gpui::test]
fn deleting_edited_tunnel_clears_the_form(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    let edited = SshTunnelProfile {
        id: uuid::Uuid::new_v4(),
        name: "Edited tunnel".into(),
        config: SshTunnelConfig {
            host: "tunnel.example".into(),
            port: 2222,
            user: "test".into(),
            auth_method: SshAuthMethod::PrivateKey { key_path: None },
            ssh_config_host: None,
        },
        save_secret: false,
    };
    let mut other = edited.clone();
    other.id = uuid::Uuid::new_v4();
    other.name = "Other tunnel".into();
    let (app_state, section) = window.update(|window, cx| {
        let settings = settings.read(cx);
        let ActiveSettingsSection::SshTunnels(section) = &settings.active_section_entity else {
            unreachable!("SSH Tunnels is open");
        };
        let (app_state, section) = (settings.app_state.clone(), section.clone());
        app_state.update(cx, |state, _| {
            state.add_ssh_tunnel(other.clone());
            state.add_ssh_tunnel(edited.clone());
        });
        section.update(cx, |section, cx| {
            section.ssh_selected_idx = Some(1);
            section.edit_tunnel(&edited, window, cx);
            section.request_delete_tunnel(other.id, cx);
        });
        (app_state, section)
    });

    confirm_delete(window);
    window.update(|_, cx| {
        let section = section.read(cx);
        assert_eq!(section.editing_tunnel_id, Some(edited.id));
        assert_eq!(section.input_ssh_port.read(cx).value(), "2222");
        assert_eq!(section.ssh_selected_idx, Some(0));
        assert_eq!(app_state.read(cx).ssh_tunnels().len(), 1);
    });

    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            section.request_delete_tunnel(edited.id, cx)
        })
    });
    confirm_delete(window);
    window.update(|_, cx| {
        let section = section.read(cx);
        assert!(section.editing_tunnel_id.is_none());
        assert!(section.input_tunnel_name.read(cx).value().is_empty());
        assert!(section.input_ssh_host.read(cx).value().is_empty());
        assert!(!section.has_unsaved_ssh_changes(cx));
        assert!(section.ssh_selected_idx.is_none());
    });

    window.simulate_keystrokes("ctrl-s");
    assert!(window.update(|_, cx| app_state.read(cx).ssh_tunnels().is_empty()));
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.request_section_transition(SettingsSectionId::General, window, cx);
            assert_eq!(settings.active_section, SettingsSectionId::General);
        })
    });
}

/// The close guard: with an unsaved change, the Close button, Ctrl W and the
/// window's own close ask with the discard dialog first, and Discard closes.
#[gpui::test]
fn settings_close_guard_asks_first_and_discard_closes(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    window.update(|_, cx| {
        let ActiveSettingsSection::General(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("General is open");
        };
        section.clone().update(cx, |section, _| {
            section.gen_settings.theme = match section.gen_settings.theme {
                ThemeSetting::Dark => ThemeSetting::Light,
                _ => ThemeSetting::Dark,
            };
        });
    });
    window.run_until_parked();
    assert!(window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)));

    let close_button = capture
        .frame(window)
        .nodes()
        .find(|(_, node)| node.id() == "settings-close")
        .expect("the Settings Close button")
        .1
        .bounds()
        .center();
    let dialog =
        |window: &mut VisualTestContext| accessible_name(&capture.frame(window), CONFIRM_ID);
    let open_count = window_count(window);

    // The Close button asks first; Cancel keeps Settings open with the change.
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count,
        "the Close button does not close the window"
    );
    assert_eq!(
        dialog(window),
        Some("Discard".into()),
        "the Close button asks first"
    );
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(dialog(window), None);
    assert_eq!(window_count(window), open_count);
    assert!(window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)));

    // Ctrl W asks first.
    window.simulate_keystrokes("ctrl-w");
    window.run_until_parked();
    assert_eq!(dialog(window), Some("Discard".into()), "Ctrl W asks first");
    assert_eq!(window_count(window), open_count);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(dialog(window), None);

    // The window's own close asks first.
    assert!(
        !window.simulate_close(),
        "the window close waits for the answer"
    );
    window.run_until_parked();
    assert_eq!(
        dialog(window),
        Some("Discard".into()),
        "the window close asks first"
    );
    assert_eq!(window_count(window), open_count);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(dialog(window), None);

    // A section-switch dialog already open holds a close request to it,
    // instead of asking a second question.
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.request_section_transition(SettingsSectionId::Keybindings, window, cx);
        });
    });
    window.run_until_parked();
    assert_eq!(dialog(window), Some("Discard".into()));
    assert!(
        !window.simulate_close(),
        "the section dialog keeps the window"
    );
    window.run_until_parked();
    window.update(|_, cx| {
        let settings = settings.read(cx);
        assert!(settings.pending_section_confirm.is_some());
        assert!(!settings.pending_close_confirm);
        assert_eq!(settings.active_section, SettingsSectionId::General);
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(dialog(window), None);

    // A repeated request while the dialog is open is ignored, not stacked.
    window.simulate_keystrokes("ctrl-w");
    window.run_until_parked();
    assert!(
        !window.simulate_close(),
        "a close request waits on the dialog"
    );
    window.simulate_keystrokes("ctrl-w");
    window.run_until_parked();
    assert_eq!(dialog(window), Some("Discard".into()));

    // Discard closes Settings.
    window.simulate_keystrokes("tab");
    press_enter(window);
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "Discard closes the Settings window"
    );
}

/// Without an unsaved change, Settings closes at once, as before.
#[gpui::test]
fn settings_closes_at_once_without_an_unsaved_change(cx: &mut TestAppContext) {
    let (_settings, window) = open_settings(cx, SettingsSectionId::General);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();
    let open_count = window_count(window);

    assert!(
        window.simulate_close(),
        "the window close goes straight through"
    );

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
    assert_eq!(
        window_count(window),
        open_count - 1,
        "the Close button closes Settings at once"
    );
}

/// A typed context predicate is a draft the section switch does not see; the
/// close guard must still ask before it is dropped.
#[gpui::test]
fn settings_close_guard_asks_for_a_keybindings_predicate_draft(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    let section = window.update(|window, cx| {
        let ActiveSettingsSection::Keybindings(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("Keybindings is open");
        };
        let section = section.clone();
        section.update(cx, |section, cx| {
            section.start_predicate_editing(predicate_test_slot(), window, cx)
        });
        section
    });
    window.run_until_parked();

    window.update(|window, cx| {
        let input = section
            .read(cx)
            .predicate_editing
            .as_ref()
            .expect("the predicate editor is open")
            .input
            .clone();
        input.update(cx, |input, cx| {
            input.set_value("Editor && vim_mode == normal", window, cx)
        });
    });
    window.run_until_parked();
    assert!(
        !window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)),
        "the section-switch check does not count the predicate draft"
    );

    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count,
        "the predicate draft holds the close"
    );
    assert_eq!(
        accessible_name(&capture.frame(window), CONFIRM_ID),
        Some("Discard".into())
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| section.read(cx).predicate_editing.is_some()),
        "Cancel keeps the editor and its draft"
    );

    window.simulate_keystrokes("ctrl-w");
    window.run_until_parked();
    window.simulate_keystrokes("tab");
    press_enter(window);
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "Discard closes the Settings window"
    );
}

/// A typed context predicate is a draft the old section switch did not see;
/// switching sections must ask first, Cancel keeps it, Discard switches.
#[gpui::test]
fn settings_section_switch_asks_for_a_keybindings_predicate_draft(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let capture = FrameCapture::observe(window);

    let section = window.update(|window, cx| {
        let ActiveSettingsSection::Keybindings(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("Keybindings is open");
        };
        let section = section.clone();
        section.update(cx, |section, cx| {
            section.start_predicate_editing(predicate_test_slot(), window, cx)
        });
        section
    });
    window.run_until_parked();

    window.update(|window, cx| {
        let input = section
            .read(cx)
            .predicate_editing
            .as_ref()
            .expect("the predicate editor is open")
            .input
            .clone();
        input.update(cx, |input, cx| {
            input.set_value("Editor && vim_mode == normal", window, cx)
        });
    });
    window.run_until_parked();
    assert!(
        !window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)),
        "the old section-switch check does not count the predicate draft"
    );

    let request = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            settings.update(cx, |settings, cx| {
                settings.request_section_transition(SettingsSectionId::General, window, cx);
            });
        });
        window.run_until_parked();
    };
    let state = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let settings = settings.read(cx);
            (settings.active_section, settings.pending_section_confirm)
        })
    };

    request(window);
    assert_eq!(
        state(window),
        (
            SettingsSectionId::Keybindings,
            Some(SettingsSectionId::General)
        ),
        "the predicate draft asks before the section changes"
    );
    assert_eq!(
        accessible_name(&capture.frame(window), CONFIRM_ID),
        Some("Discard".into())
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(
        state(window),
        (SettingsSectionId::Keybindings, None),
        "Cancel stays on the section"
    );
    assert!(
        window.update(|_, cx| section.read(cx).predicate_editing.is_some()),
        "Cancel keeps the editor and its draft"
    );

    request(window);
    window.simulate_keystrokes("tab");
    press_enter(window);
    window.run_until_parked();
    assert_eq!(
        state(window),
        (SettingsSectionId::General, None),
        "Discard switches"
    );
}

/// An opened predicate editor whose text still matches the saved predicate
/// is not a change: it closes at once.
#[gpui::test]
fn an_opened_but_unchanged_keybindings_predicate_editor_closes_at_once(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    window.update(|window, cx| {
        let ActiveSettingsSection::Keybindings(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("Keybindings is open");
        };
        section.clone().update(cx, |section, cx| {
            section.start_predicate_editing(predicate_test_slot(), window, cx)
        });
    });
    window.run_until_parked();
    assert!(!window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)));

    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "an unchanged predicate editor closes at once"
    );
}

/// An in-progress shortcut recording is not part of the close check: closing
/// behaves as before the guard and asks nothing.
#[gpui::test]
fn closing_during_a_recording_does_not_ask(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    let section = window.update(|_window, cx| {
        let ActiveSettingsSection::Keybindings(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("Keybindings is open");
        };
        let section = section.clone();
        section.update(cx, |section, cx| {
            section.start_recording(
                predicate_test_slot(),
                datatab_app::keymap::ContextId::Global,
                cx,
            )
        });
        section
    });
    window.run_until_parked();
    assert!(window.update(|_, cx| section.read(cx).recorder.is_active()));
    assert!(
        !window.update(|_, cx| settings
            .read(cx)
            .active_section_entity
            .has_unsaved_close_draft(cx)),
        "a recording is not a close-time draft"
    );

    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "a recording does not hold the close"
    );
}

/// A number typed into an Audit field is only read on Save, so the
/// section-switch check misses it; closing must ask.
#[gpui::test]
fn settings_close_guard_asks_for_a_typed_audit_field(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Audit);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    let (section, original) = window.update(|window, cx| {
        let ActiveSettingsSection::Audit(section) = &settings.read(cx).active_section_entity else {
            unreachable!("Audit is open");
        };
        let section = section.clone();
        let input = section.read(cx).input_retention_days.clone();
        let original = input.read(cx).value().to_string();
        let next = (original.trim().parse::<u32>().unwrap_or(30) + 1).to_string();
        input.update(cx, |input, cx| input.set_value(next, window, cx));
        (section, original)
    });
    window.run_until_parked();
    assert!(
        !window.update(|_, cx| settings.read(cx).active_section_entity.is_dirty(cx)),
        "the section-switch check does not read the typed field"
    );

    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count,
        "the typed field holds the close"
    );
    assert_eq!(
        accessible_name(&capture.frame(window), CONFIRM_ID),
        Some("Discard".into())
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    // Back at the saved text, the field is not a change and the window closes.
    window.update(|window, cx| {
        let input = section.read(cx).input_retention_days.clone();
        input.update(cx, |input, cx| input.set_value(original, window, cx));
    });
    window.run_until_parked();
    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "an unchanged Audit field closes at once"
    );
}

/// Save parses `030` to 30 while the field keeps its text; the saved value is
/// not a draft, and text that does not parse is.
#[gpui::test]
fn a_saved_audit_field_compares_parsed_values(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Audit);
    let capture = FrameCapture::observe(window);
    let window_count = |window: &VisualTestContext| window.windows().len();

    window.update(|window, cx| {
        let ActiveSettingsSection::Audit(section) = &settings.read(cx).active_section_entity else {
            unreachable!("Audit is open");
        };
        let section = section.clone();
        section.update(cx, |section, cx| {
            // Keep the save clear of the degraded-store refusal, so the stored
            // value is the one compared.
            section.settings.enabled = false;

            let input = section.input_retention_days.clone();
            input.update(cx, |input, cx| input.set_value("030", window, cx));
            section.save_audit_settings(window, cx);

            assert_eq!(section.settings.retention_days, 30);
            assert_eq!(section.input_retention_days.read(cx).value(), "030");
            assert!(
                !section.has_unsaved_field_draft(cx),
                "the saved value behind `030` is not a draft"
            );

            input.update(cx, |input, cx| input.set_value("not-a-number", window, cx));
            assert!(
                section.has_unsaved_field_draft(cx),
                "text that does not parse is a draft"
            );

            input.update(cx, |input, cx| input.set_value("030", window, cx));
        });
    });
    window.run_until_parked();

    let open_count = window_count(window);
    let close_button = settings_close_button(&capture, window);
    window.simulate_click(close_button, Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window_count(window),
        open_count - 1,
        "a saved field written with leading zeros closes at once"
    );
}

/// The close dialog owns the keyboard: no key saves or changes the predicate
/// draft behind it. Enter and Escape answer the dialog only.
#[gpui::test]
fn keys_answer_the_close_dialog_and_do_not_save_the_predicate_draft(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let capture = FrameCapture::observe(window);
    let slot = predicate_test_slot();

    let section = window.update(|window, cx| {
        let ActiveSettingsSection::Keybindings(section) = &settings.read(cx).active_section_entity
        else {
            unreachable!("Keybindings is open");
        };
        let section = section.clone();
        section.update(cx, |section, cx| {
            section.start_predicate_editing(slot.clone(), window, cx)
        });
        section
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let input = section
            .read(cx)
            .predicate_editing
            .as_ref()
            .expect("the predicate editor is open")
            .input
            .clone();
        input.update(cx, |input, cx| {
            input.set_value("Editor && vim_mode == normal", window, cx)
        });
    });
    window.run_until_parked();

    let dialog_shown = |window: &mut VisualTestContext| {
        accessible_name(&capture.frame(window), CONFIRM_ID).is_some()
    };
    let draft = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            let editing = section
                .predicate_editing
                .as_ref()
                .expect("the predicate editor stays open");
            (
                editing.input.read(cx).value().to_string(),
                section.overrides.custom_predicate(&slot).is_some(),
            )
        })
    };

    let open_close_dialog = |window: &mut VisualTestContext| {
        let close_button = settings_close_button(&capture, window);
        window.simulate_click(close_button, Modifiers::default());
        window.run_until_parked();
        assert!(dialog_shown(window), "the draft opens the close dialog");
    };

    open_close_dialog(window);

    // Ctrl+S and Ctrl+Enter leave both the dialog and the draft alone.
    for keys in ["ctrl-s", "ctrl-enter"] {
        window.simulate_keystrokes(keys);
        window.run_until_parked();
        assert!(dialog_shown(window), "{keys} keeps the dialog open");
        let (text, saved) = draft(window);
        assert_eq!(
            text, "Editor && vim_mode == normal",
            "{keys} keeps the draft"
        );
        assert!(!saved, "{keys} does not save the draft");
    }

    // A bare Enter does not save behind the dialog; its release answers the
    // dialog with the focused Cancel.
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    assert!(
        dialog_shown(window),
        "Enter without its release answers nothing"
    );
    let (text, saved) = draft(window);
    assert_eq!(text, "Editor && vim_mode == normal");
    assert!(!saved, "Enter does not save the draft behind the dialog");

    press_enter(window);
    window.run_until_parked();
    assert!(!dialog_shown(window), "Enter answers the dialog");
    let (text, saved) = draft(window);
    assert_eq!(text, "Editor && vim_mode == normal", "the draft survives");
    assert!(!saved, "the editor did not save");

    // Escape answers the dialog, not the predicate editor behind it.
    open_close_dialog(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(!dialog_shown(window), "Escape answers the dialog");
    let (text, saved) = draft(window);
    assert_eq!(
        text, "Editor && vim_mode == normal",
        "Escape did not cancel the editor"
    );
    assert!(!saved);
}
