use super::*;

/// A panel showing `id` and `note` of a table that also has a
/// `quantity` column between them, with `note` of the only row edited.
fn panel_with_edited_partial_row(
    cx: &mut TestAppContext,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Table {
                profile_id: Uuid::nil(),
                database: Some("app".to_string()),
                table: TableRef::with_schema("public", "order_lines"),
                pagination: Pagination::default(),
                order_by: Vec::new(),
                total_rows: Some(1),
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
                    vec![key_column("id", true), key_column("note", false)],
                    vec![vec![
                        datatab_core::Value::Int(1),
                        datatab_core::Value::Text("before".to_string()),
                    ]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );

            if let Some(table_state) = panel.grid_table.table_state.clone() {
                table_state.update(cx, |state, _cx| {
                    state.edit_buffer_mut().set_cell(
                        0,
                        1,
                        datatab_components::components::data_table::model::CellValue::text("saved"),
                    );
                });
            }

            panel
        });

        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });

    let panel = panel_holder
        .borrow()
        .clone()
        .expect("panel should be created");

    (panel, window)
}

fn shown_cells(panel: &gpui::Entity<DataGridPanel>, window: &mut VisualTestContext) -> Vec<String> {
    window.update(|_, app| {
        let state = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("a table");
        let state = state.read(app);
        let model = state.model();

        (0..model.col_count())
            .map(|col| {
                let base = model.cell(0, col).cloned().expect("a cell");
                state
                    .edit_buffer()
                    .get_cell(0, col, &base)
                    .display_text()
                    .to_string()
            })
            .collect()
    })
}

#[gpui::test]
fn a_saved_row_wider_than_the_grid_keeps_each_value_in_its_column(cx: &mut TestAppContext) {
    let (panel, window) = panel_with_edited_partial_row(cx);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.handle_save_result(
                0,
                Ok(datatab_core::CrudResult::success(vec![
                    datatab_core::Value::Int(1),
                    datatab_core::Value::Int(5),
                    datatab_core::Value::Text("saved".to_string()),
                ])),
                false,
                cx,
            )
        })
    });
    window.run_until_parked();

    assert_eq!(
        shown_cells(&panel, window),
        vec!["1".to_string(), "saved".to_string()],
        "the table's quantity column must not shift into note"
    );
}

#[gpui::test]
fn a_saved_row_matching_the_grid_replaces_the_row(cx: &mut TestAppContext) {
    let (panel, window) = panel_with_edited_partial_row(cx);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.handle_save_result(
                0,
                Ok(datatab_core::CrudResult::success(vec![
                    datatab_core::Value::Int(1),
                    datatab_core::Value::Text("from the server".to_string()),
                ])),
                false,
                cx,
            )
        })
    });
    window.run_until_parked();

    assert_eq!(
        shown_cells(&panel, window),
        vec!["1".to_string(), "from the server".to_string()]
    );
}

// =========================================================================
// Reloads keep or refuse to drop pending edits (DBF-262)
// =========================================================================

/// Connection that answers a table browse with whatever `rows` holds when
/// the query runs, so a reload lands through the real request path.
struct StubBrowseConnection {
    rows: Arc<std::sync::Mutex<QueryResult>>,
}

impl datatab_core::Connection for StubBrowseConnection {
    /// Facets as a driver of the stub's category declares them.
    fn collection_facets(
        &self,
        _collection: &datatab_core::CollectionRef,
    ) -> Vec<datatab_core::ObjectFacet> {
        datatab_core::category_collection_facets(self.metadata().category)
    }

    fn metadata(&self) -> &datatab_core::DriverMetadata {
        use datatab_core::{
            DatabaseCategory, DriverCapabilities, DriverMetadata, Icon as CoreIcon, QueryLanguage,
            TransferFamily,
        };

        static META: std::sync::OnceLock<DriverMetadata> = std::sync::OnceLock::new();
        META.get_or_init(|| DriverMetadata {
            id: "stub-browse".to_string(),
            display_name: "Stub".to_string(),
            description: "test".to_string(),
            category: DatabaseCategory::Relational,
            transfer_family: TransferFamily::Sql,
            deployment_class: None,
            query_language: QueryLanguage::Sql,
            capabilities: DriverCapabilities::empty(),
            default_port: None,
            uri_scheme: "stub".to_string(),
            icon: CoreIcon::Database,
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
        })
    }

    fn kind(&self) -> datatab_core::DbKind {
        datatab_core::DbKind::SQLite
    }

    fn schema_loading_strategy(&self) -> datatab_core::SchemaLoadingStrategy {
        datatab_core::SchemaLoadingStrategy::SingleDatabase
    }

    #[expect(
        clippy::unimplemented,
        reason = "test-only stub connection: raw browse does not call the dialect"
    )]
    fn dialect(&self) -> &dyn datatab_core::SqlDialect {
        unimplemented!("StubBrowseConnection::dialect is not reached by a raw browse")
    }

    fn ping(&self) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn execute(
        &self,
        _: &datatab_core::QueryRequest,
    ) -> Result<QueryResult, datatab_core::DbError> {
        Err(datatab_core::DbError::NotSupported("stub".to_string()))
    }

    fn browse_table(
        &self,
        _: &datatab_core::TableBrowseRequest,
    ) -> Result<QueryResult, datatab_core::DbError> {
        let rows = self
            .rows
            .lock()
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))?;
        Ok(rows.clone())
    }

    fn cancel(&self, _: &datatab_core::QueryHandle) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn schema(&self) -> Result<datatab_core::SchemaSnapshot, datatab_core::DbError> {
        Ok(datatab_core::SchemaSnapshot::default())
    }
}

/// Registers a connected profile whose table browse returns `reloaded`.
fn register_browse_stub(
    app_state: &gpui::Entity<AppStateEntity>,
    reloaded: QueryResult,
    cx: &mut TestAppContext,
) -> Uuid {
    let profile_id = Uuid::new_v4();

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
                connection: Arc::new(StubBrowseConnection {
                    rows: Arc::new(std::sync::Mutex::new(reloaded)),
                }),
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

    profile_id
}

fn keyed_table_panel(
    window: &mut gpui::VisualTestContext,
    app_state: gpui::Entity<AppStateEntity>,
    profile_id: Uuid,
    pk_columns: Vec<String>,
) -> gpui::Entity<DataGridPanel> {
    window.update(|window, app| {
        let source = DataSource::Table {
            profile_id,
            database: Some("app".to_string()),
            table: TableRef::with_schema("public", "users"),
            pagination: Pagination::default(),
            order_by: Vec::new(),
            total_rows: Some(2),
        };

        let panel =
            app.new(|cx| DataGridPanel::new_internal(source, app_state, pk_columns, window, cx));
        panel.update(app, |panel, cx| {
            panel.set_result(keyed_result(&["1", "2"]), cx);
        });
        panel
    })
}

fn stage_name(panel: &DataGridPanel, row: usize, value: &str, cx: &mut gpui::App) {
    let table_state = panel.grid_table.table_state.clone().expect("table state");
    table_state.update(cx, |state, _cx| {
        state.stage_base_cell_value(
            row,
            1,
            datatab_components::components::data_table::model::CellValue::text(value),
        );
    });
}

fn staged_names(panel: &DataGridPanel, cx: &gpui::App) -> Vec<(usize, String)> {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    let buffer = table_state.read(cx).edit_buffer();

    let mut staged: Vec<(usize, String)> = buffer
        .dirty_rows()
        .into_iter()
        .flat_map(|row| {
            buffer
                .row_changes(row)
                .into_iter()
                .map(move |(_, value)| (row, value.display_text().to_string()))
        })
        .collect();
    staged.sort();
    staged
}

/// Stages a pending insert whose typed values are named by column id.
fn stage_insert(panel: &DataGridPanel, values: &[(&str, &str)], cx: &mut gpui::App) {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    table_state.update(cx, |state, _cx| {
        let model = state.model();
        let mut data = vec![
            datatab_components::components::data_table::model::CellValue::missing();
            model.col_count()
        ];
        for (field, text) in values {
            if let Some(col) = model
                .columns
                .iter()
                .position(|col| col.id.as_ref() == *field)
            {
                data[col] =
                    datatab_components::components::data_table::model::CellValue::text(text);
            }
        }
        state.edit_buffer_mut().add_pending_insert(data);
    });
}

/// The pending insert's cells as `(column id, text)`, with `None` for a cell
/// the insert has no value for.
fn pending_insert_cells(panel: &DataGridPanel, cx: &gpui::App) -> Vec<(String, Option<String>)> {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    let state = table_state.read(cx);
    let model = state.model();
    let data = state
        .edit_buffer()
        .get_pending_insert_by_idx(0)
        .expect("a pending insert");

    model
        .columns
        .iter()
        .zip(data)
        .map(|(column, cell)| {
            let text = (!cell.is_missing()).then(|| cell.display_text().to_string());
            (column.id.to_string(), text)
        })
        .collect()
}

