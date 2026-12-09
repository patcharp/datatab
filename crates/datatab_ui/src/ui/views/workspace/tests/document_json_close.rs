//! #755: unsent JSON view edits are unsaved work.
//!
//! A collection's JSON view stages its edits in the page text, apart from the
//! grid's edit buffer. Closing the tab must ask about them exactly as it asks
//! about grid and tree edits, and the dialog's answers must reach them: Save
//! sends the typed documents, Don't save drops them with the tab, and Cancel
//! keeps them.
//!
//! These tests follow the workspace's real close funnel (`Workspace::close_tab`
//! and the unsaved-changes modal), not the grid's helpers.

use crate::ui::document::{DataDocument, DocumentId, Tab};
use crate::ui::overlays::modals::UnsavedChangesOutcome;
use crate::ui::views::workspace::{QuitConfirmed, Workspace};
use datatab_core::{
    CollectionBrowseRequest, CollectionRef, ColumnKind, ColumnMeta, Connection, CrudResult,
    DbError, DbKind, DocumentFeatures, DocumentFetchRequest, DocumentReplaceRequest,
    DriverMetadata, ObjectFacet, QueryRequest, QueryResult, SchemaLoadingStrategy, SchemaSnapshot,
    SqlDialect, Value,
};
use datatab_ui_base::AppStateEntity;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A document connection that answers one page and records the documents a
/// save replaces.
struct StubCollectionConnection {
    metadata: DriverMetadata,
    page: QueryResult,
    server_document: Value,
    replace_calls: Mutex<usize>,
    replaced_documents: Mutex<Vec<Value>>,
    fail_replaces: Mutex<usize>,
}

impl StubCollectionConnection {
    fn new(page: QueryResult, server_document: Value) -> Self {
        Self {
            metadata: DriverMetadata {
                id: "stub-collection".to_string(),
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
            page,
            server_document,
            replace_calls: Mutex::new(0),
            replaced_documents: Mutex::new(Vec::new()),
            fail_replaces: Mutex::new(0),
        }
    }

    /// Makes the next `replace_document` call fail, as a database error would.
    fn failing_once(mut self) -> Self {
        self.fail_replaces = Mutex::new(1);
        self
    }

    fn replace_calls(&self) -> usize {
        *self.replace_calls.lock().expect("replace calls")
    }

    fn replaced_documents(&self) -> Vec<Value> {
        self.replaced_documents
            .lock()
            .expect("replaced documents")
            .clone()
    }
}

impl Connection for StubCollectionConnection {
    fn metadata(&self) -> &DriverMetadata {
        &self.metadata
    }

    fn kind(&self) -> DbKind {
        DbKind::MongoDB
    }

    fn schema_loading_strategy(&self) -> SchemaLoadingStrategy {
        SchemaLoadingStrategy::SingleDatabase
    }

    fn dialect(&self) -> &dyn SqlDialect {
        &datatab_core::DefaultSqlDialect
    }

    fn ping(&self) -> Result<(), DbError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    fn execute(&self, _request: &QueryRequest) -> Result<QueryResult, DbError> {
        Err(DbError::NotSupported("stub".to_string()))
    }

    fn cancel(&self, _handle: &datatab_core::QueryHandle) -> Result<(), DbError> {
        Ok(())
    }

    fn schema(&self) -> Result<SchemaSnapshot, DbError> {
        Ok(SchemaSnapshot::default())
    }

    fn collection_facets(&self, _collection: &CollectionRef) -> Vec<ObjectFacet> {
        datatab_core::category_collection_facets(self.metadata().category)
    }

    fn document_features(&self) -> DocumentFeatures {
        DocumentFeatures::FIELD_PATCH | DocumentFeatures::QUERY_SLOTS
    }

    fn browse_collection(
        &self,
        _request: &CollectionBrowseRequest,
    ) -> Result<QueryResult, DbError> {
        Ok(self.page.clone())
    }

    fn fetch_document(&self, _request: &DocumentFetchRequest) -> Result<Option<Value>, DbError> {
        Ok(Some(self.server_document.clone()))
    }

