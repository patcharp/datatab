//! Keyboard tests of the settings window: the keymap's FormNavigation keys
//! reach the navigation and the sections as commands, and the segmented
//! fields answer Left and Right.

use super::form_section::FormSection;
use super::general_section::{GeneralFormRow, GeneralSection};
use super::hooks_section::{HookFocus, HookFormField};
use super::keybindings_section::{KeybindingsListItem, KeybindingsSelection};
use super::{ActiveSettingsSection, SettingsCoordinator, SettingsFocus, SettingsSectionId};
use datatab_app::keymap::Command;
use datatab_core::{HookExecutionMode, ThemeSetting};
use datatab_storage::bootstrap::StorageRuntime;
use datatab_ui_base::AppStateEntity;
use datatab_ui_base::keymap::init_keymap;
use datatab_ui_base::toast::{ToastGlobal, ToastHost};
use gpui::{
    AppContext as _, Entity, Focusable as _, KeyDownEvent, Keystroke, TestAppContext,
    VisualTestContext,
};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn open_settings(
    cx: &mut TestAppContext,
    section: SettingsSectionId,
) -> (Entity<SettingsCoordinator>, &mut VisualTestContext) {
    cx.update(gpui_component::init);
    cx.update(datatab_components::theme::init);
    cx.update(init_keymap);
    cx.update(|cx| {
        let host = cx.new(|_| ToastHost::new());
        cx.set_global(ToastGlobal { host });
    });

    let app_state: Entity<AppStateEntity> = cx.update(|cx| {
        cx.new(|_| {
            let runtime = StorageRuntime::in_memory().expect("in-memory storage");
            AppStateEntity::new_with_storage_runtime(runtime).expect("test storage setup")
        })
    });

    let slot: Rc<RefCell<Option<Entity<SettingsCoordinator>>>> = Rc::default();
    let (_, window) = cx.add_window_view({
        let slot = slot.clone();
        move |window, cx| {
            let settings =
                cx.new(|cx| SettingsCoordinator::new_with_section(app_state, section, window, cx));
            slot.replace(Some(settings.clone()));
            gpui_component::Root::new(settings, window, cx)
        }
    });
    window.run_until_parked();

    let settings = slot.borrow().clone().expect("the settings window is built");
    (settings, window)
}

/// Moves the keyboard into the section content, as Ctrl+L does.
fn focus_content(settings: &Entity<SettingsCoordinator>, window: &mut VisualTestContext) {
    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.focus_handle.focus(window, cx);
            settings.handle_command(Command::FocusRight, window, cx);
        })
    });
    window.run_until_parked();
}

fn general_theme(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
) -> ThemeSetting {
    window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::General(section) => section.read(cx).gen_settings.theme,
        _ => unreachable!("the general section is open"),
    })
}

fn general_cursor(settings: &Entity<SettingsCoordinator>, window: &mut VisualTestContext) -> usize {
    window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::General(section) => section.read(cx).gen_form_cursor,
        _ => unreachable!("the general section is open"),
    })
}

fn general_dropdown_test(
    cx: &mut TestAppContext,
) -> (Entity<GeneralSection>, &mut VisualTestContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    focus_content(&settings, window);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::General(section) => section.clone(),
        _ => unreachable!("the general section is open"),
    });
    (section, window)
}

fn general_row_index(section: &GeneralSection, row: GeneralFormRow) -> usize {
    section
        .gen_form_rows()
        .iter()
        .position(|candidate| *candidate == row)
        .expect("General row")
}

fn click_general_dropdown(window: &mut VisualTestContext, id: &'static str) {
    let trigger = window.debug_bounds(id).expect("dropdown trigger");
    window.update(|window, cx| {
        let position = trigger.center();
        let modifiers = gpui::Modifiers::none();
        let button = gpui::MouseButton::Left;
        // Deliver the click in one frame so ancestor focus on press cannot
        // dispatch the input blur before the dropdown opens on release.
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                modifiers,
                button,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                modifiers,
                button,
                click_count: 1,
            }),
            cx,
        );
    });
    window.run_until_parked();
}

#[gpui::test]
fn general_dropdown_accepts_keys_after_a_text_input_blurs(cx: &mut TestAppContext) {
    let (section, window) = general_dropdown_test(cx);
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.gen_form_cursor = general_row_index(section, GeneralFormRow::MaxHistory);
            section
                .input_max_history
                .update(cx, |input, cx| input.set_value("321", window, cx));
            section
                .dropdown_vim_leader
                .update(cx, |dropdown, cx| dropdown.set_selected_index(Some(0), cx));
            cx.notify();
        });
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(window.is_window_active());
        assert!(
            section
                .read(cx)
                .input_max_history
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    click_general_dropdown(window, "general-vim-leader");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("down enter");
    window.run_until_parked();
    window.update(|window, cx| {
        let section = section.read(cx);
        assert_eq!(
            section.gen_settings.vim_leader,
            GeneralSection::vim_leader_for_index(1)
        );
        assert_eq!(section.input_max_history.read(cx).value(), "321");
        assert!(!section.gen_editing_field);
        assert!(section.dropdown_vim_leader.read(cx).is_focused(window));
    });
}

#[gpui::test]
fn general_dropdown_tab_accepts_and_focuses_the_adjacent_input(cx: &mut TestAppContext) {
    let (section, window) = general_dropdown_test(cx);
    for (pointer_open, key, adjacent) in [
        (false, "tab", GeneralFormRow::DefaultRefreshInterval),
        (true, "shift-tab", GeneralFormRow::AutoSaveInterval),
    ] {
        window.update(|_window, cx| {
            section.update(cx, |section, cx| {
                section.gen_form_cursor =
                    general_row_index(section, GeneralFormRow::DefaultRefreshPolicy);
                section
                    .dropdown_refresh_policy
                    .update(cx, |dropdown, cx| dropdown.set_selected_index(Some(0), cx));
                cx.notify();
            });
        });
        if pointer_open {
            click_general_dropdown(window, "general-refresh-policy");
        } else {
            window.simulate_keystrokes("enter");
        }
        window.simulate_keystrokes(&format!("down {key}"));
        window.run_until_parked();
        window.update(|window, cx| {
            let section = section.read(cx);
            let dropdown = section.dropdown_refresh_policy.read(cx);
            assert_eq!(dropdown.selected(), Some(1));
            assert!(!dropdown.is_open());
            assert_eq!(
                section.gen_form_cursor,
                general_row_index(section, adjacent)
            );
            let input = if pointer_open {
                &section.input_auto_save
            } else {
                &section.input_refresh_interval
            };
            assert!(input.focus_handle(cx).is_focused(window));
        });
    }
}

#[gpui::test]
fn ctrl_h_and_ctrl_l_move_between_navigation_and_section(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    let area = |window: &mut VisualTestContext| window.update(|_, cx| settings.read(cx).focus_area);

    window.simulate_keystrokes("ctrl-l");
    assert!(
        area(window) == SettingsFocus::Content,
        "Ctrl+L enters the section"
    );

    window.simulate_keystrokes("ctrl-h");
    assert!(
        area(window) == SettingsFocus::Sidebar,
        "Ctrl+H returns to the navigation"
    );
}

/// The theme row is a segmented field: Left and Right pick the choice next
/// to the current one and stop at either end.
#[gpui::test]
fn arrows_move_the_choice_of_a_segmented_general_row(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    focus_content(&settings, window);
    assert_eq!(
        general_cursor(&settings, window),
        0,
        "the cursor starts on Theme"
    );

    window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::General(section) => section.clone(),
            _ => unreachable!("the general section is open"),
        };
        section.update(cx, |section, _| {
            section.gen_settings.theme = ThemeSetting::Dark
        });
    });

    window.simulate_keystrokes("left");
    let after_left = general_theme(&settings, window);
    window.simulate_keystrokes("right");
    let after_right = general_theme(&settings, window);

    assert_ne!(after_left, after_right, "Left and Right change the choice");
    assert_eq!(
        general_cursor(&settings, window),
        0,
        "the cursor stays on the row"
    );
}

/// A FormNavigation key reaches the section as its command; the same key
/// arriving without a binding (the user removed it) is ignored.
#[gpui::test]
fn form_navigation_keys_only_move_through_the_keymap(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    focus_content(&settings, window);

    window.simulate_keystrokes("j");
    assert_eq!(general_cursor(&settings, window), 1, "`j` moves down");

    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            let event = KeyDownEvent {
                keystroke: Keystroke::parse("j").expect("valid keystroke"),
                is_held: false,
                prefer_character_input: false,
            };
            settings.handle_key_event(&event, window, cx);
        })
    });
    assert_eq!(
        general_cursor(&settings, window),
        1,
        "an unbound `j` does not move the cursor"
    );
}

/// Execution mode is one stop of the hook form; Left and Right switch it
/// between blocking and detached.
#[gpui::test]
fn arrows_switch_the_hook_execution_mode(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    focus_content(&settings, window);

    let hooks = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.clone(),
        _ => unreachable!("the hooks section is open"),
    });
    window.update(|_, cx| {
        hooks.update(cx, |section, _| {
            section.hook_focus = HookFocus::Form;
            section.hook_form_field = HookFormField::ExecutionMode;
        })
    });

    let mode =
        |window: &mut VisualTestContext| window.update(|_, cx| hooks.read(cx).hook_execution_mode);

    window.simulate_keystrokes("right");
    assert_eq!(mode(window), HookExecutionMode::Detached);

    window.simulate_keystrokes("left");
    assert_eq!(mode(window), HookExecutionMode::Blocking);
}

/// Recording in the keybindings editor captures a key sequence and saves it
/// after a pause; the context editor saves a predicate that parses and keeps
/// one that does not open with its error. Both apply to the live keymap, so
/// the test restores the defaults at the end.
#[gpui::test]
fn the_keybindings_editor_records_sequences_and_edits_predicates(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();
    use datatab_app::keymap::{BindingSlot, ContextId, KeyChord, KeySequence, Modifiers};
    use datatab_ui_base::keymap::{effective_keymap, keymap_overrides};

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    focus_content(&settings, window);

    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    let slot = BindingSlot::new(
        ContextId::Global,
        Command::OpenAuditViewer,
        KeyChord::new("a", Modifiers::primary_shift()),
    );

    window.update(|_, cx| {
        keybindings.update(cx, |section, cx| {
            section.start_recording(slot.clone(), ContextId::Global, cx)
        })
    });
    window.simulate_keystrokes("ctrl-k shift-a");
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();

    let sequence = KeySequence::parse("ctrl+k shift+a").expect("valid sequence");
    assert_eq!(
        keymap_overrides().effective_keys(&slot),
        Some(sequence.clone()),
        "the pause saves the recorded sequence"
    );
    assert_eq!(
        effective_keymap().resolve_sequence(ContextId::Global, &sequence),
        Some(Command::OpenAuditViewer)
    );

    window.update(|window, cx| {
        keybindings.update(cx, |section, cx| {
            section.start_predicate_editing(slot.clone(), window, cx)
        })
    });
    window.run_until_parked();
    // The editor row opens below the drawn rows of the virtual list; opening
    // it scrolls it into view, or its input could not take keys.
    for _ in 0..2 {
        window.update(|window, _| window.refresh());
        window.run_until_parked();
    }

    let set_predicate_text = |text: &str, window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let input = keybindings
                .read(cx)
                .predicate_editing
                .as_ref()
                .expect("the context editor is open")
                .input
                .clone();
            input.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            });
        });
    };

    set_predicate_text("Editor &&", window);
    window.simulate_keystrokes("enter");
    assert!(
        window.update(|_, cx| {
            keybindings
                .read(cx)
                .predicate_editing
                .as_ref()
                .is_some_and(|editing| editing.error.is_some())
        }),
        "an invalid predicate keeps the editor open with its error"
    );

    set_predicate_text("Editor && vim_mode == normal", window);
    window.simulate_keystrokes("enter");
    assert_eq!(
        keymap_overrides().custom_predicate(&slot),
        Some("Editor && vim_mode == normal"),
        "a valid predicate is saved"
    );

    window.update(|_, cx| keybindings.update(cx, |section, cx| section.reset_all(cx)));
    assert!(keymap_overrides().is_empty(), "the defaults are back");
}

fn proxies_focus(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
) -> super::proxies_section::ProxyFocus {
    window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Proxies(section) => section.read(cx).proxy_focus,
        _ => unreachable!("the proxies section is open"),
    })
}

/// The section keys (`n` new, `d` delete, `i` import) are keymap commands of
/// the Settings context: `n` opens a new profile form, the same key arriving
/// without its binding does nothing, and a rebound key takes over.
#[gpui::test]
fn section_keys_run_through_the_keymap_and_follow_a_rebind(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();
    use super::proxies_section::ProxyFocus;
    use datatab_app::keymap::{BindingSlot, ContextId, KeyChord, KeySequence, Modifiers};
    use datatab_ui_base::keymap::{apply_keymap_overrides, keymap_overrides};

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    focus_content(&settings, window);
    assert_eq!(proxies_focus(&settings, window), ProxyFocus::ProfileList);

    window.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            let event = KeyDownEvent {
                keystroke: Keystroke::parse("n").expect("valid keystroke"),
                is_held: false,
                prefer_character_input: false,
            };
            settings.handle_key_event(&event, window, cx);
        })
    });
    assert_eq!(
        proxies_focus(&settings, window),
        ProxyFocus::ProfileList,
        "an `n` that no binding turned into a command does nothing"
    );

    window.simulate_keystrokes("n");
    assert_eq!(
        proxies_focus(&settings, window),
        ProxyFocus::Form,
        "`n` opens the form of a new proxy"
    );

    window.simulate_keystrokes("escape");
    assert_eq!(proxies_focus(&settings, window), ProxyFocus::ProfileList);

    // The section keys carry their own predicate, and so does their slot.
    let slot = BindingSlot::new(
        ContextId::Settings,
        Command::AddItem,
        KeyChord::new("n", Modifiers::none()),
    )
    .with_predicate("Settings && focus == section && !Input");
    let mut overrides = keymap_overrides();
    overrides.set(slot, Some(KeySequence::parse("a").expect("valid sequence")));
    window.update(|_, cx| apply_keymap_overrides(overrides, cx));
    window.run_until_parked();

    window.simulate_keystrokes("n");
    assert_eq!(
        proxies_focus(&settings, window),
        ProxyFocus::ProfileList,
        "the old key no longer adds a proxy"
    );

    window.simulate_keystrokes("a");
    assert_eq!(
        proxies_focus(&settings, window),
        ProxyFocus::Form,
        "the new key adds one"
    );
}

/// The proxy form state a test reads: focus area, list selection, the proxy
/// loaded in the form, its name field and whether a prompt is waiting.
type ProxyView = (
    super::proxies_section::ProxyFocus,
    Option<usize>,
    Option<uuid::Uuid>,
    String,
    bool,
);

fn proxies_section(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
) -> Entity<super::proxies_section::ProxiesSection> {
    window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Proxies(section) => section.clone(),
        _ => unreachable!("the proxies section is open"),
    })
}

fn proxies_view(
    section: &Entity<super::proxies_section::ProxiesSection>,
    window: &mut VisualTestContext,
) -> ProxyView {
    window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.proxy_focus,
            section.proxy_selected_idx,
            section.editing_proxy_id,
            section.input_proxy_name.read(cx).value().to_string(),
            section.pending_form_load.is_some(),
        )
    })
}

fn add_proxies(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    names: &[&str],
) -> Vec<uuid::Uuid> {
    use datatab_core::{ProxyAuth, ProxyKind, ProxyProfile};

    let ids = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let ids: Vec<_> = names
                .iter()
                .map(|name| {
                    let id = uuid::Uuid::new_v4();
                    settings.app_state.update(cx, |state, _| {
                        state.add_proxy(ProxyProfile {
                            id,
                            name: name.to_string(),
                            kind: ProxyKind::Http,
                            host: format!("{name}.example.com"),
                            port: 8080,
                            auth: ProxyAuth::None,
                            no_proxy: None,
                            enabled: true,
                            save_secret: false,
                        });
                    });
                    id
                })
                .collect();
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(datatab_ui_base::AppStateChanged));
            ids
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    ids
}