/// The reloaded page: three columns plus `extra`, so the column count grows.
fn result_with_extra_column() -> QueryResult {
    QueryResult::table(
        vec![
            key_column("id", true),
            key_column("name", false),
            key_column("email", false),
            key_column("extra", false),
        ],
        vec![
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Text("name".to_string()),
                datatab_core::Value::Text("email".to_string()),
                datatab_core::Value::Text("extra".to_string()),
            ],
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("name".to_string()),
                datatab_core::Value::Text("email".to_string()),
                datatab_core::Value::Text("extra".to_string()),
            ],
        ],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn a_document_save_reload_that_adds_a_column_keeps_a_pending_insert(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "note"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("first".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("note", "typed")], cx)
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "note", "extra"],
            vec![
                vec![
                    datatab_core::Value::Text("2".to_string()),
                    datatab_core::Value::Null,
                    datatab_core::Value::Text("extra".to_string()),
                ],
                vec![
                    datatab_core::Value::Text("1".to_string()),
                    datatab_core::Value::Text("first".to_string()),
                    datatab_core::Value::Text("extra".to_string()),
                ],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        assert_eq!(
            pending_insert_cells(panel.read(app), app),
            vec![
                ("_id".to_string(), None),
                ("note".to_string(), Some("typed".to_string())),
                ("extra".to_string(), None),
            ],
            "the insert must survive a reload whose page has more columns"
        );
    });
}

#[gpui::test]
fn a_saved_insert_leaves_the_other_insert_with_its_columns(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "note"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("first".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("note", "saved")], cx);
            stage_insert(panel, &[("note", "pending")], cx);
            let table_state = panel.grid_table.table_state.clone().expect("table state");
            table_state.update(cx, |state, _cx| {
                state.edit_buffer_mut().remove_pending_insert_by_idx(0);
            });
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "note", "extra"],
            vec![
                vec![
                    datatab_core::Value::Text("1".to_string()),
                    datatab_core::Value::Text("first".to_string()),
                    datatab_core::Value::Text("extra".to_string()),
                ],
                vec![
                    datatab_core::Value::Text("2".to_string()),
                    datatab_core::Value::Null,
                    datatab_core::Value::Text("extra".to_string()),
                ],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        assert_eq!(
            pending_insert_cells(panel.read(app), app),
            vec![
                ("_id".to_string(), None),
                ("note".to_string(), Some("pending".to_string())),
                ("extra".to_string(), None),
            ],
            "the insert still waiting keeps its values when the other one's save reloads"
        );
    });
}

#[gpui::test]
fn a_table_save_reload_that_changes_the_column_count_drops_edits_as_before(
    cx: &mut TestAppContext,
) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let profile_id = register_browse_stub(&app_state, result_with_extra_column(), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, vec!["id".to_string()]);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("id", "9"), ("name", "typed")], cx);
            stage_name(panel, 1, "bob", cx);
        });
    });
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(staged_cells(panel, app).is_empty());
        let table_state = panel.grid_table.table_state.as_ref().expect("table state");
        assert!(
            table_state
                .read(app)
                .edit_buffer()
                .get_pending_insert_by_idx(0)
                .is_none(),
            "a non-document grid drops its edits when the column count changes"
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_edits_dropped_on_reload(2))
    );
}

/// A document collection stub's mutable state, kept by the test after the
/// connection is registered.
#[derive(Clone)]
struct DocumentStub {
    rows: Arc<std::sync::Mutex<QueryResult>>,
    inserts: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    deletes: Arc<std::sync::Mutex<usize>>,
    patches: Arc<std::sync::Mutex<Vec<datatab_core::DocumentPatch>>>,
}

/// A collection connection whose browse answers with the rows it holds when
/// the query runs, so a save reload lands through the real request path.
struct StubDocumentCollection {
    stub: DocumentStub,
}

/// Writes the kind of the copied command, so a test can tell what was copied.
struct StubCommandGenerator;

impl datatab_core::QueryGenerator for StubCommandGenerator {
    fn supported_categories(&self) -> &'static [datatab_core::MutationCategory] {
        &[]
    }

    fn generate_mutation(
        &self,
        mutation: &datatab_core::MutationRequest,
    ) -> Option<datatab_core::GeneratedQuery> {
        let text = match mutation {
            datatab_core::MutationRequest::DocumentUpdate(_) => "update",
            datatab_core::MutationRequest::DocumentDelete(_) => "delete",
            _ => "other",
        };

        Some(datatab_core::GeneratedQuery {
            language: datatab_core::QueryLanguage::MongoQuery,
            text: text.to_string(),
        })
    }
}

impl datatab_core::Connection for StubDocumentCollection {
    fn collection_facets(
        &self,
        _collection: &datatab_core::CollectionRef,
    ) -> Vec<datatab_core::ObjectFacet> {
        vec![datatab_core::ObjectFacet::Document]
    }

    fn metadata(&self) -> &datatab_core::DriverMetadata {
        &datatab_driver_mongodb::MONGODB_METADATA
    }

    fn kind(&self) -> datatab_core::DbKind {
        datatab_core::DbKind::MongoDB
    }

    fn document_features(&self) -> datatab_core::DocumentFeatures {
        datatab_core::DocumentFeatures::FIELD_PATCH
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
        _: &datatab_core::QueryRequest,
    ) -> Result<QueryResult, datatab_core::DbError> {
        Err(datatab_core::DbError::NotSupported("stub".to_string()))
    }

    fn browse_collection(
        &self,
        _: &datatab_core::CollectionBrowseRequest,
    ) -> Result<QueryResult, datatab_core::DbError> {
        self.stub
            .rows
            .lock()
            .map(|rows| rows.clone())
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))
    }

    fn count_collection(
        &self,
        _: &datatab_core::CollectionCountRequest,
    ) -> Result<u64, datatab_core::DbError> {
        self.stub
            .rows
            .lock()
            .map(|rows| rows.row_count() as u64)
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))
    }

    fn insert_document(
        &self,
        insert: &datatab_core::DocumentInsert,
    ) -> Result<datatab_core::CrudResult, datatab_core::DbError> {
        if let Some(document) = insert.documents.first() {
            self.stub
                .inserts
                .lock()
                .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))?
                .push(document.clone());
        }
        Ok(datatab_core::CrudResult::new(1, None))
    }

    fn delete_document(
        &self,
        _delete: &datatab_core::DocumentDelete,
    ) -> Result<datatab_core::CrudResult, datatab_core::DbError> {
        *self
            .stub
            .deletes
            .lock()
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))? += 1;
        Ok(datatab_core::CrudResult::new(1, None))
    }

    fn fetch_document(
        &self,
        request: &datatab_core::DocumentFetchRequest,
    ) -> Result<Option<datatab_core::Value>, datatab_core::DbError> {
        let identity: std::collections::BTreeMap<String, datatab_core::Value> =
            request.identity.iter().cloned().collect();
        // The stored document is the loaded row with this `_id`, so a patch of
        // any of its fields is checked against the value that was shown.
        let page = self
            .stub
            .rows
            .lock()
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))?;
        let stored = page
            .rows
            .iter()
            .find(|row| identity.get("_id") == row.first())
            .map(|row| {
                page.columns
                    .iter()
                    .map(|column| column.name.clone())
                    .zip(row.iter().cloned())
                    .collect()
            });

        Ok(Some(datatab_core::Value::Document(
            stored.unwrap_or(identity),
        )))
    }

    fn query_generator(&self) -> Option<&dyn datatab_core::QueryGenerator> {
        Some(&StubCommandGenerator)
    }

    fn patch_document(
        &self,
        request: &datatab_core::DocumentPatchRequest,
    ) -> Result<datatab_core::CrudResult, datatab_core::DbError> {
        self.stub
            .patches
            .lock()
            .map_err(|_| datatab_core::DbError::NotSupported("poisoned".to_string()))?
            .push(request.patch.clone());
        Ok(datatab_core::CrudResult::new(1, None))
    }

    fn cancel(&self, _: &datatab_core::QueryHandle) -> Result<(), datatab_core::DbError> {
        Ok(())
    }

    fn schema(&self) -> Result<datatab_core::SchemaSnapshot, datatab_core::DbError> {
        Ok(datatab_core::SchemaSnapshot::default())
    }
}

/// A page of a document collection; `_id` is the only key.
fn document_result(names: &[&str], rows: Vec<Vec<datatab_core::Value>>) -> QueryResult {
    let columns = names
        .iter()
        .map(|name| key_column(name, *name == "_id"))
        .collect();
    QueryResult::table(columns, rows, None, Duration::ZERO)
}

/// Opens a document collection panel on `initial` and loads it.
fn document_panel(
    cx: &mut TestAppContext,
    initial: QueryResult,
) -> (
    gpui::Entity<DataGridPanel>,
    DocumentStub,
    &mut VisualTestContext,
) {
    let stub = DocumentStub {
        rows: Arc::new(std::sync::Mutex::new(initial)),
        inserts: Arc::new(std::sync::Mutex::new(Vec::new())),
        deletes: Arc::new(std::sync::Mutex::new(0)),
        patches: Arc::new(std::sync::Mutex::new(Vec::new())),
    };
    let (app_state, profile_id) =
        register_stub_connection(cx, Arc::new(StubDocumentCollection { stub: stub.clone() }));
    let window = cx.add_empty_window();

    let panel = window.update(|window, app| {
        let source = DataSource::Collection {
            profile_id,
            collection: CollectionRef::new("db", "items"),
            pagination: Pagination::default(),
            total_docs: None,
        };
        app.new(|cx| DataGridPanel::new_internal(source, app_state, vec![], window, cx))
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.refresh(window, cx));
    });
    window.run_until_parked();

    (panel, stub, window)
}

