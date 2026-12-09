use super::*;
use datatab_components::components::data_table::model::CellValue;
use datatab_core::{DbKind, RowState, Value};
use datatab_test_support::fake_driver::{CrudOp, FakeDriver};

// === #763 — the grid after a SQL save that failed part way ===

/// A keyed `orders` grid holding ids 1 and 2, in a window that is never drawn,
/// so a queued reload stays observable instead of running at once.
fn two_row_panel(cx: &mut TestAppContext) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();

    let panel = window.update(|window, app| {
        let source = DataSource::Table {
            profile_id: Uuid::nil(),
            database: Some("app".to_string()),
            table: TableRef::with_schema("public", "orders"),
            pagination: Pagination::default(),
            order_by: Vec::new(),
            total_rows: Some(2),
        };

        let panel = app.new(|cx| {
            DataGridPanel::new_internal(
                source,
                app_state.clone(),
                vec!["id".to_string()],
                window,
                cx,
            )
        });
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    vec![key_column("id", true), key_column("name", false)],
                    vec![
                        vec![Value::Int(1), Value::Text("one".to_string())],
                        vec![Value::Int(2), Value::Text("two".to_string())],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
        });

        panel
    });

    (panel, window)
}

fn table_state(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> gpui::Entity<datatab_components::components::data_table::DataTableState> {
    window.update(|_, app| {
        panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("a table source builds a table state")
    })
}

/// Whether the failed save left a reload of the page queued that carries the
/// unsent edits over to the reloaded rows.
fn reload_keeping_edits_is_queued(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> bool {
    window.update(|_, app| {
        let panel = panel.read(app);
        panel.pending.refresh && panel.pending.refresh_keeps_edits
    })
}

fn process_pending_actions(panel: &gpui::Entity<DataGridPanel>, window: &mut VisualTestContext) {
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.process_pending_actions(window, cx);
        });
    });
    window.run_until_parked();
}

/// A later insert fails after the delete before it landed, so the grid must
/// reload: without one the deleted row stays on screen. The insert that never
/// landed stays staged for the user.
#[gpui::test]
fn a_failed_insert_after_a_landed_delete_reloads_and_keeps_the_insert(cx: &mut TestAppContext) {
    let (panel, window) = two_row_panel(cx);
    // The server after the delete: row 1 is gone and the failed insert never
    // arrived.
    let driver = FakeDriver::new(DbKind::SQLite).with_default_result(QueryResult::table(
        vec![key_column("id", true), key_column("name", false)],
        vec![vec![Value::Int(2), Value::Text("two".to_string())]],
        None,
        Duration::ZERO,
    ));
    register_fake_connection(&panel, window, &driver);

    let state = table_state(&panel, window);
    window.update(|_, app| {
        state.update(app, |state, cx| {
            state.edit_buffer_mut().mark_for_delete(0);
            // An insert with nothing to write, which the save refuses before it
            // reaches the driver.
            state
                .edit_buffer_mut()
                .add_pending_insert(vec![CellValue::null(), CellValue::null()]);
            cx.notify();
        });
        panel.update(app, |panel, cx| {
            panel.handle_save_all(vec![0], vec![0], Vec::new(), cx);
        });
    });

    // A table delete waits for its confirmation, as it always does.
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.confirm_delete(window, cx));
    });
    window.run_until_parked();

    assert!(
        !driver.stats().crud_ops.is_empty(),
        "the confirmed delete must reach the driver"
    );
    assert!(
        reload_keeping_edits_is_queued(&panel, window),
        "a delete that landed must reload the page even though the next insert failed"
    );
    assert!(
        !window.update(|_, app| panel.read(app).batch_op_in_flight),
        "a failed batch must not look like a write still in flight"
    );
    assert_eq!(
        window.update(|_, app| panel.read(app).pending_edit_counts(app)),
        (1, 0, 0),
        "the insert that failed stays staged"
    );

    process_pending_actions(&panel, window);

    window.update(|_, app| {
        assert_eq!(
            panel.read(app).result.rows,
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            "the deleted row must leave the grid"
        );
        assert_eq!(
            panel.read(app).pending_edit_counts(app),
            (1, 0, 0),
            "the reload keeps the unsent insert"
        );
    });
}