/// Leaves the section in the list with an unsaved edit on the first proxy:
/// select it, open its form, change the name, then Escape twice (the first
/// leaves the field but keeps the form, the second leaves the form).
fn leave_unsaved_proxy_edit(
    settings: &Entity<SettingsCoordinator>,
    section: &Entity<super::proxies_section::ProxiesSection>,
    window: &mut VisualTestContext,
) {
    focus_content(settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_proxy_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        })
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.run_until_parked();
}

/// A list key that loads another proxy asks first when the form has an
/// unsaved edit: Cancel keeps the edit and the selection, Discard moves on.
#[gpui::test]
fn a_proxy_list_move_asks_before_discarding_form_edits(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let ids = add_proxies(&settings, window, &["alpha", "beta"]);
    let section = proxies_section(&settings, window);
    leave_unsaved_proxy_edit(&settings, &section, window);

    window.simulate_keystrokes("j");
    let (focus, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(pending, "moving to another proxy asks before discarding");
    assert_eq!(focus, ProxyFocus::ProfileList);
    assert_eq!(selected, Some(0), "the selection does not move");
    assert_eq!(editing, Some(ids[0]), "the edited proxy stays loaded");
    assert_eq!(name, "alpha edited", "the edit is still there");
    assert!(
        window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_some()),
        "the discard prompt is shown"
    );

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(!pending);
    assert_eq!(selected, Some(0), "Cancel keeps the selection");
    assert_eq!(editing, Some(ids[0]), "Cancel keeps the edit loaded");
    assert_eq!(name, "alpha edited", "Cancel keeps the edit");

    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (focus, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(!pending);
    assert_eq!(focus, ProxyFocus::ProfileList);
    assert_eq!(selected, Some(1), "Discard moves on");
    assert_eq!(editing, Some(ids[1]), "Discard loads the next proxy");
    assert_eq!(name, "beta");
    assert!(
        !window.update(|_, cx| section.read(cx).has_unsaved_proxy_changes(cx)),
        "the loaded proxy is clean"
    );
}

/// `n` and `g` take the same path: each asks before it drops an unsaved
/// edit, and Cancel keeps the edit.
#[gpui::test]
fn proxy_list_new_and_first_keys_ask_before_discarding(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let ids = add_proxies(&settings, window, &["alpha", "beta"]);
    let section = proxies_section(&settings, window);
    leave_unsaved_proxy_edit(&settings, &section, window);

    for key in ["n", "g"] {
        window.simulate_keystrokes(key);
        let (_, selected, editing, name, pending) = proxies_view(&section, window);
        assert!(pending, "`{key}` asks before discarding");
        assert_eq!(selected, Some(0), "`{key}` does not move the selection");
        assert_eq!(editing, Some(ids[0]), "`{key}` keeps the edit loaded");
        assert_eq!(name, "alpha edited", "`{key}` keeps the edit");

        window.update(|_, cx| {
            section.update(cx, |section, cx| section.cancel_discard_changes(cx));
        });
    }

    let beta_row: &'static str = Box::leak(format!("proxy-item-{}", ids[1]).into_boxed_str());
    click_named(window, beta_row);
    let (_, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(pending, "a row click asks before discarding");
    assert_eq!(
        selected,
        Some(0),
        "the row click does not move the selection"
    );
    assert_eq!(editing, Some(ids[0]), "the row click keeps the edit loaded");
    assert_eq!(name, "alpha edited", "the row click keeps the edit");
    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });

    click_named(window, "new-proxy");
    let (_, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(pending, "New asks before discarding");
    assert_eq!(selected, Some(0), "New does not move the selection");
    assert_eq!(editing, Some(ids[0]), "New keeps the edit loaded");
    assert_eq!(name, "alpha edited", "New keeps the edit");
    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });

    window.simulate_keystrokes("g");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (focus, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(!pending);
    assert_eq!(focus, ProxyFocus::ProfileList);
    assert_eq!(selected, None, "`g` clears the selection in the list");
    assert_eq!(editing, None);
    assert_eq!(name, "");

    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_proxy_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        })
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("n");
    let (_, _, _, _, pending) = proxies_view(&section, window);
    assert!(pending, "`n` asks before discarding");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (focus, selected, editing, name, _) = proxies_view(&section, window);
    assert_eq!(focus, ProxyFocus::Form, "`n` opens a new proxy form");
    assert_eq!(selected, None);
    assert_eq!(editing, None);
    assert_eq!(name, "");
}

/// `G` arrives as `g` with Shift, so it takes the same path as the other
/// moves: it asks before it drops an unsaved edit, and Cancel keeps the edit
/// and the selection. Discarding it loads the last proxy (#707, #590).
#[gpui::test]
fn shift_g_moves_the_proxy_list_to_its_last_proxy(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let ids = add_proxies(&settings, window, &["alpha", "beta", "gamma"]);
    let section = proxies_section(&settings, window);
    leave_unsaved_proxy_edit(&settings, &section, window);

    window.simulate_keystrokes("shift-g");
    let (focus, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(pending, "`G` asks before discarding the edit");
    assert_eq!(focus, ProxyFocus::ProfileList);
    assert_eq!(selected, Some(0), "`G` does not move the selection yet");
    assert_eq!(editing, Some(ids[0]), "`G` keeps the edit loaded");
    assert_eq!(name, "alpha edited", "`G` keeps the edit");
    assert!(
        window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_some()),
        "the discard prompt is shown"
    );

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(!pending);
    assert_eq!(selected, Some(0), "Cancel keeps the selection");
    assert_eq!(editing, Some(ids[0]), "Cancel keeps the edit loaded");
    assert_eq!(name, "alpha edited", "Cancel keeps the edit");

    window.simulate_keystrokes("shift-g");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (focus, selected, editing, name, pending) = proxies_view(&section, window);
    assert!(!pending);
    assert_eq!(focus, ProxyFocus::ProfileList);
    assert_eq!(selected, Some(2), "`G` selects the last proxy");
    assert_eq!(editing, Some(ids[2]), "`G` loads the last proxy");
    assert_eq!(name, "gamma");
}

fn add_ssh_tunnels(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    names: &[&str],
) -> Vec<uuid::Uuid> {
    let ids = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let ids: Vec<_> = names
                .iter()
                .map(|name| {
                    let id = uuid::Uuid::new_v4();
                    settings.app_state.update(cx, |state, _| {
                        state.add_ssh_tunnel(datatab_core::SshTunnelProfile {
                            id,
                            name: name.to_string(),
                            config: datatab_core::SshTunnelConfig {
                                host: format!("{name}.example.com"),
                                port: 22,
                                user: "deploy".to_string(),
                                auth_method: datatab_core::SshAuthMethod::PrivateKey {
                                    key_path: None,
                                },
                                ssh_config_host: None,
                            },
                            save_secret: true,
                        });
                    });
                    id
                })
                .collect();
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(datatab_ui_base::AppStateChanged));
            ids
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    ids
}

/// The SSH tunnel list had the same loss: a list key loads another tunnel
/// over an unsaved edit without asking. It now asks, and Cancel keeps it.
#[gpui::test]
fn an_ssh_tunnel_list_move_asks_before_discarding_form_edits(cx: &mut TestAppContext) {
    use super::ssh_tunnels_section::SshFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    let ids = add_ssh_tunnels(&settings, window, &["alpha", "beta"]);

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::SshTunnels(section) => section.clone(),
        _ => unreachable!("the SSH tunnel section is open"),
    });

    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_tunnel_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        })
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let view = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.ssh_focus,
                section.ssh_selected_idx,
                section.editing_tunnel_id,
                section.input_tunnel_name.read(cx).value().to_string(),
                section.pending_form_load.is_some(),
            )
        })
    };

    window.simulate_keystrokes("j");
    let (focus, selected, editing, name, pending) = view(window);
    assert!(pending, "moving to another tunnel asks before discarding");
    assert_eq!(focus, SshFocus::ProfileList);
    assert_eq!(selected, Some(0), "the selection does not move");
    assert_eq!(editing, Some(ids[0]), "the edited tunnel stays loaded");
    assert_eq!(name, "alpha edited", "the edit is still there");
    assert!(
        window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_some()),
        "the discard prompt is shown"
    );

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, name, pending) = view(window);
    assert!(!pending);
    assert_eq!(selected, Some(0), "Cancel keeps the selection");
    assert_eq!(editing, Some(ids[0]), "Cancel keeps the edit loaded");
    assert_eq!(name, "alpha edited", "Cancel keeps the edit");

    let beta_row: &'static str = Box::leak(format!("ssh-tunnel-item-{}", ids[1]).into_boxed_str());
    click_named(window, beta_row);
    let (_, selected, editing, name, pending) = view(window);
    assert!(pending, "a row click asks before discarding");
    assert_eq!(
        selected,
        Some(0),
        "the row click does not move the selection"
    );
    assert_eq!(editing, Some(ids[0]), "the row click keeps the edit loaded");
    assert_eq!(name, "alpha edited", "the row click keeps the edit");
    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });

    click_named(window, "new-ssh-tunnel");
    let (_, selected, editing, name, pending) = view(window);
    assert!(pending, "New asks before discarding");
    assert_eq!(selected, Some(0), "New does not move the selection");
    assert_eq!(editing, Some(ids[0]), "New keeps the edit loaded");
    assert_eq!(name, "alpha edited", "New keeps the edit");
    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });

    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (_, selected, editing, name, pending) = view(window);
    assert!(!pending);
    assert_eq!(selected, Some(1), "Discard moves on");
    assert_eq!(editing, Some(ids[1]), "Discard loads the next tunnel");
    assert_eq!(name, "beta");
}

/// `G` in the SSH tunnel list: the key arrives as `g` with Shift, asks before
/// it drops an unsaved edit, and Discard loads the last tunnel (#707, #590).
#[gpui::test]
fn shift_g_moves_the_ssh_tunnel_list_to_its_last_tunnel(cx: &mut TestAppContext) {
    use super::ssh_tunnels_section::SshFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    let ids = add_ssh_tunnels(&settings, window, &["alpha", "beta", "gamma"]);

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::SshTunnels(section) => section.clone(),
        _ => unreachable!("the SSH tunnel section is open"),
    });

    let view = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.ssh_focus,
                section.ssh_selected_idx,
                section.editing_tunnel_id,
                section.input_tunnel_name.read(cx).value().to_string(),
                section.pending_form_load.is_some(),
            )
        })
    };

    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_tunnel_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        })
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    window.simulate_keystrokes("shift-g");
    let (focus, selected, editing, name, pending) = view(window);
    assert!(pending, "`G` asks before discarding the edit");
    assert_eq!(focus, SshFocus::ProfileList);
    assert_eq!(selected, Some(0), "`G` does not move the selection yet");
    assert_eq!(editing, Some(ids[0]), "`G` keeps the edit loaded");
    assert_eq!(name, "alpha edited", "`G` keeps the edit");

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, name, pending) = view(window);
    assert!(!pending);
    assert_eq!(selected, Some(0), "Cancel keeps the selection");
    assert_eq!(editing, Some(ids[0]), "Cancel keeps the edit loaded");
    assert_eq!(name, "alpha edited", "Cancel keeps the edit");

    window.simulate_keystrokes("shift-g");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        });
    });
    let (focus, selected, editing, name, pending) = view(window);
    assert!(!pending);
    assert_eq!(focus, SshFocus::ProfileList);
    assert_eq!(selected, Some(2), "`G` selects the last tunnel");
    assert_eq!(editing, Some(ids[2]), "`G` loads the last tunnel");
    assert_eq!(name, "gamma");
}

/// `G` arrives as `g` with Shift, so the form panes take it the way the two
/// lists already do (#707). It moves the page's form cursor to its last
/// field on General, Audit, the proxy form and the SSH tunnel form.
#[gpui::test]
fn shift_g_moves_the_settings_forms_to_their_last_field(cx: &mut TestAppContext) {
    use super::form_section::FormSection;

    // General: the form is the whole page.
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    focus_content(&settings, window);
    let last_row = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::General(section) => section.read(cx).gen_form_rows().len() - 1,
        _ => unreachable!("the general section is open"),
    });
    window.simulate_keystrokes("shift-g");
    assert_eq!(
        general_cursor(&settings, window),
        last_row,
        "`G` moves the General form to its last field"
    );

    // Audit.
    let (settings, window) = open_settings(cx, SettingsSectionId::Audit);
    focus_content(&settings, window);
    window.simulate_keystrokes("shift-g");
    let cursor = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Audit(section) => section.read(cx).audit_form_cursor,
        _ => unreachable!("the audit section is open"),
    });
    assert_eq!(
        cursor, 11,
        "`G` moves the 12-row Audit form to its last field"
    );

    // The proxy form.
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = proxies_section(&settings, window);
    let last_field = window.update(|_, cx| {
        FormSection::form_rows(section.read(cx))
            .last()
            .and_then(|row| row.last().copied())
    });
    window.simulate_keystrokes("shift-g");
    let field = window.update(|_, cx| section.read(cx).proxy_form_field);
    assert_eq!(
        Some(field),
        last_field,
        "`G` moves the proxy form to its last field"
    );

    // The SSH tunnel form.
    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::SshTunnels(section) => section.clone(),
        _ => unreachable!("the SSH tunnel section is open"),
    });
    let last_field = window.update(|_, cx| {
        FormSection::form_rows(section.read(cx))
            .last()
            .and_then(|row| row.last().copied())
    });
    window.simulate_keystrokes("shift-g");
    let field = window.update(|_, cx| section.read(cx).ssh_form_field);
    assert_eq!(
        Some(field),
        last_field,
        "`G` moves the SSH tunnel form to its last field"
    );
}

/// Tab on the last field of the proxy form wraps to the first: the form uses
/// the shared navigation's ring, so the end of the form is not a dead stop
/// (#599).
#[gpui::test]
fn proxy_form_tab_on_the_last_field_wraps_to_the_first(cx: &mut TestAppContext) {
    use super::proxies_section::{ProxyFocus, ProxyFormField};

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = proxies_section(&settings, window);
    let field =
        |window: &mut VisualTestContext| window.update(|_, cx| section.read(cx).proxy_form_field);

    assert_eq!(
        window.update(|_, cx| section.read(cx).proxy_focus),
        ProxyFocus::Form,
        "`n` opens the proxy form"
    );
    let last = window.update(|_, cx| {
        FormSection::form_rows(section.read(cx))
            .last()
            .and_then(|row| row.last().copied())
            .expect("the proxy form has a last field")
    });

    window.simulate_keystrokes("shift-g");
    assert_eq!(field(window), last, "`G` reaches the last proxy field");

    window.simulate_keystrokes("tab");
    assert_eq!(
        field(window),
        ProxyFormField::Name,
        "Tab on the last proxy field wraps to the first"
    );
}

/// Shift+Tab on the first field of the proxy form wraps to the last (#599).
#[gpui::test]
fn proxy_form_shift_tab_on_the_first_field_wraps_to_the_last(cx: &mut TestAppContext) {
    use super::proxies_section::{ProxyFocus, ProxyFormField};

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = proxies_section(&settings, window);

    assert_eq!(
        window.update(|_, cx| section.read(cx).proxy_focus),
        ProxyFocus::Form,
        "`n` opens the proxy form"
    );
    assert_eq!(
        window.update(|_, cx| section.read(cx).proxy_form_field),
        ProxyFormField::Name,
        "`n` puts the cursor on the first proxy field"
    );
    let last = window.update(|_, cx| {
        FormSection::form_rows(section.read(cx))
            .last()
            .and_then(|row| row.last().copied())
            .expect("the proxy form has a last field")
    });

    window.simulate_keystrokes("shift-tab");
    assert_eq!(
        window.update(|_, cx| section.read(cx).proxy_form_field),
        last,
        "Shift+Tab on the first proxy field wraps to the last"
    );
}