    fn replace_document(&self, request: &DocumentReplaceRequest) -> Result<CrudResult, DbError> {
        {
            let mut remaining = self
                .fail_replaces
                .lock()
                .map_err(|_| DbError::query_failed("fail replaces lock was poisoned"))?;
            if *remaining > 0 {
                *remaining -= 1;
                return Err(DbError::query_failed("stub replace failed"));
            }
        }

        *self
            .replace_calls
            .lock()
            .map_err(|_| DbError::query_failed("replace calls lock was poisoned"))? += 1;
        self.replaced_documents
            .lock()
            .map_err(|_| DbError::query_failed("replaced documents lock was poisoned"))?
            .push(request.document.clone());
        Ok(CrudResult::new(1, None))
    }
}

fn column(name: &str, kind: ColumnKind, is_primary_key: bool) -> ColumnMeta {
    ColumnMeta {
        name: name.to_string(),
        type_name: "text".to_string(),
        kind,
        nullable: true,
        is_primary_key,
    }
}

fn page() -> QueryResult {
    QueryResult::table(
        vec![
            column("_id", ColumnKind::Integer, true),
            column("name", ColumnKind::Text, false),
        ],
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
        None,
        Duration::ZERO,
    )
}

fn loaded_document() -> Value {
    Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    )
}

/// A workspace whose app state holds `connection` behind a fresh profile.
fn workspace_with_collection(
    cx: &mut TestAppContext,
    connection: Arc<StubCollectionConnection>,
) -> (
    Entity<Workspace>,
    Entity<AppStateEntity>,
    uuid::Uuid,
    &mut VisualTestContext,
) {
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
                connection,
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

    let (workspace, app_state, window) = super::new_workspace_with(cx, app_state);
    (workspace, app_state, profile_id, window)
}

/// A workspace started the way `crates/datatab/src/main.rs` starts the app:
/// `theme::init` (which runs `gpui_component::init`), the stored keymap
/// overrides, then `init_keymap`, with the workspace under a
/// `gpui_component::Root` window root.
fn workspace_like_main_with_collection(
    cx: &mut TestAppContext,
    connection: Arc<StubCollectionConnection>,
) -> (
    Entity<Workspace>,
    Entity<AppStateEntity>,
    uuid::Uuid,
    &mut VisualTestContext,
) {
    // crates/datatab/src/main.rs: `datatab_ui::theme::init(cx)` first.
    cx.update(crate::theme::init);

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
                connection,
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

    // crates/datatab/src/main.rs: the stored overrides, then the keymap.
    cx.update(|cx| {
        let overrides = datatab_app::keymap::load_keymap_overrides(
            app_state.read(cx).storage_runtime(),
            datatab_ui_base::keymap::default_keymap(),
        );
        datatab_ui_base::keymap::apply_keymap_overrides(overrides, cx);
        datatab_ui_base::keymap::init_keymap(cx);
    });

    let holder: Rc<RefCell<Option<Entity<Workspace>>>> = Rc::default();
    let workspace_ref = holder.clone();
    let (_, window) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| Workspace::new(app_state.clone(), window, cx));
        workspace_ref.replace(Some(workspace.clone()));
        gpui_component::Root::new(workspace, window, cx)
    });
    window.run_until_parked();

    let workspace = holder
        .borrow()
        .clone()
        .expect("the window root built the workspace");
    (workspace, app_state, profile_id, window)
}

/// Opens a real collection tab, waits for its page, then switches it to the
/// JSON view. Returns the tab id, the document, and the JSON text it opened
/// with.
fn open_json_collection_tab(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    app_state: &Entity<AppStateEntity>,
    profile_id: uuid::Uuid,
) -> (DocumentId, Entity<DataDocument>, String) {
    let document = window.update(|window, cx| {
        cx.new(|cx| {
            DataDocument::new_for_collection(
                profile_id,
                CollectionRef::new("shop", "orders"),
                app_state.clone(),
                window,
                cx,
            )
        })
    });
    window.run_until_parked();

    let document_id = window.update(|_, cx| document.read(cx).id());

    window.update(|window, cx| {
        document.update(cx, |document, cx| {
            document.open_collection_json_view_for_test(window, cx);
        });
        workspace.update(cx, |workspace, cx| {
            let pane = DataDocument::into_pane(document.clone(), cx);
            workspace.tab_manager.update(cx, |manager, cx| {
                manager.open(Tab::Pane(Box::new(pane)), cx)
            });
        });
    });
    window.run_until_parked();

    let baseline = window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx));
    (document_id, document, baseline)
}