/// A later update fails after the insert before it landed. The grid must
/// reload so the landed insert stops looking unsaved and cannot be typed
/// again, and the failed row keeps its edits and its error.
#[gpui::test]
fn a_failed_update_after_a_landed_insert_reloads_and_keeps_the_failed_row(cx: &mut TestAppContext) {
    let (panel, window) = two_row_panel(cx);
    // The server after the insert: rows 1 and 2 unchanged, row 10 added.
    let driver = FakeDriver::new(DbKind::SQLite).with_default_result(QueryResult::table(
        vec![key_column("id", true), key_column("name", false)],
        vec![
            vec![Value::Int(1), Value::Text("one".to_string())],
            vec![Value::Int(2), Value::Text("two".to_string())],
            vec![Value::Int(10), Value::Text("ten".to_string())],
        ],
        None,
        Duration::ZERO,
    ));
    register_fake_connection(&panel, window, &driver);

    let state = table_state(&panel, window);
    window.update(|_, app| {
        state.update(app, |cx_state, cx| {
            cx_state
                .edit_buffer_mut()
                .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            // A value the row save refuses, so the update step fails after the
            // insert landed.
            cx_state
                .edit_buffer_mut()
                .set_cell(0, 1, CellValue::unsupported("xml"));
            cx.notify();
        });
        panel.update(app, |panel, cx| {
            panel.handle_save_all(Vec::new(), vec![0], vec![0], cx);
        });
    });
    window.run_until_parked();

    assert!(
        reload_keeping_edits_is_queued(&panel, window),
        "an insert that landed must reload the page when the next update fails"
    );
    assert_eq!(
        window.update(|_, app| panel.read(app).pending_edit_counts(app).0),
        0,
        "the landed insert must not be staged again"
    );
    assert!(
        window.update(|_, app| {
            matches!(
                state.read(app).edit_buffer().row_state(0),
                RowState::Error(_)
            )
        }),
        "the failed row keeps its error"
    );

    process_pending_actions(&panel, window);

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows.len(),
            3,
            "the reloaded page holds the row the insert added"
        );
        assert_eq!(
            panel.pending_edit_counts(app).0,
            0,
            "the reload does not stage the landed insert again"
        );
    });

    let state = table_state(&panel, window);
    window.update(|_, app| {
        let state = state.read(app);
        assert!(
            matches!(state.edit_buffer().row_state(0), RowState::Error(_)),
            "the reloaded row keeps the error the failed save left"
        );
        assert_eq!(
            state.edit_buffer().row_changes(0).len(),
            1,
            "the reloaded row keeps the value the failed save did not send"
        );
    });
}

/// A two-row `orders` grid in the keyboard host, connected to a fake driver
/// that records what a save writes.
fn hosted_two_row_orders(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<DataGridPanel>,
    &mut VisualTestContext,
    FakeDriver,
) {
    use crate::keyboard_test_support::{host_document, init_keyboard_runtime};

    init_keyboard_runtime(cx);
    let app_state = isolated_test_app_state(cx);

    let (host, window) = host_document(
        cx,
        move |window, cx| {
            cx.new(|cx| {
                let source = DataSource::Table {
                    profile_id: Uuid::nil(),
                    database: Some("app".to_string()),
                    table: TableRef::with_schema("public", "orders"),
                    pagination: Pagination::default(),
                    order_by: Vec::new(),
                    total_rows: Some(2),
                };

                let mut panel = DataGridPanel::new_internal(
                    source,
                    app_state.clone(),
                    vec!["id".to_string()],
                    window,
                    cx,
                );
                panel.set_result(
                    QueryResult::table(
                        vec![key_column("id", true), key_column("name", false)],
                        vec![
                            vec![Value::Int(1), Value::Text("one".to_string())],
                            vec![Value::Int(2), Value::Text("two".to_string())],
                        ],
                        None,
                        Duration::ZERO,
                    ),
                    cx,
                );
                panel
            })
        },
        |panel, cx| panel.active_context(cx),
        DataGridPanel::dispatch_command,
    );
    let panel = window.update(|_, cx| host.read(cx).document.clone());

    let driver = FakeDriver::new(DbKind::SQLite);
    register_fake_connection(&panel, window, &driver);

    (panel, window, driver)
}

/// Opens the inline editor on the cell at `row`, `col`, types `text` when
/// given and leaves the editor open, as a user does before saving.
fn edit_cell_without_committing(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
    row: usize,
    col: usize,
    text: Option<&str>,
) {
    use datatab_components::components::data_table::selection::CellCoord;

    window.update(|window, cx| {
        let table = panel
            .read(cx)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        table.update(cx, |table, cx| {
            assert!(
                table.start_editing(CellCoord::new(row, col), window, cx),
                "the cell at {row},{col} takes an editor"
            );
            if let Some(text) = text {
                let input = table.cell_input().cloned().expect("the inline editor");
                input.update(cx, |input, cx| {
                    input.set_value(text.to_string(), window, cx)
                });
            }
        });
    });
    window.run_until_parked();
}