/// The Services form keeps its own row/column cursor, and Tab on its last
/// field wraps to the first like every other page (#599).
#[gpui::test]
fn service_form_tab_on_the_last_field_wraps_to_the_first(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    let cursor = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (section.svc_form_cursor, section.svc_env_col)
        })
    };

    assert_eq!(
        window.update(|_, cx| section.read(cx).svc_focus),
        ServiceFocus::Form,
        "`n` opens the service form"
    );
    let last_index = window.update(|_, cx| section.read(cx).svc_form_rows().len() - 1);
    let first_row = window.update(|_, cx| section.read(cx).current_form_row());

    window.simulate_keystrokes("shift-g");
    assert_eq!(
        cursor(window),
        (last_index, 0),
        "`G` reaches the last service field"
    );

    window.simulate_keystrokes("tab");
    assert_eq!(
        cursor(window),
        (0, 0),
        "Tab on the last service field wraps to the first"
    );
    assert_eq!(
        window.update(|_, cx| section.read(cx).current_form_row()),
        first_row,
        "the first service field has the cursor"
    );
}

/// Shift+Tab on the first field of the Services form wraps to the last (#599).
#[gpui::test]
fn service_form_shift_tab_on_the_first_field_wraps_to_the_last(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    let cursor = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (section.svc_form_cursor, section.svc_env_col)
        })
    };

    assert_eq!(
        window.update(|_, cx| section.read(cx).svc_focus),
        ServiceFocus::Form,
        "`n` opens the service form"
    );
    assert_eq!(
        cursor(window),
        (0, 0),
        "`n` puts the cursor on the first service field"
    );
    let last_index = window.update(|_, cx| section.read(cx).svc_form_rows().len() - 1);

    window.simulate_keystrokes("shift-tab");
    assert_eq!(
        cursor(window),
        (last_index, 0),
        "Shift+Tab on the first service field wraps to the last"
    );
}

/// The MCP pages offer `G` too: the client form moves to its last field.
#[cfg(feature = "mcp")]
#[gpui::test]
fn shift_g_moves_the_mcp_form_to_its_last_field(cx: &mut TestAppContext) {
    use super::form_section::FormSection;
    use super::mcp_section::McpFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    assert_eq!(
        window.update(|_, cx| FormSection::focus_area(section.read(cx))),
        McpFocus::Form,
        "`n` opens the client form"
    );

    let last_field = window.update(|_, cx| {
        FormSection::form_rows(section.read(cx))
            .last()
            .and_then(|row| row.last().copied())
    });
    window.simulate_keystrokes("shift-g");
    let field = window.update(|_, cx| FormSection::form_field(section.read(cx)));
    assert_eq!(
        Some(field),
        last_field,
        "`G` moves the MCP client form to its last field"
    );
}

/// One Escape from a proxy field leaves editing but keeps the form: the page
/// gets the keyboard back from the field, the typed text stays and the list
/// selection does not move. Escape must not throw the typed work away (#758).
#[gpui::test]
fn escape_from_a_proxy_field_keeps_the_form_and_the_typed_text(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    add_proxies(&settings, window, &["alpha", "beta"]);
    let section = proxies_section(&settings, window);
    let view = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.proxy_focus,
                section.proxy_selected_idx,
                section.proxy_editing_field,
                section.input_proxy_name.read(cx).value().to_string(),
            )
        })
    };
    let page_has_the_keyboard = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            settings.read(cx).focus_handle.is_focused(window)
                && !section
                    .read(cx)
                    .input_proxy_name
                    .focus_handle(cx)
                    .is_focused(window)
        })
    };

    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.simulate_keystrokes("enter");
    let (focus, selected, editing, _) = view(window);
    assert_eq!(focus, ProxyFocus::Form, "the form is open");
    assert!(editing, "the name field has the keyboard");
    assert_eq!(selected, Some(0), "the first proxy is selected");

    window.simulate_keystrokes("t y p e d");
    window.run_until_parked();
    let (_, _, _, typed) = view(window);
    assert!(
        typed.ends_with("typed"),
        "the letters are typed into the field: was {typed:?}"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, name) = view(window);
    assert_eq!(focus, ProxyFocus::Form, "Escape keeps the form focus");
    assert!(!editing, "Escape leaves editing");
    assert!(
        page_has_the_keyboard(window),
        "the page, not the field, has the keyboard"
    );
    assert_eq!(name, typed, "Escape keeps the typed text");
    assert_eq!(selected, Some(0), "Escape does not move the list selection");

    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let (focus, selected, editing, name) = view(window);
    assert_eq!(focus, ProxyFocus::Form, "Enter keeps the form focus");
    assert!(editing, "Enter opens the same field again");
    assert_eq!(name, typed, "Enter on the same field keeps the text");
    assert_eq!(selected, Some(0), "Enter does not move the list selection");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("j");
    window.run_until_parked();
    let (_, selected, editing, name) = view(window);
    assert_eq!(
        selected,
        Some(0),
        "a form key after Escape does not move the list selection"
    );
    assert!(!editing, "the form stays in keyboard mode");
    assert_eq!(name, typed, "the typed text is still in the field");
}

/// The same on the SSH tunnel page, which shares the form code.
#[gpui::test]
fn escape_from_an_ssh_tunnel_field_keeps_the_form_and_the_typed_text(cx: &mut TestAppContext) {
    use super::ssh_tunnels_section::SshFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    add_ssh_tunnels(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::SshTunnels(section) => section.clone(),
        _ => unreachable!("the SSH tunnel section is open"),
    });
    let view = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.ssh_focus,
                section.ssh_selected_idx,
                section.ssh_editing_field,
                section.input_tunnel_name.read(cx).value().to_string(),
            )
        })
    };
    let page_has_the_keyboard = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            settings.read(cx).focus_handle.is_focused(window)
                && !section
                    .read(cx)
                    .input_tunnel_name
                    .focus_handle(cx)
                    .is_focused(window)
        })
    };

    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.simulate_keystrokes("enter");
    let (focus, selected, editing, _) = view(window);
    assert_eq!(focus, SshFocus::Form, "the form is open");
    assert!(editing, "the name field has the keyboard");
    assert_eq!(selected, Some(0), "the first tunnel is selected");

    window.simulate_keystrokes("t y p e d");
    window.run_until_parked();
    let (_, _, _, typed) = view(window);
    assert!(
        typed.ends_with("typed"),
        "the letters are typed into the field: was {typed:?}"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, name) = view(window);
    assert_eq!(focus, SshFocus::Form, "Escape keeps the form focus");
    assert!(!editing, "Escape leaves editing");
    assert!(
        page_has_the_keyboard(window),
        "the page, not the field, has the keyboard"
    );
    assert_eq!(name, typed, "Escape keeps the typed text");
    assert_eq!(selected, Some(0), "Escape does not move the list selection");

    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let (focus, selected, editing, name) = view(window);
    assert_eq!(focus, SshFocus::Form, "Enter keeps the form focus");
    assert!(editing, "Enter opens the same field again");
    assert_eq!(name, typed, "Enter on the same field keeps the text");
    assert_eq!(selected, Some(0), "Enter does not move the list selection");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("j");
    window.run_until_parked();
    let (_, selected, editing, name) = view(window);
    assert_eq!(
        selected,
        Some(0),
        "a form key after Escape does not move the list selection: was {selected:?}"
    );
    assert!(!editing, "the form stays in keyboard mode");
    assert_eq!(name, typed, "the typed text is still in the field");
}

/// Escape from a Services field keeps its form and text too, and the page
/// gets the keyboard back from the field.
#[gpui::test]
fn escape_from_a_service_field_keeps_the_form_and_the_typed_text(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    focus_content(&settings, window);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            for name in ["alpha", "beta"] {
                section.svc_services.push(datatab_core::ServiceConfig {
                    socket_id: format!("{name}.sock"),
                    enabled: true,
                    command: Some("datatab-driver-host".to_string()),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    startup_timeout_ms: None,
                    kind: datatab_core::RpcServiceKind::Driver,
                    api_contract: None,
                });
            }
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    let view = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.svc_focus,
                section.svc_selected_idx,
                section.svc_editing_field,
                section.input_socket_id.read(cx).value().to_string(),
            )
        })
    };
    let page_has_the_keyboard = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            settings.read(cx).focus_handle.is_focused(window)
                && !section
                    .read(cx)
                    .input_socket_id
                    .focus_handle(cx)
                    .is_focused(window)
        })
    };

    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.simulate_keystrokes("enter");
    let (focus, selected, editing, _) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "the form is open");
    assert!(editing, "the socket id field has the keyboard");
    assert_eq!(selected, Some(0), "the first service is selected");

    window.simulate_keystrokes("t y p e d");
    window.run_until_parked();
    let (_, _, _, typed) = view(window);
    assert!(
        typed.ends_with("typed"),
        "the letters are typed into the field: was {typed:?}"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, value) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "Escape keeps the form focus");
    assert!(!editing, "Escape leaves editing");
    assert!(
        page_has_the_keyboard(window),
        "the page, not the field, has the keyboard"
    );
    assert_eq!(value, typed, "Escape keeps the typed text");
    assert_eq!(selected, Some(0), "Escape does not move the list selection");

    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let (focus, selected, editing, value) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "Enter keeps the form focus");
    assert!(editing, "Enter opens the same field again");
    assert_eq!(value, typed, "Enter on the same field keeps the text");
    assert_eq!(selected, Some(0), "Enter does not move the list selection");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("j");
    window.run_until_parked();
    let (_, selected, editing, value) = view(window);
    assert_eq!(
        selected,
        Some(0),
        "a form key after Escape does not move the list selection"
    );
    assert!(!editing, "the form stays in keyboard mode");
    assert_eq!(value, typed, "the typed text is still in the field");
}

fn add_services(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    names: &[&str],
) {
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            section.svc_services = names
                .iter()
                .map(|name| datatab_core::ServiceConfig {
                    socket_id: format!("{name}.sock"),
                    enabled: true,
                    command: Some("datatab-driver-host".to_string()),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    startup_timeout_ms: None,
                    kind: datatab_core::RpcServiceKind::Driver,
                    api_contract: None,
                })
                .collect();
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
}

/// Selects the first service, leaves its form with an unsaved socket id, and
/// gives the list the keyboard. Since #758 one Escape only leaves the field;
/// the second leaves the form.
fn leave_unsaved_service_edit(
    settings: &Entity<SettingsCoordinator>,
    section: &Entity<super::services_section::ServicesSection>,
    window: &mut VisualTestContext,
) {
    focus_content(settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_socket_id
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        });
    });
    window.simulate_keystrokes("escape");
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let focus = window.update(|_, cx| section.read(cx).svc_focus);
    assert_eq!(
        focus,
        super::services_section::ServiceFocus::List,
        "the helper leaves the list with the keyboard"
    );
}

/// A service list move over an unsaved form asks first: it keeps the
/// selection, the loaded service and its text until the question is answered.
#[gpui::test]
fn a_service_list_move_asks_before_discarding_form_edits(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    add_services(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    leave_unsaved_service_edit(&settings, &section, window);

    window.simulate_keystrokes("j");

    let (focus, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.svc_focus,
            section.svc_selected_idx,
            section.editing_svc_idx,
            section.input_socket_id.read(cx).value().to_string(),
        )
    });
    assert_eq!(focus, ServiceFocus::List);
    assert_eq!(selected, Some(0), "the selection does not move yet");
    assert_eq!(editing, Some(0), "the edited service stays loaded");
    assert_eq!(value, "alpha edited", "the edit is still there");
    assert!(
        window.update(|_, cx| section.read(cx).confirmation(&section).is_some()),
        "the discard prompt is shown"
    );

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.svc_focus,
            section.svc_selected_idx,
            section.editing_svc_idx,
            section.input_socket_id.read(cx).value().to_string(),
        )
    });
    assert_eq!(selected, Some(0), "Cancel keeps the selection");
    assert_eq!(editing, Some(0), "Cancel keeps the edit loaded");
    assert_eq!(value, "alpha edited", "Cancel keeps the edit");

    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        })
    });
    let (_, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.svc_focus,
            section.svc_selected_idx,
            section.editing_svc_idx,
            section.input_socket_id.read(cx).value().to_string(),
        )
    });
    assert_eq!(selected, Some(1), "Discard moves on");
    assert_eq!(editing, Some(1), "Discard loads the next service");
    assert_eq!(value, "beta.sock");
    assert!(
        !window.update(|_, cx| section.read(cx).has_unsaved_svc_changes(cx)),
        "the loaded service is clean"
    );
}

/// Every service list key and the list buttons ask the same question before
/// they drop an unsaved form edit, and Cancel keeps the edit each time.
#[gpui::test]
fn service_list_keys_and_buttons_ask_before_discarding(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    add_services(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    leave_unsaved_service_edit(&settings, &section, window);

    let assert_edit_intact = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let view = section.read(cx);
            assert_eq!(
                view.svc_selected_idx,
                Some(0),
                "the selection does not move"
            );
            assert_eq!(
                view.editing_svc_idx,
                Some(0),
                "the edited service stays loaded"
            );
            assert_eq!(
                view.input_socket_id.read(cx).value(),
                "alpha edited",
                "the edit is still there"
            );
            assert!(
                view.confirmation(&section).is_some(),
                "the discard prompt is shown"
            );
        });
    };

    let cancel = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            section.update(cx, |section, cx| section.cancel_discard_changes(cx));
        });
    };

    for key in ["j", "k", "down", "up", "g", "shift-g", "n"] {
        window.simulate_keystrokes(key);
        assert_edit_intact(window);
        cancel(window);
    }

    click_named(window, "svc-item-1");
    assert_edit_intact(window);
    cancel(window);

    click_named(window, "new-service");
    assert_edit_intact(window);
    cancel(window);

    assert_eq!(
        window.update(|_, cx| section.read(cx).svc_focus),
        ServiceFocus::List,
        "Cancel leaves the list with the keyboard"
    );
}

fn add_hooks(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    names: &[&str],
) {
    use datatab_app::config_loader::EditableGlobalHook;
    use datatab_core::{ConnectionHook, HookFailureMode, HookKind};
    use std::collections::HashMap;

    let definitions: HashMap<String, EditableGlobalHook> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                name.to_string(),
                EditableGlobalHook {
                    id: Some(format!("hook-{index}")),
                    hook: ConnectionHook {
                        enabled: true,
                        kind: HookKind::Command {
                            command: format!("{name}-cmd"),
                            args: Vec::new(),
                        },
                        cwd: None,
                        env: HashMap::new(),
                        inherit_env: true,
                        env_denylist: Vec::new(),
                        timeout_ms: None,
                        execution_mode: HookExecutionMode::Blocking,
                        ready_signal: None,
                        on_failure: HookFailureMode::Warn,
                    },
                },
            )
        })
        .collect();

    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            settings.app_state.update(cx, |state, cx| {
                state.set_hook_definitions(definitions);
                cx.emit(datatab_ui_base::AppStateChanged);
            });
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
}

/// Selects the first hook, leaves its form with an unsaved command, and gives
/// the list the keyboard. The form is entered without focusing a field, so one
/// Escape leaves the form.
fn leave_unsaved_hook_edit(
    settings: &Entity<SettingsCoordinator>,
    section: &Entity<super::hooks_section::HooksSection>,
    window: &mut VisualTestContext,
) {
    focus_content(settings, window);
    window.simulate_keystrokes("g");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_hook_command
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        });
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let focus = window.update(|_, cx| section.read(cx).hook_focus);
    assert_eq!(
        focus,
        super::hooks_section::HookFocus::List,
        "the helper leaves the list with the keyboard"
    );
}