/// A JSON text with the loaded document's name changed, as typing would.
fn edited_text(baseline: &str) -> String {
    let edited = baseline.replace("\"one\"", "\"two\"");
    assert_ne!(edited, baseline, "the fixture must change a value");
    edited
}

fn set_text(window: &mut VisualTestContext, document: &Entity<DataDocument>, text: &str) {
    window.update(|window, cx| {
        document.update(cx, |document, cx| {
            document.set_collection_json_text_for_test(text, window, cx);
        });
    });
}

fn close_tab(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    id: DocumentId,
) -> bool {
    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.close_tab(id, window, cx))
    })
}

fn request_quit(window: &mut VisualTestContext, workspace: &Entity<Workspace>) -> bool {
    let allowed = window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.request_quit(window, cx))
    });
    window.run_until_parked();

    allowed
}

fn count_quit_confirmed(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let sink = count.clone();

    window.update(|_, cx| {
        cx.subscribe(workspace, move |_, _: &QuitConfirmed, _| {
            sink.set(sink.get() + 1);
        })
        .detach();
    });

    count
}

fn prompt_is_visible(window: &mut VisualTestContext, workspace: &Entity<Workspace>) -> bool {
    window.update(|_, cx| {
        workspace
            .read(cx)
            .modal_unsaved_changes
            .read(cx)
            .is_visible()
    })
}

fn tab_is_open(
    window: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    id: DocumentId,
) -> bool {
    window.update(|_, cx| {
        workspace
            .read(cx)
            .tab_manager
            .read(cx)
            .document(id)
            .is_some()
    })
}

/// A JSON tab with no edits closes without asking.
#[gpui::test]
fn a_json_tab_with_no_changes_closes_without_asking(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) = workspace_with_collection(cx, connection);
    let (id, _document, _baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);

    assert!(
        close_tab(window, &workspace, id),
        "a clean JSON tab closes immediately"
    );
    assert!(
        !prompt_is_visible(window, &workspace),
        "nothing to ask about"
    );
    assert!(!tab_is_open(window, &workspace, id), "the tab is gone");
}

/// Editing the JSON text back to the loaded value leaves nothing to ask
/// about, as for grid edits reverted by hand.
#[gpui::test]
fn json_text_edited_back_to_the_loaded_value_closes_without_asking(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) = workspace_with_collection(cx, connection);
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);

    set_text(window, &document, &edited_text(&baseline));
    set_text(window, &document, &baseline);

    assert!(
        close_tab(window, &workspace, id),
        "text equal to the loaded page is not unsaved work"
    );
    assert!(
        !prompt_is_visible(window, &workspace),
        "nothing to ask about"
    );
    assert!(!tab_is_open(window, &workspace, id), "the tab is gone");
}

/// A close over an unsent JSON edit asks, and Cancel keeps both the tab and
/// the typed text.
#[gpui::test]
fn closing_with_an_unsent_json_edit_asks_and_cancel_keeps_it(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) = workspace_with_collection(cx, connection);
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    let edited = edited_text(&baseline);
    set_text(window, &document, &edited);

    assert!(
        !close_tab(window, &workspace, id),
        "the close waits for the user's answer"
    );
    assert!(
        prompt_is_visible(window, &workspace),
        "unsent JSON edits must raise the unsaved-changes prompt"
    );
    assert!(
        tab_is_open(window, &workspace, id),
        "the tab stays open while the dialog asks"
    );

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.cancel(cx));
        });
    });
    window.run_until_parked();

    assert!(tab_is_open(window, &workspace, id), "Cancel keeps the tab");
    assert_eq!(
        window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx)),
        edited,
        "Cancel keeps the typed text"
    );
}

