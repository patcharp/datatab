//! The query builder rails driven from the keyboard, beside a grid hosted
//! as the workspace hosts it.

use super::*;
use crate::keyboard_test_support::init_keyboard_runtime;
use crate::query_builder::QueryBuilderPanel;
use datatab_app::keymap::ContextId;
use datatab_core::{Comparator, FilterNode};

/// A two-row table beside its inspector rail, under the app keymap, with
/// the table focused.
pub(super) fn host_table_grid_with_rail(
    cx: &mut TestAppContext,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    init_keyboard_runtime(cx);
    let app_state = isolated_test_app_state(cx);

    host_in_rail(cx, move |window, cx| {
        let source = DataSource::Table {
            profile_id: Uuid::nil(),
            database: Some("app".to_string()),
            table: TableRef::with_schema("public", "users"),
            pagination: Pagination::default(),
            order_by: Vec::new(),
            total_rows: Some(2),
        };
        cx.new(|cx| {
            let mut panel =
                DataGridPanel::new_internal(source, app_state, vec!["id".to_string()], window, cx);
            panel.set_result(keyed_result(&["1", "2"]), cx);
            panel
        })
    })
}

/// Hosts the grid `build` makes beside its inspector rail, as the workspace
/// hosts it, with keyboard focus on the grid (its table when it has one).
pub(crate) fn host_in_rail(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut gpui::Window, &mut gpui::App) -> gpui::Entity<DataGridPanel> + 'static,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    let slot: Rc<RefCell<Option<gpui::Entity<DataGridPanel>>>> = Rc::default();

    let (_, window) = cx.add_window_view({
        let slot = slot.clone();
        move |window, cx| {
            let panel = build(window, cx);
            slot.replace(Some(panel.clone()));

            let host = cx.new(|cx| {
                let subscription = cx.subscribe(
                    &panel,
                    |host: &mut RailHost, _, event: &DataGridEvent, cx| match event {
                        DataGridEvent::OpenInspector { content, .. } => {
                            host.rail = Some(content.clone());
                            cx.notify();
                        }
                        DataGridEvent::CloseInspector => {
                            host.rail = None;
                            cx.notify();
                        }
                        _ => {}
                    },
                );

                RailHost {
                    panel: panel.clone(),
                    rail: None,
                    _subscription: subscription,
                }
            });

            Root::new(host, window, cx)
        }
    });
    window.run_until_parked();

    let panel = slot
        .borrow()
        .clone()
        .expect("the window builder stores the grid");
    window.update(|window, cx| {
        let grid = panel.read(cx);
        let focus_handle = grid
            .grid_table
            .table_state
            .as_ref()
            .map(|state| state.read(cx).focus_handle().clone())
            .unwrap_or_else(|| grid.focus_handle.clone());
        focus_handle.focus(window, cx);
    });
    window.run_until_parked();

    (panel, window)
}

pub(crate) fn keys(window: &mut VisualTestContext, keys: &str) {
    for key in keys.split(' ') {
        window.simulate_keystrokes(key);
        window.run_until_parked();
    }
}