/// The hooks page had the same loss: a list key reloads the form over an
/// unsaved edit without asking. It now asks and keeps the edit until the
/// question is answered.
#[gpui::test]
fn a_hook_list_move_asks_before_discarding_form_edits(cx: &mut TestAppContext) {
    use super::hooks_section::HookFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    add_hooks(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.clone(),
        _ => unreachable!("the hooks section is open"),
    });
    leave_unsaved_hook_edit(&settings, &section, window);

    window.simulate_keystrokes("j");

    let (focus, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.hook_focus,
            section.hook_selected_id.clone(),
            section.editing_hook_id.clone(),
            section.input_hook_command.read(cx).value().to_string(),
        )
    });
    assert_eq!(focus, HookFocus::List);
    assert_eq!(
        selected.as_deref(),
        Some("alpha"),
        "the selection does not move yet"
    );
    assert_eq!(
        editing.as_deref(),
        Some("alpha"),
        "the edited hook stays loaded"
    );
    assert_eq!(value, "alpha edited", "the edit is still there");
    assert!(
        window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_some()),
        "the discard prompt is shown"
    );

    window.update(|_, cx| {
        section.update(cx, |section, cx| section.cancel_discard_changes(cx));
    });
    let (_, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.hook_focus,
            section.hook_selected_id.clone(),
            section.editing_hook_id.clone(),
            section.input_hook_command.read(cx).value().to_string(),
        )
    });
    assert_eq!(
        selected.as_deref(),
        Some("alpha"),
        "Cancel keeps the selection"
    );
    assert_eq!(
        editing.as_deref(),
        Some("alpha"),
        "Cancel keeps the edit loaded"
    );
    assert_eq!(value, "alpha edited", "Cancel keeps the edit");

    window.simulate_keystrokes("j");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.confirm_discard_changes(window, cx)
        })
    });
    let (_, selected, editing, value) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.hook_focus,
            section.hook_selected_id.clone(),
            section.editing_hook_id.clone(),
            section.input_hook_command.read(cx).value().to_string(),
        )
    });
    assert_eq!(selected.as_deref(), Some("beta"), "Discard moves on");
    assert_eq!(
        editing.as_deref(),
        Some("beta"),
        "Discard loads the next hook"
    );
    assert_eq!(value, "beta-cmd");
    assert!(
        !window.update(|_, cx| section.read(cx).has_unsaved_hook_changes(cx)),
        "the loaded hook is clean"
    );
}

/// Every hook list key and the list buttons ask the same question before they
/// drop an unsaved form edit, and Cancel keeps the edit each time.
#[gpui::test]
fn hook_list_keys_and_buttons_ask_before_discarding(cx: &mut TestAppContext) {
    use super::hooks_section::HookFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    add_hooks(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.clone(),
        _ => unreachable!("the hooks section is open"),
    });
    leave_unsaved_hook_edit(&settings, &section, window);

    let assert_edit_intact = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            let view = section.read(cx);
            assert_eq!(
                view.hook_selected_id.as_deref(),
                Some("alpha"),
                "the selection does not move"
            );
            assert_eq!(
                view.editing_hook_id.as_deref(),
                Some("alpha"),
                "the edited hook stays loaded"
            );
            assert_eq!(
                view.input_hook_command.read(cx).value(),
                "alpha edited",
                "the edit is still there"
            );
        });
    };

    let assert_prompt = |window: &mut VisualTestContext| {
        assert!(
            window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_some()),
            "the discard prompt is shown"
        );
    };

    let assert_no_prompt = |window: &mut VisualTestContext| {
        assert!(
            window.update(|_, cx| section.read(cx).confirmation(&section, cx).is_none()),
            "a key that stays on the loaded hook asks nothing"
        );
    };

    let cancel = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            section.update(cx, |section, cx| section.cancel_discard_changes(cx));
        });
    };

    // These keys reach another hook or the new form, so they ask first.
    for key in ["j", "down", "shift-g", "n"] {
        window.simulate_keystrokes(key);
        assert_edit_intact(window);
        assert_prompt(window);
        cancel(window);
    }

    // These stay on the hook already loaded: nothing is discarded, so there is
    // no question and the edit stays (#759).
    for key in ["k", "up", "g"] {
        window.simulate_keystrokes(key);
        assert_edit_intact(window);
        assert_no_prompt(window);
    }

    click_named(window, "hook-item-beta");
    assert_edit_intact(window);
    assert_prompt(window);
    cancel(window);

    click_named(window, "new-hook");
    assert_edit_intact(window);
    assert_prompt(window);
    cancel(window);

    assert_eq!(
        window.update(|_, cx| section.read(cx).hook_focus),
        HookFocus::List,
        "cancelling the row and New clicks leaves the list with the keyboard"
    );
}

/// Entering the form of the proxy that is already loaded keeps the typed text:
/// it neither reloads the saved profile nor asks to discard the edit (#759).
#[gpui::test]
fn entering_the_loaded_proxy_form_keeps_the_typed_text(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    add_proxies(&settings, window, &["alpha", "beta"]);
    let section = proxies_section(&settings, window);
    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_proxy_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        });
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    for key in ["enter", "right"] {
        window.simulate_keystrokes(key);
        window.run_until_parked();
        let (focus, selected, editing, name, pending) = proxies_view(&section, window);
        assert_eq!(
            focus,
            super::proxies_section::ProxyFocus::Form,
            "after key `{key}`"
        );
        assert_eq!(selected, Some(0), "`{key}` keeps the selection");
        assert!(editing.is_some(), "`{key}` keeps the proxy loaded");
        assert_eq!(name, "alpha edited", "`{key}` keeps the typed name");
        assert!(!pending, "`{key}` asks nothing: nothing is discarded");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
    }
}

/// The SSH tunnel form behaves the same when the list re-enters it (#759).
#[gpui::test]
fn entering_the_loaded_ssh_tunnel_form_keeps_the_typed_text(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    add_ssh_tunnels(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::SshTunnels(section) => section.clone(),
        _ => unreachable!("the SSH tunnel section is open"),
    });
    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_tunnel_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        });
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    for key in ["enter", "right"] {
        window.simulate_keystrokes(key);
        window.run_until_parked();
        let (focus, selected, editing, name, pending) = window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.ssh_focus,
                section.ssh_selected_idx,
                section.editing_tunnel_id,
                section.input_tunnel_name.read(cx).value().to_string(),
                section.pending_form_load.is_some(),
            )
        });
        assert_eq!(
            focus,
            super::ssh_tunnels_section::SshFocus::Form,
            "after key `{key}`"
        );
        assert_eq!(selected, Some(0), "`{key}` keeps the selection");
        assert!(editing.is_some(), "`{key}` keeps the tunnel loaded");
        assert_eq!(name, "alpha edited", "`{key}` keeps the typed name");
        assert!(!pending, "`{key}` asks nothing: nothing is discarded");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
    }
}

/// The RPC service form behaves the same when the list re-enters it (#759).
#[gpui::test]
fn entering_the_loaded_service_form_keeps_the_typed_text(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    add_services(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    focus_content(&settings, window);
    window.simulate_keystrokes("j");
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.input_socket_id.update(cx, |input, cx| {
                input.set_value("alpha-edited.sock", window, cx)
            });
        });
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    for key in ["enter", "right"] {
        window.simulate_keystrokes(key);
        window.run_until_parked();
        let (focus, selected, editing, value, pending) = window.update(|_, cx| {
            let section = section.read(cx);
            (
                section.svc_focus,
                section.svc_selected_idx,
                section.editing_svc_idx,
                section.input_socket_id.read(cx).value().to_string(),
                section.pending_form_load.is_some(),
            )
        });
        assert_eq!(
            focus,
            super::services_section::ServiceFocus::Form,
            "after key `{key}`"
        );
        assert_eq!(selected, Some(0), "`{key}` keeps the selection");
        assert_eq!(editing, Some(0), "`{key}` keeps the service loaded");
        assert_eq!(value, "alpha-edited.sock", "`{key}` keeps the typed id");
        assert!(!pending, "`{key}` asks nothing: nothing is discarded");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
    }
}

/// A new service form is unsaved as soon as any field is typed, not only the
/// socket id: leaving it must ask before the text is dropped (#759).
#[gpui::test]
fn a_new_service_form_with_typed_text_is_unsaved(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    focus_content(&settings, window);
    window.simulate_keystrokes("n");
    assert!(!window.update(|_, cx| section.read(cx).has_unsaved_svc_changes(cx)));

    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_svc_command
                .update(cx, |input, cx| input.set_value("typed-command", window, cx));
        });
    });
    assert!(
        window.update(|_, cx| section.read(cx).has_unsaved_svc_changes(cx)),
        "a typed command is an unsaved edit"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("j");
    assert!(
        window.update(|_, cx| section.read(cx).pending_form_load.is_some()),
        "a list move asks before it drops the typed command"
    );
}

/// A hook whose edited field is emptied or invalid still holds unsaved work,
/// so leaving the form must ask before it is thrown away (#759).
#[gpui::test]
fn a_hook_form_with_an_emptied_or_invalid_field_is_unsaved(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    add_hooks(&settings, window, &["alpha", "beta"]);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.clone(),
        _ => unreachable!("the hooks section is open"),
    });
    focus_content(&settings, window);
    window.simulate_keystrokes("g");
    window.simulate_keystrokes("enter");

    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_hook_command
                .update(cx, |input, cx| input.set_value("", window, cx));
        });
    });
    assert!(
        window.update(|_, cx| section.read(cx).has_unsaved_hook_changes(cx)),
        "an emptied command field is an unsaved edit"
    );

    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_hook_command
                .update(cx, |input, cx| input.set_value("alpha-cmd", window, cx));
            section
                .input_hook_timeout
                .update(cx, |input, cx| input.set_value("not-a-number", window, cx));
        });
    });
    assert!(
        window.update(|_, cx| section.read(cx).has_unsaved_hook_changes(cx)),
        "an invalid timeout is an unsaved edit"
    );
}

/// The auth profile list had no question before it loaded another profile
/// over an edit. Every list key, a row click and New now ask, Cancel keeps the
/// edit, and Discard loads the asked-for profile (#759).
#[gpui::test]
fn auth_profile_list_moves_and_new_ask_before_discarding(cx: &mut TestAppContext) {
    use datatab_core::AuthProfile;
    use datatab_ui_base::AppStateChanged;
    use std::collections::HashMap;
    use uuid::Uuid;

    let (settings, window) = open_settings(cx, SettingsSectionId::AuthProfiles);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));

    let ids: Vec<Uuid> = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let ids: Vec<Uuid> = ["alpha", "beta"]
                .iter()
                .map(|name| {
                    let id = Uuid::new_v4();
                    settings.app_state.update(cx, |state, _| {
                        state.add_auth_profile(AuthProfile {
                            id,
                            name: name.to_string(),
                            provider_id: "rpc-auth".to_string(),
                            fields: HashMap::new(),
                            secret_fields: HashMap::new(),
                            enabled: true,
                        });
                    });
                    id
                })
                .collect();
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(AppStateChanged));
            ids
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::AuthProfiles(section) => section.clone(),
        _ => unreachable!("the auth profiles section is open"),
    });
    focus_content(&settings, window);
    window.simulate_keystrokes("g");
    window.run_until_parked();
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_name
                .update(cx, |input, cx| input.set_value("alpha edited", window, cx));
        });
    });
    window.run_until_parked();

    let blocked = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        })
    };
    let assert_intact = |window: &mut VisualTestContext| {
        let (selected, loaded, name) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(selected, Some(ids[0]), "the selection stays");
        assert_eq!(loaded, Some(ids[0]), "the edited profile stays loaded");
        assert_eq!(name, "alpha edited", "the edit stays");
        assert!(blocked(window), "the discard prompt is shown");
    };

    // Keys that reach a different profile, and New, all ask first.
    for key in ["j", "down", "shift-g", "n"] {
        window.simulate_keystrokes(key);
        assert_intact(window);
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        assert!(!blocked(window), "Cancel closes the prompt");
    }

    let beta_row: &'static str =
        Box::leak(format!("auth-profile-item-{}", ids[1]).into_boxed_str());
    click_named(window, beta_row);
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "new-auth-profile");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    // Discard loads the profile the key asked for.
    window.simulate_keystrokes("j");
    click_named(window, super::confirmation::CONFIRM_ID);
    let (selected, loaded, name) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(selected, Some(ids[1]), "Discard moves the selection");
    assert_eq!(loaded, Some(ids[1]), "Discard loads the next profile");
    assert_eq!(name, "beta");

    // From the second profile, the keys that reach the first ask too.
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_name
                .update(cx, |input, cx| input.set_value("beta edited", window, cx));
        });
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    for key in ["k", "up", "g"] {
        window.simulate_keystrokes(key);
        let (selected, loaded, name) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(selected, Some(ids[1]), "`{key}` keeps the selection");
        assert_eq!(loaded, Some(ids[1]), "`{key}` keeps the profile loaded");
        assert_eq!(name, "beta edited", "`{key}` keeps the edit");
        assert!(blocked(window), "`{key}` shows the discard prompt");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
    }
}

/// An empty stored list must not wipe a new auth-profile draft on an
/// `AppStateChanged` (an import of nothing or another state refresh) (#759).
#[gpui::test]
fn an_auth_profile_draft_survives_an_empty_app_state_sync(cx: &mut TestAppContext) {
    use datatab_ui_base::AppStateChanged;

    let (settings, window) = open_settings(cx, SettingsSectionId::AuthProfiles);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::AuthProfiles(section) => section.clone(),
        _ => unreachable!("the auth profiles section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section
                .input_name
                .update(cx, |input, cx| input.set_value("draft", window, cx));
        });
    });
    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(AppStateChanged));
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    assert_eq!(
        window.update(|_, cx| section.read(cx).input_name.read(cx).value()),
        "draft",
        "the new-profile draft is still in the form"
    );
}

#[cfg(feature = "mcp")]
fn add_mcp_clients(settings: &Entity<SettingsCoordinator>, window: &mut VisualTestContext) {
    use datatab_mcp::TrustedClientDto;
    use datatab_ui_base::AppStateChanged;

    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            for (id, name) in [("alpha", "Alpha"), ("beta", "Beta")] {
                settings.app_state.update(cx, |state, _| {
                    state
                        .upsert_mcp_trusted_client(TrustedClientDto {
                            id: id.to_string(),
                            name: name.to_string(),
                            issuer: None,
                            active: true,
                        })
                        .expect("seed trusted client");
                });
            }
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(AppStateChanged));
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_client_list_moves_and_new_ask_before_discarding(cx: &mut TestAppContext) {
    use super::mcp_section::McpFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    add_mcp_clients(&settings, window);

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    focus_content(&settings, window);
    click_named(window, "master-detail-row-alpha");
    let input = window.update(|_, cx| section.read(cx).leave_form_input());
    window.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("Alpha edited", window, cx));
    });
    window.run_until_parked();
    // The row click opened the form; the list keys below start from the list.
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let blocked = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        })
    };
    let assert_intact = |window: &mut VisualTestContext| {
        let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(
            selected.as_deref(),
            Some("alpha"),
            "the edited client stays loaded"
        );
        assert_eq!(text, "Alpha edited", "the edit stays");
        assert!(
            window.update(|_, cx| section.read(cx).pending_form_load().is_some()),
            "the load is parked"
        );
        assert!(blocked(window), "the discard prompt is shown");
    };

    for key in ["j", "down", "shift-g", "n"] {
        window.simulate_keystrokes(key);
        assert_intact(window);
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        assert!(!blocked(window), "Cancel closes the prompt");
    }

    click_named(window, "master-detail-row-beta");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "master-detail-list-new-action");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    window.simulate_keystrokes("j");
    click_named(window, super::confirmation::CONFIRM_ID);
    let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(
        selected.as_deref(),
        Some("beta"),
        "Discard loads the next client"
    );
    assert_eq!(text, "Beta");

    // From the second client the keys that reach the first ask too.
    window.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("Beta edited", window, cx));
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    for key in ["k", "up", "g"] {
        window.simulate_keystrokes(key);
        let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(
            selected.as_deref(),
            Some("beta"),
            "`{key}` keeps the selection"
        );
        assert_eq!(text, "Beta edited", "`{key}` keeps the edit");
        assert!(blocked(window), "`{key}` shows the discard prompt");
        window.simulate_keystrokes("escape");
        window.run_until_parked();
    }
    assert_eq!(
        window.update(|_, cx| super::form_section::FormSection::focus_area(section.read(cx))),
        McpFocus::List,
        "cancelling leaves the list with the keyboard"
    );
}

