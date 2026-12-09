// Explicit imports, not `use super::*`: the parent glob together with
// `#[gpui::test]` sends the macro expansion into unbounded recursion.
use crate::ui::document::{DataDocument, Tab};
use crate::ui::views::workspace::{FocusTarget, Workspace};
use datatab_app::keymap::ContextId;
use datatab_ui_base::AppStateEntity;
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use std::sync::Arc;

/// A document connection that answers no query. It exists so a collection
/// tab renders its query bar in the workspace without a database.
struct StubDocumentConnection {
    metadata: datatab_core::DriverMetadata,
    features: datatab_core::DocumentFeatures,
}

impl StubDocumentConnection {
    fn new() -> Self {
        Self {
            metadata: datatab_core::DriverMetadata {
                id: "stub-documents".to_string(),
                display_name: "Stub".to_string(),
                description: "test stub".to_string(),
                category: datatab_core::DatabaseCategory::Document,
                transfer_family: datatab_core::TransferFamily::Incompatible,
                deployment_class: None,
                query_language: datatab_core::QueryLanguage::MongoQuery,
                capabilities: datatab_core::DriverCapabilities::empty(),
                default_port: None,
                uri_scheme: "stub".to_string(),
                icon: datatab_core::Icon::Database,
                syntax: None,
                query: None,
                mutation: None,
                ddl: None,
                transactions: None,
                limits: None,
                ssl_modes: None,
                ssl_cert_fields: None,
                classification_override: None,
                default_chunk_size: None,
                supports_lock_timeout: false,
                editor_profile: None,
            },
            features: datatab_core::DocumentFeatures::QUERY_SLOTS,
        }
    }
}

impl datatab_core::Connection for StubDocumentConnection {
    /// Facets as a driver of the stub's category declares them.
    fn collection_facets(
        &self,
        _collection: &datatab_core::CollectionRef,
    ) -> Vec<datatab_core::ObjectFacet> {
        datatab_core::category_collection_facets(self.metadata().category)
    }

    fn metadata(&self) -> &datatab_core::DriverMetadata {
        &self.metadata
    }

    fn kind(&self) -> datatab_core::DbKind {
        datatab_core::DbKind::MongoDB
    }

    fn schema_loading_strategy(&self) -> datatab_core::SchemaLoadingStrategy {
        datatab_core::SchemaLoadingStrategy::SingleDatabase
    }

    fn dialect(&self) -> &dyn datatab_core::SqlDialect {
        &datatab_core::DefaultSqlDialect
    }

    fn ping(&self) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn execute(
        &self,
        _request: &datatab_core::QueryRequest,
    ) -> Result<datatab_core::QueryResult, datatab_core::DbError> {
        Err(datatab_core::DbError::NotSupported("stub".to_string()))
    }

    fn cancel(&self, _handle: &datatab_core::QueryHandle) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn schema(&self) -> Result<datatab_core::SchemaSnapshot, datatab_core::DbError> {
        Ok(datatab_core::SchemaSnapshot::default())
    }

    fn document_features(&self) -> datatab_core::DocumentFeatures {
        self.features
    }

    fn browse_collection(
        &self,
        _request: &datatab_core::CollectionBrowseRequest,
    ) -> Result<datatab_core::QueryResult, datatab_core::DbError> {
        Ok(datatab_core::QueryResult::json(
            Vec::new(),
            Vec::new(),
            std::time::Duration::from_millis(1),
        ))
    }
}