/// Don't save drops the JSON edits with the tab and sends nothing.
#[gpui::test]
fn discarding_unsent_json_edits_closes_without_sending(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    set_text(window, &document, &edited_text(&baseline));

    assert!(!close_tab(window, &workspace, id), "the close asks first");

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.modal_unsaved_changes.update(cx, |modal, cx| {
                cx.emit(UnsavedChangesOutcome::DiscardAll(vec![id]));
                modal.close(cx);
            });
        });
    });
    window.run_until_parked();

    assert!(
        !tab_is_open(window, &workspace, id),
        "discard closes the tab"
    );
    assert_eq!(
        connection.replace_calls(),
        0,
        "discard must not send the edits the user chose to drop"
    );
}

/// Save sends what is typed and closes the tab once the write lands.
#[gpui::test]
fn saving_unsent_json_edits_sends_the_typed_document_and_closes(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    set_text(window, &document, &edited_text(&baseline));

    assert!(!close_tab(window, &workspace, id), "the close asks first");

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.confirm(cx));
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection.replace_calls(),
        1,
        "Save must send the typed document once"
    );
    let replaced = connection.replaced_documents();
    assert_eq!(replaced.len(), 1);
    let Value::Document(fields) = &replaced[0] else {
        panic!("the replacement must be a document, got {:?}", replaced[0]);
    };
    assert_eq!(
        fields.get("name"),
        Some(&Value::Text("two".to_string())),
        "the save must send what is typed, not the loaded page"
    );
    assert!(
        !tab_is_open(window, &workspace, id),
        "the tab closes once the write lands"
    );
}

/// A batch close (Close All, Close Others and the side variants all funnel
/// through `close_tabs`) asks once about the JSON tab, closes the clean ones,
/// and Save then sends the JSON edits.
#[gpui::test]
fn closing_all_tabs_asks_about_unsent_json_edits(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (dirty_id, dirty_document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    let (clean_id, _clean_document, _clean_baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    set_text(window, &dirty_document, &edited_text(&baseline));

    window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.close_tabs_by(window, cx, |ids| ids.to_vec());
        });
    });
    window.run_until_parked();

    assert!(
        prompt_is_visible(window, &workspace),
        "a batch close must ask about the JSON tab's unsent edits"
    );
    assert!(
        tab_is_open(window, &workspace, dirty_id),
        "the asked JSON tab stays open"
    );
    assert!(
        !tab_is_open(window, &workspace, clean_id),
        "the clean tab still closes"
    );

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.confirm(cx));
        });
    });
    window.run_until_parked();

    assert_eq!(connection.replace_calls(), 1, "Save sends the JSON edits");
    assert!(
        !tab_is_open(window, &workspace, dirty_id),
        "the JSON tab closes once its write lands"
    );
}

/// Invalid JSON cannot be sent, but it is never dropped without a decision:
/// the dialog offers Save and Don't save, and Save keeps the tab and its text
/// while it reports why it could not run.
#[gpui::test]
fn invalid_json_asks_and_is_kept_when_the_save_cannot_run(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (id, document, _baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    let invalid = "[{\"_id\": 1, \"name\": ".to_string();
    set_text(window, &document, &invalid);

    assert!(
        !close_tab(window, &workspace, id),
        "unreadable JSON is unsaved work too"
    );
    assert!(
        prompt_is_visible(window, &workspace),
        "the prompt must not drop invalid JSON silently"
    );

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.confirm(cx));
        });
    });
    window.run_until_parked();

    assert!(
        tab_is_open(window, &workspace, id),
        "a save that cannot run keeps the tab open"
    );
    assert_eq!(connection.replace_calls(), 0, "invalid JSON sends nothing");
    assert_eq!(
        window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx)),
        invalid,
        "the typed text survives the failed save"
    );
}