/// A loaded MCP client whose fields are emptied is still unsaved, so a list
/// move asks instead of loading another client (#759).
#[cfg(feature = "mcp")]
#[gpui::test]
fn an_emptied_mcp_client_is_unsaved(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    add_mcp_clients(&settings, window);

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    focus_content(&settings, window);
    click_named(window, "master-detail-row-alpha");
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            section.clear_client_fields_for_test(window, cx);
        });
    });
    window.run_until_parked();
    assert!(
        window.update(|_, cx| FormSection::has_unsaved_form_changes(section.read(cx), cx)),
        "a loaded client with emptied fields is unsaved"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("j");

    assert!(
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        }),
        "the list move asks before dropping the emptied client"
    );
    let (selected, _) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(
        selected.as_deref(),
        Some("alpha"),
        "the client stays loaded while the prompt waits"
    );
}

/// Cancelling a row click made while the MCP form has the keyboard keeps the
/// form focus, not the list the mouse-down briefly gave it (#759).
#[cfg(feature = "mcp")]
#[gpui::test]
fn cancelling_a_mcp_row_click_keeps_the_form_focus(cx: &mut TestAppContext) {
    use super::mcp_section::McpFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    add_mcp_clients(&settings, window);

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    focus_content(&settings, window);
    click_named(window, "master-detail-row-alpha");
    let input = window.update(|_, cx| section.read(cx).leave_form_input());
    window.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("Alpha edited", window, cx));
    });
    window.run_until_parked();

    click_named(window, "master-detail-row-beta");
    assert!(
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        }),
        "the row click asks before discarding"
    );
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    assert_eq!(
        window.update(|_, cx| FormSection::focus_area(section.read(cx))),
        McpFocus::Form,
        "Cancel keeps the form focus"
    );
    let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(
        selected.as_deref(),
        Some("alpha"),
        "the client stays loaded"
    );
    assert_eq!(text, "Alpha edited", "the edit stays");
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_role_list_move_and_new_ask_before_discarding(cx: &mut TestAppContext) {
    use datatab_mcp::PolicyRoleDto;
    use datatab_ui_base::AppStateChanged;

    let (settings, window) = open_settings(cx, SettingsSectionId::McpRoles);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            for id in ["alpha", "beta"] {
                settings.app_state.update(cx, |state, _| {
                    state
                        .upsert_mcp_role(PolicyRoleDto {
                            id: id.to_string(),
                            policy_ids: Vec::new(),
                        })
                        .expect("seed role");
                });
            }
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(AppStateChanged));
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpRoles(section) => section.clone(),
        _ => unreachable!("the MCP roles section is open"),
    });
    focus_content(&settings, window);
    click_named(window, "master-detail-row-alpha");
    let input = window.update(|_, cx| section.read(cx).leave_form_input());
    window.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("alpha edited", window, cx));
    });
    window.run_until_parked();
    // The row click opened the form; the list keys below start from the list.
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let blocked = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        })
    };
    let assert_intact = |window: &mut VisualTestContext| {
        let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(selected.as_deref(), Some("alpha"), "the role stays loaded");
        assert_eq!(text, "alpha edited", "the edit stays");
        assert!(blocked(window), "the discard prompt is shown");
    };

    window.simulate_keystrokes("j");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    window.simulate_keystrokes("n");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "master-detail-row-beta");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "master-detail-row-beta");
    click_named(window, super::confirmation::CONFIRM_ID);
    let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(
        selected.as_deref(),
        Some("beta"),
        "Discard loads the next role"
    );
    assert_eq!(text, "beta");
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_policy_list_move_and_new_ask_before_discarding(cx: &mut TestAppContext) {
    use datatab_mcp::ToolPolicyDto;
    use datatab_ui_base::AppStateChanged;

    let (settings, window) = open_settings(cx, SettingsSectionId::McpPolicies);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            for id in ["alpha", "beta"] {
                settings.app_state.update(cx, |state, _| {
                    state
                        .upsert_mcp_policy(ToolPolicyDto {
                            id: id.to_string(),
                            allowed_tools: Vec::new(),
                            allowed_classes: vec!["metadata".to_string(), "read".to_string()],
                            approval_classes: Vec::new(),
                        })
                        .expect("seed policy");
                });
            }
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(AppStateChanged));
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpPolicies(section) => section.clone(),
        _ => unreachable!("the MCP policies section is open"),
    });
    focus_content(&settings, window);
    click_named(window, "master-detail-row-alpha");
    let input = window.update(|_, cx| section.read(cx).leave_form_input());
    window.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("alpha-edited", window, cx));
    });
    window.run_until_parked();
    // The row click opened the form; the list keys below start from the list.
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let blocked = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            settings.update(cx, |settings, cx| settings.confirmation_blocks_keys(cx))
        })
    };
    let assert_intact = |window: &mut VisualTestContext| {
        let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
        assert_eq!(
            selected.as_deref(),
            Some("alpha"),
            "the policy stays loaded"
        );
        assert_eq!(text, "alpha-edited", "the edit stays");
        assert!(blocked(window), "the discard prompt is shown");
    };

    window.simulate_keystrokes("j");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    window.simulate_keystrokes("n");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "master-detail-row-beta");
    assert_intact(window);
    window.simulate_keystrokes("escape");
    window.run_until_parked();

    click_named(window, "master-detail-row-beta");
    click_named(window, super::confirmation::CONFIRM_ID);
    let (selected, text) = window.update(|_, cx| section.read(cx).leave_form_state(cx));
    assert_eq!(
        selected.as_deref(),
        Some("beta"),
        "Discard loads the next policy"
    );
    assert_eq!(text, "beta");
}

/// A click on a Services field while the navigation still has the keyboard
/// gives the field the keyboard. One Escape leaves editing but keeps the form,
/// its typed text and the page keyboard; a second Escape leaves the form.
#[gpui::test]
fn escape_from_a_clicked_service_field_keeps_the_form_and_the_typed_text(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Sidebar,
        "the navigation starts with the keyboard"
    );

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            for name in ["alpha", "beta"] {
                section.svc_services.push(datatab_core::ServiceConfig {
                    socket_id: format!("{name}.sock"),
                    enabled: true,
                    command: Some("datatab-driver-host".to_string()),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    startup_timeout_ms: None,
                    kind: datatab_core::RpcServiceKind::Driver,
                    api_contract: None,
                });
            }
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    let view = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let section = section.read(cx);
            (
                section.svc_focus,
                section.svc_selected_idx,
                section.svc_editing_field,
                section.input_socket_id.read(cx).value().to_string(),
                section
                    .input_socket_id
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                settings.read(cx).focus_handle.is_focused(window),
                section.svc_form_cursor,
            )
        })
    };

    click_named(window, "svc-socket-id");
    let (focus, selected, editing, _, field_focused, _, _) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "the form is open");
    assert_eq!(selected, None, "no service is selected");
    assert!(field_focused, "the clicked field takes the keyboard");
    assert!(editing, "the page treats the field as being edited");

    window.simulate_keystrokes("t y p e d");
    window.run_until_parked();
    let (_, _, _, typed, _, _, _) = view(window);
    assert!(typed.ends_with("typed"), "the text is typed: {typed:?}");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, value, field_focused, root_focused, _) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "Escape keeps the form focus");
    assert!(!editing, "Escape leaves editing");
    assert!(!field_focused, "the field gives up the keyboard");
    assert!(
        root_focused,
        "the page gets the keyboard back from the field"
    );
    assert_eq!(value, typed, "Escape keeps the typed text");
    assert_eq!(selected, None, "Escape does not move the list");

    // Enter reopens the same field, with the text kept.
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let (focus, selected, editing, value, field_focused, _, _) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "Enter keeps the form focus");
    assert!(editing, "Enter opens the field again");
    assert!(field_focused, "the field has the keyboard again");
    assert_eq!(value, typed, "Enter keeps the typed text");
    assert_eq!(selected, None, "Enter does not move the list");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    let (_, _, editing, value, _, root_focused, cursor) = view(window);
    assert!(!editing, "the second Escape leaves editing");
    assert!(root_focused, "the page still has the keyboard");
    assert_eq!(value, typed, "the text stays in the field");

    // `l` is the window's focus switch, consumed before the section; Right
    // moves within the row, and this row has one column.
    window.simulate_keystrokes("l");
    window.run_until_parked();
    let (focus, selected, editing, value, _, root_focused, after_l) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "`l` keeps the form focus");
    assert!(!editing, "`l` leaves editing off");
    assert!(root_focused, "`l` keeps the page keyboard");
    assert_eq!(value, typed, "`l` keeps the typed text");
    assert_eq!(after_l, cursor, "`l` does not move the form cursor");
    assert_eq!(selected, None, "`l` does not move the list");

    window.simulate_keystrokes("right");
    window.run_until_parked();
    let (focus, selected, editing, value, _, root_focused, after_right) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "Right keeps the form focus");
    assert!(!editing, "Right leaves editing off");
    assert!(root_focused, "Right keeps the page keyboard");
    assert_eq!(value, typed, "Right keeps the typed text");
    assert_eq!(
        after_right, cursor,
        "Right does not move off the one-column row"
    );
    assert_eq!(selected, None, "Right does not move the list");

    // A list key is a form key while the form has the keyboard: it moves the
    // form cursor, not the list, so the typed text cannot be dropped.
    window.simulate_keystrokes("j");
    window.run_until_parked();
    let (focus, selected, editing, value, _, root_focused, after_j) = view(window);
    assert_eq!(focus, ServiceFocus::Form, "`j` stays in the form");
    assert!(!editing, "`j` leaves editing off");
    assert!(root_focused, "`j` keeps the page keyboard");
    assert_eq!(value, typed, "`j` keeps the typed text");
    assert_ne!(after_j, cursor, "`j` moves the form cursor");
    assert_eq!(selected, None, "`j` does not move the list");

    // One more Escape from the non-editing form leaves it for the list.
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    let (focus, selected, editing, value, _, root_focused, _) = view(window);
    assert_eq!(focus, ServiceFocus::List, "Escape leaves the form");
    assert!(!editing, "no field is being edited");
    assert!(root_focused, "the page keeps the keyboard");
    assert_eq!(value, typed, "the form keeps the typed text");
    assert_eq!(selected, None, "leaving the form does not move the list");
}

/// A click on an auth profile field while the navigation still has the
/// keyboard gives the field the keyboard. One Escape leaves editing but keeps
/// the form, its typed text and the page keyboard; a second Escape leaves the
/// form for the list.
#[gpui::test]
fn escape_from_a_clicked_auth_profile_field_keeps_the_form_and_the_typed_text(
    cx: &mut TestAppContext,
) {
    use super::auth_profiles_section::AuthFocus;
    use super::form_section::FormSection;

    let (settings, window) = open_settings(cx, SettingsSectionId::AuthProfiles);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Sidebar,
        "the navigation starts with the keyboard"
    );

    click_named(window, "new-auth-profile");
    click_named(window, "auth-profile-name");

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::AuthProfiles(section) => section.clone(),
        _ => unreachable!("the auth profiles section is open"),
    });
    let view = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let section = section.read(cx);
            (
                FormSection::focus_area(section),
                FormSection::editing_field(section),
                section.input_name.read(cx).value().to_string(),
                section
                    .input_name
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                settings.read(cx).focus_handle.is_focused(window),
            )
        })
    };

    let (focus, editing, _, field_focused, _) = view(window);
    assert_eq!(focus, AuthFocus::Form, "the form is open");
    assert!(editing, "the clicked field takes the keyboard for editing");
    assert!(field_focused, "the field has the keyboard");

    window.simulate_keystrokes("t y p e d");
    window.run_until_parked();
    let (_, _, typed, _, _) = view(window);
    assert!(typed.ends_with("typed"), "the text is typed: {typed:?}");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, editing, value, field_focused, root_focused) = view(window);
    assert_eq!(focus, AuthFocus::Form, "Escape keeps the form focus");
    assert!(!editing, "Escape leaves editing");
    assert!(!field_focused, "the field gives up the keyboard");
    assert!(
        root_focused,
        "the page gets the keyboard back from the field"
    );
    assert_eq!(value, typed, "Escape keeps the typed text");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, editing, value, _, root_focused) = view(window);
    assert_eq!(
        focus,
        AuthFocus::ProfileList,
        "a second Escape leaves the form for the list"
    );
    assert!(!editing, "no field is being edited");
    assert!(root_focused, "the page keeps the keyboard");
    assert_eq!(value, typed, "the form keeps the typed text");

    window.simulate_keystrokes("i");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).import_visible),
        "the page's list key works once the form is left"
    );
}

/// A click on a driver's refresh interval field while the navigation still
/// has the keyboard: one Escape leaves editing but keeps the editor, its typed
/// value and the page keyboard; a second Escape leaves the editor for the list.
#[gpui::test]
fn escape_from_a_clicked_driver_field_keeps_the_editor_and_the_typed_text(cx: &mut TestAppContext) {
    use super::drivers_section::DriversFocus;

    let (settings, window) = open_settings(cx, SettingsSectionId::Drivers);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(3000.0)));
    window.run_until_parked();

    let (section, first_key, entry_count) =
        window.update(|_, cx| match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Drivers(section) => {
                let data = section.read(cx);
                let first_key = data
                    .drv_entries
                    .first()
                    .expect("the driver list has an entry")
                    .driver_key
                    .clone();
                let entry_count = data.drv_entries.len();
                (section.clone(), first_key, entry_count)
            }
            _ => unreachable!("the drivers section is open"),
        });
    assert!(entry_count > 1, "the driver list has more than one entry");

    let row_id: &'static str = Box::leak(format!("settings-driver-{first_key}").into_boxed_str());
    click_named(window, row_id);
    let selected_before = window.update(|_, cx| section.read(cx).drv_selected_idx);

    click_named(window, "drv-override-refresh-interval");
    click_named(window, "drv-refresh-interval");

    let view = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let section = section.read(cx);
            (
                section.drv_focus,
                section.drv_selected_idx,
                section.drv_editing_field,
                section
                    .drv_refresh_interval_input
                    .read(cx)
                    .value()
                    .to_string(),
                section
                    .drv_refresh_interval_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                settings.read(cx).focus_handle.is_focused(window),
            )
        })
    };

    let (focus, selected, editing, _, field_focused, _) = view(window);
    assert_eq!(focus, DriversFocus::Editor, "the editor is open");
    assert!(field_focused, "the clicked field takes the keyboard");
    assert!(editing, "the page treats the field as being edited");
    assert_eq!(selected, selected_before, "the click keeps the selection");

    window.simulate_input("0");
    window.run_until_parked();
    let (_, _, _, typed, _, _) = view(window);

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, value, field_focused, root_focused) = view(window);
    assert_eq!(focus, DriversFocus::Editor, "Escape keeps the editor");
    assert!(!editing, "Escape leaves editing");
    assert!(!field_focused, "the field gives up the keyboard");
    assert!(
        root_focused,
        "the page gets the keyboard back from the field"
    );
    assert_eq!(value, typed, "Escape keeps the typed value");
    assert_eq!(selected, selected_before, "Escape does not move the list");

    // Enter reopens the interval field, with its value kept.
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    let (focus, selected, editing, value, field_focused, _) = view(window);
    assert_eq!(focus, DriversFocus::Editor, "Enter keeps the editor");
    assert!(editing, "Enter opens the field again");
    assert!(field_focused, "the field has the keyboard again");
    assert_eq!(value, typed, "Enter keeps the typed value");
    assert_eq!(selected, selected_before, "Enter does not move the list");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    let (_, _, editing, value, _, root_focused) = view(window);
    assert!(!editing, "Escape leaves editing again");
    assert!(root_focused, "the page still has the keyboard");
    assert_eq!(value, typed, "the value stays in the field");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    let (focus, selected, editing, value, _, root_focused) = view(window);
    assert_eq!(
        focus,
        DriversFocus::List,
        "Escape from the non-editing editor leaves it for the list"
    );
    assert!(!editing, "no field is being edited");
    assert!(root_focused, "the page keeps the keyboard");
    assert_eq!(value, typed, "the editor keeps the typed value");
    assert_eq!(
        selected, selected_before,
        "leaving the editor does not move the list"
    );
}