fn set_rows(stub: &DocumentStub, result: QueryResult) {
    *stub.rows.lock().expect("row fixture") = result;
}

fn column_index(panel: &DataGridPanel, id: &str, cx: &gpui::App) -> usize {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    table_state
        .read(cx)
        .model()
        .columns
        .iter()
        .position(|column| column.id.as_ref() == id)
        .unwrap_or_else(|| panic!("column {id}"))
}

/// The grid's column id for a full document field path, encoded the way
/// `flat_table_model` encodes it (a segment holding a dot needs the encoded
/// form; ordinary paths keep their dotted id).
fn encoded_id(path: &[&str]) -> String {
    let path = path
        .iter()
        .map(|segment| (*segment).to_string())
        .collect::<Vec<_>>();
    crate::data_grid_panel::documents::columns::column_id(&path)
}

fn stage_cell_by_id(panel: &DataGridPanel, row: usize, id: &str, value: &str, cx: &mut gpui::App) {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    table_state.update(cx, |state, _cx| {
        let col = state
            .model()
            .columns
            .iter()
            .position(|column| column.id.as_ref() == id)
            .unwrap_or_else(|| panic!("column {id}"));
        state.stage_base_cell_value(
            row,
            col,
            datatab_components::components::data_table::model::CellValue::text(value),
        );
    });
}

fn stage_cell_at(panel: &DataGridPanel, row: usize, col: usize, value: &str, cx: &mut gpui::App) {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    table_state.update(cx, |state, _cx| {
        state.stage_base_cell_value(
            row,
            col,
            datatab_components::components::data_table::model::CellValue::text(value),
        );
    });
}

/// The staged cell changes as `(row, column id, text)`.
fn staged_cells(panel: &DataGridPanel, cx: &gpui::App) -> Vec<(usize, String, Option<String>)> {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    let state = table_state.read(cx);
    let model = state.model();
    let buffer = state.edit_buffer();

    let mut staged: Vec<(usize, String, Option<String>)> = buffer
        .dirty_rows()
        .into_iter()
        .flat_map(|row| {
            buffer.row_changes(row).into_iter().map(move |(col, cell)| {
                (
                    row,
                    model.columns[col].id.to_string(),
                    (!cell.is_missing()).then(|| cell.display_text().to_string()),
                )
            })
        })
        .collect();
    staged.sort();
    staged
}

fn row_with_id(panel: &DataGridPanel, id_column: &str, id: &str, cx: &gpui::App) -> usize {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    let state = table_state.read(cx);
    let model = state.model();
    let col = model
        .columns
        .iter()
        .position(|column| column.id.as_ref() == id_column)
        .expect("id column");

    (0..model.row_count())
        .find(|&row| {
            model
                .cell(row, col)
                .is_some_and(|cell| cell.display_text().as_ref() == id)
        })
        .unwrap_or_else(|| panic!("row with {id_column} {id}"))
}

fn result_with_reordered_columns() -> QueryResult {
    QueryResult::table(
        vec![
            key_column("id", true),
            key_column("email", false),
            key_column("name", false),
        ],
        vec![
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Text("email".to_string()),
                datatab_core::Value::Text("name".to_string()),
            ],
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("email".to_string()),
                datatab_core::Value::Text("name".to_string()),
            ],
        ],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn a_document_save_reload_with_the_same_column_count_keeps_each_value_under_its_name(
    cx: &mut TestAppContext,
) {
    let initial = document_result(
        &["_id", "note", "qty"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("note 1".to_string()),
                datatab_core::Value::Text("qty 1".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Text("note 2".to_string()),
                datatab_core::Value::Text("qty 2".to_string()),
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_cell_by_id(panel, 1, "note", "bob", cx);
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "qty", "note"],
            vec![
                vec![
                    datatab_core::Value::Text("2".to_string()),
                    datatab_core::Value::Text("qty 2".to_string()),
                    datatab_core::Value::Text("note 2".to_string()),
                ],
                vec![
                    datatab_core::Value::Text("1".to_string()),
                    datatab_core::Value::Text("qty 1".to_string()),
                    datatab_core::Value::Text("note 1".to_string()),
                ],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let row = row_with_id(panel, "_id", "2", app);
        assert_eq!(
            staged_cells(panel, app),
            vec![(row, "note".to_string(), Some("bob".to_string()))],
            "the edit must stay on `note`, not land on the column now at its old index"
        );
    });
}

#[gpui::test]
fn a_table_save_reload_with_the_same_count_maps_cells_by_index_as_before(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let profile_id = register_browse_stub(&app_state, result_with_reordered_columns(), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, vec!["id".to_string()]);

    window.update(|_, app| {
        panel.update(app, |panel, cx| stage_name(panel, 1, "bob", cx));
    });
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let row = row_with_id(panel, "id", "2", app);
        assert_eq!(
            staged_cells(panel, app),
            vec![(row, "email".to_string(), Some("bob".to_string()))],
            "a non-document grid keeps its old index matching"
        );
    });
}

#[gpui::test]
fn a_document_save_reload_that_drops_a_column_keeps_its_unsent_values(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "note"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("first".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("note", "typed insert")], cx);
            stage_cell_by_id(panel, 0, "note", "typed edit", cx);
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id"],
            vec![
                vec![datatab_core::Value::Text("1".to_string())],
                vec![datatab_core::Value::Text("2".to_string())],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            staged_cells(panel, app),
            vec![(
                row_with_id(panel, "_id", "1", app),
                "note".to_string(),
                Some("typed edit".to_string())
            )],
            "a column the page dropped must stay while it holds an unsent value"
        );
        assert_eq!(
            pending_insert_cells(panel, app),
            vec![
                ("_id".to_string(), None),
                ("note".to_string(), Some("typed insert".to_string())),
            ],
            "the insert keeps its typed value and its other fields stay missing"
        );
    });
}

#[gpui::test]
fn a_document_save_reload_that_drops_a_nested_column_keeps_its_unsent_value(
    cx: &mut TestAppContext,
) {
    use std::collections::BTreeMap;

    let price = |currency: bool| {
        let mut fields = BTreeMap::new();
        fields.insert("amount".to_string(), datatab_core::Value::Int(5));
        if currency {
            fields.insert(
                "currency".to_string(),
                datatab_core::Value::Text("USD".to_string()),
            );
        }
        datatab_core::Value::Document(fields)
    };
    let initial = document_result(
        &["_id", "price"],
        vec![
            vec![datatab_core::Value::Text("1".to_string()), price(true)],
            vec![datatab_core::Value::Text("2".to_string()), price(false)],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let price_col = window.update(|_, app| column_index(panel.read(app), "price", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(price_col, cx);
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_cell_by_id(panel, 1, "price.currency", "THB", cx);
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "price"],
            vec![
                vec![datatab_core::Value::Text("1".to_string()), price(false)],
                vec![datatab_core::Value::Text("2".to_string()), price(false)],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            staged_cells(panel, app),
            vec![(
                row_with_id(panel, "_id", "2", app),
                "price.currency".to_string(),
                Some("THB".to_string())
            )],
            "an expanded child column the page dropped keeps its unsent value"
        );
    });
}

/// Stages a pending insert the way Add row does in a document grid: a
/// generated key, and a null cell for every other column.
fn stage_new_row(panel: &DataGridPanel, id: &str, cx: &mut gpui::App) {
    let table_state = panel.grid_table.table_state.as_ref().expect("table state");
    table_state.update(cx, |state, _cx| {
        let model = state.model();
        let data = model
            .columns
            .iter()
            .map(|column| {
                if column.id.as_ref() == "_id" {
                    datatab_components::components::data_table::model::CellValue::text(id)
                } else {
                    datatab_components::components::data_table::model::CellValue::null()
                }
            })
            .collect();
        state.edit_buffer_mut().add_pending_insert(data);
    });
}

#[gpui::test]
fn a_document_delete_of_the_only_field_holder_keeps_a_pending_inserts_value(
    cx: &mut TestAppContext,
) {
    let initial = document_result(
        &["_id", "note"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("only".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("note", "pending")], cx);
        });
    });
    // The delete removes the only document holding `note`, so the reloaded
    // page has no such column.
    set_rows(
        &stub,
        document_result(
            &["_id"],
            vec![vec![datatab_core::Value::Text("2".to_string())]],
        ),
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_delete(0, cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(*stub.deletes.lock().expect("delete fixture"), 1);
    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            pending_insert_cells(panel, app),
            vec![
                ("_id".to_string(), None),
                ("note".to_string(), Some("pending".to_string())),
            ],
            "the delete reload keeps the column and the insert's typed value"
        );
    });
}

#[gpui::test]
fn an_untouched_new_row_does_not_keep_a_dropped_column(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "note"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("first".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| stage_new_row(panel, "9", cx));
    });
    set_rows(
        &stub,
        document_result(
            &["_id"],
            vec![
                vec![datatab_core::Value::Text("1".to_string())],
                vec![datatab_core::Value::Text("2".to_string())],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let table_state = panel.grid_table.table_state.as_ref().expect("table state");
        let state = table_state.read(app);
        assert!(
            !state
                .model()
                .columns
                .iter()
                .any(|column| column.id.as_ref() == "note"),
            "an untouched null cell must not keep a dropped column"
        );
        assert_eq!(
            pending_insert_cells(panel, app),
            vec![("_id".to_string(), Some("9".to_string()))]
        );
    });
}