pub(crate) fn context(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> ContextId {
    window.update(|_, cx| panel.read(cx).active_context(cx))
}

fn sql_builder(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> gpui::Entity<QueryBuilderPanel> {
    window.update(|_, cx| {
        panel
            .read(cx)
            .builder
            .builder_panel
            .clone()
            .expect("the builder is open")
    })
}

fn cursor_row(
    builder: &gpui::Entity<QueryBuilderPanel>,
    window: &mut VisualTestContext,
) -> Option<String> {
    window.update(|_, cx| {
        builder
            .read(cx)
            .rail
            .cursor_row()
            .map(|row| row.to_string())
    })
}

/// The single WHERE predicate of the builder's spec.
fn only_predicate(
    builder: &gpui::Entity<QueryBuilderPanel>,
    window: &mut VisualTestContext,
) -> Option<datatab_core::Predicate> {
    window.update(|_, cx| match &builder.read(cx).current_spec.filter {
        Some(FilterNode::Group { children, .. }) => match children.as_slice() {
            [FilterNode::Predicate(predicate)] => Some(predicate.clone()),
            _ => None,
        },
        _ => None,
    })
}

/// Leaves a text field of the rail: Escape closes a completion list first,
/// then hands the keyboard back to the rail.
pub(crate) fn leave_field(
    builder: &gpui::Entity<QueryBuilderPanel>,
    window: &mut VisualTestContext,
) {
    for _ in 0..2 {
        let on_rail = window.update(|window, cx| {
            builder
                .read(cx)
                .focus_handle
                .as_ref()
                .is_some_and(|handle| handle.is_focused(window))
        });
        if on_rail {
            return;
        }
        keys(window, "escape");
    }
}

/// Ctrl+L enters the SQL builder; A adds a WHERE condition and the cursor
/// follows it; the column, operator and value are filled with Enter, the
/// operator list and typing; Ctrl+Enter runs it through the same path as the
/// Run button; X removes the condition; Escape leaves the rail.
#[gpui::test]
fn the_sql_builder_adds_fills_runs_and_removes_a_condition_by_keys(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);

    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();

    keys(window, "ctrl-l");
    assert_eq!(
        context(&panel, window),
        ContextId::QueryBuilder,
        "Ctrl+L moves the keyboard into the builder"
    );
    let builder = sql_builder(&panel, window);

    keys(window, "j");
    assert_eq!(cursor_row(&builder, window).as_deref(), Some("where-empty"));

    keys(window, "a");
    let predicate = only_predicate(&builder, window).expect("A adds a condition");
    let row = format!("where-predicate-{}", predicate.node_id);
    assert_eq!(
        cursor_row(&builder, window),
        Some(row.clone()),
        "the cursor moves onto the new condition"
    );

    keys(window, "enter");
    assert_eq!(
        context(&panel, window),
        ContextId::QueryBuilder,
        "a text field keeps the rail's context"
    );
    window.simulate_input("users.name");
    window.run_until_parked();
    leave_field(&builder, window);

    keys(window, "l enter j enter");
    keys(window, "l enter");
    window.simulate_input("bob");
    window.run_until_parked();
    leave_field(&builder, window);

    let predicate = only_predicate(&builder, window).expect("the condition stays");
    assert_eq!(predicate.column, "name", "the column was typed");
    assert_ne!(
        predicate.comparator,
        Comparator::Eq,
        "the operator was picked from its list"
    );
    assert_eq!(
        predicate.value,
        datatab_core::PredicateValue::Single(datatab_core::LiteralValue::Text("bob".to_string())),
        "the value was typed"
    );

    keys(window, "ctrl-enter");
    assert!(
        window.update(|_, cx| panel.read(cx).builder.filter_input_hidden),
        "Ctrl+Enter applies the builder's query like Run"
    );

    keys(window, "x");
    assert!(
        only_predicate(&builder, window).is_none(),
        "X removes the condition"
    );

    keys(window, "escape");
    assert_eq!(context(&panel, window), ContextId::Results);
}

/// M lists the cursor row's actions and the rail's own; its entries run
/// with the context-menu keys, and Escape closes it.
#[gpui::test]
fn m_opens_the_sql_builder_menu_and_runs_an_entry(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);

    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    keys(window, "ctrl-l j");
    let builder = sql_builder(&panel, window);

    keys(window, "m");
    assert_eq!(context(&panel, window), ContextId::ContextMenu);
    let labels = window.update(|_, cx| builder.read(cx).rail.menu_labels());
    assert_eq!(
        labels.first().map(|label| label.to_string()),
        Some(datatab_i18n::t!("composites.rail.add")),
        "the cursor row's actions come first"
    );
    assert!(
        labels
            .iter()
            .any(|label| label.as_ref() == datatab_i18n::t!("document.query_builder.status.run")),
        "the rail's Run is listed: {labels:?}"
    );

    keys(window, "escape");
    assert_eq!(context(&panel, window), ContextId::QueryBuilder);

    keys(window, "m enter");
    assert!(
        only_predicate(&builder, window).is_some(),
        "the first entry, Add, added a condition"
    );
    assert_eq!(context(&panel, window), ContextId::QueryBuilder);
}

