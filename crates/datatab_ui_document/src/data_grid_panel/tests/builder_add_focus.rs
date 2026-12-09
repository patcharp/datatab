//! The SQL query builder's add buttons move the keyboard to the row they add
//! (#745): "+ Group" gives it to the rail on the new empty group, and a join's
//! "+ Condition" to the new condition's left field.

use super::rail_keys::{context, host_in_rail, keys};
use super::*;
use crate::keyboard_test_support::init_keyboard_runtime;
use crate::query_builder::QueryBuilderPanel;
use datatab_app::keymap::ContextId;
use datatab_core::{DatabaseCategory, FilterNode, JoinFilterNode, JoinOn, QueryCapabilities};
use gpui::{AppContext as _, Entity, Focusable as _, Modifiers, MouseButton, VisualTestContext};

/// A relational table beside its builder rail, whose driver declares joins.
fn relational_grid(cx: &mut TestAppContext) -> (Entity<DataGridPanel>, &mut VisualTestContext) {
    init_keyboard_runtime(cx);
    let capabilities = QueryCapabilities {
        supports_joins: true,
        ..QueryCapabilities::default()
    };
    let (app_state, profile_id) = register_builder_stub_connection(
        cx,
        DatabaseCategory::Relational,
        datatab_core::QueryLanguage::Sql,
        Some(capabilities),
    );

    host_in_rail(cx, move |window, cx| {
        let source = DataSource::Table {
            profile_id,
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

fn query_builder(
    grid: &Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> Entity<QueryBuilderPanel> {
    window.update(|_, cx| {
        grid.read(cx)
            .builder
            .builder_panel
            .clone()
            .expect("the query builder is open")
    })
}

/// A pointer click as the app sees it: a mouse-down frame, then the mouse-up
/// that runs the button's click handler.
fn click(window: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    window.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    window.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
}

/// The node ids of the predicates in the first join's condition group.
fn join_condition_ids(panel: &QueryBuilderPanel) -> Vec<u64> {
    match panel.join_rows.first().map(|row| &row.on) {
        Some(JoinOn::Conditions(JoinFilterNode::Group { children, .. })) => children
            .iter()
            .filter_map(|child| match child {
                JoinFilterNode::Predicate(predicate) => Some(predicate.node_id),
                JoinFilterNode::Group { .. } => None,
            })
            .collect(),
        _ => panic!("the first join has a condition group"),
    }
}

fn all_join_condition_ids(node: &JoinFilterNode, ids: &mut Vec<u64>) {
    match node {
        JoinFilterNode::Predicate(predicate) => ids.push(predicate.node_id),
        JoinFilterNode::Group { children, .. } => {
            for child in children {
                all_join_condition_ids(child, ids);
            }
        }
    }
}

fn is_focused(
    window: &mut VisualTestContext,
    state: &Entity<gpui_component::input::EditorState>,
) -> bool {
    window.update(|window, cx| state.read(cx).focus_handle(cx).is_focused(window))
}

/// Clicking "+ Group" while a filter field holds the keyboard gives the
/// keyboard to the rail on the new empty group, not to the old field.
#[gpui::test]
fn adding_a_filter_group_by_click_moves_the_keyboard_to_its_rail_row(cx: &mut TestAppContext) {
    let (grid, window) = relational_grid(cx);
    window.update(|window, cx| {
        grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
    });
    window.run_until_parked();

    keys(window, "ctrl-l j a");
    let builder = query_builder(&grid, window);
    let first_id = window.update(
        |_, cx| match builder.read(cx).current_spec.filter.as_ref() {
            Some(FilterNode::Group { children, .. }) => match children.first() {
                Some(FilterNode::Predicate(predicate)) => predicate.node_id,
                _ => panic!("the first filter is a predicate"),
            },
            _ => panic!("the filter tree exists"),
        },
    );
    let first_column = window
        .update(|_, cx| {
            builder
                .read(cx)
                .predicate_column_input_states
                .get(&first_id)
                .cloned()
        })
        .expect("the first filter draws its column field");
    assert!(
        is_focused(window, &first_column),
        "A puts the keyboard in the first filter's column field"
    );

    let add = window
        .debug_bounds("qb-grp-add-grp")
        .expect("the root filter group draws its + Group link");
    click(window, add.center());

    let (cursor, children) = window.update(|_, cx| {
        let panel = builder.read(cx);
        let children = match panel.current_spec.filter.as_ref() {
            Some(FilterNode::Group { children, .. }) => children.clone(),
            _ => panic!("the filter tree exists"),
        };
        (panel.rail.cursor_row().map(|row| row.to_string()), children)
    });

    assert_eq!(children.len(), 2, "+ Group adds a second child");
    assert!(
        matches!(children.last(), Some(FilterNode::Group { children, .. }) if children.is_empty()),
        "the new group is empty"
    );
    assert_eq!(
        cursor.as_deref(),
        Some("where-group-1"),
        "the rail cursor lands on the new group"
    );
    assert!(
        window.update(|window, cx| {
            builder
                .read(cx)
                .focus_handle
                .as_ref()
                .is_some_and(|handle| handle.is_focused(window))
        }),
        "the rail on the new group takes the keyboard"
    );
    assert!(
        !is_focused(window, &first_column),
        "the keyboard leaves the old filter field"
    );
    assert_eq!(context(&grid, window), ContextId::QueryBuilder);
}

/// Clicking "+ Condition" while a join field holds the keyboard moves the
/// keyboard to the new condition's left field.
#[gpui::test]
fn adding_a_join_condition_by_click_moves_the_keyboard_to_the_new_left_field(
    cx: &mut TestAppContext,
) {
    let (grid, window) = relational_grid(cx);
    window.update(|window, cx| {
        grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
    });
    window.run_until_parked();
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(1600.0)));
    window.run_until_parked();

    let add_join = window
        .debug_bounds("qb-add-join")
        .expect("the joins section draws its + Add join button");
    click(window, add_join.center());

    let builder = query_builder(&grid, window);
    let first_id = window
        .update(|_, cx| join_condition_ids(builder.read(cx)))
        .first()
        .copied()
        .expect("the new join has a condition");
    let first_left = window
        .update(|_, cx| {
            builder
                .read(cx)
                .join_cond_left_inputs
                .get(&first_id)
                .cloned()
        })
        .expect("the first condition draws its left field");

    window.update(|window, cx| {
        window.activate_window();
        first_left.update(cx, |state, cx| state.focus(window, cx));
    });
    window.run_until_parked();
    assert!(
        is_focused(window, &first_left),
        "the left field holds the keyboard"
    );

    let add = window
        .debug_bounds("qb-join-grp-add-cond-0")
        .expect("the join group draws its + Condition button");
    click(window, add.center());

    let ids = window.update(|_, cx| join_condition_ids(builder.read(cx)));
    assert_eq!(ids.len(), 2, "+ Condition adds a second condition");
    let second_id = *ids.last().expect("the second condition exists");
    let second_left = window
        .update(|_, cx| {
            builder
                .read(cx)
                .join_cond_left_inputs
                .get(&second_id)
                .cloned()
        })
        .expect("the new condition draws its left field");

    let cursor = window.update(|_, cx| {
        builder
            .read(cx)
            .rail
            .cursor_row()
            .map(|row| row.to_string())
    });
    assert_eq!(
        cursor.as_deref(),
        Some(format!("join-0-condition-{second_id}").as_str()),
        "the rail cursor lands on the new condition"
    );
    assert!(
        is_focused(window, &second_left),
        "the keyboard moves to the new condition's left field"
    );
    assert!(
        !is_focused(window, &first_left),
        "the keyboard leaves the first condition's left field"
    );

    window.simulate_input("orders.id");
    window.run_until_parked();
    let lefts = window.update(|_, cx| {
        let panel = builder.read(cx);
        match panel.join_rows.first().map(|row| &row.on) {
            Some(JoinOn::Conditions(JoinFilterNode::Group { children, .. })) => children
                .iter()
                .filter_map(|child| match child {
                    JoinFilterNode::Predicate(predicate) => Some(predicate.left.clone()),
                    JoinFilterNode::Group { .. } => None,
                })
                .collect::<Vec<_>>(),
            _ => panic!("the first join has a condition group"),
        }
    });
    assert_eq!(
        lefts,
        vec![String::new(), "orders.id".to_string()],
        "typing fills the new condition, not the first"
    );
    assert_eq!(context(&grid, window), ContextId::QueryBuilder);
}

/// Clicking the join's "+ Group" adds a subgroup whose one condition carries
/// the first editable field, and the keyboard moves there.
#[gpui::test]
fn adding_a_join_group_by_click_moves_the_keyboard_to_its_new_left_field(cx: &mut TestAppContext) {
    let (grid, window) = relational_grid(cx);
    window.update(|window, cx| {
        grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
    });
    window.run_until_parked();
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(1600.0)));
    window.run_until_parked();

    let add_join = window
        .debug_bounds("qb-add-join")
        .expect("the joins section draws its + Add join button");
    click(window, add_join.center());
    let builder = query_builder(&grid, window);

    let add_group = window
        .debug_bounds("qb-join-grp-add-grp-0")
        .expect("the join group draws its + Group button");
    click(window, add_group.center());

    let ids = window.update(|_, cx| {
        let mut ids = Vec::new();
        if let Some(JoinOn::Conditions(root)) =
            builder.read(cx).join_rows.first().map(|row| &row.on)
        {
            all_join_condition_ids(root, &mut ids);
        }
        ids
    });
    assert_eq!(ids.len(), 2, "+ Group adds a subgroup with a condition");
    let new_id = *ids.last().expect("the new condition exists");
    let new_left = window
        .update(|_, cx| builder.read(cx).join_cond_left_inputs.get(&new_id).cloned())
        .expect("the new condition draws its left field");
    let first_left = window
        .update(|_, cx| builder.read(cx).join_cond_left_inputs.get(&ids[0]).cloned())
        .expect("the first condition draws its left field");

    assert!(
        is_focused(window, &new_left),
        "the keyboard moves to the new condition's left field"
    );
    assert!(
        !is_focused(window, &first_left),
        "the keyboard leaves the first condition's left field"
    );
}

/// A adds a join condition from the rail and puts the keyboard in its left
/// field.
#[gpui::test]
fn adding_a_join_condition_by_key_puts_the_keyboard_in_its_left_field(cx: &mut TestAppContext) {
    let (grid, window) = relational_grid(cx);
    window.update(|window, cx| {
        grid.update(cx, |grid, cx| grid.open_query_builder(window, cx));
    });
    window.run_until_parked();
    window.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(1600.0)));
    window.run_until_parked();

    let add_join = window
        .debug_bounds("qb-add-join")
        .expect("the joins section draws its + Add join button");
    click(window, add_join.center());
    let builder = query_builder(&grid, window);
    let first_id = window
        .update(|_, cx| join_condition_ids(builder.read(cx)))
        .first()
        .copied()
        .expect("the new join has a condition");

    window.update(|window, cx| {
        window.activate_window();
        builder.update(cx, |panel, cx| {
            use datatab_components::composites::RailOwner as _;
            let rows = panel.rail_rows(cx);
            panel.rail.place_on(&rows, "join-0-group-", None);
            panel.focus_rail(window, cx);
        });
    });
    window.run_until_parked();

    keys(window, "a");

    let ids = window.update(|_, cx| join_condition_ids(builder.read(cx)));
    assert_eq!(ids.len(), 2, "A adds a second condition");
    let second_id = *ids.last().expect("the second condition exists");
    let (new_focused, old_focused) = window.update(|window, cx| {
        let panel = builder.read(cx);
        (
            panel
                .join_cond_left_inputs
                .get(&second_id)
                .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window)),
            panel
                .join_cond_left_inputs
                .get(&first_id)
                .is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window)),
        )
    });
    assert!(
        new_focused,
        "A puts the keyboard in the new condition's left field"
    );
    assert!(!old_focused, "the first condition's field gives it up");
}