#[gpui::test]
fn expanded_columns_with_the_same_label_keep_their_own_values(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let address = |city: &str| {
        datatab_core::Value::Document(BTreeMap::from([(
            "city".to_string(),
            datatab_core::Value::Text(city.to_string()),
        )]))
    };
    let initial = document_result(
        &["_id", "home", "work"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                address("home 1"),
                address("work 1"),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                address("home 2"),
                address("work 2"),
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let home_col = window.update(|_, app| column_index(panel.read(app), "home", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(home_col, cx)
        });
    });
    window.run_until_parked();
    let work_col = window.update(|_, app| column_index(panel.read(app), "work", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(work_col, cx)
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_cell_by_id(panel, 0, "home.city", "typed home", cx);
            stage_cell_by_id(panel, 1, "work.city", "typed work", cx);
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "work", "home"],
            vec![
                vec![
                    datatab_core::Value::Text("2".to_string()),
                    address("work 2"),
                    address("home 2"),
                ],
                vec![
                    datatab_core::Value::Text("1".to_string()),
                    address("work 1"),
                    address("home 1"),
                ],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let mut expected = vec![
            (
                row_with_id(panel, "_id", "1", app),
                "home.city".to_string(),
                Some("typed home".to_string()),
            ),
            (
                row_with_id(panel, "_id", "2", app),
                "work.city".to_string(),
                Some("typed work".to_string()),
            ),
        ];
        expected.sort();
        assert_eq!(
            staged_cells(panel, app),
            expected,
            "each `.city` keeps its own full field path, never the shared label"
        );
    });
}

#[gpui::test]
fn a_dotted_top_level_field_keeps_its_segment_when_its_column_is_kept(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "a.b"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("only".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Null,
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_cell_at(panel, 1, 1, "typed edit", cx);
        });
    });
    // Delete the only document holding a value for the field; the reloaded
    // page has no `a.b` column.
    set_rows(
        &stub,
        document_result(
            &["_id"],
            vec![vec![datatab_core::Value::Text("2".to_string())]],
        ),
    );
    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_delete(0, cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let column = panel
            .collection
            .flat
            .columns
            .iter()
            .find(|column| column.path == vec!["a.b".to_string()])
            .expect("the kept top-level a.b column");
        assert_eq!(column.label, "a.b");
        assert_eq!(column.group, None);
        assert_ne!(
            column_id_of(&column.path),
            encoded_id(&["a", "b"]),
            "a top-level a.b must not share an id with the nested a -> b"
        );
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    let patches = stub.patches.lock().expect("patch fixture");
    assert_eq!(patches.len(), 1);
    assert_eq!(
        patches[0].set,
        vec![(
            vec!["a.b".to_string()],
            datatab_core::Value::Text("typed edit".to_string())
        )],
        "saving must send the field path [\"a.b\"], not [\"a\", \"b\"]"
    );
}

fn column_id_of(path: &[String]) -> String {
    crate::data_grid_panel::documents::columns::column_id(path)
}

#[gpui::test]
fn a_dotted_top_level_field_and_a_nested_one_keep_their_own_values(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let nested = |value: &str| {
        datatab_core::Value::Document(BTreeMap::from([(
            "b".to_string(),
            datatab_core::Value::Text(value.to_string()),
        )]))
    };
    let initial = document_result(
        &["_id", "a.b", "a"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("top 1".to_string()),
                nested("nested 1"),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Text("top 2".to_string()),
                nested("nested 2"),
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let a_col = window.update(|_, app| column_index(panel.read(app), "a", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(a_col, cx)
        });
    });
    window.run_until_parked();

    // Columns are `_id`, top-level `a.b`, nested `a.b` after the expansion.
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_cell_at(panel, 0, 1, "typed top", cx);
            stage_cell_at(panel, 1, 2, "typed nested", cx);
        });
    });
    set_rows(
        &stub,
        document_result(
            &["_id", "a", "a.b"],
            vec![
                vec![
                    datatab_core::Value::Text("2".to_string()),
                    nested("nested 2"),
                    datatab_core::Value::Text("top 2".to_string()),
                ],
                vec![
                    datatab_core::Value::Text("1".to_string()),
                    nested("nested 1"),
                    datatab_core::Value::Text("top 1".to_string()),
                ],
            ],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let paths: Vec<Vec<String>> = panel
            .collection
            .flat
            .columns
            .iter()
            .map(|column| column.path.clone())
            .collect();
        assert!(paths.contains(&vec!["a.b".to_string()]));
        assert!(paths.contains(&vec!["a".to_string(), "b".to_string()]));

        let mut expected = vec![
            (
                row_with_id(panel, "_id", "1", app),
                encoded_id(&["a.b"]),
                Some("typed top".to_string()),
            ),
            (
                row_with_id(panel, "_id", "2", app),
                "a.b".to_string(),
                Some("typed nested".to_string()),
            ),
        ];
        expected.sort();
        assert_eq!(
            staged_cells(panel, app),
            expected,
            "the top-level a.b and the nested a -> b keep their own values"
        );
    });
}

/// An inserted document writes an expanded object as nested fields, not as
/// keys named after the dotted column path.
#[gpui::test]
fn an_insert_nests_expanded_columns_and_keeps_a_literal_dotted_field(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let initial = document_result(
        &["_id", "home", "a.b"],
        vec![vec![
            datatab_core::Value::Text("1".to_string()),
            datatab_core::Value::Document(BTreeMap::from([
                (
                    "city".to_string(),
                    datatab_core::Value::Text("old city".to_string()),
                ),
                (
                    "zip".to_string(),
                    datatab_core::Value::Text("111".to_string()),
                ),
            ])),
            datatab_core::Value::Text("top".to_string()),
        ]],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let home_col = window.update(|_, app| column_index(panel.read(app), "home", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(home_col, cx)
        });
    });
    window.run_until_parked();

    let literal_id = encoded_id(&["a.b"]);
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(
                panel,
                &[
                    ("_id", "9"),
                    ("home.city", "Bangkok"),
                    ("home.zip", "10110"),
                    (literal_id.as_str(), "literal"),
                ],
                cx,
            );
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(
        inserted.as_slice(),
        &[serde_json::json!({
            "_id": "9",
            "home": {"city": "Bangkok", "zip": "10110"},
            "a.b": "literal",
        })],
        "an inserted document nests expanded columns and keeps a literal dotted field"
    );
}

/// A literal `a.b` field and a nested `a -> b` field in one new row stay two
/// different fields, as they do on an update.
#[gpui::test]
fn an_insert_keeps_a_literal_dotted_field_beside_a_nested_one(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let initial = document_result(
        &["_id", "a.b", "a"],
        vec![vec![
            datatab_core::Value::Text("1".to_string()),
            datatab_core::Value::Text("top".to_string()),
            datatab_core::Value::Document(BTreeMap::from([(
                "b".to_string(),
                datatab_core::Value::Text("nested".to_string()),
            )])),
        ]],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let a_col = window.update(|_, app| column_index(panel.read(app), "a", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(a_col, cx)
        });
    });
    window.run_until_parked();

    let literal_id = encoded_id(&["a.b"]);
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(
                panel,
                &[
                    ("_id", "9"),
                    (literal_id.as_str(), "literal"),
                    ("a.b", "nested new"),
                ],
                cx,
            );
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(
        inserted.as_slice(),
        &[serde_json::json!({
            "_id": "9",
            "a.b": "literal",
            "a": {"b": "nested new"},
        })],
        "the literal a.b and the nested a -> b are written to their own fields"
    );
}