/// Registers the stub as the profile behind a collection tab.
fn register_stub_document_connection(
    cx: &mut TestAppContext,
) -> (Entity<AppStateEntity>, uuid::Uuid) {
    let profile_id = uuid::Uuid::new_v4();

    let app_state: Entity<AppStateEntity> = cx.update(|cx| {
        cx.new(|_| {
            let runtime =
                datatab_storage::bootstrap::StorageRuntime::in_memory().expect("in-memory storage");
            AppStateEntity::new_with_storage_runtime(runtime).expect("test storage setup")
        })
    });

    cx.update(|cx| {
        app_state.update(cx, |app, _cx| {
            let profile = datatab_core::ConnectionProfile::new(
                "test",
                datatab_core::DbConfig::SQLite {
                    path: std::path::PathBuf::from(":memory:"),
                    connection_id: None,
                },
            );
            let connected = datatab_core::ConnectedProfile {
                profile,
                connection: Arc::new(StubDocumentConnection::new()),
                schema: None,
                mutation_policy: datatab_core::MutationPolicy::default(),
                read_only_reason: None,
                database_schemas: Default::default(),
                table_details: Default::default(),
                schema_types: Default::default(),
                schema_columns: Default::default(),
                schema_indexes: Default::default(),
                schema_foreign_keys: Default::default(),
                schema_routines: Default::default(),
                dependents_cache: Default::default(),
                active_database: None,
                redis_key_cache: Default::default(),
                database_connections: Default::default(),
                proxy_tunnel: None,
            };
            app.connections_mut().insert(profile_id, connected);
        });
    });

    (app_state, profile_id)
}

fn new_document_workspace(
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<DataDocument>,
    &mut VisualTestContext,
) {
    cx.update(gpui_component::init);
    cx.update(datatab_components::theme::init);
    cx.update(datatab_ui_base::keymap::init_keymap);

    let (app_state, profile_id) = register_stub_document_connection(cx);

    let workspace_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<Workspace>>>> =
        Default::default();
    let document_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<DataDocument>>>> =
        Default::default();
    let workspace_ref = workspace_holder.clone();
    let document_ref = document_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| Workspace::new(app_state.clone(), window, cx));
        workspace_ref.replace(Some(workspace.clone()));

        let document = cx.new(|cx| {
            DataDocument::new_for_collection(
                profile_id,
                datatab_core::CollectionRef::new("shop", "orders"),
                app_state.clone(),
                window,
                cx,
            )
        });
        document_ref.replace(Some(document.clone()));

        workspace.update(cx, |workspace, cx| {
            let pane = DataDocument::into_pane(document, cx);
            workspace.tab_manager.update(cx, |manager, cx| {
                manager.open(Tab::Pane(Box::new(pane)), cx);
            });
        });

        gpui_component::Root::new(workspace, window, cx)
    });

    let workspace = workspace_holder
        .borrow()
        .clone()
        .expect("workspace should be created");
    let document = document_holder
        .borrow()
        .clone()
        .expect("document should be created");

    window.run_until_parked();
    (workspace, document, window)
}

/// The first click into the document area after the sidebar held the
/// keyboard must leave the keyboard on the query-bar field the click landed
/// on. The workspace used to refocus the active document on that click,
/// which took the keyboard away from the very editor it had just focused:
/// every typed letter then ran a grid shortcut and no filter could be
/// entered on a document collection (#1234).
#[gpui::test]
fn first_click_into_the_document_area_keeps_the_query_bar_field(cx: &mut TestAppContext) {
    let (workspace, document, window) = new_document_workspace(cx);

    // The sidebar owns the keyboard, as after the user picked the collection.
    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Sidebar, window, cx)
        })
    });
    window.run_until_parked();
    window.update(|window, _| window.activate_window());

    let slot = window
        .debug_bounds("collection-slot-filter")
        .expect("the document query bar renders its filter slot");
    // The editor fills the slot behind the keyword; click inside it.
    let inside_editor = gpui::point(slot.right() - px(20.0), slot.center().y);
    window.simulate_click(inside_editor, gpui::Modifiers::none());
    window.run_until_parked();

    let context = window.update(|_, cx| {
        document
            .read(cx)
            .data_grid_for_tests()
            .read(cx)
            .active_context(cx)
    });
    assert_eq!(
        context,
        ContextId::TextInput,
        "the first click into the document area must leave the filter field holding the keyboard"
    );
}

use gpui::px;