/// Ctrl+Enter in DELETE mode asks for the same mutation run the Run button
/// asks for, so the grid's no-WHERE confirmation and mutation policy apply
/// to it unchanged.
#[gpui::test]
fn ctrl_enter_in_delete_mode_requests_the_run_button_mutation(cx: &mut TestAppContext) {
    use crate::query_builder::{BuilderEvent, BuilderMode};

    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    keys(window, "ctrl-l");
    let builder = sql_builder(&panel, window);

    let requested: Rc<RefCell<Vec<datatab_core::VisualMutationSpec>>> = Rc::default();
    let _subscription = window.update(|_, cx| {
        builder.update(cx, |builder, cx| {
            builder.switch_builder_mode(BuilderMode::Delete, cx)
        });
        let requested = requested.clone();
        cx.subscribe(&builder, move |_, event: &BuilderEvent, _| {
            if let BuilderEvent::MutationRunRequested { spec, .. } = event {
                requested.borrow_mut().push(spec.as_ref().clone());
            }
        })
    });
    window.run_until_parked();

    keys(window, "ctrl-enter");

    let requested = requested.borrow();
    assert_eq!(requested.len(), 1, "Ctrl+Enter requests one mutation run");
    assert!(
        matches!(requested[0].kind, datatab_core::MutationKind::Delete),
        "the DELETE the Run button would request"
    );
    assert!(
        requested[0].filter.is_none(),
        "without WHERE, left to the grid's no-WHERE confirmation"
    );
}

/// With Vim mode on, the SQL preview takes Vim motions and stays unchanged:
/// `l` and `w` move the cursor, `x` deletes nothing.
#[gpui::test]
fn the_sql_preview_takes_vim_motions(cx: &mut TestAppContext) {
    cx.update(|cx| datatab_components::vim::set_vim_enabled(cx, true));
    let (panel, window) = host_table_grid_with_rail(cx);

    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);

    let preview = window.update(|_, cx| {
        builder
            .read(cx)
            .sql_preview_state
            .clone()
            .expect("the builder has a preview")
    });
    window.update(|window, cx| {
        preview.update(cx, |state, cx| {
            state.set_value("SELECT id FROM users", window, cx);
            state.set_selected_range(0..0, cx);
            state.focus(window, cx);
        });
    });
    window.run_until_parked();
    let before = window.update(|_, cx| preview.read(cx).value().to_string());

    keys(window, "l x");
    let (text, cursor) = window.update(|_, cx| {
        (
            preview.read(cx).value().to_string(),
            preview.read(cx).cursor(),
        )
    });
    assert_eq!(text, before, "the preview is read-only");
    assert_eq!(cursor, 1, "l moved the cursor");
}

/// A builder text field focused by the pointer (a click, not Ctrl+L) must make
/// the grid report the builder's key context, so the sidebar's letters do not
/// run as shortcuts while the user types.
#[gpui::test]
fn a_pointer_focused_builder_field_reports_the_query_builder_context(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);
    let limit = window
        .update(|_, cx| builder.read(cx).limit_input_state.clone())
        .expect("the builder draws its limit field");

    window.update(|window, cx| {
        window.activate_window();
        limit.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        context(&panel, window),
        ContextId::QueryBuilder,
        "a builder field focused by the pointer keeps the builder's key context"
    );
}

/// A click on a builder control moves the rail cursor onto it, so the next
/// Down and Enter keep working the control the pointer chose instead of
/// jumping back to the first row.
#[gpui::test]
fn clicking_a_filter_operator_puts_the_rail_cursor_on_it(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);

    keys(window, "ctrl-l j a");
    let predicate = only_predicate(&builder, window).expect("A adds a condition");
    let row = format!("where-predicate-{}", predicate.node_id);
    // The keyboard cursor starts nowhere, as after a pointer added the row.
    window.update(|_, cx| builder.update(cx, |builder, _| builder.rail.reset()));
    assert_eq!(cursor_row(&builder, window), None);

    let selector = format!("qb-pred-cmp-dd-{}", predicate.node_id);
    let trigger = window
        .debug_bounds(selector.leak())
        .expect("the condition draws its operator dropdown");
    window.simulate_click(trigger.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert_eq!(
        cursor_row(&builder, window).as_deref(),
        Some(row.as_str()),
        "the rail cursor follows the control the pointer clicked"
    );
}