/// A parent whose child columns are all empty adds no field at all.
#[gpui::test]
fn an_insert_with_every_child_empty_writes_no_parent(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let initial = document_result(
        &["_id", "home"],
        vec![vec![
            datatab_core::Value::Text("1".to_string()),
            datatab_core::Value::Document(BTreeMap::from([(
                "city".to_string(),
                datatab_core::Value::Text("old city".to_string()),
            )])),
        ]],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let home_col = window.update(|_, app| column_index(panel.read(app), "home", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(home_col, cx)
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("_id", "9")], cx);
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(
        inserted.as_slice(),
        &[serde_json::json!({"_id": "9"})],
        "empty child cells must not write an empty parent object"
    );
}

/// Duplicating a row whose object is expanded keeps the object nested in the
/// inserted copy.
#[gpui::test]
fn duplicating_a_row_with_an_expanded_object_inserts_it_nested(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let initial = document_result(
        &["_id", "home"],
        vec![vec![
            datatab_core::Value::Text("1".to_string()),
            datatab_core::Value::Document(BTreeMap::from([(
                "city".to_string(),
                datatab_core::Value::Text("old city".to_string()),
            )])),
        ]],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let home_col = window.update(|_, app| column_index(panel.read(app), "home", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(home_col, cx)
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_duplicate_row(0, false, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(inserted.len(), 1, "the duplicate must send one document");
    let document = &inserted[0];
    assert_eq!(
        document["home"],
        serde_json::json!({"city": "old city"}),
        "the duplicated document keeps its expanded object nested"
    );
    assert!(
        document.get("home.city").is_none(),
        "the duplicate must not send a key named after the dotted path"
    );
}

/// A reload can leave a new row with a whole parent column and a nested child
/// column. Filling both must refuse the row instead of dropping a value.
#[gpui::test]
fn a_new_row_with_a_whole_parent_and_its_nested_child_is_not_sent(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    let initial = document_result(
        &["_id", "home"],
        vec![vec![
            datatab_core::Value::Text("1".to_string()),
            datatab_core::Value::Document(BTreeMap::from([(
                "city".to_string(),
                datatab_core::Value::Text("old city".to_string()),
            )])),
        ]],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    let home_col = window.update(|_, app| column_index(panel.read(app), "home", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.toggle_document_column_group(home_col, cx)
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("home.city", "typed city")], cx)
        });
    });

    // The reloaded page returns `home` as a plain value, so the kept child
    // column is appended after it.
    set_rows(
        &stub,
        document_result(
            &["_id", "home"],
            vec![vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("plain".to_string()),
            ]],
        ),
    );
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let home_col = column_index(panel.read(app), "home", app);
        let table_state = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("table state");
        table_state.update(app, |state, _cx| {
            state.edit_buffer_mut().set_insert_cell(
                0,
                home_col,
                datatab_components::components::data_table::model::CellValue::text("whole home"),
            );
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    assert!(
        stub.inserts.lock().expect("insert fixture").is_empty(),
        "a row whose parent and child both hold a value must not be sent"
    );
    window.update(|_, app| {
        assert_eq!(
            pending_insert_cells(panel.read(app), app),
            vec![
                ("_id".to_string(), None),
                ("home".to_string(), Some("whole home".to_string())),
                ("home.city".to_string(), Some("typed city".to_string())),
            ],
            "the refused row keeps both typed values"
        );
    });
    let title = last_toast_title(window);
    assert!(
        title
            .as_deref()
            .is_some_and(|text| text.contains("home.city")),
        "the error must name the nested field; last toast: {title:?}"
    );
}

#[gpui::test]
fn an_undone_insert_sends_every_field_it_carried(cx: &mut TestAppContext) {
    let initial = document_result(
        &["_id", "note", "qty"],
        vec![
            vec![
                datatab_core::Value::Text("1".to_string()),
                datatab_core::Value::Text("note 1".to_string()),
                datatab_core::Value::Text("qty 1".to_string()),
            ],
            vec![
                datatab_core::Value::Text("2".to_string()),
                datatab_core::Value::Text("note 2".to_string()),
                datatab_core::Value::Text("qty 2".to_string()),
            ],
        ],
    );
    let (panel, stub, window) = document_panel(cx, initial);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("_id", "9"), ("note", "a"), ("qty", "5")], cx);
            let table_state = panel.grid_table.table_state.clone().expect("table state");
            table_state.update(cx, |state, _cx| {
                let buffer = state.edit_buffer_mut();
                buffer.remove_pending_insert_by_idx(0);
                assert!(buffer.undo(), "the removed insert must come back");
            });
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(
        inserted.as_slice(),
        &[serde_json::json!({"_id": "9", "note": "a", "qty": "5"})],
        "the undone insert must send every field it carried"
    );
}

/// Queues the reload a saved mutation asks for and issues it the way the
/// next render does, leaving the request in flight.
fn issue_mutation_reload(
    window: &mut gpui::VisualTestContext,
    panel: &gpui::Entity<DataGridPanel>,
) {
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.queue_reload_after_mutation(cx);
            assert!(panel.pending.refresh, "the saved mutation must reload");

            panel.process_pending_actions(window, cx);
        });
    });
}

#[gpui::test]
fn a_reload_after_a_save_keeps_edits_on_other_rows(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    // The rows come back in another order: the edit must follow the row
    // with id 2, not stay at index 1.
    let profile_id = register_browse_stub(&app_state, keyed_result(&["2", "1"]), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, vec!["id".to_string()]);

    window.update(|_, app| {
        panel.update(app, |panel, cx| stage_name(panel, 1, "bob", cx));
    });
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows[0][0],
            datatab_core::Value::Text("2".to_string())
        );
        assert_eq!(staged_names(panel, app), vec![(0, "bob".to_string())]);
    });
    assert_eq!(last_toast_title(window), None);
}

#[gpui::test]
fn a_reload_after_a_save_reports_edits_whose_row_is_gone(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let profile_id = register_browse_stub(&app_state, keyed_result(&["2"]), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, vec!["id".to_string()]);

    window.update(|_, app| {
        panel.update(app, |panel, cx| stage_name(panel, 0, "alice", cx));
    });
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        assert!(staged_names(panel.read(app), app).is_empty());
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_edits_dropped_on_reload(1)),
        "an edit that could not be carried over must not vanish silently"
    );
}

/// A result that lacks part of a composite primary key cannot address one
/// row per save, so the grid must not take edits (a column projection can
/// drop a key column before the key is known).
#[gpui::test]
fn a_result_missing_part_of_a_composite_key_is_read_only(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let partial = keyed_table_panel(
        window,
        app_state.clone(),
        Uuid::nil(),
        vec!["tenant_id".to_string(), "id".to_string()],
    );
    let whole = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    window.update(|_, app| {
        let editable = |panel: &gpui::Entity<DataGridPanel>, app: &gpui::App| {
            panel
                .read(app)
                .grid_table
                .table_state
                .as_ref()
                .expect("table state")
                .read(app)
                .is_editable()
        };

        assert!(!editable(&partial, app), "tenant_id is not in the result");
        assert!(editable(&whole, app), "every key column is in the result");
    });
}

#[gpui::test]
fn a_reload_after_a_save_without_a_primary_key_is_refused(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), Vec::new());

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_name(panel, 1, "bob", cx);
            panel.queue_reload_after_mutation(cx);

            assert!(
                !panel.pending.refresh,
                "edits addressed by position cannot survive a reload"
            );
            assert!(!panel.pending.refresh_keeps_edits);
        });
    });

    window.update(|_, app| {
        assert_eq!(
            staged_names(panel.read(app), app),
            vec![(1, "bob".to_string())]
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

#[gpui::test]
fn a_reload_after_a_save_without_edits_reloads_as_before(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let profile_id = register_browse_stub(&app_state, keyed_result(&["2"]), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, Vec::new());

    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        assert_eq!(panel.read(app).result.row_count(), 1);
    });
    assert_eq!(last_toast_title(window), None);
}

/// A local re-sort rebuilds the table while the save reload is still
/// loading. The keep-edits intent belongs to the reload's request, so the
/// sort rebuild cannot take it, and the reload still carries the edit
/// staged after the sort.
#[gpui::test]
fn a_local_sort_rebuild_during_a_save_reload_leaves_it_the_intent(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let profile_id = register_browse_stub(&app_state, keyed_result(&["2", "1"]), cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, profile_id, vec!["id".to_string()]);

    issue_mutation_reload(window, &panel);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert!(
                !panel.grid_table.keep_edits_on_reload,
                "the in-flight request holds the intent, not the panel"
            );

            // What a pending local-sort rebuild runs.
            panel.rebuild_table(None, cx);

            stage_name(panel, 1, "bob", cx);
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        assert_eq!(
            staged_names(panel.read(app), app),
            vec![(0, "bob".to_string())],
            "the reload must still carry the edit on the row with id 2"
        );
    });
}

#[gpui::test]
fn a_save_reload_that_cannot_run_does_not_leak_its_intent(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    // The profile is not connected, so the request fails before it starts.
    issue_mutation_reload(window, &panel);
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(!panel.grid_table.keep_edits_on_reload);
        assert!(!panel.pending.refresh_keeps_edits);
    });
    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        ))
    );
}

#[gpui::test]
fn page_change_with_pending_edits_keeps_them_and_skips_the_query(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    let handled = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            stage_name(panel, 1, "bob", cx);
            panel.dispatch_command(Command::ResultsNextPage, window, cx)
        })
    });
    window.run_until_parked();

    assert!(handled);
    window.update(|_, app| {
        let panel = panel.read(app);

        assert_eq!(staged_names(panel, app), vec![(1, "bob".to_string())]);
        assert_eq!(
            panel.source.pagination().map(|p| p.offset()),
            Some(0),
            "the page must not move"
        );
        assert!(panel.refresh.state != GridState::Loading);
        assert!(!panel.runner.is_primary_active());
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

#[gpui::test]
fn page_change_without_pending_edits_runs_the_query(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    let handled = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.dispatch_command(Command::ResultsNextPage, window, cx)
        })
    });
    window.run_until_parked();

    assert!(handled);
    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        ))
    );
}

/// A pending delete alone counts as an unsaved edit: the reload would
/// drop it just the same.
#[gpui::test]
fn filter_change_with_a_pending_delete_keeps_the_filter_and_the_delete(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel
                .filter_bar
                .filter_input
                .update(cx, |input, cx| input.set_value("id = '1'", window, cx));

            let table_state = panel.grid_table.table_state.clone().expect("table state");
            table_state.update(cx, |state, _cx| state.edit_buffer_mut().mark_for_delete(0));

            panel.replace_filter_and_reload("", window, cx);
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        let table_state = panel.grid_table.table_state.as_ref().expect("table state");

        assert!(table_state.read(app).edit_buffer().is_pending_delete(0));
        assert_eq!(
            panel.filter_bar.filter_input.read(app).value().to_string(),
            "id = '1'",
            "a refused filter change must leave the filter the rows were loaded with"
        );
        assert!(!panel.runner.is_primary_active());
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

#[gpui::test]
fn filter_change_without_pending_edits_runs_the_query(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel
                .filter_bar
                .filter_input
                .update(cx, |input, cx| input.set_value("id = '1'", window, cx));

            panel.replace_filter_and_reload("", window, cx);
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        assert_eq!(
            panel
                .read(app)
                .filter_bar
                .filter_input
                .read(app)
                .value()
                .to_string(),
            ""
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        ))
    );
}