#[gpui::test]
fn document_focus_request_from_sidebar_focuses_the_document(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    super::open_code_tab(window, &workspace, &app_state);
    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Sidebar, window, cx);
        });
    });
    window.run_until_parked();
    let sidebar_focus = window.update(|window, cx| window.focused(cx));
    window.update(|_, cx| {
        let manager = workspace.read(cx).tab_manager.clone();
        manager.update(cx, |_, cx| {
            cx.emit(crate::ui::document::TabManagerEvent::DocumentRequestedFocus);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        assert_ne!(window.focused(cx), sidebar_focus);
        assert_eq!(workspace.read(cx).focus_target, FocusTarget::Document);
    });
}

#[gpui::test]
fn grid_click_then_shift_right_extends_selection(cx: &mut TestAppContext) {
    use datatab_core::{ColumnKind, ColumnMeta, QueryResult, Value};
    let (workspace, app_state, window) = super::new_workspace(cx);
    let columns = ["first", "second", "third"]
        .into_iter()
        .map(|name| ColumnMeta {
            name: name.to_string(),
            type_name: "TEXT".to_string(),
            kind: ColumnKind::Text,
            nullable: false,
            is_primary_key: false,
        })
        .collect();
    let result = QueryResult::table(
        columns,
        vec![vec![
            Value::Text("one".into()),
            Value::Text("two".into()),
            Value::Text("three".into()),
        ]],
        None,
        std::time::Duration::ZERO,
    );
    window.update(|window, cx| {
        let document =
            cx.new(|cx| DataDocument::new_for_test_table(result, vec![], app_state, window, cx));
        workspace.update(cx, |workspace, cx| {
            let pane = DataDocument::into_pane(document, cx);
            workspace.tab_manager.update(cx, |manager, cx| {
                manager.open(Tab::Pane(Box::new(pane)), cx)
            });
            workspace.set_focus(FocusTarget::Sidebar, window, cx);
        });
        window.activate_window();
    });
    window.run_until_parked();
    let header = window
        .debug_bounds("table-header")
        .expect("table header renders");
    let cell = gpui::point(header.left() + px(60.0), header.bottom() + px(15.0));
    window.simulate_click(cell, gpui::Modifiers::none());
    window.run_until_parked();
    window.simulate_keystrokes("ctrl-c");
    let initial = window
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text());
    assert_eq!(
        initial.as_deref(),
        Some("one"),
        "the click selects the first cell"
    );
    window.simulate_keystrokes("shift-right shift-right ctrl-c");
    let copied = window
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("one\ttwo\tthree"));
}

fn register_reserved_collection_connection(
    cx: &mut TestAppContext,
) -> (Entity<AppStateEntity>, uuid::Uuid) {
    let (app_state, profile_id) = register_stub_document_connection(cx);
    cx.update(|cx| {
        app_state.update(cx, |state, _| {
            let connected = state
                .connections_mut()
                .get_mut(&profile_id)
                .expect("connected fixture");
            connected.schema = Some(datatab_core::SchemaSnapshot::document(
                datatab_core::DocumentSchema {
                    databases: Vec::new(),
                    current_database: Some("shop".to_string()),
                    collections: vec![datatab_core::CollectionInfo {
                        name: "events".to_string(),
                        database: Some("shop".to_string()),
                        document_count: None,
                        avg_document_size: None,
                        sample_fields: None,
                        indexes: None,
                        validator: None,
                        is_capped: false,
                        presentation: datatab_core::CollectionPresentation::ReservedEventStream,
                        child_items: None,
                    }],
                },
            ));
        });
    });
    (app_state, profile_id)
}