/// #777: the app's own startup path, with a real click inside the JSON
/// editor, sends the save key through the window's real key dispatch.
#[gpui::test]
fn ctrl_s_in_the_json_view_editor_commits(cx: &mut TestAppContext) {
    #[cfg(target_os = "macos")]
    const SAVE_KEY: &str = "cmd-s";
    #[cfg(not(target_os = "macos"))]
    const SAVE_KEY: &str = "ctrl-s";

    let _keymap_state = datatab_ui_base::keymap::keymap_state_test_guard();

    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_like_main_with_collection(cx, connection.clone());
    let (_id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);

    window.update(|window, _| window.activate_window());
    window.run_until_parked();

    // A real click inside the editor's text.
    let bounds = window
        .debug_bounds("collection-json-view")
        .expect("the JSON view renders");
    window.simulate_click(bounds.center(), gpui::Modifiers::none());
    window.run_until_parked();

    // A bare letter must type into the editor, not run a results command.
    let before = window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx));
    window.simulate_keystrokes("t");
    window.run_until_parked();
    let after = window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx));
    assert_ne!(after, before, "a bare letter types into the JSON editor");

    set_text(window, &document, &edited_text(&baseline));
    window.simulate_keystrokes(SAVE_KEY);
    window.run_until_parked();

    assert_eq!(
        connection.replace_calls(),
        1,
        "the save key commits from the JSON view editor"
    );
}

/// #768: a quit asks about unsent JSON edits in the dialog a tab close uses,
/// and Cancel keeps the app and the typed text.
#[gpui::test]
fn quitting_asks_about_unsent_json_edits(cx: &mut TestAppContext) {
    let connection = Arc::new(StubCollectionConnection::new(page(), loaded_document()));
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    let edited = edited_text(&baseline);
    set_text(window, &document, &edited);

    let allowed = window.update(|window, cx| {
        workspace.update(cx, |workspace, cx| workspace.request_quit(window, cx))
    });
    window.run_until_parked();

    assert!(!allowed, "unsent JSON edits must hold the quit");
    assert!(
        prompt_is_visible(window, &workspace),
        "the unsaved-changes prompt must list the JSON tab"
    );
    assert!(tab_is_open(window, &workspace, id));

    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.cancel(cx));
        });
    });
    window.run_until_parked();

    assert!(
        tab_is_open(window, &workspace, id),
        "Cancel keeps the tab and the app"
    );
    assert_eq!(
        window.update(|_, cx| document.read(cx).collection_json_text_for_test(cx)),
        edited,
        "Cancel keeps the typed text"
    );
    assert_eq!(
        connection.replace_calls(),
        0,
        "nothing is sent while the prompt wonders"
    );
}

/// #768 review: a document save that fails must report to the waiting quit.
/// Leaving the quit armed would keep it waiting forever and swallow the next
/// single-tab close's `RequestClose`.
#[gpui::test]
fn a_failed_json_apply_on_quit_drops_the_quit_and_does_not_swallow_a_close(
    cx: &mut TestAppContext,
) {
    let connection =
        Arc::new(StubCollectionConnection::new(page(), loaded_document()).failing_once());
    let (workspace, app_state, profile_id, window) =
        workspace_with_collection(cx, connection.clone());
    let (id, document, baseline) =
        open_json_collection_tab(window, &workspace, &app_state, profile_id);
    let edited = edited_text(&baseline);
    set_text(window, &document, &edited);

    let quit_confirmed = count_quit_confirmed(window, &workspace);
    assert!(
        !request_quit(window, &workspace),
        "the JSON edit holds the quit"
    );
    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.confirm(cx));
        });
    });
    window.run_until_parked();

    assert!(
        window.update(|_, cx| workspace.read(cx).pending_quit.is_none()),
        "a failed save drops the quit instead of leaving it waiting"
    );
    assert_eq!(quit_confirmed.get(), 0, "the app has not quit");

    // The next single-tab close must still reach its own `RequestClose`.
    assert!(
        !close_tab(window, &workspace, id),
        "the unsaved JSON edit still asks on close"
    );
    window.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .modal_unsaved_changes
                .update(cx, |modal, cx| modal.confirm(cx));
        });
    });
    window.run_until_parked();

    assert!(
        !tab_is_open(window, &workspace, id),
        "a stale quit must not swallow the close's RequestClose"
    );
    assert_eq!(quit_confirmed.get(), 0, "a close is not a quit");
}