/// Builds the keyed panel on an unconnected profile, optionally stages an
/// edit, and runs `act` on it.
fn with_keyed_panel<R>(
    cx: &mut TestAppContext,
    stage_edit: bool,
    act: impl FnOnce(&mut DataGridPanel, &mut gpui::Window, &mut gpui::Context<DataGridPanel>) -> R,
) -> (R, gpui::Entity<DataGridPanel>, &mut gpui::VisualTestContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = keyed_table_panel(window, app_state, Uuid::nil(), vec!["id".to_string()]);

    let outcome = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            if stage_edit {
                stage_name(panel, 1, "bob", cx);
            }
            act(panel, window, cx)
        })
    });
    window.run_until_parked();

    (outcome, panel, window)
}

fn assert_blocked_with_edit_kept(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut gpui::VisualTestContext,
) {
    window.update(|_, app| {
        assert_eq!(
            staged_names(panel.read(app), app),
            vec![(1, "bob".to_string())]
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

fn request_server_sort(panel: &mut DataGridPanel, cx: &mut gpui::Context<DataGridPanel>) {
    let table_state = panel.grid_table.table_state.clone().expect("table state");
    table_state.update(cx, |state, cx| {
        state.set_sort(Some(TableSortState::ascending(1)), cx);
    });
}

#[gpui::test]
fn server_sort_with_pending_edits_is_refused_and_keeps_the_loaded_sort(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, true, |panel, _, cx| {
        request_server_sort(panel, cx);
    });

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.requery.is_none(),
            "the sort must not re-query"
        );
        assert_eq!(
            panel
                .grid_table
                .table_state
                .as_ref()
                .expect("table state")
                .read(app)
                .sort(),
            None,
            "the header must show the sort the rows were loaded with"
        );
    });
    assert_blocked_with_edit_kept(&panel, window);
}

#[gpui::test]
fn server_sort_without_pending_edits_queues_the_query(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, false, |panel, _, cx| {
        request_server_sort(panel, cx);
    });

    window.update(|_, app| {
        assert!(panel.read(app).pending.requery.is_some());
    });
}

/// Panel over a static query result, which sorts in memory.
fn static_keyed_panel(
    cx: &mut TestAppContext,
    pk_columns: Vec<String>,
) -> (gpui::Entity<DataGridPanel>, &mut gpui::VisualTestContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();

    let panel = window.update(|window, app| {
        let source = DataSource::QueryResult {
            result: Arc::new(keyed_result(&["1", "2"])),
            original_query: "SELECT * FROM users".to_string(),
            profile_id: None,
        };

        let panel =
            app.new(|cx| DataGridPanel::new_internal(source, app_state, pk_columns, window, cx));
        panel.update(app, |panel, cx| {
            panel.set_result(keyed_result(&["1", "2"]), cx);
        });
        panel
    });

    (panel, window)
}

/// Sorts the key column descending through the table header, then runs
/// the rebuild the next render would.
fn sort_ids_descending(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut gpui::VisualTestContext,
    stage_edit: bool,
) {
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            if stage_edit {
                stage_name(panel, 1, "bob", cx);
            }

            let table_state = panel.grid_table.table_state.clone().expect("table state");
            table_state.update(cx, |state, cx| {
                state.set_sort(Some(TableSortState::descending(0)), cx);
            });
        });
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();
}

fn first_id(panel: &gpui::Entity<DataGridPanel>, window: &mut gpui::VisualTestContext) -> String {
    window.update(|_, app| match &panel.read(app).result.rows[0][0] {
        datatab_core::Value::Text(id) => id.clone(),
        other => panic!("unexpected key cell {other:?}"),
    })
}

#[gpui::test]
fn local_sort_with_pending_edits_keeps_them_on_their_rows(cx: &mut TestAppContext) {
    let (panel, window) = static_keyed_panel(cx, vec!["id".to_string()]);

    sort_ids_descending(&panel, window, true);

    assert_eq!(first_id(&panel, window), "2");
    window.update(|_, app| {
        assert_eq!(
            staged_names(panel.read(app), app),
            vec![(0, "bob".to_string())],
            "the edit must move with the row with id 2"
        );
    });
    assert_eq!(last_toast_title(window), None);
}

#[gpui::test]
fn local_sort_without_a_primary_key_and_with_edits_is_refused(cx: &mut TestAppContext) {
    let (panel, window) = static_keyed_panel(cx, Vec::new());

    sort_ids_descending(&panel, window, true);

    assert_eq!(first_id(&panel, window), "1", "the rows must not move");
    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(staged_names(panel, app), vec![(1, "bob".to_string())]);
        assert_eq!(
            panel
                .grid_table
                .table_state
                .as_ref()
                .expect("table state")
                .read(app)
                .sort(),
            None,
            "the header must show the order the rows are in"
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

#[gpui::test]
fn local_sort_without_pending_edits_sorts_as_before(cx: &mut TestAppContext) {
    let (panel, window) = static_keyed_panel(cx, Vec::new());

    sort_ids_descending(&panel, window, false);

    assert_eq!(first_id(&panel, window), "2");
    assert_eq!(last_toast_title(window), None);
}

#[gpui::test]
fn builder_run_with_pending_edits_is_refused(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, true, |panel, window, cx| {
        panel.builder.builder_draft_spec = Some(make_test_spec());
        panel.handle_builder_event(&super::super::BuilderEvent::RunRequested, window, cx);

        assert!(
            !panel.builder.filter_input_hidden,
            "the spec must not be applied"
        );
        assert!(!panel.pending.refresh);
    });

    assert_blocked_with_edit_kept(&panel, window);
}

#[gpui::test]
fn builder_run_without_pending_edits_applies_the_spec(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, false, |panel, window, cx| {
        panel.builder.builder_draft_spec = Some(make_test_spec());
        panel.handle_builder_event(&super::super::BuilderEvent::RunRequested, window, cx);

        assert!(panel.builder.filter_input_hidden);
    });

    window.update(|_, app| {
        assert!(panel.read(app).builder.builder_draft_spec.is_some());
    });
    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        ))
    );
}

#[gpui::test]
fn builder_reset_with_pending_edits_is_refused(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, true, |panel, window, cx| {
        panel.builder.builder_draft_spec = Some(make_test_spec());
        panel.handle_builder_event(&super::super::BuilderEvent::ResetRequested, window, cx);

        assert!(
            panel.builder.builder_draft_spec.is_some(),
            "the spec the rows were loaded with must stay"
        );
    });

    assert_blocked_with_edit_kept(&panel, window);
}

#[gpui::test]
fn builder_reset_without_pending_edits_clears_the_spec(cx: &mut TestAppContext) {
    with_keyed_panel(cx, false, |panel, window, cx| {
        panel.builder.builder_draft_spec = Some(make_test_spec());
        panel.handle_builder_event(&super::super::BuilderEvent::ResetRequested, window, cx);

        assert!(panel.builder.builder_draft_spec.is_none());
    });
}

#[gpui::test]
fn closing_the_builder_restores_the_where_filter(cx: &mut TestAppContext) {
    with_keyed_panel(cx, false, |panel, window, cx| {
        assert!(panel.filter_input_visible());

        panel.open_query_builder(window, cx);
        assert!(
            !panel.filter_input_visible(),
            "the builder owns composition while it is open"
        );

        panel.builder.builder_draft_spec = Some(make_test_spec());
        panel.builder.visual_select = Some(datatab_core::SelectQuery {
            sql: "SELECT * FROM users".to_string(),
            params: Vec::new(),
        });

        panel.handle_builder_event(&super::super::BuilderEvent::CloseRequested, window, cx);

        assert!(
            panel.filter_input_visible(),
            "closing the builder must bring the WHERE filter back"
        );
        assert!(
            panel.builder.visual_select.is_none(),
            "an unrun draft must not replace the raw filter on the next reload"
        );
        assert!(panel.builder.builder_panel.is_some());
    });
}

#[gpui::test]
fn dismissing_the_rail_restores_the_where_filter(cx: &mut TestAppContext) {
    with_keyed_panel(cx, false, |panel, window, cx| {
        panel.open_query_builder(window, cx);
        assert!(!panel.filter_input_visible());

        panel.clear_inspector_state(cx);

        assert!(panel.filter_input_visible());
    });
}

struct ShortGridHost {
    panel: gpui::Entity<DataGridPanel>,
}

impl gpui::Render for ShortGridHost {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};

        gpui::div().size_full().child(
            gpui::div()
                .debug_selector(|| "short-grid-host".to_string())
                .h(gpui::px(160.0))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.panel.clone()),
        )
    }
}