#[gpui::test]
fn reserved_event_stream_collection_opens_as_data_grid(cx: &mut TestAppContext) {
    use crate::ui::views::workspace::actions::TabPlacement;
    use std::cell::RefCell;
    use std::rc::Rc;

    let (app_state, profile_id) = register_reserved_collection_connection(cx);
    let (workspace, _, window) = super::new_workspace_with(cx, app_state);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let subscription = window.update(|_, cx| {
        let opened = opened.clone();
        cx.observe_new::<DataDocument>(move |_, _, cx| {
            opened.borrow_mut().push(cx.entity());
        })
    });
    let collection = datatab_core::CollectionRef::new("shop", "events");
    for _ in 0..2 {
        window.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_collection_document(
                    profile_id,
                    collection.clone(),
                    TabPlacement::ReuseExisting,
                    window,
                    cx,
                );
            });
        });
        window.run_until_parked();
    }
    assert_eq!(
        opened.borrow().len(),
        1,
        "reserved presentation opens a grid and reuses it"
    );
    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_collection_document(
                profile_id,
                collection.clone(),
                TabPlacement::NewTab,
                window,
                cx,
            );
        });
    });
    window.run_until_parked();
    assert_eq!(
        opened.borrow().len(),
        2,
        "New Tab preserves the explicit duplicate request"
    );
    drop(subscription);
}

type QueryDocument = crate::ui::document::CodeDocument;
type QueryDocumentId = datatab_core::document_id::DocumentId;

fn open_query_tab_with_document(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    app_state: &Entity<AppStateEntity>,
) -> (QueryDocumentId, Entity<QueryDocument>) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let slot: Rc<RefCell<Option<Entity<QueryDocument>>>> = Rc::new(RefCell::new(None));
    let sink = slot.clone();
    let subscription = window.update(|_, cx| {
        cx.observe_new::<QueryDocument>(move |_, _, cx| {
            sink.borrow_mut().replace(cx.entity());
        })
    });

    let id = super::open_code_tab(window, workspace, app_state);
    window.run_until_parked();
    let document = slot
        .borrow()
        .clone()
        .expect("the code document was created");
    drop(subscription);
    (id, document)
}

fn click_tab_header(window: &mut VisualTestContext, id: QueryDocumentId) {
    let selector = Box::leak(format!("tab-{}", id.0).into_boxed_str());
    let header = window
        .debug_bounds(selector)
        .expect("the tab header is drawn");
    window.simulate_click(header.center(), gpui::Modifiers::none());
    window.run_until_parked();
}

fn typed_query(window: &mut VisualTestContext, document: &Entity<QueryDocument>) -> Option<String> {
    window.update(|_, cx| document.read(cx).current_query_text(cx))
}

/// Clicking the header of the already active query tab must leave the keyboard
/// in that tab's editor while the editor already held it (#719).
#[gpui::test]
fn clicking_the_active_tab_header_keeps_the_keyboard_in_its_editor(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (id, document) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    // The editor holds the keyboard and the user types a query.
    window.simulate_input("select");
    click_tab_header(window, id);
    window.simulate_input(" 1");

    assert_eq!(
        typed_query(window, &document).as_deref(),
        Some("select 1"),
        "typing after a click on the active tab's own header must reach its editor"
    );
}

/// The same click must take the keyboard from the sidebar and bring it to the
/// active tab's editor.
#[gpui::test]
fn clicking_the_active_tab_header_takes_the_keyboard_from_the_sidebar(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (id, document) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Sidebar, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &document).as_deref(),
        Some("select 1"),
        "the active tab's editor must receive typing after the click took the keyboard from the sidebar"
    );
}

/// The same click must give the keyboard back when no control held it.
#[gpui::test]
fn clicking_the_active_tab_header_focuses_its_editor_from_nowhere(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (id, document) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        window.activate_window();
        window.blur(cx);
    });
    window.run_until_parked();

    click_tab_header(window, id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &document).as_deref(),
        Some("select 1"),
        "the active tab's editor must receive typing when no control held the keyboard"
    );
}

/// With the keyboard in the results, the same click lands in the editor the
/// user types into.
#[gpui::test]
fn clicking_the_active_tab_header_moves_the_keyboard_from_results_to_the_editor(
    cx: &mut TestAppContext,
) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (id, document) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        document.update(cx, |document, cx| {
            document.focus_results_for_tests(window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &document).as_deref(),
        Some("select 1"),
        "the active tab's editor must receive typing after the click took the keyboard from the results"
    );
}