/// A click on a driver-specific settings field: one Escape leaves editing but
/// keeps the editor, its typed value and the page keyboard; a second Escape
/// leaves the editor for the list.
#[gpui::test]
fn escape_from_a_clicked_driver_schema_field_keeps_the_editor_and_the_typed_text(
    cx: &mut TestAppContext,
) {
    use super::drivers_section::DriversFocus;
    use datatab_core::FormFieldKind;

    let (settings, window) = open_settings(cx, SettingsSectionId::Drivers);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(3000.0)));
    window.run_until_parked();

    let (section, driver_key, field_id, entry_count) =
        window.update(|_, cx| match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Drivers(section) => {
                let data = section.read(cx);
                let (driver_key, field_id) = data
                    .drv_entries
                    .iter()
                    .find_map(|entry| {
                        let schema = entry.settings_schema.as_ref()?;
                        let field = schema
                            .tabs
                            .iter()
                            .flat_map(|tab| tab.sections.iter())
                            .flat_map(|section| section.fields.iter())
                            .find(|field| {
                                !matches!(
                                    field.kind,
                                    FormFieldKind::Checkbox | FormFieldKind::Select { .. }
                                ) && field.enabled_when_checked.is_none()
                                    && field.enabled_when_unchecked.is_none()
                                    && field.disabled_when_field_set.is_none()
                                    && field.enabled_when_field_equals.is_none()
                            })?;
                        Some((entry.driver_key.clone(), field.id.clone()))
                    })
                    .expect("a driver declares an always-enabled text settings field");
                let entry_count = data.drv_entries.len();
                (section.clone(), driver_key, field_id, entry_count)
            }
            _ => unreachable!("the drivers section is open"),
        });
    assert!(entry_count > 1, "the driver list has more than one entry");

    let row_id: &'static str = Box::leak(format!("settings-driver-{driver_key}").into_boxed_str());
    click_named(window, row_id);
    let selected_before = window.update(|_, cx| section.read(cx).drv_selected_idx);

    let field_selector: &'static str = Box::leak(format!("drv-schema-{field_id}").into_boxed_str());
    click_named(window, field_selector);

    let view = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let section = section.read(cx);
            let input = section.drv_form_state.inputs.get(field_id.as_str());
            (
                section.drv_focus,
                section.drv_selected_idx,
                section.drv_editing_field,
                input.map(|input| input.read(cx).value().to_string()),
                input.is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window)),
                settings.read(cx).focus_handle.is_focused(window),
            )
        })
    };

    let (focus, selected, editing, _, field_focused, _) = view(window);
    assert_eq!(focus, DriversFocus::Editor, "the editor is open");
    assert_eq!(selected, selected_before, "the click keeps the selection");
    assert!(
        field_focused,
        "the clicked driver settings field takes the keyboard"
    );
    assert!(editing, "the page treats the field as being edited");

    window.simulate_input("7");
    window.run_until_parked();
    let (_, _, _, typed, _, _) = view(window);
    let typed = typed.expect("the schema field has a value");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, value, field_focused, root_focused) = view(window);
    assert_eq!(focus, DriversFocus::Editor, "Escape keeps the editor");
    assert!(!editing, "Escape leaves editing");
    assert!(!field_focused, "the field gives up the keyboard");
    assert!(
        root_focused,
        "the page gets the keyboard back from the field"
    );
    assert_eq!(
        value.as_deref(),
        Some(typed.as_str()),
        "Escape keeps the typed value"
    );
    assert_eq!(selected, selected_before, "Escape does not move the list");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, selected, editing, value, _, root_focused) = view(window);
    assert_eq!(
        focus,
        DriversFocus::List,
        "Escape from the non-editing editor leaves it for the list"
    );
    assert!(!editing, "no field is being edited");
    assert!(root_focused, "the page keeps the keyboard");
    assert_eq!(
        value.as_deref(),
        Some(typed.as_str()),
        "the editor keeps the typed value"
    );
    assert_eq!(
        selected, selected_before,
        "leaving the editor does not move the list"
    );
}

/// A driver settings field clicked while the keyboard-opened refresh interval
/// has the keyboard keeps it: the interval's blur must not take it back (#745).
#[gpui::test]
fn clicking_a_driver_schema_field_keeps_the_keyboard_after_the_interval_field(
    cx: &mut TestAppContext,
) {
    use super::drivers_section::DriversFocus;
    use datatab_core::FormFieldKind;

    let (settings, window) = open_settings(cx, SettingsSectionId::Drivers);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(3000.0)));
    window.run_until_parked();

    let (section, driver_key, field_id) =
        window.update(|_, cx| match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Drivers(section) => {
                let data = section.read(cx);
                let (driver_key, field_id) = data
                    .drv_entries
                    .iter()
                    .find_map(|entry| {
                        let schema = entry.settings_schema.as_ref()?;
                        let field = schema
                            .tabs
                            .iter()
                            .flat_map(|tab| tab.sections.iter())
                            .flat_map(|section| section.fields.iter())
                            .find(|field| {
                                !matches!(
                                    field.kind,
                                    FormFieldKind::Checkbox | FormFieldKind::Select { .. }
                                ) && field.enabled_when_checked.is_none()
                                    && field.enabled_when_unchecked.is_none()
                                    && field.disabled_when_field_set.is_none()
                                    && field.enabled_when_field_equals.is_none()
                            })?;
                        Some((entry.driver_key.clone(), field.id.clone()))
                    })
                    .expect("a driver declares an always-enabled text settings field");
                (section.clone(), driver_key, field_id)
            }
            _ => unreachable!("the drivers section is open"),
        });

    let row_id: &'static str = Box::leak(format!("settings-driver-{driver_key}").into_boxed_str());
    click_named(window, row_id);
    click_named(window, "drv-override-refresh-interval");

    // Open the refresh interval from the keyboard, so no click arms
    // `switching_input`: Right moves from the override checkbox to the
    // interval and Enter focuses it. (`l` is the window's focus switch, so it
    // never reaches the section.)
    window.simulate_keystrokes("right enter");
    window.run_until_parked();

    let (interval_focused, switching_input) = window.update(|window, cx| {
        let section = section.read(cx);
        (
            section
                .drv_refresh_interval_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            section.switching_input,
        )
    });
    assert!(
        interval_focused,
        "the keyboard-opened refresh interval has the keyboard"
    );
    assert!(
        !switching_input,
        "the keyboard opened the refresh interval, not a click"
    );

    window.simulate_input("0");
    window.run_until_parked();
    let interval_value = window.update(|_, cx| {
        section
            .read(cx)
            .drv_refresh_interval_input
            .read(cx)
            .value()
            .to_string()
    });

    let field_selector: &'static str = Box::leak(format!("drv-schema-{field_id}").into_boxed_str());
    click_named(window, field_selector);
    window.run_until_parked();

    let (schema_focused, editing, kept_interval_value) = window.update(|window, cx| {
        let section = section.read(cx);
        (
            section
                .drv_form_state
                .inputs
                .get(field_id.as_str())
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window)),
            section.drv_editing_field,
            section
                .drv_refresh_interval_input
                .read(cx)
                .value()
                .to_string(),
        )
    });
    assert!(
        schema_focused,
        "the clicked driver settings field keeps the keyboard"
    );
    assert!(editing, "the clicked field is being edited");
    assert_eq!(
        kept_interval_value, interval_value,
        "leaving the interval keeps its typed value"
    );
    assert_eq!(
        window.update(|_, cx| section.read(cx).drv_focus),
        DriversFocus::Editor,
        "the editor keeps the keyboard"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, editing, schema_focused, root_focused, value) = window.update(|window, cx| {
        let section = section.read(cx);
        (
            section.drv_focus,
            section.drv_editing_field,
            section
                .drv_form_state
                .inputs
                .get(field_id.as_str())
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window)),
            settings.read(cx).focus_handle.is_focused(window),
            section
                .drv_refresh_interval_input
                .read(cx)
                .value()
                .to_string(),
        )
    });
    assert_eq!(focus, DriversFocus::Editor, "Escape keeps the editor");
    assert!(!editing, "no field is being edited after Escape");
    assert!(!schema_focused, "the schema field gives up the keyboard");
    assert!(root_focused, "the page owns the keyboard after Escape");
    assert_eq!(value, interval_value, "Escape keeps the interval's value");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let (focus, editing, root_focused, value) = window.update(|window, cx| {
        let section = section.read(cx);
        (
            section.drv_focus,
            section.drv_editing_field,
            settings.read(cx).focus_handle.is_focused(window),
            section
                .drv_refresh_interval_input
                .read(cx)
                .value()
                .to_string(),
        )
    });
    assert_eq!(
        focus,
        DriversFocus::List,
        "a second Escape leaves the editor for the list"
    );
    assert!(!editing, "no field is being edited");
    assert!(root_focused, "the page keeps the keyboard");
    assert_eq!(
        value, interval_value,
        "the editor keeps the interval's value"
    );
}

/// `G` jumps to the last row of the virtual list, which is far below the
/// rows that were measured.
#[gpui::test]
fn shift_g_scrolls_the_keybindings_list_to_its_last_row(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    focus_content(&settings, window);

    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    // Expand every context, so the list is long.
    window.update(|_, cx| {
        keybindings.update(cx, |section, cx| {
            section.keybindings_expanded.extend(
                datatab_app::keymap::ContextId::all_variants()
                    .iter()
                    .copied(),
            );
            cx.notify();
        });
    });
    window.run_until_parked();

    window.simulate_keystrokes("shift-g");
    for _ in 0..2 {
        window.update(|window, _| window.refresh());
        window.run_until_parked();
    }

    window.update(|_, cx| {
        let section = keybindings.read(cx);
        let last = section.keybindings_items.len() - 1;
        assert!(
            section.keybindings_list.bounds_for_item(last).is_some(),
            "the last row is drawn"
        );
    });
}

/// Collapsing a group halfway down the list keeps the list where it was,
/// instead of jumping back to the top.
#[gpui::test]
fn collapsing_a_keybindings_group_keeps_the_scroll_position(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    focus_content(&settings, window);

    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    window.update(|_, cx| {
        keybindings.update(cx, |section, cx| {
            section.keybindings_expanded.extend(
                datatab_app::keymap::ContextId::all_variants()
                    .iter()
                    .copied(),
            );
            cx.notify();
        });
    });
    window.run_until_parked();

    // Scroll to a context header far down, select it, and collapse it.
    let header_index = window.update(|_, cx| {
        keybindings.update(cx, |section, cx| {
            let (header_index, ctx_idx) = section
                .keybindings_items
                .iter()
                .enumerate()
                .find_map(|(index, item)| match item {
                    KeybindingsListItem::ContextHeader { ctx_idx, .. } if index > 20 => {
                        Some((index, *ctx_idx))
                    }
                    _ => None,
                })
                .expect("a context header far down the list");
            section.keybindings_selection = KeybindingsSelection::Context(ctx_idx);
            section.keybindings_list.scroll_to(gpui::ListOffset {
                item_ix: header_index,
                offset_in_item: gpui::px(0.),
            });
            cx.notify();
            header_index
        })
    });
    window.run_until_parked();

    window.simulate_keystrokes("enter");
    for _ in 0..2 {
        window.update(|window, _| window.refresh());
        window.run_until_parked();
    }

    let top = window.update(|_, cx| keybindings.read(cx).keybindings_list.logical_scroll_top());
    assert_eq!(top.item_ix, header_index, "the list stays where it was");
}

/// Typing in the key bindings filter types: its letters are not the page's
/// single-key commands, however the field got focus.
#[gpui::test]
fn typing_in_the_keybindings_filter_does_not_run_the_page_commands(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    focus_content(&settings, window);

    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    window.update(|window, cx| {
        // Focus events reach an input only in the active window.
        window.activate_window();
        let filter = keybindings.read(cx).keybindings_filter.clone();
        filter.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();

    window.simulate_keystrokes("c");

    let (open, value) = window.update(|_, cx| {
        let section = keybindings.read(cx);
        (
            section.context_filter.read(cx).is_open(),
            section.keybindings_filter.read(cx).value().to_string(),
        )
    });
    assert!(
        !open,
        "`c` typed in the filter does not open the context filter"
    );
    assert_eq!(value, "c");
}

/// In the key bindings editor `c` opens the context filter with keyboard
/// focus and Shift+R drops every override, as the Reset to defaults button.
#[gpui::test]
fn keybindings_keys_open_the_context_filter_and_reset_everything(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();
    use datatab_app::keymap::{BindingSlot, ContextId, KeyChord, KeySequence, Modifiers};
    use datatab_ui_base::keymap::{apply_keymap_overrides, keymap_overrides};

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    focus_content(&settings, window);

    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    window.simulate_keystrokes("c");
    let (open, focused) = window.update(|window, cx| {
        let filter = keybindings.read(cx).context_filter.read(cx);
        (filter.is_open(), filter.is_focused(window))
    });
    assert!(open && focused, "`c` opens the context filter with focus");

    window.simulate_keystrokes("escape");
    window.run_until_parked();

    let slot = BindingSlot::new(
        ContextId::Global,
        Command::OpenAuditViewer,
        KeyChord::new("a", Modifiers::primary_shift()),
    );
    let mut overrides = keymap_overrides();
    overrides.set(
        slot,
        Some(KeySequence::parse("ctrl+k a").expect("valid sequence")),
    );
    window.update(|_, cx| {
        apply_keymap_overrides(overrides.clone(), cx);
        keybindings.update(cx, |section, _| section.overrides = overrides);
    });

    window.simulate_keystrokes("shift-r");
    assert!(
        keymap_overrides().is_empty(),
        "Shift+R restores the defaults"
    );
}

/// Navigation returns to Report a bug and Enter opens the contact address.
#[gpui::test]
fn about_report_bug_opens_the_contact_address(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::About);
    focus_content(&settings, window);

    window.simulate_keystrokes("j k tab shift-tab");
    assert_eq!(window.opened_url(), None, "moving the cursor opens nothing");

    window.simulate_keystrokes("enter");
    assert_eq!(window.opened_url().as_deref(), Some("mailto:me@pcplab.me"));
}

#[gpui::test]
fn about_view_source_is_keyboard_reachable(cx: &mut TestAppContext) {
    use datatab_components::accessibility::{FrameCapture, accessible_name};

    let (settings, window) = open_settings(cx, SettingsSectionId::About);
    let capture = FrameCapture::observe(window);
    assert_eq!(
        accessible_name(&capture.frame(window), "about-link-source"),
        Some("View source".into()),
    );
    focus_content(&settings, window);
    window.simulate_keystrokes("tab");
    assert_eq!(window.opened_url(), None);
    window.simulate_keystrokes("enter");
    assert_eq!(
        window.opened_url().as_deref(),
        Some("https://github.com/patcharp/datatab")
    );
}

/// TRADEMARK.md asks a modified build to say it is derived and unofficial. The
/// line is drawn on the About page, in the catalog of the active language.
#[gpui::test]
fn about_says_it_is_not_the_official_build(cx: &mut TestAppContext) {
    use datatab_components::accessibility::{FrameCapture, accessible_name};

    let (_settings, window) = open_settings(cx, SettingsSectionId::About);
    let capture = FrameCapture::observe(window);

    assert_eq!(
        accessible_name(&capture.frame(window), "about-derived-notice"),
        Some(datatab_i18n::t!("settings.about.derived_notice")),
    );
}

/// Recording a Vim leader binding stores the leader key pressed first as
/// the leader itself, so the new keys keep following the leader when it
/// changes.
#[gpui::test]
fn recording_a_leader_binding_keeps_it_relative_to_the_leader(cx: &mut TestAppContext) {
    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();
    use datatab_app::keymap::{BindingSlot, ContextId, KeyChord, KeySequence, Modifiers};
    use datatab_ui_base::keymap::{
        apply_keymap_overrides, default_vim_leader, effective_keymap, keymap_overrides,
        set_vim_leader,
    };

    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    let keybindings = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });

    let leader_then = |key: &str| {
        KeySequence::new(vec![
            KeyChord::leader(),
            KeyChord::new(key, Modifiers::none()),
        ])
        .expect("two chords")
    };
    let slot = BindingSlot::new(
        ContextId::VimNormal,
        Command::OpenPaneActions,
        leader_then("a"),
    );

    window.update(|_, cx| {
        keybindings.update(cx, |section, cx| {
            section.start_recording(slot.clone(), ContextId::VimNormal, cx)
        })
    });
    window.simulate_keystrokes("space x");
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(2));
    window.run_until_parked();

    assert_eq!(
        keymap_overrides().effective_keys(&slot),
        Some(leader_then("x")),
        "Space pressed first is recorded as the leader"
    );

    window.update(|_, cx| set_vim_leader(KeyChord::new(",", Modifiers::none()), cx));
    assert_eq!(
        effective_keymap()
            .keys_for_command(ContextId::VimNormal, Command::OpenPaneActions)
            .map(KeySequence::to_storage_string)
            .as_deref(),
        Some(", x"),
        "the recorded binding follows the new leader"
    );

    window.update(|_, cx| {
        set_vim_leader(default_vim_leader(), cx);
        apply_keymap_overrides(datatab_app::keymap::KeymapOverrides::new(), cx);
    });
}