// Dragging the editor/results split down used to push the footer under
// the next bar while the rows kept their height.
#[gpui::test]
fn a_short_grid_keeps_its_footer_inside_the_pane(cx: &mut TestAppContext) {
    let (_, window) = rendered_short_grid(cx);

    let host = window
        .debug_bounds("short-grid-host")
        .expect("the host should render");
    let footer = window
        .debug_bounds("data-grid-footer")
        .expect("the footer should render");

    assert!(
        footer.origin.y >= host.origin.y
            && footer.origin.y + footer.size.height <= host.origin.y + host.size.height,
        "footer {footer:?} must stay inside the pane {host:?}"
    );
}

/// A table grid rendered inside a `ShortGridHost` window.
fn rendered_short_grid(
    cx: &mut TestAppContext,
) -> (gpui::Entity<DataGridPanel>, &mut gpui::VisualTestContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let host = cx.new(|cx| {
            let source = DataSource::Table {
                profile_id: Uuid::nil(),
                database: Some("app".to_string()),
                table: TableRef::with_schema("public", "users"),
                pagination: Pagination::default(),
                order_by: Vec::new(),
                total_rows: Some(2),
            };

            let panel = cx.new(|cx| {
                DataGridPanel::new_internal(source, app_state.clone(), vec![], window, cx)
            });
            panel.update(cx, |panel, cx| {
                panel.set_result(keyed_result(&["1", "2"]), cx);
            });
            panel_handle.replace(Some(panel.clone()));

            ShortGridHost { panel }
        });

        Root::new(host, window, cx)
    });
    window.run_until_parked();
    window.update(|_, _| {});

    let panel = panel_holder
        .borrow()
        .clone()
        .expect("the host should build its panel");

    (panel, window)
}

/// Counts the builder rail openings `panel` emits from now on.
fn count_builder_openings(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut gpui::VisualTestContext,
) -> (Rc<RefCell<usize>>, gpui::Subscription) {
    let openings = Rc::new(RefCell::new(0));

    let subscription = window.update(|_, app| {
        let openings = openings.clone();
        app.subscribe(panel, move |_, event: &DataGridEvent, _| {
            if let DataGridEvent::OpenInspector {
                content_has_header, ..
            } = event
            {
                assert!(
                    *content_has_header,
                    "the builder draws the rail's only header"
                );
                *openings.borrow_mut() += 1;
            }
        })
    });

    (openings, subscription)
}

#[gpui::test]
fn builder_closed_with_its_button_stays_closed_across_tab_switches(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, false, |panel, window, cx| {
        panel.open_query_builder(window, cx);
        panel.handle_builder_event(&super::super::BuilderEvent::CloseRequested, window, cx);
    });

    let (openings, _subscription) = count_builder_openings(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_active_tab(false, cx);
            panel.set_active_tab(true, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(*openings.borrow(), 0, "a closed builder must not reopen");

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.open_query_builder(window, cx));
    });
    window.run_until_parked();

    assert_eq!(*openings.borrow(), 1, "opening it again must still work");

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_active_tab(false, cx);
            panel.set_active_tab(true, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *openings.borrow(),
        2,
        "an open builder is re-mounted when its tab comes back"
    );
}

#[gpui::test]
fn builder_dismissed_from_the_rail_stays_closed_across_tab_switches(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, false, |panel, window, cx| {
        panel.open_query_builder(window, cx);
        panel.clear_inspector_state(cx);
    });

    let (openings, _subscription) = count_builder_openings(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_active_tab(false, cx);
            panel.set_active_tab(true, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(*openings.borrow(), 0);
}

#[gpui::test]
fn closing_the_builder_after_a_run_shows_the_notice_and_reset_restores_where(
    cx: &mut TestAppContext,
) {
    let (panel, window) = rendered_short_grid(cx);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.open_query_builder(window, cx);
            panel.apply_builder_draft_spec(make_test_spec(), cx);
            panel.handle_builder_event(&super::super::BuilderEvent::CloseRequested, window, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, _| {});

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            !panel.filter_input_visible(),
            "the applied spec drives the rows, so the WHERE input gives way"
        );
        assert!(panel.builder_notice_visible());
        assert!(panel.builder.builder_draft_spec.is_some());
    });
    assert!(
        window.debug_bounds("builder-query-notice").is_some(),
        "the filter row must say where the rows come from"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(panel.reset_builder_query(window, cx));
        });
    });
    window.run_until_parked();
    window.update(|_, _| {});

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.filter_input_visible(),
            "Reset brings the WHERE input back"
        );
        assert!(!panel.builder_notice_visible());
        assert!(panel.builder.builder_draft_spec.is_none());
        assert!(panel.builder.builder_panel.is_none());
    });
    assert!(window.debug_bounds("builder-query-notice").is_none());
}

#[gpui::test]
fn the_notice_is_hidden_while_the_builder_is_open(cx: &mut TestAppContext) {
    with_keyed_panel(cx, false, |panel, window, cx| {
        panel.open_query_builder(window, cx);
        panel.apply_builder_draft_spec(make_test_spec(), cx);

        assert!(!panel.builder_notice_visible());
        assert!(!panel.filter_input_visible());
    });
}

#[gpui::test]
fn fk_rerun_with_pending_edits_is_refused_and_stops_resolving(cx: &mut TestAppContext) {
    use super::super::filter_bar::RelationalFilterState;

    let (_, panel, window) = with_keyed_panel(cx, true, |panel, _, cx| {
        panel.builder.relational_filter_state = RelationalFilterState::Resolving;
        panel.apply_fk_result(Vec::new(), cx);

        assert!(!panel.pending.refresh);
        assert!(matches!(
            panel.builder.relational_filter_state,
            RelationalFilterState::Inactive
        ));
    });

    assert_blocked_with_edit_kept(&panel, window);
}

#[gpui::test]
fn fk_rerun_without_pending_edits_queues_the_reload(cx: &mut TestAppContext) {
    use super::super::filter_bar::RelationalFilterState;

    with_keyed_panel(cx, false, |panel, _, cx| {
        panel.builder.relational_filter_state = RelationalFilterState::Resolving;
        panel.apply_fk_result(Vec::new(), cx);

        assert!(panel.pending.refresh);
    });
}

#[gpui::test]
fn chart_reexecute_with_pending_edits_is_refused(cx: &mut TestAppContext) {
    let (_, panel, window) = with_keyed_panel(cx, true, |panel, _, cx| {
        panel.chart_host_request_reexecute(cx);

        assert!(!panel.pending.refresh);
    });

    assert_blocked_with_edit_kept(&panel, window);
}

#[gpui::test]
fn chart_reexecute_without_pending_edits_queues_the_reload(cx: &mut TestAppContext) {
    with_keyed_panel(cx, false, |panel, _, cx| {
        panel.chart_host_request_reexecute(cx);

        assert!(panel.pending.refresh);
    });
}

#[gpui::test]
fn reload_keeps_record_mode_and_widths(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let window = cx.add_empty_window();
    let panel = table_panel(window, app_state);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert!(panel.record_view_available());
            panel.set_record_mode(true, cx);
            widen_name_and_select(panel, cx);

            panel.apply_table_result(
                Uuid::nil(),
                TableRef::with_schema("public", "users"),
                Pagination::default(),
                Vec::new(),
                Some(2),
                reload_result(&["id", "name", "email"], 2),
                cx,
            );
        });
    });

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(panel.record_mode(), "the chosen presentation must survive");
        assert_eq!(name_width(panel, app), 260.0);
        assert!(
            panel
                .grid_table
                .table_state
                .as_ref()
                .expect("table state")
                .read(app)
                .record_mode(),
            "the grid entity itself must stay in record mode"
        );
    });
}

#[gpui::test]
fn document_shaped_query_result_opens_in_the_tree(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            DataGridPanel::new_for_result(
                Arc::new(nested_document_rows()),
                "db.products.find({})".to_string(),
                None,
                app_state.clone(),
                window,
                cx,
            )
        });
        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });

    let panel = panel_holder
        .borrow()
        .clone()
        .expect("panel should be created");

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert_eq!(
                panel.result_view_mode(),
                super::super::ResultViewMode::Table
            );
            assert!(!panel.uses_result_view());
            assert_eq!(
                panel.view_config.mode,
                crate::data_view::DataViewMode::Document,
                "a document-shaped result opens in the tree"
            );

            panel.set_query_result(
                Arc::new(reload_result(&["id", "name"], 2)),
                "SELECT id, name FROM users".to_string(),
                None,
                cx,
            );
            assert_eq!(
                panel.view_config.mode,
                crate::data_view::DataViewMode::Table,
                "a table-shaped result stays in the grid"
            );
        });
    });
}

#[gpui::test]
fn new_query_result_remaps_widths_by_name_and_drops_sort(cx: &mut TestAppContext) {
    init_test_runtime(cx);

    let app_state = isolated_test_app_state(cx);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            DataGridPanel::new_for_result(
                Arc::new(reload_result(&["id", "name"], 2)),
                "SELECT id, name FROM users".to_string(),
                None,
                app_state.clone(),
                window,
                cx,
            )
        });
        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });

    let panel = panel_holder
        .borrow()
        .clone()
        .expect("panel should be created");

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            widen_name_and_select(panel, cx);
            let table_state = panel.grid_table.table_state.clone().expect("table state");
            table_state.update(cx, |state, _cx| {
                state.set_sort_without_emit(TableSortState::ascending(1));
            });

            panel.set_query_result(
                Arc::new(reload_result(&["name", "extra"], 2)),
                "SELECT name, extra FROM users".to_string(),
                None,
                cx,
            );
        });
    });

    window.update(|_, app| {
        let panel = panel.read(app);
        let table_state = panel.grid_table.table_state.as_ref().expect("table state");
        let state = table_state.read(app);

        assert_eq!(
            state.column_widths()[0],
            260.0,
            "`name` moved to index 0 and must carry its width with it"
        );
        assert_eq!(
            state.column_widths().len(),
            2,
            "widths must be sized to the new column count"
        );
        assert_eq!(
            state.sort(),
            None,
            "the old sort column index addresses a shape that is gone"
        );
        assert_eq!(state.selection().active, None);
    });
}