fn tab_header_bounds(
    window: &mut VisualTestContext,
    id: QueryDocumentId,
) -> gpui::Bounds<gpui::Pixels> {
    let selector = Box::leak(format!("tab-{}", id.0).into_boxed_str());
    window
        .debug_bounds(selector)
        .expect("the tab header is drawn")
}

fn active_tab_id(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Option<QueryDocumentId> {
    window.update(|_, cx| workspace.read(cx).tab_manager.read(cx).active_id())
}

/// A click on an inactive query tab's header must hand that tab's editor the
/// keyboard, exactly as a click on the active tab's header does (#739).
#[gpui::test]
fn clicking_an_inactive_tab_header_takes_the_keyboard_from_the_editor(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (inactive_id, inactive) = open_query_tab_with_document(window, &workspace, &app_state);
    let (_, active) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, inactive_id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &inactive).as_deref(),
        Some("select 1"),
        "typing after the click must reach the clicked tab's editor"
    );
    assert_eq!(
        typed_query(window, &active),
        None,
        "the previously active tab must not receive the typing"
    );
    assert_eq!(
        active_tab_id(window, &workspace),
        Some(inactive_id),
        "the click activates the tab it hit"
    );
}

/// The same click while the sidebar holds the keyboard.
#[gpui::test]
fn clicking_an_inactive_tab_header_takes_the_keyboard_from_the_sidebar(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (inactive_id, inactive) = open_query_tab_with_document(window, &workspace, &app_state);
    let _ = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Sidebar, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, inactive_id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &inactive).as_deref(),
        Some("select 1"),
        "the clicked tab's editor must receive typing after the click took the keyboard from the sidebar"
    );
}

/// The same click while the active tab's results hold the keyboard.
#[gpui::test]
fn clicking_an_inactive_tab_header_takes_the_keyboard_from_the_results(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (inactive_id, inactive) = open_query_tab_with_document(window, &workspace, &app_state);
    let (_, active) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        active.update(cx, |document, cx| {
            document.focus_results_for_tests(window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, inactive_id);
    window.simulate_input("select 1");

    assert_eq!(
        typed_query(window, &inactive).as_deref(),
        Some("select 1"),
        "the clicked tab's editor must receive typing after the click took the keyboard from the results"
    );
}

/// A click on an inactive collection tab's header must give the keyboard to
/// that tab's content instead of leaving it on the workspace root (#739).
#[gpui::test]
fn clicking_an_inactive_collection_tab_header_focuses_that_tab(cx: &mut TestAppContext) {
    let (workspace, first, window) = new_document_workspace(cx);
    let app_state = window.update(|_, cx| workspace.read(cx).app_state.clone());
    let profile_id = window.update(|_, cx| {
        first
            .read(cx)
            .connection_id(cx)
            .expect("the collection tab has a connection")
    });
    let first_id = window.update(|_, cx| first.read(cx).id());

    let second = window.update(|window, cx| {
        cx.new(|cx| {
            DataDocument::new_for_collection(
                profile_id,
                datatab_core::CollectionRef::new("shop", "orders"),
                app_state,
                window,
                cx,
            )
        })
    });
    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            let pane = DataDocument::into_pane(second, cx);
            workspace.tab_manager.update(cx, |manager, cx| {
                manager.open(Tab::Pane(Box::new(pane)), cx);
            });
            workspace.set_focus(FocusTarget::Document, window, cx);
        });
        window.activate_window();
    });
    window.run_until_parked();

    click_tab_header(window, first_id);
    window.update(|window, cx| {
        assert!(
            !workspace.read(cx).focus_handle.is_focused(window),
            "the click must hand the keyboard to the clicked collection tab, not the workspace root"
        );
    });
}