/// The "alias.column" entry of the Columns card is an `EditorState`, not an
/// `InputState`; it must still put the grid in the builder's key context when
/// the pointer focuses it, or its letters run grid shortcuts.
#[gpui::test]
fn a_pointer_focused_alias_column_field_reports_the_query_builder_context(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);
    window.update(|_, cx| {
        builder.update(cx, |builder, cx| {
            builder.set_all_columns(false, cx);
            builder.toggle_column_picker(cx);
        });
    });
    window.run_until_parked();
    let input = window
        .update(|_, cx| builder.read(cx).add_column_input_state.clone())
        .expect("the Columns card draws its alias.column entry");
    window.update(|window, cx| {
        window.activate_window();
        input.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();

    let (focused, tracked) = window.update(|window, cx| {
        use gpui::Focusable as _;
        (
            input.read(cx).focus_handle(cx).is_focused(window),
            builder.read(cx).text_input_has_focus(),
        )
    });
    assert!(focused, "the alias.column entry took the keyboard");
    assert!(tracked, "the builder tracked the alias.column entry");
    assert_eq!(
        context(&panel, window),
        ContextId::QueryBuilder,
        "the alias.column entry keeps the builder's key context"
    );
}

/// Closing the Columns picker hides its focused entry; the grid's keys must be
/// back even though the input never sent a blur.
#[gpui::test]
fn closing_the_column_picker_gives_the_grid_keys_back(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);
    window.update(|_, cx| {
        builder.update(cx, |builder, cx| {
            builder.set_all_columns(false, cx);
            builder.toggle_column_picker(cx);
        });
    });
    window.run_until_parked();
    let input = window
        .update(|_, cx| builder.read(cx).add_column_input_state.clone())
        .expect("the Columns card draws its alias.column entry");
    window.update(|window, cx| {
        window.activate_window();
        input.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();
    assert_eq!(context(&panel, window), ContextId::QueryBuilder);

    window.update(|_, cx| {
        builder.update(cx, |builder, cx| builder.toggle_column_picker(cx));
    });
    window.run_until_parked();

    assert_eq!(
        context(&panel, window),
        ContextId::Results,
        "a hidden field must not keep the builder's key context"
    );
}

/// A mode switch hides the previous mode's fields; the grid's keys must be
/// back even without a blur.
#[gpui::test]
fn switching_mode_gives_the_grid_keys_back(cx: &mut TestAppContext) {
    use crate::query_builder::BuilderMode;

    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);
    window.update(|_, cx| {
        builder.update(cx, |builder, cx| {
            builder.set_all_columns(false, cx);
            builder.toggle_column_picker(cx);
        });
    });
    window.run_until_parked();
    let input = window
        .update(|_, cx| builder.read(cx).add_column_input_state.clone())
        .expect("the Columns card draws its alias.column entry");
    window.update(|window, cx| {
        window.activate_window();
        input.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();
    assert_eq!(context(&panel, window), ContextId::QueryBuilder);

    window.update(|_, cx| {
        builder.update(cx, |builder, cx| {
            builder.switch_builder_mode(BuilderMode::Update, cx)
        });
    });
    window.run_until_parked();

    assert_eq!(
        context(&panel, window),
        ContextId::Results,
        "a mode switch must not leave the old mode's field owning the keys"
    );
}

/// Turning on "all columns (*)" hides the Columns card's alias.column entry;
/// the grid's keys must be back even though the input never sent a blur.
#[gpui::test]
fn turning_on_all_columns_gives_the_grid_keys_back(cx: &mut TestAppContext) {
    let (panel, window) = host_table_grid_with_rail(cx);
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();
    let builder = sql_builder(&panel, window);
    let input = window
        .update(|_, cx| builder.read(cx).add_column_input_state.clone())
        .expect("the builder keeps its alias.column entry");
    // Seed the remembered keyboard without a real focus, so no GPUI blur can
    // clear it: this is the no-blur path the fix must cover.
    window.update(|_, cx| {
        builder.update(cx, |builder, _| {
            builder.remember_input_focus_for_test(input.downgrade().into());
        });
    });
    assert!(window.update(|_, cx| builder.read(cx).text_input_has_focus()));
    assert_eq!(context(&panel, window), ContextId::QueryBuilder);

    window.update(|_, cx| {
        builder.update(cx, |builder, cx| builder.set_all_columns(true, cx));
    });

    assert_eq!(
        context(&panel, window),
        ContextId::Results,
        "a hidden column entry must not keep the builder's key context"
    );
}