/// A loaded page with one column of each kind a new row is typed against.
fn typed_columns_page() -> QueryResult {
    use datatab_core::Value::{Bool, Float, Int, Text};

    document_result(
        &["_id", "count", "flag", "price", "mixed", "label"],
        vec![
            vec![
                Int(1),
                Int(3),
                Bool(false),
                Float(1.5),
                Int(2),
                Text("a".to_string()),
            ],
            vec![
                Int(2),
                Int(4),
                Bool(true),
                Float(2.0),
                Float(2.5),
                Text("b".to_string()),
            ],
        ],
    )
}

/// #747: text typed in a new row takes the type an edit of that column's cells
/// would give it. `_id` and text columns keep the text.
#[gpui::test]
fn a_new_row_types_its_text_as_an_edit_of_the_column_would(cx: &mut TestAppContext) {
    let (panel, stub, window) = document_panel(cx, typed_columns_page());

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(
                panel,
                &[
                    ("_id", "9"),
                    ("count", "5"),
                    ("flag", "TRUE"),
                    ("price", "5"),
                    ("mixed", "6"),
                    ("label", "7"),
                ],
                cx,
            );
        });
    });
    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    let inserted = stub.inserts.lock().expect("insert fixture");
    assert_eq!(
        inserted.as_slice(),
        &[serde_json::json!({
            "_id": "9",
            "count": 5,
            "flag": true,
            "price": 5.0,
            "mixed": 6,
            "label": "7",
        })],
    );
}

/// #747: a new row refuses the text an edit of that column would refuse.
#[gpui::test]
fn a_new_row_with_text_an_edit_would_refuse_is_not_sent(cx: &mut TestAppContext) {
    let (panel, stub, window) = document_panel(cx, typed_columns_page());

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            stage_insert(panel, &[("_id", "9"), ("count", "abc")], cx);
        });
    });
    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_commit_insert(0, false, cx));
    });
    window.run_until_parked();

    assert!(
        stub.inserts.lock().expect("insert fixture").is_empty(),
        "a refused row must not be sent"
    );
    window.update(|_, app| {
        assert!(
            pending_insert_cells(panel.read(app), app)
                .contains(&("count".to_string(), Some("abc".to_string()))),
            "the refused row keeps what was typed"
        );
    });
    let title = last_toast_title(window);
    assert!(
        title
            .as_deref()
            .is_some_and(|text| text.contains("count") && text.contains("abc")),
        "the error must say what was refused; last toast: {title:?}"
    );
}

/// Opens a page whose first document embeds an object with an `_id` of its
/// own, equal to the `_id` of the second document, and steps into it.
fn panel_inside_an_embedded_object(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<DataGridPanel>,
    DocumentStub,
    &mut VisualTestContext,
) {
    use datatab_core::Value::{Document, Int, Text};
    use std::collections::BTreeMap;

    let parent = Document(BTreeMap::from([
        ("_id".to_string(), Int(2)),
        ("name".to_string(), Text("parent".to_string())),
    ]));
    let page = document_result(
        &["_id", "parent"],
        vec![
            vec![Int(1), parent],
            vec![Int(2), datatab_core::Value::Null],
        ],
    );
    let (panel, stub, window) = document_panel(cx, page);

    let parent_col = window.update(|_, app| column_index(panel.read(app), "parent", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            panel.step_into_document_value(0, parent_col, cx);
            assert!(panel.is_stepped_into(), "fixture: inside the object");
        });
    });
    window.run_until_parked();

    (panel, stub, window)
}

fn save_the_grid(panel: &gpui::Entity<DataGridPanel>, window: &mut VisualTestContext) {
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("table state");
            table.update(cx, |table, cx| table.request_save_all(cx));
        });
    });
    window.run_until_parked();
}

/// #767: a row inside a nested value is not a document, so deleting it must
/// not delete the document that happens to share its `_id`.
#[gpui::test]
fn delete_inside_a_nested_value_sends_no_delete(cx: &mut TestAppContext) {
    let (panel, stub, window) = panel_inside_an_embedded_object(cx);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_delete_row(0, cx));
    });
    save_the_grid(&panel, window);

    assert_eq!(*stub.deletes.lock().expect("delete fixture"), 0);
}

/// #767: Add row inside a nested value must not insert a document.
#[gpui::test]
fn add_row_inside_a_nested_value_inserts_nothing(cx: &mut TestAppContext) {
    let (panel, stub, window) = panel_inside_an_embedded_object(cx);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.handle_add_row(0, false, cx);
        });
    });
    save_the_grid(&panel, window);

    assert!(stub.inserts.lock().expect("insert fixture").is_empty());
}

/// #767: Duplicate inside a nested value must not insert a document.
#[gpui::test]
fn duplicate_inside_a_nested_value_inserts_nothing(cx: &mut TestAppContext) {
    let (panel, stub, window) = panel_inside_an_embedded_object(cx);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.handle_duplicate_row(0, false, cx));
    });
    save_the_grid(&panel, window);

    assert!(stub.inserts.lock().expect("insert fixture").is_empty());
}

/// #767: the menu inside a nested value offers no row operation.
#[gpui::test]
fn the_menu_inside_a_nested_value_offers_no_row_operation(cx: &mut TestAppContext) {
    use datatab_components::components::data_table::ContextMenuAction;

    let (panel, _stub, window) = panel_inside_an_embedded_object(cx);

    window.update(|_, app| {
        let panel = panel.read(app);
        let items = panel.adapt_menu_items_for_documents(
            DataGridPanel::build_context_menu_items(true, false, true, false, true),
            false,
            app,
        );
        assert!(
            !items.iter().any(|item| matches!(
                item.action,
                Some(
                    ContextMenuAction::AddRow
                        | ContextMenuAction::DuplicateRow
                        | ContextMenuAction::DeleteRow
                )
            )),
            "no row operation inside a nested value"
        );
    });
}

/// #767: editing a field inside a nested value still writes that field.
#[gpui::test]
fn an_edit_inside_a_nested_value_still_patches_the_field(cx: &mut TestAppContext) {
    let (panel, stub, window) = panel_inside_an_embedded_object(cx);

    let name_col = window.update(|_, app| column_index(panel.read(app), "name", app));
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("table state");
            table.update(cx, |table, _| {
                table.stage_cell_value(
                    0,
                    name_col,
                    datatab_components::components::data_table::model::CellValue::text("renamed"),
                );
            });
        });
    });
    save_the_grid(&panel, window);

    let patches = stub.patches.lock().expect("patch fixture");
    assert_eq!(patches.len(), 1, "the nested field is saved");
    assert_eq!(*stub.deletes.lock().expect("delete fixture"), 0);
}

/// #767: Tree and JSON show whole documents, so their commands must not read
/// the rows of the nested value the table was in.
#[gpui::test]
fn leaving_the_table_inside_a_nested_value_returns_to_the_documents(cx: &mut TestAppContext) {
    use crate::data_view::DataViewMode;
    use datatab_core::Value::Int;

    for mode in [DataViewMode::Document, DataViewMode::Json] {
        let (panel, _stub, window) = panel_inside_an_embedded_object(cx);

        window.update(|_, app| {
            panel.update(app, |panel, cx| {
                panel.set_document_view_mode(mode, cx);

                assert!(!panel.is_stepped_into(), "{mode:?}");
                let ids: Vec<_> = panel.result.rows.iter().map(|row| row[0].clone()).collect();
                assert_eq!(ids, vec![Int(1), Int(2)], "{mode:?}");
            });
        });
    }
}

fn copied_after(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
    action: datatab_components::components::data_table::ContextMenuAction,
) -> Option<String> {
    window.update(|_, app| {
        app.write_to_clipboard(gpui::ClipboardItem::new_string("before".to_string()));
        panel.update(app, |panel, cx| panel.handle_copy_as_query(0, action, cx));
        app.read_from_clipboard().and_then(|item| item.text())
    })
}

/// #781: a copied update or delete made inside a nested value would name the
/// document that shares the nested `_id`, so neither is copied there.
#[gpui::test]
fn copy_update_and_delete_inside_a_nested_value_copy_nothing(cx: &mut TestAppContext) {
    use datatab_components::components::data_table::ContextMenuAction;

    let (panel, _stub, window) = panel_inside_an_embedded_object(cx);

    for action in [
        ContextMenuAction::CopyAsUpdate,
        ContextMenuAction::CopyAsDelete,
    ] {
        assert_eq!(
            copied_after(&panel, window, action).as_deref(),
            Some("before"),
            "{action:?}"
        );
    }

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.step_out_of_document_value(cx));
    });
    window.run_until_parked();

    assert_eq!(
        copied_after(&panel, window, ContextMenuAction::CopyAsDelete).as_deref(),
        Some("delete"),
        "the page itself still copies a delete"
    );
}