/// A middle-click on an inactive tab's header closes that tab without
/// activating it or moving the keyboard into its content (#739).
#[gpui::test]
fn middle_click_on_an_inactive_tab_header_does_not_move_the_keyboard(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (inactive_id, inactive) = open_query_tab_with_document(window, &workspace, &app_state);
    let (active_id, active) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();
    window.simulate_input("select 2");

    let header = tab_header_bounds(window, inactive_id);
    window.simulate_mouse_down(
        header.center(),
        gpui::MouseButton::Middle,
        gpui::Modifiers::none(),
    );
    window.run_until_parked();

    assert_eq!(
        active_tab_id(window, &workspace),
        Some(active_id),
        "a middle-click must not activate the tab it closes"
    );
    window.simulate_input(" 2");
    assert_eq!(
        typed_query(window, &active).as_deref(),
        Some("select 2"),
        "typing never reaches another tab's content"
    );
    assert_eq!(
        typed_query(window, &inactive),
        None,
        "the closed tab's editor never receives the typing"
    );
}

/// The close button on an inactive tab's header closes that tab without
/// activating it or moving the keyboard into its content (#739).
#[gpui::test]
fn close_button_on_an_inactive_tab_header_does_not_move_the_keyboard(cx: &mut TestAppContext) {
    let (workspace, app_state, window) = super::new_workspace(cx);
    let (inactive_id, inactive) = open_query_tab_with_document(window, &workspace, &app_state);
    let (active_id, active) = open_query_tab_with_document(window, &workspace, &app_state);

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Document, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();
    window.simulate_input("select 2");

    // The close button of an inactive tab shows only while the tab is hovered.
    let header = tab_header_bounds(window, inactive_id);
    window.simulate_mouse_move(header.center(), None, gpui::Modifiers::none());
    window.run_until_parked();
    let selector = Box::leak(format!("tab-close-{}", inactive_id.0).into_boxed_str());
    let close = window
        .debug_bounds(selector)
        .expect("the close button is drawn");

    window.simulate_click(close.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert_eq!(
        active_tab_id(window, &workspace),
        Some(active_id),
        "the close button must not activate the tab it closes"
    );
    window.simulate_input(" 2");
    assert_eq!(
        typed_query(window, &active).as_deref(),
        Some("select 2 2"),
        "typing stays in the tab that already held the keyboard"
    );
    assert_eq!(
        typed_query(window, &inactive),
        None,
        "the closed tab's editor never receives the typing"
    );
}

/// A focusable field to mount in the workspace inspector rail, which the
/// workspace draws beside the document rather than inside it.
struct InspectorField {
    state: Entity<datatab_components::controls::InputState>,
}

impl gpui::Render for InspectorField {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::prelude::*;

        gpui::div()
            .size_full()
            .child(datatab_components::controls::Input::new(&self.state).id("inspector-test-field"))
    }
}

/// A click in the workspace inspector rail (the side island the builders use)
/// must move the keyboard out of the sidebar, as a click in the document area
/// does. It must land on the control the click hit, not steal it back.
#[gpui::test]
fn a_click_in_the_inspector_rail_moves_the_keyboard_off_the_sidebar(cx: &mut TestAppContext) {
    let (workspace, _, window) = super::new_workspace(cx);

    let field_handle = window.update(|window, cx| {
        let state = cx.new(|cx| datatab_components::controls::InputState::new(window, cx));
        let handle = state.read(cx).focus_handle(cx);
        let content = cx.new(|_| InspectorField { state });
        workspace.update(cx, |workspace, cx| {
            workspace.workspace_inspector.update(cx, |inspector, cx| {
                inspector.open_with(gpui::AnyView::from(content), "Test".into(), false, cx);
            });
        });
        handle
    });
    window.run_until_parked();

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.set_focus(FocusTarget::Sidebar, window, cx)
        });
        window.activate_window();
    });
    window.run_until_parked();

    let bounds = window
        .debug_bounds("inspector-test-field")
        .expect("the inspector field is drawn");
    window.simulate_click(bounds.center(), gpui::Modifiers::none());
    window.run_until_parked();

    window.update(|window, cx| {
        assert!(
            field_handle.is_focused(window),
            "the field the click hit keeps the keyboard"
        );
        assert_eq!(
            workspace.read(cx).focus_target,
            FocusTarget::Document,
            "a click in the inspector rail takes the focus target off the sidebar"
        );
    });
}