/// Every section of the settings window. The tests above prove the
/// navigation, section keys and form rings.
#[gpui::test]
fn every_settings_section_is_covered(cx: &mut TestAppContext) {
    use crate::keyboard_coverage::SETTINGS;
    use datatab_ui_base::keyboard_coverage::{Coverage, FrameCapture};

    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    let capture = FrameCapture::observe(window);

    let sections = [
        SettingsSectionId::General,
        SettingsSectionId::Audit,
        SettingsSectionId::Keybindings,
        SettingsSectionId::Updates,
        SettingsSectionId::Proxies,
        SettingsSectionId::SshTunnels,
        SettingsSectionId::AuthProfiles,
        SettingsSectionId::Services,
        SettingsSectionId::Hooks,
        SettingsSectionId::Drivers,
        SettingsSectionId::About,
        #[cfg(feature = "mcp")]
        SettingsSectionId::McpClients,
        #[cfg(feature = "mcp")]
        SettingsSectionId::McpRoles,
        #[cfg(feature = "mcp")]
        SettingsSectionId::McpPolicies,
    ];

    for section in sections {
        window.update(|window, cx| {
            settings.update(cx, |settings, cx| {
                settings.set_active_section(section, window, cx)
            })
        });
        window.run_until_parked();

        let checked = Coverage::new(SETTINGS).assert_covered(&capture.frame(window));
        assert!(
            checked.iter().any(|id| id.starts_with("settings-nav-")),
            "{section:?}: {checked:?}"
        );
    }
}

#[test]
fn window_controls_are_registered_as_chrome() {
    use crate::keyboard_coverage::{CONNECTION_MANAGER, SETTINGS};
    use datatab_ui_base::keyboard_coverage::KeyboardPath;

    for registry in [SETTINGS, CONNECTION_MANAGER] {
        for id in [
            "shell-window-title-drag",
            "csd-minimize",
            "csd-maximize",
            "csd-close",
        ] {
            assert!(
                registry.entries.iter().any(|(entry, path)| {
                    *entry == id && matches!(path, KeyboardPath::MouseOnly("window chrome"))
                }),
                "{}: missing window chrome entry for {id}",
                registry.name
            );
        }
    }
}

/// A click on a control of the form moves the keyboard to the section, so the
/// navigation keys stop moving in the sidebar.
#[gpui::test]
fn a_click_on_a_general_control_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Sidebar,
        "the navigation starts with the keyboard"
    );

    let bounds = window
        .debug_bounds("segmented-density-compact")
        .expect("the Density row draws its Compact control");
    window.simulate_click(bounds.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "a click on a form control moves the keyboard to the form"
    );

    let before = general_cursor(&settings, window);
    window.simulate_keystrokes("j");
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "the navigation stays with the form after the click"
    );
    assert_ne!(
        general_cursor(&settings, window),
        before,
        "`j` moves the form cursor, not the sidebar"
    );
}

/// Opens Settings at General and picks a section by clicking its navigation
/// row, the way a user does; the section then has the keyboard.
fn open_section_by_click<'a>(
    cx: &'a mut TestAppContext,
    nav_row_id: &'static str,
) -> (Entity<SettingsCoordinator>, &'a mut VisualTestContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::General);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2400.0)));
    window.run_until_parked();

    let row = window
        .debug_bounds(nav_row_id)
        .expect("the section's navigation row draws");
    window.simulate_click(row.center(), gpui::Modifiers::none());
    window.run_until_parked();
    (settings, window)
}

fn click_named(window: &mut VisualTestContext, id: &'static str) {
    let bounds = window.debug_bounds(id).expect("the control draws");
    window.simulate_click(bounds.center(), gpui::Modifiers::none());
    window.run_until_parked();
}

/// Tests for #712: a letter typed into a field of any Settings section is
/// text, never the page's shortcut, however the field got the keyboard.
#[gpui::test]
fn typing_a_shortcut_letter_into_an_ssh_tunnel_field_stays_in_the_field(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-ssh-tunnels");
    click_named(window, "ssh-tunnel-name");
    click_named(window, "ssh-tunnel-host");

    window.simulate_keystrokes("s s h . i n v a l i d");
    window.run_until_parked();

    let (value, import_visible, section_focus) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::SshTunnels(section) => section.clone(),
            _ => unreachable!("the SSH tunnel section is open"),
        };
        let section = section.read(cx);
        (
            section.input_ssh_host.read(cx).value().to_string(),
            settings.read(cx).import_visible,
            section.ssh_focus,
        )
    });

    assert_eq!(value, "ssh.invalid", "every letter is typed into the field");
    assert!(!import_visible, "`i` does not open Import");
    assert_eq!(
        section_focus,
        super::ssh_tunnels_section::SshFocus::Form,
        "the form still has the keyboard"
    );
}

/// A masked field is the same text field: the letters stay in it.
#[gpui::test]
fn typing_shortcut_letters_into_a_masked_ssh_field_stays_in_the_field(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-ssh-tunnels");
    click_named(window, "ssh-tunnel-passphrase");

    window.simulate_keystrokes("s s h . i n v a l i d");
    window.run_until_parked();

    let (value, section_focus) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::SshTunnels(section) => section.clone(),
            _ => unreachable!("the SSH tunnel section is open"),
        };
        let section = section.read(cx);
        (
            section
                .input_ssh_key_passphrase
                .read(cx)
                .value()
                .to_string(),
            section.ssh_focus,
        )
    });

    assert_eq!(value, "ssh.invalid", "every letter is typed into the field");
    assert_eq!(
        section_focus,
        super::ssh_tunnels_section::SshFocus::Form,
        "the form still has the keyboard"
    );
}

/// Escape leaves the field but keeps the form and its text: the page gets the
/// keyboard back from the field, Enter returns to the same field, and a
/// second Escape leaves the form for the list.
#[gpui::test]
fn leaving_an_ssh_tunnel_field_with_escape_keeps_the_form_and_the_text(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-ssh-tunnels");
    click_named(window, "ssh-tunnel-name");

    window.simulate_keystrokes("h");
    window.run_until_parked();
    let form_state = |window: &mut VisualTestContext| {
        window.update(|_, cx| match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::SshTunnels(section) => {
                let section = section.read(cx);
                (
                    section.ssh_focus,
                    section.ssh_form_field,
                    section.ssh_editing_field,
                    section.input_tunnel_name.read(cx).value().to_string(),
                )
            }
            _ => unreachable!("the SSH tunnel section is open"),
        })
    };
    let page_has_the_keyboard = |window: &mut VisualTestContext| {
        window.update(|window, cx| {
            let section = match &settings.read(cx).active_section_entity {
                ActiveSettingsSection::SshTunnels(section) => section.clone(),
                _ => unreachable!("the SSH tunnel section is open"),
            };
            settings.read(cx).focus_handle.is_focused(window)
                && !section
                    .read(cx)
                    .input_tunnel_name
                    .focus_handle(cx)
                    .is_focused(window)
        })
    };
    assert_eq!(
        form_state(window),
        (
            super::ssh_tunnels_section::SshFocus::Form,
            super::ssh_tunnels_section::SshFormField::Name,
            true,
            "h".to_string(),
        ),
        "`h` is text while the field has the keyboard"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(
        form_state(window),
        (
            super::ssh_tunnels_section::SshFocus::Form,
            super::ssh_tunnels_section::SshFormField::Name,
            false,
            "h".to_string(),
        ),
        "Escape keeps the form and the typed text and leaves editing"
    );
    assert!(
        page_has_the_keyboard(window),
        "the page, not the field, has the keyboard"
    );

    window.simulate_keystrokes("enter");
    window.run_until_parked();
    assert_eq!(
        form_state(window),
        (
            super::ssh_tunnels_section::SshFocus::Form,
            super::ssh_tunnels_section::SshFormField::Name,
            true,
            "h".to_string(),
        ),
        "Enter opens the same field again and keeps the text"
    );

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(
        form_state(window).0,
        super::ssh_tunnels_section::SshFocus::ProfileList,
        "a second Escape leaves the form for the list"
    );

    window.simulate_keystrokes("i");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).import_visible),
        "the page's list keys work once the form is left"
    );
}

/// The same letters in a proxy field: `h` must not leave the form and `i`
/// must not open Import.
#[gpui::test]
fn typing_shortcut_letters_into_a_proxy_field_stays_in_the_field(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-proxies");
    click_named(window, "proxy-name");

    window.simulate_keystrokes("s s h . i n v a l i d");
    window.run_until_parked();

    let (value, import_visible, section_focus) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Proxies(section) => section.clone(),
            _ => unreachable!("the proxies section is open"),
        };
        let section = section.read(cx);
        (
            section.input_proxy_name.read(cx).value().to_string(),
            settings.read(cx).import_visible,
            section.proxy_focus,
        )
    });

    assert_eq!(value, "ssh.invalid", "every letter is typed into the field");
    assert!(!import_visible, "`i` does not open Import");
    assert_eq!(
        section_focus,
        ProxyFocus::Form,
        "the form still has the keyboard"
    );
}

/// The same letters in an auth profile name field.
#[gpui::test]
fn typing_shortcut_letters_into_an_auth_profile_field_stays_in_the_field(cx: &mut TestAppContext) {
    use super::auth_profiles_section::AuthFocus;

    use super::form_section::FormSection;

    let (settings, window) = open_section_by_click(cx, "settings-nav-auth-profiles");
    click_named(window, "auth-profile-name");

    window.simulate_keystrokes("h");
    window.run_until_parked();

    let section_focus = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::AuthProfiles(section) => section.clone(),
            _ => unreachable!("the auth profiles section is open"),
        };
        FormSection::focus_area(section.read(cx))
    });

    assert_eq!(
        section_focus,
        AuthFocus::Form,
        "`h` does not leave the form; the field keeps the keyboard"
    );
}

/// `h` in a hook field: the field keeps the keyboard and the form stays open.
#[gpui::test]
fn typing_a_shortcut_letter_into_a_hook_field_stays_in_the_field(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-hooks");
    click_named(window, "hook-id");

    window.simulate_keystrokes("h");
    window.run_until_parked();

    let (value, section_focus) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Hooks(section) => section.clone(),
            _ => unreachable!("the hooks section is open"),
        };
        let section = section.read(cx);
        (
            section.input_hook_id.read(cx).value().to_string(),
            section.hook_focus,
        )
    });

    assert_eq!(value, "h", "the letter is typed into the field");
    assert_eq!(section_focus, HookFocus::Form, "the form stays open");
}

/// `h` in a service field: the field keeps the keyboard.
#[gpui::test]
fn typing_a_shortcut_letter_into_a_service_field_stays_in_the_field(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-services");
    window.simulate_keystrokes("n");
    window.run_until_parked();

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|window, cx| {
        let input = section.read(cx).input_socket_id.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();

    window.simulate_keystrokes("h");
    window.run_until_parked();

    let (value, section_focus) = window.update(|_, cx| {
        let section = section.read(cx);
        (
            section.input_socket_id.read(cx).value().to_string(),
            section.svc_focus,
        )
    });

    assert_eq!(value, "h", "the letter is typed into the field");
    assert_eq!(section_focus, ServiceFocus::Form, "the form stays open");
}

/// `h` in an MCP client field: the field keeps the keyboard.
#[cfg(feature = "mcp")]
#[gpui::test]
fn typing_a_shortcut_letter_into_an_mcp_field_stays_in_the_field(cx: &mut TestAppContext) {
    use super::mcp_section::McpFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-mcp-clients");
    window.simulate_keystrokes("n");
    window.run_until_parked();

    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            use super::form_section::FormSection;
            FormSection::focus_current_field(section, window, cx);
        });
    });
    window.run_until_parked();

    window.simulate_keystrokes("h");
    window.run_until_parked();

    let section_focus = window.update(|_, cx| {
        use super::form_section::FormSection;
        FormSection::focus_area(section.read(cx))
    });

    assert_eq!(
        section_focus,
        McpFocus::Form,
        "`h` does not leave the form; the field keeps the keyboard"
    );
}

/// `h` in a driver's refresh interval field: the editor keeps the keyboard.
#[gpui::test]
fn typing_a_shortcut_letter_into_a_driver_field_stays_in_the_field(cx: &mut TestAppContext) {
    use super::drivers_section::DriversFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-drivers");
    window.simulate_keystrokes("g enter");
    window.run_until_parked();
    click_named(window, "drv-override-refresh-interval");
    click_named(window, "drv-refresh-interval");

    window.simulate_keystrokes("h");
    window.run_until_parked();

    let (value, section_focus) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::Drivers(section) => section.clone(),
            _ => unreachable!("the drivers section is open"),
        };
        let section = section.read(cx);
        (
            section
                .drv_refresh_interval_input
                .read(cx)
                .value()
                .to_string(),
            section.drv_focus,
        )
    });

    assert!(
        value.ends_with('h'),
        "the letter is typed into the field: {value}"
    );
    assert_eq!(section_focus, DriversFocus::Editor, "the editor stays open");
}

/// A click on a list row leaves the field: the row loads its tunnel, the
/// field's keyboard is gone, and the page's keys move the form again.
#[gpui::test]
fn clicking_the_ssh_tunnel_list_leaves_the_field_and_restores_the_page_keys(
    cx: &mut TestAppContext,
) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-ssh-tunnels");
    let tunnel_id = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let id = uuid::Uuid::new_v4();
            settings.app_state.update(cx, |state, _| {
                state.add_ssh_tunnel(datatab_core::SshTunnelProfile {
                    id,
                    name: "alpha".to_string(),
                    config: datatab_core::SshTunnelConfig {
                        host: "alpha.example.com".to_string(),
                        port: 22,
                        user: "deploy".to_string(),
                        auth_method: datatab_core::SshAuthMethod::PrivateKey { key_path: None },
                        ssh_config_host: None,
                    },
                    save_secret: true,
                });
            });
            id
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();

    click_named(window, "ssh-tunnel-name");
    // The row id carries the tunnel's id, which this test made.
    let row_id: &'static str = Box::leak(format!("ssh-tunnel-item-{tunnel_id}").into_boxed_str());
    click_named(window, row_id);

    window.simulate_keystrokes("j");
    window.run_until_parked();

    let (name, host, field, editing, name_focused) = window.update(|window, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::SshTunnels(section) => section.clone(),
            _ => unreachable!("the SSH tunnel section is open"),
        };
        let section = section.read(cx);
        (
            section.input_tunnel_name.read(cx).value().to_string(),
            section.input_ssh_host.read(cx).value().to_string(),
            section.ssh_form_field,
            section.ssh_editing_field,
            section
                .input_tunnel_name
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
        )
    });

    assert_eq!(name, "alpha", "the clicked row loaded its tunnel");
    assert_eq!(host, "alpha.example.com");
    assert!(!editing, "the click left the field");
    assert!(!name_focused, "the field no longer has the keyboard");
    assert_eq!(
        field,
        super::ssh_tunnels_section::SshFormField::SshConfigHost,
        "`j` moves the form cursor again"
    );
}