/// The value the driver was asked to write to `name`, whichever write it was.
fn written_name(driver: &FakeDriver) -> Option<Value> {
    driver.stats().crud_ops.into_iter().find_map(|op| match op {
        CrudOp::Insert(insert) => insert
            .assignments
            .iter()
            .find(|assignment| assignment.name == "name")
            .map(|assignment| assignment.value.clone()),
        CrudOp::Update(patch) => patch
            .changes
            .iter()
            .find(|change| change.name == "name")
            .map(|change| change.value.clone()),
        _ => None,
    })
}

/// #790: Ctrl+S with a new row's cell editor still open must save the value
/// typed into it, the way Enter saves it.
#[gpui::test]
fn ctrl_s_saves_the_value_still_open_in_a_new_rows_editor(cx: &mut TestAppContext) {
    let (panel, window, driver) = hosted_two_row_orders(cx);

    window.update(|_, cx| {
        let table = panel
            .read(cx)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        table.update(cx, |table, _| {
            table
                .edit_buffer_mut()
                .add_pending_insert(vec![CellValue::int(10), CellValue::text("")]);
        });
    });
    edit_cell_without_committing(&panel, window, 2, 1, Some("typed"));

    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();

    assert_eq!(
        written_name(&driver),
        Some(Value::Text("typed".to_string())),
        "Ctrl+S must save the value typed into the new row"
    );
}

/// #790: Ctrl+S with an edited row's cell editor still open must save the
/// value typed into it. Nothing else is pending, so the key itself has to see
/// the open editor as the work it saves.
#[gpui::test]
fn ctrl_s_saves_the_value_still_open_in_a_saved_rows_editor(cx: &mut TestAppContext) {
    let (panel, window, driver) = hosted_two_row_orders(cx);

    edit_cell_without_committing(&panel, window, 0, 1, Some("typed"));

    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();

    assert_eq!(
        written_name(&driver),
        Some(Value::Text("typed".to_string())),
        "Ctrl+S must save the value typed over the saved row"
    );
}

/// #790: the edit bar's Save with a saved row's cell editor still open must
/// save the value typed into it.
#[gpui::test]
fn save_button_saves_the_value_still_open_in_a_saved_rows_editor(cx: &mut TestAppContext) {
    let (panel, window, driver) = hosted_two_row_orders(cx);

    edit_cell_without_committing(&panel, window, 0, 1, Some("typed"));

    let save = window
        .debug_bounds("save-btn")
        .expect("the Save button is drawn");
    window.simulate_click(save.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert_eq!(
        written_name(&driver),
        Some(Value::Text("typed".to_string())),
        "Save must save the value typed over the saved row"
    );
}

/// #790: the toolbar offers Save while a value is still being typed, so the
/// same work is reachable from it.
#[gpui::test]
fn the_toolbar_offers_save_for_the_value_still_being_typed(cx: &mut TestAppContext) {
    use crate::data_grid_panel::context_menu::toolbar::ToolbarAction;

    let (panel, window, _driver) = hosted_two_row_orders(cx);

    window.update(|_, cx| {
        assert!(
            !panel
                .read(cx)
                .toolbar_actions(cx)
                .contains(&ToolbarAction::SaveChanges),
            "nothing is staged before an editor opens"
        );
    });

    edit_cell_without_committing(&panel, window, 0, 1, Some("typed"));

    window.update(|_, cx| {
        assert!(
            panel
                .read(cx)
                .toolbar_actions(cx)
                .contains(&ToolbarAction::SaveChanges),
            "the toolbar offers Save for the value still being typed"
        );
    });
}

/// #790: Save with an editor open but its value unchanged writes nothing and
/// reports nothing.
#[gpui::test]
fn save_with_an_unchanged_editor_writes_nothing(cx: &mut TestAppContext) {
    let (panel, window, driver) = hosted_two_row_orders(cx);

    edit_cell_without_committing(&panel, window, 0, 1, None);

    let save = window
        .debug_bounds("save-btn")
        .expect("the Save button is drawn");
    window.simulate_click(save.center(), gpui::Modifiers::none());
    window.run_until_parked();

    let still_editing = window.update(|_, cx| {
        panel
            .read(cx)
            .grid_table
            .table_state
            .as_ref()
            .is_some_and(|table| table.read(cx).is_editing())
    });
    assert!(!still_editing, "Save ends the unchanged editor");
    assert!(
        driver.stats().crud_ops.is_empty(),
        "an unchanged value writes nothing"
    );
    assert!(
        last_toast_title(window).is_none(),
        "and reports nothing wrong"
    );
}