/// A press on empty list space gives the list the keyboard: Import opens
/// (the field no longer has it), instead of leaving an invisible form cursor.
#[gpui::test]
fn clicking_empty_ssh_tunnel_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-ssh-tunnels");
    click_named(window, "ssh-tunnel-name");

    let new_button = window
        .debug_bounds("new-ssh-tunnel")
        .expect("the list toolbar draws");
    let empty_space = gpui::point(
        new_button.origin.x + gpui::px(60.0),
        new_button.origin.y + gpui::px(180.0),
    );
    window.simulate_click(empty_space, gpui::Modifiers::none());
    window.run_until_parked();

    let (focus, editing) = window.update(|_, cx| {
        let section = match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::SshTunnels(section) => section.clone(),
            _ => unreachable!("the SSH tunnel section is open"),
        };
        let section = section.read(cx);
        (section.ssh_focus, section.ssh_editing_field)
    });
    assert_eq!(
        focus,
        super::ssh_tunnels_section::SshFocus::ProfileList,
        "the click gives the list the keyboard"
    );
    assert!(!editing, "no field is being edited");

    window.simulate_keystrokes("i");
    window.run_until_parked();

    assert!(
        window.update(|_, cx| settings.read(cx).import_visible),
        "`i` opens Import after the click on empty list space"
    );
}

fn click_empty_space_below(window: &mut VisualTestContext, toolbar_button: &'static str) {
    let button = window
        .debug_bounds(toolbar_button)
        .expect("the list toolbar button draws");
    let empty_space = gpui::point(
        button.origin.x + gpui::px(60.0),
        button.origin.y + gpui::px(180.0),
    );
    window.simulate_click(empty_space, gpui::Modifiers::none());
    window.run_until_parked();
}

#[gpui::test]
fn clicking_empty_proxy_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::proxies_section::ProxyFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-proxies");
    click_named(window, "proxy-name");
    click_empty_space_below(window, "new-proxy");

    let focus = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Proxies(section) => section.read(cx).proxy_focus,
        _ => unreachable!("the proxies section is open"),
    });
    assert_eq!(focus, ProxyFocus::ProfileList, "the list has the keyboard");

    window.simulate_keystrokes("i");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).import_visible),
        "`i` opens Import after the click on empty list space"
    );
}

#[gpui::test]
fn clicking_empty_auth_profile_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::auth_profiles_section::AuthFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-auth-profiles");
    click_named(window, "auth-profile-name");
    click_empty_space_below(window, "new-auth-profile");

    let focus = window.update(|_, cx| {
        use super::form_section::FormSection;
        match &settings.read(cx).active_section_entity {
            ActiveSettingsSection::AuthProfiles(section) => {
                FormSection::focus_area(section.read(cx))
            }
            _ => unreachable!("the auth profiles section is open"),
        }
    });
    assert_eq!(focus, AuthFocus::ProfileList, "the list has the keyboard");

    window.simulate_keystrokes("i");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).import_visible),
        "`i` opens Import after the click on empty list space"
    );
}

#[gpui::test]
fn clicking_empty_hook_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    let (settings, window) = open_section_by_click(cx, "settings-nav-hooks");
    click_named(window, "hook-id");
    click_empty_space_below(window, "new-hook");

    let focus = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.read(cx).hook_focus,
        _ => unreachable!("the hooks section is open"),
    });
    assert_eq!(focus, HookFocus::List, "the list has the keyboard");

    window.simulate_keystrokes("n");
    window.run_until_parked();
    let focus = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.read(cx).hook_focus,
        _ => unreachable!("the hooks section is open"),
    });
    assert_eq!(focus, HookFocus::Form, "`n` opens a new hook from the list");
}

#[gpui::test]
fn clicking_empty_service_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-services");
    window.simulate_keystrokes("n");
    window.run_until_parked();
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            use super::form_section::FormSection;
            FormSection::focus_current_field(section, window, cx);
        });
    });
    window.run_until_parked();
    click_empty_space_below(window, "new-service");

    let focus = window.update(|_, cx| section.read(cx).svc_focus);
    assert_eq!(focus, ServiceFocus::List, "the list has the keyboard");

    window.simulate_keystrokes("n");
    window.run_until_parked();
    let focus = window.update(|_, cx| section.read(cx).svc_focus);
    assert_eq!(
        focus,
        ServiceFocus::Form,
        "`n` opens a new service from the list"
    );
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn clicking_empty_mcp_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::mcp_section::McpFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-mcp-clients");
    window.simulate_keystrokes("n");
    window.run_until_parked();
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::McpClients(section) => section.clone(),
        _ => unreachable!("the MCP clients section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            use super::form_section::FormSection;
            FormSection::focus_current_field(section, window, cx);
        });
    });
    window.run_until_parked();

    let list = window
        .debug_bounds("mcp-clients-list")
        .expect("the MCP list draws");
    window.simulate_click(list.center(), gpui::Modifiers::none());
    window.run_until_parked();

    let focus = window.update(|_, cx| {
        use super::form_section::FormSection;
        FormSection::focus_area(section.read(cx))
    });
    assert_eq!(focus, McpFocus::List, "the list has the keyboard");

    window.simulate_keystrokes("n");
    window.run_until_parked();
    let focus = window.update(|_, cx| {
        use super::form_section::FormSection;
        FormSection::focus_area(section.read(cx))
    });
    assert_eq!(
        focus,
        McpFocus::Form,
        "`n` opens a new client from the list"
    );
}

#[gpui::test]
fn clicking_empty_driver_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::drivers_section::DriversFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-drivers");
    window.simulate_keystrokes("g enter");
    window.run_until_parked();
    click_named(window, "drv-override-refresh-interval");
    click_named(window, "drv-refresh-interval");

    let last_row = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Drivers(section) => section
            .read(cx)
            .drv_entries
            .last()
            .expect("a driver entry")
            .driver_key
            .clone(),
        _ => unreachable!("the drivers section is open"),
    });
    let row_id: &'static str = Box::leak(format!("settings-driver-{last_row}").into_boxed_str());
    let row = window
        .debug_bounds(row_id)
        .expect("the last driver row draws");
    let empty_space = gpui::point(
        row.origin.x + gpui::px(30.0),
        row.origin.y + row.size.height + gpui::px(80.0),
    );
    window.simulate_click(empty_space, gpui::Modifiers::none());
    window.run_until_parked();

    let (focus, selected) = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Drivers(section) => {
            let section = section.read(cx);
            (section.drv_focus, section.drv_selected_idx)
        }
        _ => unreachable!("the drivers section is open"),
    });
    assert_eq!(focus, DriversFocus::List, "the list has the keyboard");

    window.simulate_keystrokes("j");
    window.run_until_parked();
    let selected_after = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Drivers(section) => section.read(cx).drv_selected_idx,
        _ => unreachable!("the drivers section is open"),
    });
    assert_ne!(
        selected_after, selected,
        "`j` moves the list cursor after the click on empty list space"
    );
}

#[gpui::test]
fn clicking_empty_keybindings_list_space_gives_the_list_the_keyboard(cx: &mut TestAppContext) {
    use super::keybindings_section::{KeybindingsSection, KeybindingsSelection};

    let (settings, window) = open_section_by_click(cx, "settings-nav-keybindings");
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Keybindings(section) => section.clone(),
        _ => unreachable!("the keybindings section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section: &mut KeybindingsSection, cx| {
            section.keybindings_expanded.clear();
            section.keybindings_selection = KeybindingsSelection::Context(0);
            let filter = section.keybindings_filter.clone();
            filter.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
        });
    });
    window.run_until_parked();
    window.simulate_keystrokes("a");
    window.run_until_parked();

    let close = window
        .debug_bounds("settings-close")
        .expect("the footer close button draws");
    let empty_space = gpui::point(gpui::px(600.0), close.origin.y - gpui::px(100.0));
    window.simulate_click(empty_space, gpui::Modifiers::none());
    window.run_until_parked();

    let before = window.update(|_, cx| section.read(cx).keybindings_selection);
    window.simulate_keystrokes("j");
    window.run_until_parked();
    let after = window.update(|_, cx| section.read(cx).keybindings_selection);
    assert_ne!(
        after, before,
        "`j` moves the keybindings list after the click on empty list space"
    );
}

/// A press on a list button keeps the button's own behaviour: the New
/// service button clears the form and does not hand the keyboard to the list.
#[gpui::test]
fn a_service_list_button_keeps_its_own_behaviour(cx: &mut TestAppContext) {
    use super::services_section::ServiceFocus;

    let (settings, window) = open_section_by_click(cx, "settings-nav-services");
    window.simulate_keystrokes("n");
    window.run_until_parked();
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|window, cx| {
        section.update(cx, |section, cx| {
            use super::form_section::FormSection;
            FormSection::focus_current_field(section, window, cx);
        });
    });
    window.run_until_parked();

    click_named(window, "new-service");

    let focus = window.update(|_, cx| section.read(cx).svc_focus);
    assert_eq!(
        focus,
        ServiceFocus::Form,
        "the New button keeps today's behaviour"
    );
}

fn assert_row_press_moves_the_keyboard_to_the_content(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    row_id: &'static str,
) {
    click_named(window, row_id);
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "a row press moves the keyboard from the sidebar to the content"
    );
    window.simulate_keystrokes("j");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "`j` does not go back to the sidebar after a row press"
    );
}

fn assert_button_press_moves_the_keyboard_to_the_content(
    settings: &Entity<SettingsCoordinator>,
    window: &mut VisualTestContext,
    button_id: &'static str,
) {
    click_named(window, button_id);
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "a list button press moves the keyboard from the sidebar to the content"
    );
    window.simulate_keystrokes("j");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| settings.read(cx).focus_area) == SettingsFocus::Content,
        "`j` does not go back to the sidebar after a list button press"
    );
}

#[gpui::test]
fn an_ssh_tunnel_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    let id = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let id = uuid::Uuid::new_v4();
            settings.app_state.update(cx, |state, _| {
                state.add_ssh_tunnel(datatab_core::SshTunnelProfile {
                    id,
                    name: "alpha".to_string(),
                    config: datatab_core::SshTunnelConfig {
                        host: "alpha.example.com".to_string(),
                        port: 22,
                        user: "deploy".to_string(),
                        auth_method: datatab_core::SshAuthMethod::PrivateKey { key_path: None },
                        ssh_config_host: None,
                    },
                    save_secret: true,
                });
            });
            id
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    let row_id: &'static str = Box::leak(format!("ssh-tunnel-item-{id}").into_boxed_str());
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, row_id);
}

#[gpui::test]
fn a_proxy_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    let ids = add_proxies(&settings, window, &["alpha"]);
    let row_id: &'static str = Box::leak(format!("proxy-item-{}", ids[0]).into_boxed_str());
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, row_id);
}

#[gpui::test]
fn an_auth_profile_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::AuthProfiles);
    let id = window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            let id = uuid::Uuid::new_v4();
            settings.app_state.update(cx, |state, _| {
                state.add_auth_profile(datatab_core::AuthProfile {
                    id,
                    name: "alpha".to_string(),
                    provider_id: "generic".to_string(),
                    fields: std::collections::HashMap::new(),
                    secret_fields: std::collections::HashMap::new(),
                    enabled: true,
                });
            });
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(datatab_ui_base::AppStateChanged));
            id
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    let row_id: &'static str = Box::leak(format!("auth-profile-item-{id}").into_boxed_str());
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, row_id);
}

#[gpui::test]
fn a_hook_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Hooks(section) => section.clone(),
        _ => unreachable!("the hooks section is open"),
    });
    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            section.hook_definitions.insert(
                "alpha".to_string(),
                datatab_app::config_loader::EditableGlobalHook {
                    id: None,
                    hook: datatab_core::ConnectionHook {
                        enabled: true,
                        kind: datatab_core::HookKind::Command {
                            command: "true".to_string(),
                            args: Vec::new(),
                        },
                        cwd: None,
                        env: std::collections::HashMap::new(),
                        inherit_env: true,
                        env_denylist: Vec::new(),
                        timeout_ms: None,
                        execution_mode: datatab_core::HookExecutionMode::Blocking,
                        ready_signal: None,
                        on_failure: datatab_core::HookFailureMode::Warn,
                    },
                },
            );
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, "hook-item-alpha");
}

#[gpui::test]
fn a_service_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    let section = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Services(section) => section.clone(),
        _ => unreachable!("the services section is open"),
    });
    window.update(|_, cx| {
        section.update(cx, |section, cx| {
            section.svc_services.push(datatab_core::ServiceConfig {
                socket_id: "alpha.sock".to_string(),
                enabled: true,
                command: Some("datatab-driver-host".to_string()),
                args: Vec::new(),
                env: std::collections::HashMap::new(),
                startup_timeout_ms: None,
                kind: datatab_core::RpcServiceKind::Driver,
                api_contract: None,
            });
            cx.notify();
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, "svc-item-0");
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn an_mcp_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    window.update(|_, cx| {
        settings.update(cx, |settings, cx| {
            settings.app_state.update(cx, |state, _| {
                let _ = state.upsert_mcp_trusted_client(datatab_mcp::TrustedClientDto {
                    id: "alpha".to_string(),
                    name: "alpha".to_string(),
                    issuer: None,
                    active: true,
                });
            });
            settings
                .app_state
                .update(cx, |_, cx| cx.emit(datatab_ui_base::AppStateChanged));
        });
    });
    window.run_until_parked();
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    assert_row_press_moves_the_keyboard_to_the_content(
        &settings,
        window,
        "master-detail-row-alpha",
    );
}

#[gpui::test]
fn a_driver_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Drivers);
    let driver_key = window.update(|_, cx| match &settings.read(cx).active_section_entity {
        ActiveSettingsSection::Drivers(section) => section
            .read(cx)
            .drv_entries
            .first()
            .expect("a driver entry")
            .driver_key
            .clone(),
        _ => unreachable!("the drivers section is open"),
    });
    let row_id: &'static str = Box::leak(format!("settings-driver-{driver_key}").into_boxed_str());
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, row_id);
}

#[gpui::test]
fn a_keybindings_row_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Keybindings);
    assert_row_press_moves_the_keyboard_to_the_content(&settings, window, "context-Global");
}

#[gpui::test]
fn an_ssh_tunnel_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::SshTunnels);
    assert_button_press_moves_the_keyboard_to_the_content(&settings, window, "new-ssh-tunnel");
}

#[gpui::test]
fn a_proxy_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Proxies);
    assert_button_press_moves_the_keyboard_to_the_content(&settings, window, "new-proxy");
}

#[gpui::test]
fn an_auth_profile_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::AuthProfiles);
    assert_button_press_moves_the_keyboard_to_the_content(&settings, window, "new-auth-profile");
}

#[gpui::test]
fn a_hook_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Hooks);
    assert_button_press_moves_the_keyboard_to_the_content(&settings, window, "new-hook");
}

#[gpui::test]
fn a_service_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::Services);
    assert_button_press_moves_the_keyboard_to_the_content(&settings, window, "new-service");
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn an_mcp_button_press_moves_the_keyboard_to_the_content(cx: &mut TestAppContext) {
    let (settings, window) = open_settings(cx, SettingsSectionId::McpClients);
    assert_button_press_moves_the_keyboard_to_the_content(
        &settings,
        window,
        "master-detail-list-new-action",
    );
}
