use super::*;
use datatab_components::accessibility::FrameCapture;
use datatab_components::components::data_table::ContextMenuAction;
use datatab_components::components::data_table::model::CellValue;
use datatab_components::components::document_tree::NodeId;
use datatab_core::{
    CollectionBrowseRequest, CollectionCountEstimate, CollectionCountRequest, CollectionRef,
    Connection, CrudResult, DbError, DbKind, DocumentDelete, DocumentFeatures,
    DocumentFetchRequest, DocumentInsert, DocumentPatchRequest, DocumentReplaceRequest,
    DocumentUpdate, DriverMetadata, FieldPath, MutationRequest, ObjectFacet, QueryRequest,
    SchemaLoadingStrategy, SchemaSnapshot, SortDirection, SqlDialect, Value,
};
use serde_json::{Value as JsonValue, json};
use std::sync::Mutex;

#[derive(Default)]
struct RecordingConnection {
    updates: Mutex<Vec<JsonValue>>,
    deletes: Mutex<Vec<JsonValue>>,
    update_bodies: Mutex<Vec<JsonValue>>,
    inserts: Mutex<Vec<JsonValue>>,
    /// Every insert the panel attempted, including one that failed.
    insert_calls: Mutex<usize>,
    /// Every collection browse request the panel issued.
    browse_calls: Mutex<usize>,
    reloaded: Option<QueryResult>,
    update_returning_row: Option<Vec<Value>>,
    /// The server copy a field patch is checked against.
    loaded_document: Option<Value>,
    /// Server copies looked up by the identity of the fetched document.
    /// Takes precedence over `loaded_document` when it holds a match.
    server_documents: Vec<Value>,
    /// The field sets of every patch the panel sent, in order.
    patch_sets: Mutex<Vec<Vec<(FieldPath, Value)>>>,
    /// The one-based patch call that fails, if any.
    fail_patch_number: Option<usize>,
    patch_calls: Mutex<usize>,
    /// The one-based document replacement call that fails, if any.
    fail_replace_number: Option<usize>,
    replace_calls: Mutex<usize>,
    /// Whether the connection answers as a document collection with field
    /// patches, so the collection's Commit bar is drawn.
    document_capable: bool,
    /// Whether the connection reads the extended JSON number forms on insert,
    /// like MongoDB does.
    typed_insert_numbers: bool,
    /// Makes every insert fail, for the failure path of a save.
    fail_inserts: bool,
    /// The one-based insert call that fails, if any.
    fail_insert_number: Option<usize>,
    /// How many document deletes in a row succeed before the next one fails,
    /// for a bulk delete that deletes some rows and then errors.
    deletes_before_failing: Option<usize>,
    /// The count answered on each call, in order; the last answer repeats.
    count_answers: Mutex<Vec<u64>>,
    /// One-based count calls that fail instead of answering.
    counts_that_fail: Vec<usize>,
    /// The filter of every count call, in order.
    count_filters: Mutex<Vec<Option<JsonValue>>>,
    count_calls: Mutex<usize>,
}

impl Connection for RecordingConnection {
    fn metadata(&self) -> &DriverMetadata {
        &datatab_driver_mongodb::MONGODB_METADATA
    }

    fn kind(&self) -> DbKind {
        DbKind::MongoDB
    }

    fn collection_facets(&self, _collection: &CollectionRef) -> Vec<ObjectFacet> {
        if self.document_capable {
            vec![ObjectFacet::Document]
        } else {
            vec![ObjectFacet::Tabular]
        }
    }

    fn document_features(&self) -> DocumentFeatures {
        let mut features = DocumentFeatures::empty();
        if self.document_capable {
            features |= DocumentFeatures::FIELD_PATCH;
        }
        if self.typed_insert_numbers {
            features |= DocumentFeatures::TYPED_INSERT_NUMBERS;
        }
        features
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

    fn execute(&self, _: &QueryRequest) -> Result<QueryResult, DbError> {
        Err(DbError::NotSupported("recording connection".to_string()))
    }

    fn cancel(&self, _: &datatab_core::QueryHandle) -> Result<(), DbError> {
        Ok(())
    }

    fn schema(&self) -> Result<SchemaSnapshot, DbError> {
        Ok(SchemaSnapshot::default())
    }

    fn browse_collection(&self, _: &CollectionBrowseRequest) -> Result<QueryResult, DbError> {
        *self
            .browse_calls
            .lock()
            .map_err(|_| DbError::query_failed("browse calls lock was poisoned"))? += 1;
        self.reloaded
            .clone()
            .ok_or_else(|| DbError::NotSupported("no reload fixture".to_string()))
    }

    fn update_document(&self, update: &DocumentUpdate) -> Result<CrudResult, DbError> {
        self.updates
            .lock()
            .map_err(|_| DbError::query_failed("recorded updates lock was poisoned"))?
            .push(update.filter.filter.clone());
        self.update_bodies
            .lock()
            .map_err(|_| DbError::query_failed("recorded update bodies lock was poisoned"))?
            .push(update.update.clone());
        Ok(CrudResult::new(1, self.update_returning_row.clone()))
    }

    fn fetch_document(&self, request: &DocumentFetchRequest) -> Result<Option<Value>, DbError> {
        let matched = self.server_documents.iter().find(|document| {
            let Value::Document(fields) = document else {
                return false;
            };
            request
                .identity
                .iter()
                .all(|(column, value)| fields.get(column) == Some(value))
        });

        Ok(matched.cloned().or_else(|| self.loaded_document.clone()))
    }

    fn patch_document(&self, request: &DocumentPatchRequest) -> Result<CrudResult, DbError> {
        self.patch_sets
            .lock()
            .map_err(|_| DbError::query_failed("recorded patch sets lock was poisoned"))?
            .push(request.patch.set.clone());

        let call = {
            let mut calls = self
                .patch_calls
                .lock()
                .map_err(|_| DbError::query_failed("patch calls lock was poisoned"))?;
            *calls += 1;
            *calls
        };

        if self.fail_patch_number == Some(call) {
            return Err(DbError::query_failed("patch failed"));
        }

        Ok(CrudResult::new(1, None))
    }

    fn replace_document(&self, _request: &DocumentReplaceRequest) -> Result<CrudResult, DbError> {
        if !self.document_capable {
            return Err(DbError::NotSupported(
                "Document replacement not supported by this driver".to_string(),
            ));
        }

        let call = {
            let mut calls = self
                .replace_calls
                .lock()
                .map_err(|_| DbError::query_failed("replace calls lock was poisoned"))?;
            *calls += 1;
            *calls
        };

        if self.fail_replace_number == Some(call) {
            return Err(DbError::query_failed("replace failed"));
        }

        Ok(CrudResult::new(1, None))
    }

    fn insert_document(&self, insert: &DocumentInsert) -> Result<CrudResult, DbError> {
        let call = {
            let mut calls = self
                .insert_calls
                .lock()
                .map_err(|_| DbError::query_failed("insert calls lock was poisoned"))?;
            *calls += 1;
            *calls
        };

        if self.fail_inserts || self.fail_insert_number == Some(call) {
            return Err(DbError::query_failed("insert failed"));
        }

        self.inserts
            .lock()
            .map_err(|_| DbError::query_failed("recorded inserts lock was poisoned"))?
            .extend_from_slice(&insert.documents);
        Ok(CrudResult::new(1, None))
    }

    fn delete_document(&self, delete: &DocumentDelete) -> Result<CrudResult, DbError> {
        let attempt = {
            let mut deletes = self
                .deletes
                .lock()
                .map_err(|_| DbError::query_failed("recorded deletes lock was poisoned"))?;
            deletes.push(delete.filter.filter.clone());
            deletes.len()
        };

        if self
            .deletes_before_failing
            .is_some_and(|succeeding| attempt > succeeding)
        {
            return Err(DbError::query_failed("delete failed"));
        }

        Ok(CrudResult::new(1, None))
    }

    fn estimate_collection_count(
        &self,
        request: &CollectionCountRequest,
    ) -> Result<CollectionCountEstimate, DbError> {
        let call = {
            let mut calls = self
                .count_calls
                .lock()
                .map_err(|_| DbError::query_failed("count calls lock was poisoned"))?;
            *calls += 1;
            *calls
        };
        self.count_filters
            .lock()
            .map_err(|_| DbError::query_failed("count filters lock was poisoned"))?
            .push(request.filter.clone());

        if self.counts_that_fail.contains(&call) {
            return Err(DbError::query_failed("count failed"));
        }

        let mut answers = self
            .count_answers
            .lock()
            .map_err(|_| DbError::query_failed("count answers lock was poisoned"))?;
        let count = if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers.first().copied().unwrap_or(0)
        };

        Ok(CollectionCountEstimate { count, exact: true })
    }
}

#[gpui::test]
fn document_mutations_use_scalar_id_for_edit_and_delete(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let collection = CollectionRef::new("db", "items");

    for is_primary_key in [false, true] {
        for id in [
            Value::Int(7),
            Value::Int(9_007_199_254_740_993),
            Value::Bool(true),
            Value::Float(2.5),
            Value::Float(7.0),
            Value::ObjectId("507f1f77bcf86cd799439011".to_string()),
            Value::Text("seven".to_string()),
        ] {
            cx.update(|app| {
                panel.update(app, |panel, cx| {
                    panel.set_result(
                        QueryResult::table(
                            vec![key_column("name", false), key_column("_id", is_primary_key)],
                            vec![vec![Value::Text("before".to_string()), id]],
                            None,
                            Duration::ZERO,
                        ),
                        cx,
                    );
                    panel.handle_document_tree_inline_edit(
                        &NodeId::root(0).child("name"),
                        "after",
                        cx,
                    );
                    panel.commit_delete_collection(profile_id, collection.clone(), 0, cx);
                });
            });
            cx.run_until_parked();
        }
    }

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    vec![key_column("_id", false), key_column("name", false)],
                    vec![vec![Value::Float(2.5), Value::Text("before".to_string())]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            panel.save_document(
                profile_id,
                collection,
                0,
                &[(1, &CellValue::text("saved"))],
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let expected_updates = [
        json!({"_id": 7}),
        json!({"_id": 9_007_199_254_740_993_i64}),
        json!({"_id": true}),
        json!({"_id": 2.5}),
        json!({"_id": 7.0}),
        json!({"_id": {"$oid": "507f1f77bcf86cd799439011"}}),
        json!({"_id": "seven"}),
    ];
    let mut expected_deletes = expected_updates.clone();
    // The grid cell stores an ObjectId as text, which the MongoDB driver
    // decodes as an ObjectId. The inline edit uses an extended JSON object.
    let [.., object_id, _] = &mut expected_deletes;
    *object_id = json!({"_id": "507f1f77bcf86cd799439011"});
    let mut expected_updates: Vec<_> = expected_updates
        .iter()
        .chain(&expected_updates)
        .cloned()
        .collect();
    expected_updates.push(json!({"_id": 2.5}));
    let expected_deletes: Vec<_> = expected_deletes
        .iter()
        .chain(&expected_deletes)
        .cloned()
        .collect();
    let updates = connection.updates.lock().expect("recorded updates");
    let deletes = connection.deletes.lock().expect("recorded deletes");
    assert_eq!(updates.as_slice(), expected_updates.as_slice());
    assert_eq!(
        deletes.iter().map(JsonValue::to_string).collect::<Vec<_>>(),
        expected_deletes
            .iter()
            .map(JsonValue::to_string)
            .collect::<Vec<_>>(),
        "serialized grid delete filters for unmarked and marked _id"
    );
}

#[gpui::test]
fn document_mutations_refuse_missing_and_nonfinite_ids(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let collection = CollectionRef::new("db", "items");
    let missing_column = (
        key_column("name", false),
        Value::Text("another-document-id".to_string()),
    );
    let nonfinite = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY]
        .into_iter()
        .flat_map(|value| {
            [false, true]
                .map(|is_primary_key| (key_column("_id", is_primary_key), Value::Float(value)))
        });
    let unsupported = [
        Value::Null,
        Value::Document(Default::default()),
        Value::Array(Vec::new()),
        Value::Decimal("7.0".to_string()),
        Value::Bytes(vec![7]),
        Value::DateTime(chrono::DateTime::UNIX_EPOCH),
    ]
    .into_iter()
    .map(|value| (key_column("_id", true), value));

    for (case, (column, value)) in std::iter::once(missing_column)
        .chain(nonfinite)
        .chain(unsupported)
        .enumerate()
    {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.set_result(
                    QueryResult::table(
                        vec![column, key_column("value", false)],
                        vec![vec![value, Value::Int(1)]],
                        None,
                        Duration::ZERO,
                    ),
                    cx,
                );
                panel.handle_document_tree_inline_edit(&NodeId::root(0).child("value"), "2", cx);
                if case == 0 {
                    assert_eq!(
                        cx.global::<ToastGlobal>().host.read(cx).last_toast_title(),
                        Some(datatab_i18n::t!(
                            "document.data.mutation.error.document_identity_failed"
                        ))
                    );
                }
                panel.save_document(
                    profile_id,
                    collection.clone(),
                    0,
                    &[(1, &CellValue::int(2))],
                    false,
                    cx,
                );
                panel.commit_delete_collection(profile_id, collection.clone(), 0, cx);
                panel.commit_bulk_deletes_collection(profile_id, collection.clone(), vec![0], cx);
            });
        });
        cx.run_until_parked();
    }

    let updates = connection.updates.lock().expect("recorded updates");
    let deletes = connection.deletes.lock().expect("recorded deletes");
    assert_eq!(
        (updates.as_slice(), deletes.as_slice()),
        (&[][..], &[][..]),
        "unidentified rows must never reach edit, save, or delete"
    );
}

#[gpui::test]
fn document_mutations_bulk_delete_skips_and_reports_unidentified_rows(cx: &mut TestAppContext) {
    let columns = vec![key_column("_id", true), key_column("partition", true)];
    let reloaded_rows = vec![
        vec![Value::Int(9), Value::Text("first".to_string())],
        vec![
            Value::Float(f64::INFINITY),
            Value::Text("first".to_string()),
        ],
        vec![Value::Int(8)],
    ];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            columns.clone(),
            reloaded_rows.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let window = cx.add_empty_window();
    let collection = CollectionRef::new("db", "items");
    let panel = window.update(|window, app| {
        let source = DataSource::Collection {
            profile_id,
            collection: collection.clone(),
            pagination: Pagination::default(),
            total_docs: None,
        };
        app.new(|cx| DataGridPanel::new_internal(source, app_state, vec![], window, cx))
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    columns,
                    vec![
                        vec![Value::Int(7), Value::Text("first".to_string())],
                        vec![Value::Int(8)],
                        vec![
                            Value::Float(f64::INFINITY),
                            Value::Text("first".to_string()),
                        ],
                        vec![Value::Int(9), Value::Text("first".to_string())],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            let table = panel.grid_table.table_state.clone().expect("grid");
            table.update(cx, |table, _| {
                // The grid can lose a cell after RETURNING even if the result
                // row still has the original key.
                table.apply_returning_row(3, &[Value::Int(9)]);
                for row in 0..4 {
                    table.edit_buffer_mut().mark_for_delete(row);
                }
            });
            panel.commit_bulk_deletes_collection(profile_id, collection, vec![0, 1, 2, 3], cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 7, "partition": "first"})],
    );
    let staged = window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            (panel.pending.refresh, panel.pending.refresh_keeps_edits),
            (true, true),
            "the grid must reload after a verified delete lands"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        let mut rows = table.edit_buffer().pending_delete_rows();
        rows.sort_unstable();
        rows
    });
    assert_eq!(staged, vec![1, 2, 3]);
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::bulk_delete_unidentified_label(
            crate::labels::MutationItemKind::Document,
            1,
            3,
            2,
        ))
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(panel.result.rows, reloaded_rows, "deleted row is gone");
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert_eq!(
            table.edit_buffer().pending_delete_rows(),
            vec![1],
            "the reload restores the skipped row whose display key still matches"
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_edits_dropped_on_reload(2)),
        "develop's reload reports the marks it could not restore"
    );
}

/// A bulk delete that skips a document whose key cannot be read must not
/// promise that the skipped document keeps its delete mark: the reload cannot
/// match a row whose key cell is missing. The document still exists, so the
/// second warning must not say it is absent.
#[gpui::test]
fn bulk_delete_warnings_are_truthful_when_a_skipped_document_cannot_be_matched(
    cx: &mut TestAppContext,
) {
    let columns = vec![
        key_column("_id", true),
        key_column("partition", true),
        key_column("value", false),
    ];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            columns.clone(),
            vec![vec![
                Value::Int(8),
                Value::Text("first".to_string()),
                Value::Text("alpha".to_string()),
            ]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let window = cx.add_empty_window();
    let collection = CollectionRef::new("db", "items");
    let panel = window.update(|window, app| {
        let source = DataSource::Collection {
            profile_id,
            collection: collection.clone(),
            pagination: Pagination::default(),
            total_docs: None,
        };
        app.new(|cx| DataGridPanel::new_internal(source, app_state, vec![], window, cx))
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    columns,
                    vec![
                        vec![
                            Value::Int(7),
                            Value::Text("first".to_string()),
                            Value::Text("alpha".to_string()),
                        ],
                        // The partition of the composite key is missing, so
                        // neither the delete nor the reload can identify it.
                        vec![Value::Int(8)],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            let table = panel.grid_table.table_state.clone().expect("grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table.edit_buffer_mut().mark_for_delete(1);
            });
            panel.commit_bulk_deletes_collection(profile_id, collection, vec![0, 1], cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 7, "partition": "first"})],
    );

    let first = last_toast_title(window).expect("the delete must report what it skipped");
    assert!(
        !first.contains("stay marked"),
        "the skipped document cannot keep its mark across the reload, so the warning must not promise it: {first}"
    );
    assert!(
        first.contains("1 of them has no readable key"),
        "the warning must say how many skipped documents lose their mark: {first}"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    let second = last_toast_title(window).expect("the dropped mark must be reported");
    assert!(
        second.contains("could not be matched in the reloaded results"),
        "the skipped document is still there, only unmatched: {second}"
    );
    assert!(
        !second.contains("not in the reloaded results"),
        "the document is in the reloaded results: {second}"
    );
}

/// A skipped document can carry an unsaved cell edit. The reload cannot match
/// the row, so the edit is dropped and must still be reported, even though the
/// document itself exists.
#[gpui::test]
fn bulk_delete_reports_a_cell_edit_on_a_skipped_document_as_dropped(cx: &mut TestAppContext) {
    let columns = vec![
        key_column("_id", true),
        key_column("partition", true),
        key_column("value", false),
    ];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            columns.clone(),
            vec![vec![
                Value::Int(8),
                Value::Text("first".to_string()),
                Value::Text("alpha".to_string()),
            ]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let window = cx.add_empty_window();
    let collection = CollectionRef::new("db", "items");
    let panel = window.update(|window, app| {
        let source = DataSource::Collection {
            profile_id,
            collection: collection.clone(),
            pagination: Pagination::default(),
            total_docs: None,
        };
        app.new(|cx| DataGridPanel::new_internal(source, app_state, vec![], window, cx))
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    columns,
                    vec![
                        vec![
                            Value::Int(7),
                            Value::Text("first".to_string()),
                            Value::Text("alpha".to_string()),
                        ],
                        // The partition of the composite key is missing, so
                        // the reload cannot match this row.
                        vec![Value::Int(8)],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            let table = panel.grid_table.table_state.clone().expect("grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().set_cell(
                    1,
                    2,
                    datatab_components::components::data_table::model::CellValue::text("edited"),
                );
                table.edit_buffer_mut().mark_for_delete(0);
                table.edit_buffer_mut().mark_for_delete(1);
            });
            panel.commit_bulk_deletes_collection(profile_id, collection, vec![0, 1], cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 7, "partition": "first"})],
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_edits_dropped_on_reload(1)),
        "the unsaved cell edit on the skipped row must not vanish silently"
    );
    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.edit_buffer().dirty_rows().is_empty(),
            "the edit could not be matched, so it is not staged anywhere else"
        );
    });
}

#[test]
fn document_mutations_refuse_invalid_key_column_names() {
    let filters: Vec<_> = ["", "$key"]
        .into_iter()
        .map(|name| {
            super::super::utils::document_row_filter(
                &[key_column(name, true)],
                &[Value::Int(7)],
                None,
            )
            .map(|filter| filter.filter)
        })
        .collect();

    assert_eq!(filters, vec![None, None]);
}

#[gpui::test]
fn document_mutations_copy_as_query_requires_a_complete_filter(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    vec![key_column("name", false), key_column("_id", false)],
                    vec![vec![Value::Text("before".to_string()), Value::Int(7)]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            let mutation =
                panel.build_document_mutation(0, &collection, ContextMenuAction::CopyAsUpdate, cx);
            let Some(MutationRequest::DocumentUpdate(update)) = mutation else {
                panic!("expected an update for the numeric _id");
            };
            assert_eq!(update.filter.filter, json!({"_id": 7}));
            assert_eq!(update.update, json!({"$set": {"name": "before"}}));

            panel.set_result(
                QueryResult::table(
                    vec![key_column("_id", true), key_column("partition", true)],
                    vec![
                        vec![Value::Null, Value::Text("first".to_string())],
                        vec![Value::Float(f64::NAN), Value::Text("first".to_string())],
                        vec![Value::Int(7)],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            for row in 0..3 {
                assert!(
                    panel
                        .build_document_mutation(
                            row,
                            &collection,
                            ContextMenuAction::CopyAsDelete,
                            cx
                        )
                        .is_none(),
                    "row {row} must not produce a delete filter"
                );
            }

            panel.set_result(
                QueryResult::table(
                    vec![key_column("name", false)],
                    vec![vec![Value::Text("before".to_string())], vec![Value::Int(7)]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
            assert!(
                panel
                    .build_document_mutation(0, &collection, ContextMenuAction::CopyAsDelete, cx)
                    .is_none()
            );
            assert!(matches!(
                panel.build_document_mutation(0, &collection, ContextMenuAction::CopyAsInsert, cx),
                Some(MutationRequest::DocumentInsert(_))
            ));
            assert!(
                panel
                    .build_document_mutation(1, &collection, ContextMenuAction::CopyAsInsert, cx)
                    .is_none()
            );
        });
    });
}

const OLD_OBJECT_ID: &str = "507f1f77bcf86cd799439011";
const NEW_OBJECT_ID: &str = "507f1f77bcf86cd799439012";

fn object_id_result(id_is_primary_key: bool) -> QueryResult {
    QueryResult::table(
        vec![
            key_column("_id", id_is_primary_key),
            key_column("reference", false),
            key_column("text", false),
            key_column("nested", false),
        ],
        vec![vec![
            Value::Int(7),
            Value::ObjectId(OLD_OBJECT_ID.to_string()),
            Value::Text(OLD_OBJECT_ID.to_string()),
            Value::Document(
                [(
                    "refs".to_string(),
                    Value::Array(vec![
                        Value::ObjectId(OLD_OBJECT_ID.to_string()),
                        Value::Text(OLD_OBJECT_ID.to_string()),
                    ]),
                )]
                .into(),
            ),
        ]],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn object_id_writes_grid_save(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    for input in [NEW_OBJECT_ID, "plain text"] {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.set_result(object_id_result(true), cx);
                let table = panel.grid_table.table_state.clone().expect("grid");
                table.update(cx, |table, _| {
                    table.stage_cell_value(0, 1, CellValue::text(input));
                    table.stage_cell_value(0, 2, CellValue::text(NEW_OBJECT_ID));
                });
                panel.handle_save_row(0, false, cx);
            });
        });
        cx.run_until_parked();
    }

    assert_eq!(
        connection
            .update_bodies
            .lock()
            .expect("recorded updates")
            .as_slice(),
        &[
            json!({"$set": {"reference": {"$oid": NEW_OBJECT_ID}, "text": NEW_OBJECT_ID}}),
            json!({"$set": {"reference": "plain text", "text": NEW_OBJECT_ID}}),
        ],
    );
}

#[gpui::test]
fn object_id_writes_grid_insert(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    for pasted in [false, true] {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.set_result(object_id_result(false), cx);
                panel.handle_duplicate_row(0, false, cx);
                if pasted {
                    let table = panel.grid_table.table_state.clone().expect("grid");
                    table.update(cx, |table, _| {
                        table.stage_pasted_text(1, 1, NEW_OBJECT_ID);
                        table.stage_pasted_text(1, 2, NEW_OBJECT_ID);
                    });
                }
                panel.commit_insert_collection(
                    profile_id,
                    CollectionRef::new("db", "items"),
                    0,
                    false,
                    cx,
                );
            });
        });
        cx.run_until_parked();
    }

    assert_eq!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .as_slice(),
        &[
            json!({"_id": 7, "reference": {"$oid": OLD_OBJECT_ID}, "text": OLD_OBJECT_ID,
                "nested": {"refs": [{"$oid": OLD_OBJECT_ID}, OLD_OBJECT_ID]}}),
            json!({"_id": 7, "reference": {"$oid": NEW_OBJECT_ID}, "text": NEW_OBJECT_ID,
                "nested": {"refs": [{"$oid": OLD_OBJECT_ID}, OLD_OBJECT_ID]}}),
        ],
    );
}

#[gpui::test]
fn object_id_writes_tree_inline(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let root = NodeId::root(0);
    let reference = root.child("reference");
    let refs = root.child("nested").child("refs");

    for (node, input) in [
        (&reference, NEW_OBJECT_ID),
        (&root.child("text"), NEW_OBJECT_ID),
        (&refs.child("0"), NEW_OBJECT_ID),
        (&refs.child("1"), NEW_OBJECT_ID),
        (&reference, "plain text"),
    ] {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.set_result(object_id_result(false), cx);
                panel.handle_document_tree_inline_edit(node, input, cx);
            });
        });
        cx.run_until_parked();
    }

    assert_eq!(
        connection
            .update_bodies
            .lock()
            .expect("recorded updates")
            .as_slice(),
        &[
            json!({"$set": {"reference": {"$oid": NEW_OBJECT_ID}}}),
            json!({"$set": {"text": NEW_OBJECT_ID}}),
            json!({"$set": {"nested.refs.0": {"$oid": NEW_OBJECT_ID}}}),
            json!({"$set": {"nested.refs.1": NEW_OBJECT_ID}}),
            json!({"$set": {"reference": "plain text"}}),
        ],
    );
}

#[gpui::test]
fn object_id_writes_tree_nested_id(cx: &mut TestAppContext) {
    const DIGITS_ONLY: &str = "123456789012345678901234";
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let root = NodeId::root(0);
    let subdocument = || {
        Value::Document(
            [(
                "_id".to_string(),
                Value::ObjectId(OLD_OBJECT_ID.to_string()),
            )]
            .into(),
        )
    };

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    vec![
                        key_column("_id", true),
                        key_column("author", false),
                        key_column("items", false),
                    ],
                    vec![vec![
                        Value::ObjectId(OLD_OBJECT_ID.to_string()),
                        subdocument(),
                        Value::Array(vec![subdocument()]),
                    ]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
        });
    });

    for (node, input) in [
        (root.child("author").child("_id"), NEW_OBJECT_ID),
        (root.child("items").child("0").child("_id"), DIGITS_ONLY),
        (root.child("_id"), NEW_OBJECT_ID),
    ] {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.handle_document_tree_inline_edit(&node, input, cx)
            });
        });
        cx.run_until_parked();
    }

    assert_eq!(
        connection
            .update_bodies
            .lock()
            .expect("recorded updates")
            .as_slice(),
        &[
            json!({"$set": {"author._id": {"$oid": NEW_OBJECT_ID}}}),
            json!({"$set": {"items.0._id": {"$oid": DIGITS_ONLY}}}),
            json!({"$set": {"_id": NEW_OBJECT_ID}}),
        ],
    );
}

#[gpui::test]
fn object_id_writes_grid_save_twice_after_unmappable_returning(cx: &mut TestAppContext) {
    const SECOND_EDIT: &str = "507f1f77bcf86cd799439013";
    let connection = Arc::new(RecordingConnection {
        update_returning_row: Some(vec![Value::Int(7)]),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(object_id_result(true), cx)
        });
    });
    for input in [NEW_OBJECT_ID, SECOND_EDIT] {
        cx.update(|app| {
            panel.update(app, |panel, cx| {
                let table = panel.grid_table.table_state.clone().expect("grid");
                table.update(cx, |table, _| {
                    table.stage_cell_value(0, 1, CellValue::text(input))
                });
                panel.handle_save_row(0, false, cx);
            });
        });
        cx.run_until_parked();
    }

    assert_eq!(
        connection
            .update_bodies
            .lock()
            .expect("recorded updates")
            .as_slice(),
        &[
            json!({"$set": {"reference": {"$oid": NEW_OBJECT_ID}}}),
            json!({"$set": {"reference": {"$oid": SECOND_EDIT}}}),
        ],
    );
}

/// One saved row with an ObjectId in a reference field and the same digits as
/// text in a text field, which the Copy as Query tests copy from.
fn pending_copy_query_result() -> QueryResult {
    QueryResult::table(
        vec![
            key_column("_id", true),
            key_column("reference", false),
            key_column("text", false),
        ],
        vec![vec![
            Value::ObjectId(OLD_OBJECT_ID.to_string()),
            Value::ObjectId(OLD_OBJECT_ID.to_string()),
            Value::Text(OLD_OBJECT_ID.to_string()),
        ]],
        None,
        Duration::ZERO,
    )
}

/// A duplicated row is a pending insert whose cells hold the reference
/// ObjectId as text.
fn panel_with_a_duplicated_pending_row(cx: &mut TestAppContext) -> gpui::Entity<DataGridPanel> {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(pending_copy_query_result(), cx);
            panel.handle_duplicate_row(0, false, cx);
        });
    });

    panel
}

/// The INSERT item of Copy as Query must write the pending row's ObjectId
/// field as `$oid` and keep its 24-hex text field a string.
#[gpui::test]
fn copy_as_query_insert_writes_a_pending_rows_object_id_field_as_oid(cx: &mut TestAppContext) {
    let panel = panel_with_a_duplicated_pending_row(cx);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let Some(MutationRequest::DocumentInsert(insert)) =
                panel.build_document_mutation(1, &collection, ContextMenuAction::CopyAsInsert, cx)
            else {
                panic!("expected an insert for the pending row");
            };
            let Some(doc) = insert.documents.first() else {
                panic!("expected one copied document");
            };
            assert_eq!(
                doc["reference"],
                json!({"$oid": OLD_OBJECT_ID}),
                "a pending row's ObjectId field must keep its type in a copied insert"
            );
            assert_eq!(
                doc["text"],
                json!(OLD_OBJECT_ID),
                "24 hexadecimal digits of a text field stay a string"
            );
        });
    });
}

/// The INSERT item of Copy as Query writes an expanded object column as a
/// nested document, and a field whose own name holds a dot as a literal key.
#[gpui::test]
fn copy_as_query_insert_nests_an_expanded_column_and_keeps_a_literal_dotted_field(
    cx: &mut TestAppContext,
) {
    use crate::data_grid_panel::documents::columns;
    use std::collections::BTreeSet;

    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let raw = QueryResult::table(
                vec![
                    key_column("_id", true),
                    key_column("home", false),
                    key_column("a.b", false),
                ],
                vec![vec![
                    Value::Text("1".to_string()),
                    Value::Document(
                        [("city".to_string(), Value::Text("Bangkok".to_string()))].into(),
                    ),
                    Value::Text("literal".to_string()),
                ]],
                None,
                Duration::ZERO,
            );
            let documents = columns::documents_from_result(&raw);
            let top_order: Vec<String> = raw
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect();
            let expanded = BTreeSet::from(["home".to_string()]);
            let flat = columns::flatten(&documents, &top_order, &expanded, None);
            let result = flat.to_query_result(&raw, &["_id".to_string()]);
            panel.collection.flat = flat;
            panel.set_result(result, cx);

            let Some(MutationRequest::DocumentInsert(insert)) =
                panel.build_document_mutation(0, &collection, ContextMenuAction::CopyAsInsert, cx)
            else {
                panic!("expected an insert for the copied row");
            };
            assert_eq!(
                insert.documents.first(),
                Some(&json!({
                    "_id": "1",
                    "home": {"city": "Bangkok"},
                    "a.b": "literal",
                })),
                "a copied insert nests an expanded column and keeps a literal dotted field"
            );
        });
    });
}

/// The UPDATE item of Copy as Query must write the pending row's ObjectId
/// field as `$oid` and keep its 24-hex text field a string.
#[gpui::test]
fn copy_as_query_update_writes_a_pending_rows_object_id_field_as_oid(cx: &mut TestAppContext) {
    let panel = panel_with_a_duplicated_pending_row(cx);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let Some(MutationRequest::DocumentUpdate(update)) =
                panel.build_document_mutation(1, &collection, ContextMenuAction::CopyAsUpdate, cx)
            else {
                panic!("expected an update for the pending row");
            };
            assert_eq!(
                update.update,
                json!({"$set": {
                    "reference": {"$oid": OLD_OBJECT_ID},
                    "text": OLD_OBJECT_ID,
                }}),
                "a pending row's ObjectId field must keep its type in the copied query"
            );
        });
    });
}

/// 24 hexadecimal digits held as text in a pending row's text field are text,
/// not an ObjectId, and the copied query must keep them a string.
#[gpui::test]
fn copy_as_query_keeps_a_pending_rows_hex_text_field_a_string(cx: &mut TestAppContext) {
    let panel = panel_with_a_duplicated_pending_row(cx);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let Some(MutationRequest::DocumentUpdate(update)) =
                panel.build_document_mutation(1, &collection, ContextMenuAction::CopyAsUpdate, cx)
            else {
                panic!("expected an update for the pending row");
            };
            assert_eq!(
                update.update["$set"]["text"],
                json!(OLD_OBJECT_ID),
                "24 hexadecimal digits of a text field stay a string"
            );
            assert_eq!(
                update.update["$set"]["reference"],
                json!({"$oid": OLD_OBJECT_ID}),
                "the ObjectId field beside it keeps its type"
            );
        });
    });
}

/// The name and disabled state of the collection edit bar's Commit button in
/// one rendered frame.
fn commit_button_is_disabled(frame: &gpui::AccessibilityFrame) -> bool {
    collection_button_is_disabled(
        frame,
        &datatab_i18n::t!("document.collection.commit.button"),
    )
}

/// Whether the collection edit bar's button with `label` is disabled in one
/// rendered frame.
fn collection_button_is_disabled(frame: &gpui::AccessibilityFrame, label: &str) -> bool {
    for (_, node) in frame.nodes() {
        let Some(accessible) = frame.accessibility_node(node) else {
            continue;
        };
        if accessible.role() != gpui::Role::Button {
            continue;
        }

        let name = accessible
            .label()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let text = node.content_text().trim();
                (!text.is_empty()).then(|| text.to_owned())
            });

        if name
            .as_deref()
            .and_then(|name| name.split_whitespace().next())
            == Some(label)
        {
            return accessible.is_disabled();
        }
    }

    panic!("the collection edit bar drew no {label} button");
}

/// A document collection panel over a page of `rows`, in a window that is
/// never drawn, so a queued reload stays observable instead of running.
fn collection_panel_in_empty_window(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    rows: Vec<Vec<Value>>,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let window = cx.add_empty_window();
    let collection = CollectionRef::new("db", "items");
    let page = QueryResult::table(
        vec![key_column("_id", true), key_column("name", false)],
        rows,
        None,
        Duration::ZERO,
    );

    let panel = window.update(|window, app| {
        let panel = app.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: collection.clone(),
                pagination: Pagination::default(),
                total_docs: None,
            };

            DataGridPanel::new_internal(source, app_state, vec![], window, cx)
        });

        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                collection,
                Pagination::default(),
                None,
                page,
                cx,
            );
        });

        panel
    });

    (panel, window)
}

/// A document collection panel over a page of `rows` in a drawn window, so
/// its edit-bar buttons can be clicked.
fn rendered_collection_panel(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    rows: Vec<Vec<Value>>,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("db", "items"),
                pagination: Pagination::default(),
                total_docs: None,
            };

            DataGridPanel::new_internal(source, app_state.clone(), vec![], window, cx)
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
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                QueryResult::table(
                    vec![key_column("_id", true), key_column("name", false)],
                    rows,
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
        });
    });
    window.run_until_parked();

    (panel, window)
}

fn start_editing_first_row(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> bool {
    use datatab_components::components::data_table::selection::CellCoord;

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, cx| {
                table.start_editing(CellCoord::new(0, 1), window, cx)
            })
        })
    })
}

/// Ctrl+S must send every pending delete and insert, each exactly once.
#[gpui::test]
fn ctrl_s_sends_every_pending_insert_once(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.set_result(
                QueryResult::table(
                    vec![key_column("_id", true), key_column("name", false)],
                    vec![
                        vec![Value::Int(1), Value::Text("one".to_string())],
                        vec![Value::Int(2), Value::Text("two".to_string())],
                    ],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );

            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(11), CellValue::text("eleven")]);
            });

            panel.commit_document_edits(cx);
        });
    });
    cx.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 1})],
        "the pending delete must reach the driver once"
    );
    assert_eq!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .as_slice(),
        &[
            json!({"_id": 10, "name": "ten"}),
            json!({"_id": 11, "name": "eleven"}),
        ],
        "both pending inserts must reach the driver once, in order"
    );
}

/// Add row from the row menu leaves the keyboard on the new row, so Ctrl+S
/// saves the staged insert at once (issue #751).
#[gpui::test]
fn ctrl_s_saves_an_insert_added_from_the_row_menu(cx: &mut TestAppContext) {
    use crate::keyboard_test_support::{host_document, init_keyboard_runtime};
    use datatab_components::components::data_table::selection::CellCoord;

    init_keyboard_runtime(cx);
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let collection = CollectionRef::new("db", "items");

    let (host, window) = host_document(
        cx,
        move |window, cx| {
            cx.new(|cx| {
                let source = DataSource::Collection {
                    profile_id,
                    collection: collection.clone(),
                    pagination: Pagination::default(),
                    total_docs: None,
                };
                let mut panel = DataGridPanel::new_internal(source, app_state, vec![], window, cx);
                panel.apply_collection_result(
                    profile_id,
                    collection,
                    Pagination::default(),
                    None,
                    QueryResult::table(
                        vec![key_column("_id", true), key_column("name", false)],
                        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
                        None,
                        Duration::ZERO,
                    ),
                    cx,
                );
                panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
                panel
            })
        },
        |panel, cx| panel.active_context(cx),
        DataGridPanel::dispatch_command,
    );
    let panel = window.update(|_, cx| host.read(cx).document.clone());

    // The keyboard starts in the grid, as after a click on a cell.
    window.update(|window, cx| {
        let table = panel
            .read(cx)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        table.update(cx, |table, cx| table.select_cell(CellCoord::new(0, 1), cx));
        let focus_handle = table.read(cx).focus_handle().clone();
        focus_handle.focus(window, cx);
    });
    window.run_until_parked();

    // Open the row menu, then run its Add row entry.
    window.simulate_keystrokes("m");
    window.run_until_parked();
    assert!(
        window.update(|_, cx| panel.read(cx).context_menu.is_some()),
        "`m` opens the row menu"
    );
    window.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.handle_context_menu_action(ContextMenuAction::AddRow, window, cx);
        });
    });
    window.run_until_parked();

    // Ctrl+S must save the staged insert at once.
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(
        inserts.len(),
        1,
        "Ctrl+S saved the insert added from the menu: {inserts:?}"
    );

    let (new_row, table_focused) = window.update(|window, cx| {
        let table = panel
            .read(cx)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        let row = table.read(cx).selection().active.map(|cell| cell.row);
        let focused = table.read(cx).focus_handle().is_focused(window);
        (row, focused)
    });
    assert_eq!(new_row, Some(1), "the keyboard sits on the new row");
    assert!(table_focused, "the grid table holds the keyboard");
}

/// Commit must be offered with only a pending insert or delete, which are row
/// operations rather than field edits.
#[gpui::test]
fn commit_is_enabled_with_only_a_pending_insert_or_delete(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("db", "items"),
                pagination: Pagination::default(),
                total_docs: None,
            };

            DataGridPanel::new_internal(source, app_state.clone(), vec![], window, cx)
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
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                QueryResult::table(
                    vec![key_column("_id", true), key_column("name", false)],
                    vec![vec![Value::Int(1), Value::Text("one".to_string())]],
                    None,
                    Duration::ZERO,
                ),
                cx,
            );

            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(2), CellValue::text("two")]);
            });
        });
    });

    let capture = FrameCapture::observe(window);
    let frame = capture.frame(window);
    assert!(
        !commit_button_is_disabled(&frame),
        "a pending insert keeps Commit enabled"
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| table.set_editing_suspended(true));
        });
    });
    let frame = capture.frame(window);
    assert!(
        commit_button_is_disabled(&frame),
        "a running save disables Commit"
    );
    let saving = datatab_i18n::t!("document.collection.commit.saving");
    assert!(
        frame
            .nodes()
            .any(|(_, node)| node.content_text().contains(saving.as_str())),
        "the edit bar shows that a save is running"
    );
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| table.set_editing_suspended(false));
        });
    });

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().clear_all();
                table.edit_buffer_mut().mark_for_delete(0);
            });
        });
    });

    let frame = capture.frame(window);
    assert!(
        !commit_button_is_disabled(&frame),
        "a pending delete keeps Commit enabled"
    );
}

/// Step 3: a successful save keeps editing off until its reload lands.
#[gpui::test]
fn a_successful_save_reloads_before_enabling_editing(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection, page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert!(
        !start_editing_first_row(&panel, window),
        "the save is done but its reload has not landed, so editing stays off"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert!(
        start_editing_first_row(&panel, window),
        "the reload landed, so editing is enabled again"
    );
}

/// Step 4: a failed save enables editing and keeps the unsent rows.
#[gpui::test]
fn a_failed_save_enables_editing_and_keeps_the_unsent_rows(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        fail_inserts: true,
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(
        cx,
        connection.clone(),
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(11), CellValue::text("eleven")]);
            });
            panel.commit_document_edits(cx);
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "editing stays off while the failing save writes"
    );

    window.run_until_parked();

    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        1,
        "the failed save must not insert anything twice"
    );
    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        assert_eq!(
            table.read(app).edit_buffer().pending_insert_rows().len(),
            2,
            "the unsent rows stay pending"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "the failure enables editing"
    );
    assert!(
        last_toast_title(window)
            .is_some_and(|title| title.to_lowercase().contains("insert failed")),
        "the failure is shown to the user"
    );
}

/// Step 6: two presses in a row start one save.
#[gpui::test]
fn two_save_presses_in_a_row_start_one_save(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (panel, window) = collection_panel_in_empty_window(
        cx,
        connection.clone(),
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });

            panel.commit_document_edits(cx);
            panel.commit_document_edits(cx);
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "the first press disables editing before anything is sent"
    );

    window.run_until_parked();

    assert_eq!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .as_slice(),
        &[json!({"_id": 10, "name": "ten"})],
        "the second press hits a disabled save and starts nothing"
    );
}

/// Step 6: a save pressed right after the previous one finished, reload
/// included, is not dropped.
#[gpui::test]
fn a_save_right_after_the_previous_reload_is_not_dropped(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert!(
        start_editing_first_row(&panel, window),
        "the previous save and its reload finished"
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(11), CellValue::text("eleven")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .as_slice(),
        &[
            json!({"_id": 10, "name": "ten"}),
            json!({"_id": 11, "name": "eleven"}),
        ],
        "the save pressed after the previous reload must run"
    );
}

/// Step C: a field commit starts the pending insert, but its reload waits for
/// the insert to finish; editing stays off until that reload lands.
#[gpui::test]
fn a_field_commit_waits_for_pending_row_writes_before_reloading(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(loaded),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_cell_value(0, 1, CellValue::text("two"));
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });

    let mut ticks = 0;
    while !window.update(|_, app| panel.read(app).batch_op_in_flight) {
        assert!(window.executor().tick(), "the save must make progress");
        ticks += 1;
        assert!(ticks < 50, "the insert must start");
    }

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            connection
                .inserts
                .lock()
                .expect("recorded inserts")
                .is_empty(),
            "the insert has not run yet"
        );
        assert!(
            !panel.pending.refresh,
            "no reload is queued while the insert still has to run"
        );
    });

    window.run_until_parked();

    window.update(|_, app| {
        assert!(
            panel.read(app).pending.refresh,
            "the reload follows the last write"
        );
    });
    assert!(
        !start_editing_first_row(&panel, window),
        "editing stays off until that reload lands"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert!(
        start_editing_first_row(&panel, window),
        "the reload landed and editing is back"
    );
}

/// Step D: a suspended table is not insertable, and the guards that Add row,
/// Undo and Redo read keep them from acting.
#[gpui::test]
fn a_suspended_table_is_not_insertable_and_blocks_add_undo_redo(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (panel, window) = collection_panel_in_empty_window(
        cx,
        connection,
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            assert!(table.read(cx).is_insertable(), "the table can add rows");
            panel.commit_document_edits(cx);
        });
    });

    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        let table = table.read(app);
        assert!(table.is_editing_suspended(), "the save suspended editing");
        assert!(!table.is_insertable(), "Add row is off while a save runs");
        assert!(
            !table.is_editable() && !table.is_insertable(),
            "Undo and Redo return before changing the history"
        );
        assert_eq!(
            table.edit_buffer().pending_insert_rows().len(),
            1,
            "the pending row was not touched"
        );
    });
}

/// Step 2: one gate ignores every command that changes data or the page.
#[gpui::test]
fn every_change_command_is_ignored_while_a_save_runs(cx: &mut TestAppContext) {
    let rows = vec![
        vec![Value::Int(2), Value::Text("two".to_string())],
        vec![Value::Int(1), Value::Text("one".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            rows.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), rows);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
                // A save owns the grid until its reload lands.
                table.set_editing_suspended(true);
            });
            if let DataSource::Collection {
                pagination,
                total_docs,
                ..
            } = &mut panel.source
            {
                *pagination = Pagination::Offset {
                    limit: 1,
                    offset: 0,
                };
                *total_docs = Some(5);
            }
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "cell edits are ignored"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.commit_document_edits(cx);
            panel.handle_add_row(0, false, cx);
            panel.handle_delete_row(0, cx);
            panel.revert_document_edits(window, cx);

            let table = panel.grid_table.table_state.clone().expect("the grid");
            let table = table.read(cx);
            assert!(
                !table.is_editable() && !table.is_insertable(),
                "Undo and Redo return before changing the history"
            );
        });
    });

    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        let table = table.read(app);
        assert_eq!(
            table.edit_buffer().pending_insert_rows().len(),
            1,
            "Add row and Revert are ignored"
        );
        assert!(
            table.edit_buffer().pending_delete_rows().is_empty(),
            "Delete is ignored"
        );
    });
    window.run_until_parked();
    assert!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .is_empty()
            && connection
                .deletes
                .lock()
                .expect("recorded deletes")
                .is_empty(),
        "Ctrl+S is ignored while the save runs"
    );

    // No pending work now, so only the gate can keep these commands out.
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| table.edit_buffer_mut().clear_all());
        });
    });
    let before_rows = window.update(|_, app| panel.read(app).result.rows.clone());
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.request_refresh(window, cx);
            panel.find_documents(window, cx);
            panel.handle_sort_request(1, SortDirection::Ascending, cx);
            panel.go_to_next_page(window, cx);

            assert_eq!(panel.result.rows, before_rows, "sort is ignored");
            if let DataSource::Collection { pagination, .. } = &panel.source {
                assert_eq!(pagination.offset(), 0, "page is ignored");
            }
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        0,
        "reload and filter are ignored"
    );
}

/// A failed second grid write keeps the other document's staged cell.
#[gpui::test]
fn a_failed_second_grid_write_keeps_another_documents_edit(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        fail_patch_number: Some(2),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_base_cell_value(0, 1, CellValue::text("one-edited"));
                table.stage_base_cell_value(1, 1, CellValue::text("two-edited"));
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        2,
        "the first write lands and the second fails"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });

    let staged = staged_grid_edits(&panel, window);
    assert_eq!(
        staged.len(),
        1,
        "exactly the failed document keeps its edit"
    );
    let (row, values) = &staged[0];
    let expected = if *row == 0 {
        "one-edited"
    } else {
        "two-edited"
    };
    assert_eq!(values, &vec![expected.to_string()]);
}

/// Reloading the conflicting grid document leaves the other document's staged
/// cell alone.
#[gpui::test]
fn reload_on_grid_conflict_keeps_another_documents_edit(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("server-one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("server-two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("server-one".to_string())],
                vec![Value::Int(2), Value::Text("server-two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection, page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_base_cell_value(0, 1, CellValue::text("one-edited"));
                table.stage_base_cell_value(1, 1, CellValue::text("two-edited"));
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.collection.conflict.is_some(),
                "the changed server copy raises a conflict"
            );
            panel.reload_conflicting_document(window, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });

    let staged = staged_grid_edits(&panel, window);
    assert_eq!(staged.len(), 1, "only the conflicting document is reloaded");
    let (row, values) = &staged[0];
    let expected = if *row == 0 {
        "one-edited"
    } else {
        "two-edited"
    };
    assert_eq!(values, &vec![expected.to_string()]);
}

/// Staged cell text of each grid row, whatever its row state.
fn staged_grid_edits(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> Vec<(usize, Vec<String>)> {
    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        let table = table.read(app);
        let buffer = table.edit_buffer();
        (0..2)
            .filter_map(|row| {
                let changes = buffer
                    .row_changes(row)
                    .into_iter()
                    .map(|(_, value)| value.display_text().to_string())
                    .collect::<Vec<_>>();
                (!changes.is_empty()).then_some((row, changes))
            })
            .collect()
    })
}

/// A document collection shown in the JSON view, with its page loaded and its
/// editor text ready to type into.
fn json_collection_panel_in_empty_window(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    rows: Vec<Vec<Value>>,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    let (panel, window) = collection_panel_in_empty_window(cx, connection, rows);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Json, cx);
            panel.process_pending_actions(window, cx);
        });
    });

    (panel, window)
}

fn json_documents(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> Vec<JsonValue> {
    let text = window.update(|_, app| {
        panel
            .read(app)
            .collection
            .json_editor
            .read(app)
            .value()
            .to_string()
    });
    serde_json::from_str(&text).expect("the JSON view holds a document array")
}

fn set_json_documents(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
    documents: &[JsonValue],
) {
    let text = serde_json::to_string_pretty(documents).expect("documents serialize");
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let editor = panel.collection.json_editor.clone();
            editor.update(cx, |editor, cx| editor.set_value(text.clone(), window, cx));
        });
    });
}

/// Reloading the conflicting document must leave the text typed for a
/// different document in the JSON draft.
#[gpui::test]
fn reload_on_conflict_keeps_another_documents_json_text(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    // The server changed document 1, so its commit conflicts.
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(Value::Document(
            [
                ("_id".to_string(), Value::Int(1)),
                ("name".to_string(), Value::Text("server-one".to_string())),
            ]
            .into_iter()
            .collect(),
        )),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("server-one".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection, page);

    let mut documents = json_documents(&panel, window);
    documents[0]["name"] = json!("one-edited");
    documents[1]["name"] = json!("two-edited");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.collection.conflict.is_some(),
                "the changed server copy raises a conflict"
            );
            panel.reload_conflicting_document(window, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });

    let documents = json_documents(&panel, window);
    assert_eq!(
        documents[0]["name"], "server-one",
        "the conflicting document shows the server copy"
    );
    assert_eq!(
        documents[1]["name"], "two-edited",
        "the other document keeps its typed text"
    );
}

/// A fully successful JSON save reloads every document from the server; no
/// typed text is left behind as unsent.
#[gpui::test]
fn a_successful_json_save_takes_the_server_copy(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        // The server stores a different value from the text that was typed.
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("server-one".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection, page);

    let mut documents = json_documents(&panel, window);
    documents[0]["name"] = json!("one-edited");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });

    let documents = json_documents(&panel, window);
    assert_eq!(
        documents[0]["name"], "server-one",
        "a landed write shows the server copy, not the typed text"
    );
    assert_eq!(documents[1]["name"], "two");
}

/// A failed second write must leave the text typed for the document that did
/// not fail in the JSON draft.
#[gpui::test]
fn a_failed_second_write_keeps_another_documents_json_text(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        fail_replace_number: Some(2),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("one-edited".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);

    let mut documents = json_documents(&panel, window);
    documents[0]["name"] = json!("one-edited");
    documents[1]["name"] = json!("two-edited");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        2,
        "the first write lands and the second fails"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });

    let documents = json_documents(&panel, window);
    assert_eq!(
        documents[0]["name"], "one-edited",
        "the document whose write landed shows the saved value"
    );
    assert_eq!(
        documents[1]["name"], "two-edited",
        "the document whose write failed keeps its typed text"
    );
}

/// #733: a bulk delete that deleted some rows and then failed drops the
/// deleted rows from the grid through a reload. Editing must stay off until
/// that reload lands, and the error must be shown.
#[gpui::test]
fn a_partly_failed_bulk_delete_stays_gated_until_its_reload_lands(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
        vec![Value::Int(3), Value::Text("three".to_string())],
    ];
    // The page the reload reads back. Which of the two marked rows the delete
    // reached first is not fixed (the edit buffer keeps marks in a map), so the
    // fixture keeps every row: this test is about the gate, not the page.
    let connection = Arc::new(RecordingConnection {
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        deletes_before_failing: Some(1),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page.clone());

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table.edit_buffer_mut().mark_for_delete(1);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    {
        let deletes = connection.deletes.lock().expect("recorded deletes");
        assert_eq!(
            deletes.len(),
            2,
            "the first delete landed and the second stopped the run"
        );
        assert!(
            deletes.contains(&json!({"_id": 1})) && deletes.contains(&json!({"_id": 2})),
            "both marked rows were attempted in some order"
        );
    }
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::partial_delete_label(
            crate::labels::MutationItemKind::Document,
            1,
            2,
            &DbError::query_failed("delete failed").to_string(),
        )),
        "the partial failure is shown to the user"
    );
    assert!(
        !start_editing_first_row(&panel, window),
        "the reload that drops the deleted row has not landed, so the grid stays gated"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        window.update(|_, app| panel.read(app).result.rows.clone()),
        page,
        "the reload read the page back"
    );
    assert!(
        start_editing_first_row(&panel, window),
        "the reload landed, so editing is back"
    );
}

/// #733: an aborted save (a later write failed) has a queued reload for the
/// write that did land. Editing must stay off until that reload lands.
#[gpui::test]
fn an_aborted_save_stays_gated_until_its_reload_lands(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        fail_patch_number: Some(2),
        // The reload shows the document whose write landed as saved.
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("one-edited".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_base_cell_value(0, 1, CellValue::text("one-edited"));
                table.stage_base_cell_value(1, 1, CellValue::text("two-edited"));
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        2,
        "the first write lands and the second fails"
    );
    assert!(
        !start_editing_first_row(&panel, window),
        "the landed write's reload has not landed, so the grid stays gated"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        window.update(|_, app| panel.read(app).result.rows.clone()),
        vec![
            vec![Value::Int(1), Value::Text("one-edited".to_string())],
            vec![Value::Int(2), Value::Text("two".to_string())],
        ],
        "the reload shows the document whose write landed"
    );
    assert!(
        start_editing_first_row(&panel, window),
        "the reload landed, so editing is back"
    );
}

/// #733: "Reload document" on a conflict after an earlier write of the same
/// save landed must reset the commit counters and gate the grid until the
/// reload lands.
#[gpui::test]
fn reload_on_a_conflict_resets_commits_and_stays_gated_until_the_reload_lands(
    cx: &mut TestAppContext,
) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    // Document 1 is unchanged on the server, so its write lands first; document
    // 2 changed, so the same save conflicts on it. The JSON view commits in
    // page order, which makes the landed write deterministic.
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("server-two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("one-edited".to_string())],
                vec![Value::Int(2), Value::Text("server-two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        // The first save's one write lands (call 1); a new save fails on its
        // first write (call 2).
        fail_replace_number: Some(2),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);

    let mut documents = json_documents(&panel, window);
    documents[0]["name"] = json!("one-edited");
    documents[1]["name"] = json!("two-edited");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.collection.conflict.is_some(),
                "the changed server copy raises a conflict"
            );
            assert_eq!(
                panel.collection.committed, 1,
                "the first write of the save landed"
            );
            panel.reload_conflicting_document(window, cx);
            assert_eq!(
                panel.collection.committed, 0,
                "the counters of the abandoned save are reset"
            );
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "the reload has not landed, so the grid stays gated"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert!(
        start_editing_first_row(&panel, window),
        "the reload landed, so editing is back"
    );

    // A new save that fails on its first write landed nothing in this save, so
    // editing comes back at once: the abandoned save's reload flag must not
    // queue a reload and keep the grid gated.
    let mut documents = json_documents(&panel, window);
    documents[1]["name"] = json!("two-again");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        2,
        "the new save's first write failed"
    );
    assert!(
        !window.update(|_, app| panel.read(app).pending.refresh),
        "a save that landed nothing must not queue a reload"
    );
    assert!(
        start_editing_first_row(&panel, window),
        "a save that landed nothing enables editing at once"
    );
}

/// #733 (PM ruling): a reload queued by a save that cannot start — here its
/// connection is gone — is a failure under #668 step 4: the grid unlocks, the
/// error is shown, and the edits the reload would have dropped stay staged.
#[gpui::test]
fn a_reload_that_cannot_start_unlocks_the_grid_and_keeps_unsent_work(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        // The first write lands, the second fails, so the save aborts with a
        // reload queued for the write that landed and one edit still staged.
        fail_patch_number: Some(2),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection, page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_base_cell_value(0, 1, CellValue::text("one-edited"));
                table.stage_base_cell_value(1, 1, CellValue::text("two-edited"));
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    // The save is over and its reload is queued; the connection is gone before
    // that reload can start.
    let profile_id = window.update(|_, app| {
        let panel = panel.read(app);
        assert!(panel.pending.refresh, "the aborted save queued its reload");
        match &panel.source {
            DataSource::Collection { profile_id, .. } => *profile_id,
            _ => panic!("a collection panel"),
        }
    });
    window.update(|_, app| {
        let app_state = panel.read(app).app_state.clone();
        app_state.update(app, |state, _| {
            state.connections_mut().remove(&profile_id);
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "the grid is still gated over the queued reload"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        )),
        "a reload that cannot start is shown as an error"
    );
    assert_eq!(
        staged_grid_edits(&panel, window).len(),
        1,
        "the edit the reload would have dropped stays staged"
    );
    assert!(
        start_editing_first_row(&panel, window),
        "a reload that cannot start unlocks the grid, like any failed reload"
    );
}

// === #702 — closing a tab while a document commit runs ===

/// Records every event the panel emits, so a test can tell whether a close
/// waiting on the commit was reported.
fn record_panel_events(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> Rc<RefCell<Vec<DataGridEvent>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();

    window.update(|_, app| {
        app.subscribe(panel, move |_panel, event: &DataGridEvent, _| {
            sink.borrow_mut().push(event.clone());
        })
        .detach();
    });

    seen
}

fn asked_to_close(seen: &Rc<RefCell<Vec<DataGridEvent>>>) -> bool {
    seen.borrow()
        .iter()
        .any(|event| matches!(event, DataGridEvent::RequestClose))
}

/// A close arriving while a tree edit write runs must ask, and the Apply the
/// user answers with must wait for that write instead of removing the tab
/// over it.
#[gpui::test]
fn closing_during_a_tree_edit_commit_asks_and_waits(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(loaded.clone()),
        server_documents: vec![loaded],
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let seen = record_panel_events(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.commit_tree_edit(&NodeId::root(0).child("name"), "after", cx);

            assert!(
                panel.change_summary(cx).is_some(),
                "the close gate must see the tree edit commit as pending work"
            );
            assert!(
                panel.apply_for_close(cx),
                "the close must wait for the running commit instead of closing over it"
            );
        });
    });

    window.run_until_parked();

    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        1,
        "the waiting close must ride the running commit, not send it again"
    );
    assert!(
        asked_to_close(&seen),
        "the tab closes once the commit lands; got {:?}",
        seen.borrow()
    );
}

/// A close arriving while the JSON view's write runs must ask, and its Apply
/// must wait for the write.
#[gpui::test]
fn closing_during_a_json_commit_asks_and_waits(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(loaded.clone()),
        server_documents: vec![loaded],
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);
    let seen = record_panel_events(&panel, window);

    let mut documents = json_documents(&panel, window);
    documents[0]["name"] = json!("one-edited");
    set_json_documents(&panel, window, &documents);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.commit_document_edits(cx);

            assert!(
                panel.change_summary(cx).is_some(),
                "the close gate must see the JSON commit as pending work"
            );
            assert!(
                panel.apply_for_close(cx),
                "the close must wait for the running commit instead of closing over it"
            );
        });
    });

    window.run_until_parked();

    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        1,
        "the waiting close must ride the running commit, not send it again"
    );
    assert!(
        asked_to_close(&seen),
        "the tab closes once the commit lands; got {:?}",
        seen.borrow()
    );
}

/// A close arriving while an Add Document insert runs must ask, and its Apply
/// must wait for that insert.
#[gpui::test]
fn closing_during_an_add_document_insert_asks_and_waits(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let seen = record_panel_events(&panel, window);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(
                DOC_INDEX_NEW,
                r#"{"_id": 10, "name": "ten"}"#,
                window,
                cx,
            );

            assert_eq!(
                *connection
                    .insert_calls
                    .lock()
                    .expect("recorded insert calls"),
                0,
                "the insert has not reached the driver yet"
            );
            assert!(
                panel.change_summary(cx).is_some(),
                "the close gate must see the Add Document insert as pending work"
            );
            assert!(
                panel.apply_for_close(cx),
                "the close must wait for the running insert instead of closing over it"
            );
        });
    });

    window.run_until_parked();

    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        1,
        "the waiting close must ride the running insert, not send it again"
    );
    assert!(
        asked_to_close(&seen),
        "the tab closes once the insert lands; got {:?}",
        seen.borrow()
    );
}

/// Reloading a conflicted document drops the close that was waiting on the
/// commit: a later, unrelated write must not close the tab.
#[gpui::test]
fn a_conflict_reload_drops_a_waiting_close(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let server = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("server-one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(loaded),
        server_documents: vec![server],
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("server-one".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection, page);
    let seen = record_panel_events(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_base_cell_value(0, 1, CellValue::text("one-edited"));
            });

            panel.commit_document_edits(cx);
            assert!(
                panel.apply_for_close(cx),
                "the running commit is the apply the close waits on"
            );
        });
    });
    window.run_until_parked();

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.collection.conflict.is_some(),
                "the changed server copy raises a conflict"
            );
            panel.reload_conflicting_document(window, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    seen.borrow_mut().clear();

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(
                DOC_INDEX_NEW,
                r#"{"_id": 10, "name": "ten"}"#,
                window,
                cx,
            );
        });
    });
    window.run_until_parked();

    assert!(
        !asked_to_close(&seen),
        "a later insert must not close the tab over the dropped conflict close; got {:?}",
        seen.borrow()
    );
}

/// #689: runs the grid's Find, which loads the page and asks for its count.
fn find_all_documents(panel: &gpui::Entity<DataGridPanel>, window: &mut VisualTestContext) {
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.find_documents(window, cx));
    });
    window.run_until_parked();
}

fn collection_of(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> (uuid::Uuid, CollectionRef) {
    window.update(|_, app| match &panel.read(app).source {
        DataSource::Collection {
            profile_id,
            collection,
            ..
        } => (*profile_id, collection.clone()),
        _ => panic!("a collection panel"),
    })
}

/// The header's document-count chip, as the user sees it.
fn header_document_count(
    panel: &gpui::Entity<DataGridPanel>,
    window: &mut VisualTestContext,
) -> Option<String> {
    window.update(|_, app| panel.read(app).collection_meta_label())
}

/// #689: a landed delete asks for the count again when its reload lands, and
/// the header stops saying two documents once one was deleted.
#[gpui::test]
fn a_delete_recounts_the_collection_when_its_reload_lands(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        count_answers: Mutex::new(vec![2, 1]),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![page[1].clone()],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let (profile_id, collection) = collection_of(&panel, window);

    find_all_documents(&panel, window);
    assert_eq!(
        header_document_count(&panel, window),
        Some(crate::labels::collection_document_count(2)),
        "the count on open is two documents"
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.commit_delete_collection(profile_id, collection, 0, cx)
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .count_filters
            .lock()
            .expect("recorded count filters")
            .clone(),
        vec![None, None],
        "the delete's reload asks for the count again under the applied filter"
    );
    assert_eq!(
        header_document_count(&panel, window),
        Some(crate::labels::collection_document_count(1)),
        "the header takes the count the reload asked for"
    );
}

/// #689: a landed insert asks for the count again when its reload lands, and
/// the header stops saying one document once a second was inserted.
#[gpui::test]
fn an_insert_recounts_the_collection_when_its_reload_lands(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        count_answers: Mutex::new(vec![1, 2]),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                page[0].clone(),
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    find_all_documents(&panel, window);
    assert_eq!(
        header_document_count(&panel, window),
        Some(crate::labels::collection_document_count(1)),
        "the count on open is one document"
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(2), CellValue::text("two")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .count_filters
            .lock()
            .expect("recorded count filters")
            .clone(),
        vec![None, None],
        "the insert's reload asks for the count again under the applied filter"
    );
    assert_eq!(
        header_document_count(&panel, window),
        Some(crate::labels::collection_document_count(2)),
        "the header takes the count the reload asked for"
    );
}

/// #689: a count that fails is asked for once more, under the filter that was
/// applied when it failed, and the second failure ends it.
#[gpui::test]
fn a_failed_recount_is_retried_once_with_the_same_filter(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("one".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        // Both attempts fail, so a third one would show in the filter list.
        counts_that_fail: vec![1, 2],
        count_answers: Mutex::new(vec![2]),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            page.clone(),
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let filter = json!({"name": "one"});

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let input = panel.filter_bar.filter_input.clone();
            input.update(cx, |input, cx| {
                input.set_value(filter.to_string(), window, cx)
            });
            panel.find_documents(window, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .count_filters
            .lock()
            .expect("recorded count filters")
            .clone(),
        vec![Some(filter.clone()), Some(filter)],
        "the failed count is retried exactly once, under the same filter"
    );
}

/// #750: the row menu opened on a lower tree row deletes that row, and the
/// confirmation names the document it will delete. The row, the menu item and
/// the confirmation are driven by real mouse down/up events at their live
/// bounds.
#[gpui::test]
fn the_tree_row_menu_deletes_and_names_the_document_it_was_opened_on(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let collection = CollectionRef::new("db", "items");
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: collection.clone(),
                pagination: Pagination::default(),
                total_docs: None,
            };
            DataGridPanel::new_internal(source, app_state.clone(), vec![], window, cx)
        });
        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });
    let panel = panel_holder.borrow().clone().expect("panel");

    let page = QueryResult::json(
        vec![key_column("_id", true), key_column("name", false)],
        vec![
            vec![Value::Int(1), Value::Text("first".to_string())],
            vec![Value::Int(2), Value::Text("second".to_string())],
            vec![Value::Int(3), Value::Text("third".to_string())],
        ],
        Duration::ZERO,
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                collection,
                Pagination::default(),
                None,
                page,
                cx,
            );
        });
    });
    window.update(|window, _| window.activate_window());
    window.run_until_parked();

    let capture = FrameCapture::observe(window);
    let frame = capture.frame(window);
    let mut rows: Vec<(String, gpui::Bounds<gpui::Pixels>)> = frame
        .nodes()
        .filter(|(_, node)| node.id().starts_with("tree-row-"))
        .map(|(_, node)| (node.id().to_string(), node.bounds()))
        .collect();
    rows.sort_by(|a, b| a.1.top().partial_cmp(&b.1.top()).expect("row y"));
    let row_center = |index: usize| {
        rows.iter()
            .find(|(id, _)| id == &format!("tree-row-[\"{index}\"]"))
            .unwrap_or_else(|| panic!("document {index}'s tree row"))
            .1
            .center()
    };
    let cursor = |window: &mut VisualTestContext| {
        window.update(|_, app| {
            panel
                .read(app)
                .document_view
                .document_tree_state
                .as_ref()
                .and_then(|state| state.read(app).cursor().cloned())
        })
    };

    // A left click moves the selection to the row under it.
    window.simulate_click(row_center(1), gpui::Modifiers::none());
    window.run_until_parked();
    assert_eq!(
        cursor(window),
        Some(NodeId::root(1)),
        "a left click selects the row under it"
    );
    window.simulate_click(row_center(0), gpui::Modifiers::none());
    window.run_until_parked();
    assert_eq!(cursor(window), Some(NodeId::root(0)));

    // A right click selects the row and opens its menu there.
    let row = row_center(1);
    window.simulate_mouse_down(row, gpui::MouseButton::Right, gpui::Modifiers::none());
    window.run_until_parked();
    window.simulate_mouse_up(row, gpui::MouseButton::Right, gpui::Modifiers::none());
    window.run_until_parked();
    assert_eq!(
        cursor(window),
        Some(NodeId::root(1)),
        "the row the menu was opened on becomes the selection"
    );

    let delete_item = window
        .debug_bounds("Delete document")
        .expect("the row menu draws its Delete document item");
    window.simulate_click(delete_item.center(), gpui::Modifiers::none());
    window.run_until_parked();

    let modal_frame = capture.frame(window);
    let modal_text = modal_frame
        .nodes()
        .find(|(_, node)| node.id() == "delete-modal-overlay")
        .map(|(_, node)| node.content_text().to_string())
        .expect("the delete confirmation is drawn");
    assert!(
        modal_text.contains("Document 1"),
        "the confirmation names the document: {modal_text}"
    );
    assert!(
        modal_text.contains("_id: 2"),
        "the confirmation names the key the delete resolves: {modal_text}"
    );

    let confirm = window
        .debug_bounds("delete-confirm-btn")
        .expect("the confirmation's Delete button");
    window.simulate_click(confirm.center(), gpui::Modifiers::none());
    window.run_until_parked();
    window.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 2})],
        "the menu deletes the document whose row it was opened on"
    );
}
/// #752: a save whose delete lands and whose next write fails must reload the
/// page, so the deleted document is gone from the grid, and keep the insert
/// that never landed staged for the user.
#[gpui::test]
fn a_failed_insert_after_a_landed_delete_reloads_and_keeps_the_insert_staged(
    cx: &mut TestAppContext,
) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        fail_inserts: true,
        // The server after the delete: the deleted document is gone and the
        // failed insert never arrived.
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 1})],
        "the delete landed before the insert failed"
    );
    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        1,
        "the insert of the same save failed"
    );

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.refresh,
            "a save whose delete landed reloads the page after the failed insert"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.is_editing_suspended(),
            "editing stays off until the reload lands"
        );
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows,
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            "the reloaded page no longer shows the deleted document"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        let staged: Vec<Vec<String>> = table
            .edit_buffer()
            .pending_insert_rows()
            .iter()
            .map(|(_, cells)| {
                cells
                    .iter()
                    .map(|cell| cell.display_text().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            staged,
            vec![vec!["10".to_string(), "ten".to_string()]],
            "the failed insert stays staged for the next save"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "editing is back once the reload lands"
    );
}

/// #752: a save whose first insert lands and whose second fails must reload the
/// page, so the landed insert shows as saved, and keep the second staged.
#[gpui::test]
fn a_failed_second_insert_after_a_landed_first_reloads_and_keeps_the_second_staged(
    cx: &mut TestAppContext,
) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        // The second insert fails; the first is on the server of the reload.
        fail_insert_number: Some(2),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("one".to_string())],
                vec![Value::Int(10), Value::Text("ten".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(11), CellValue::text("eleven")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        2,
        "the first insert landed and the second failed"
    );

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.refresh,
            "a save whose first insert landed reloads after the failed second"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.is_editing_suspended(),
            "editing stays off until the reload lands"
        );
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows,
            vec![
                vec![Value::Int(1), Value::Text("one".to_string())],
                vec![Value::Int(10), Value::Text("ten".to_string())],
            ],
            "the landed insert shows as saved on the reloaded page"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        let staged: Vec<Vec<String>> = table
            .edit_buffer()
            .pending_insert_rows()
            .iter()
            .map(|(_, cells)| {
                cells
                    .iter()
                    .map(|cell| cell.display_text().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            staged,
            vec![vec!["11".to_string(), "eleven".to_string()]],
            "only the insert that failed stays staged"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "editing is back once the reload lands"
    );
}

/// #752: a field patch that lands and a later insert that fails must reload
/// the page to show the patch, and keep the insert staged.
#[gpui::test]
fn a_failed_insert_after_a_landed_field_patch_reloads_and_keeps_the_insert_staged(
    cx: &mut TestAppContext,
) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![loaded],
        fail_insert_number: Some(1),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("one-edited".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_cell_value(0, 1, CellValue::text("one-edited"));
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        1,
        "the field patch landed before the insert failed"
    );
    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        1,
        "the insert of the same save failed"
    );

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.refresh,
            "a save whose field patch landed reloads after the failed insert"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.is_editing_suspended(),
            "editing stays off until the reload lands"
        );
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows,
            vec![vec![Value::Int(1), Value::Text("one-edited".to_string())]],
            "the reloaded page shows the landed field patch"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        let staged: Vec<Vec<String>> = table
            .edit_buffer()
            .pending_insert_rows()
            .iter()
            .map(|(_, cells)| {
                cells
                    .iter()
                    .map(|cell| cell.display_text().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            staged,
            vec![vec!["10".to_string(), "ten".to_string()]],
            "the failed insert stays staged"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "editing is back once the reload lands"
    );
}

/// #752: a field patch that lands and a later delete that fails must reload the
/// page to show the patch, and keep the delete mark staged.
#[gpui::test]
fn a_failed_delete_after_a_landed_field_patch_reloads_and_keeps_the_delete_marked(
    cx: &mut TestAppContext,
) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        // The first delete of the save fails, so none of them lands.
        deletes_before_failing: Some(0),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![
                vec![Value::Int(1), Value::Text("one-edited".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_cell_value(0, 1, CellValue::text("one-edited"));
                table.edit_buffer_mut().mark_for_delete(1);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        1,
        "the field patch landed before the delete failed"
    );
    assert_eq!(
        connection
            .deletes
            .lock()
            .expect("recorded deletes")
            .as_slice(),
        &[json!({"_id": 2})],
        "the delete of the same save failed"
    );

    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.refresh,
            "a save whose field patch landed reloads after the failed delete"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.is_editing_suspended(),
            "editing stays off until the reload lands"
        );
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.result.rows,
            vec![
                vec![Value::Int(1), Value::Text("one-edited".to_string())],
                vec![Value::Int(2), Value::Text("two".to_string())],
            ],
            "the reloaded page shows the landed field patch"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert_eq!(
            table.edit_buffer().pending_delete_rows(),
            vec![1],
            "the delete that never landed stays marked"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "editing is back once the reload lands"
    );
}

/// #752: a close waiting on a save that failed part way keeps the tab open with
/// the error, even though the reload that shows the landed write follows.
#[gpui::test]
fn a_close_waiting_on_a_partly_failed_save_keeps_the_tab_open(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        fail_inserts: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let seen = record_panel_events(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            // A close arrived and asked for the staged edits to be applied.
            panel.close_after_apply = true;
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert!(
        seen.borrow()
            .iter()
            .any(|event| matches!(event, DataGridEvent::MutationFinished { landed: false })),
        "the close is told the save did not fully land"
    );
    assert!(
        !asked_to_close(&seen),
        "the tab must not close over the write that failed"
    );
    window.update(|_, app| {
        let panel = panel.read(app);
        assert!(
            panel.pending.refresh,
            "the landed delete still gets its reload"
        );
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.is_editing_suspended(),
            "the grid stays gated until that reload lands"
        );
    });
}

/// #752: the reload queued after a partly failed save is that save's gate. If
/// it cannot start, the grid unlocks, the error is shown, and the insert that
/// never landed stays staged.
#[gpui::test]
fn a_row_step_reload_that_cannot_start_unlocks_the_grid_and_keeps_the_insert(
    cx: &mut TestAppContext,
) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        fail_inserts: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    let profile_id = window.update(|_, app| {
        let panel = panel.read(app);
        assert!(panel.pending.refresh, "the failed save queued its reload");
        match &panel.source {
            DataSource::Collection { profile_id, .. } => *profile_id,
            _ => panic!("a collection panel"),
        }
    });
    window.update(|_, app| {
        let app_state = panel.read(app).app_state.clone();
        app_state.update(app, |state, _| {
            state.connections_mut().remove(&profile_id);
        });
    });

    assert!(
        !start_editing_first_row(&panel, window),
        "the grid is still gated over the queued reload"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        last_toast_title(window),
        Some(datatab_i18n::t!(
            "document.data.grid.error.connection_not_found"
        )),
        "a reload that cannot start is shown as an error"
    );
    window.update(|_, app| {
        let panel = panel.read(app);
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert_eq!(
            table.edit_buffer().pending_insert_rows().len(),
            1,
            "the insert the reload would have dropped stays staged"
        );
    });
    assert!(
        start_editing_first_row(&panel, window),
        "a reload that cannot start unlocks the grid, like any failed reload"
    );
}

/// A document collection panel in a drawn window, so its edit bar's buttons
/// can be inspected in a rendered frame.
fn collection_panel_in_drawn_window(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    rows: Vec<Vec<Value>>,
) -> (gpui::Entity<DataGridPanel>, &mut VisualTestContext) {
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();

    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("db", "items"),
                pagination: Pagination::default(),
                total_docs: None,
            };

            DataGridPanel::new_internal(source, app_state.clone(), vec![], window, cx)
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
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                QueryResult::table(
                    vec![key_column("_id", true), key_column("name", false)],
                    rows,
                    None,
                    Duration::ZERO,
                ),
                cx,
            );
        });
    });

    (panel, window)
}

/// #752 item 3: Revert belongs to the unsent row work too, not only to counted
/// field edits, and drops it.
#[gpui::test]
fn collection_revert_is_enabled_for_unsent_row_work_and_drops_it(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_drawn_window(
        cx,
        connection,
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );
    let revert_label = datatab_i18n::t!("document.data.grid.edit_bar.revert");

    // A new row is unsent work even though no field edit counts it.
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
        });
    });
    let capture = FrameCapture::observe(window);
    let frame = capture.frame(window);
    assert!(
        !collection_button_is_disabled(&frame, &revert_label),
        "Revert must be available for a staged new row"
    );
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.revert_document_edits(window, cx));
    });
    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert_eq!(
            table.edit_buffer().pending_insert_rows().len(),
            0,
            "Revert drops the staged new row"
        );
    });

    // A delete mark is unsent work too.
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| table.edit_buffer_mut().mark_for_delete(0));
        });
    });
    let frame = capture.frame(window);
    assert!(
        !collection_button_is_disabled(&frame, &revert_label),
        "Revert must be available for a staged delete"
    );
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.revert_document_edits(window, cx));
    });
    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.edit_buffer().pending_delete_rows().is_empty(),
            "Revert drops the staged delete mark"
        );
    });

    // Nothing is staged any more, so Revert is off again.
    let frame = capture.frame(window);
    assert!(
        collection_button_is_disabled(&frame, &revert_label),
        "Revert is disabled with no unsent work"
    );
}

/// #752 item 3: the insert a partly failed save keeps is work Revert can drop.
#[gpui::test]
fn collection_revert_is_enabled_for_the_insert_kept_after_a_partial_failure(
    cx: &mut TestAppContext,
) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        server_documents: vec![
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(1)),
                    ("name".to_string(), Value::Text("one".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Value::Document(
                [
                    ("_id".to_string(), Value::Int(2)),
                    ("name".to_string(), Value::Text("two".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ],
        fail_inserts: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_drawn_window(cx, connection, page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    window.update(|_, app| {
        let table = panel
            .read(app)
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert_eq!(
            table.edit_buffer().pending_insert_rows().len(),
            1,
            "the failed insert is the work the reload kept"
        );
    });

    let revert_label = datatab_i18n::t!("document.data.grid.edit_bar.revert");
    let capture = FrameCapture::observe(window);
    let frame = capture.frame(window);
    assert!(
        !collection_button_is_disabled(&frame, &revert_label),
        "Revert must be available for the insert the failed save kept"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.revert_document_edits(window, cx));
    });

    window.update(|_, app| {
        let panel = panel.read(app);
        let table = panel
            .grid_table
            .table_state
            .as_ref()
            .expect("grid")
            .read(app);
        assert!(
            table.edit_buffer().pending_insert_rows().is_empty(),
            "Revert drops the insert the failed save kept"
        );
    });
}

/// #752 item 4: while a reload after a failed save still gates the grid, a
/// close-and-save cannot start a write. That close is answered as not landed,
/// so the tab stays open and a later save must not close it by surprise.
#[gpui::test]
fn a_close_dropped_by_the_reload_gate_does_not_close_a_later_save(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection {
        // The partial failure's insert fails; the later save's insert lands.
        fail_insert_number: Some(1),
        // The server after the delete: the deleted row is gone.
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(2), Value::Text("two".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);
    let seen = record_panel_events(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().mark_for_delete(0);
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });
    window.run_until_parked();

    assert!(
        window.update(|_, app| panel.read(app).pending.refresh),
        "the partly failed save queued its reload"
    );

    // A close arrives before that reload lands: the gate drops its save.
    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.apply_for_close(cx),
                "a grid with unsent work must not be closed by its caller"
            );
        });
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.process_pending_actions(window, cx));
    });
    window.run_until_parked();

    // The kept insert is saved by a later press. It must not emit the close the
    // dropped close-and-save had left armed.
    window.update(|_, app| {
        panel.update(app, |panel, cx| panel.commit_document_edits(cx));
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .insert_calls
            .lock()
            .expect("recorded insert calls"),
        2,
        "the first insert failed and the later one landed"
    );
    assert!(
        !asked_to_close(&seen),
        "a later save must not close the tab over the dropped close-and-save"
    );
    assert_eq!(
        seen.borrow().iter().find_map(|event| match event {
            DataGridEvent::MutationFinished { landed } => Some(*landed),
            _ => None,
        }),
        Some(false),
        "the dropped close-and-save is answered as not landed"
    );
}

/// #752: a close pressed while a collection batch is running must wait for
/// that write and close when it lands, not be answered as not landed.
#[gpui::test]
fn a_close_during_a_collection_batch_waits_for_the_write_and_closes(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection::default());
    let (panel, window) = collection_panel_in_empty_window(
        cx,
        connection.clone(),
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );
    let seen = record_panel_events(&panel, window);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("ten")]);
            });
            panel.commit_document_edits(cx);
        });
    });

    let mut ticks = 0;
    while !window.update(|_, app| panel.read(app).batch_op_in_flight) {
        assert!(window.executor().tick(), "the save must make progress");
        ticks += 1;
        assert!(ticks < 50, "the insert must start");
    }

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            assert!(
                panel.apply_for_close(cx),
                "the close waits for the batch instead of closing over it"
            );
        });
    });

    window.run_until_parked();

    assert!(
        asked_to_close(&seen),
        "the grid asks to close once the batch's insert lands"
    );
    assert!(
        !seen
            .borrow()
            .iter()
            .any(|event| matches!(event, DataGridEvent::MutationFinished { landed: false })),
        "a running batch is not reported as not landed"
    );
}

// === #769 — unreadable JSON and reloads over unsent JSON edits ===

/// #769: text that is not valid JSON is unsaved work, just like a valid JSON
/// edit: leaving the view would drop it, so the switch is refused and the text
/// stays.
#[gpui::test]
fn invalid_json_text_refuses_the_view_switch(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection, page);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.set_json_text_for_test("{ not json", window, cx);
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);

            assert_eq!(
                panel.view_config.mode,
                crate::data_view::DataViewMode::Json,
                "the JSON view cannot be left over unreadable text"
            );
            assert_eq!(
                panel.json_text_for_test(cx),
                "{ not json",
                "a refused switch keeps the typed text"
            );
        });
    });

    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

/// #769: a refresh is refused while the JSON view holds an edit, as it is for
/// a staged grid edit, and the typed text stays.
#[gpui::test]
fn unsent_json_text_refuses_a_refresh(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("server-one".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);

    let text = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let baseline = panel.json_text_for_test(cx);
            let text = baseline.replace("\"one\"", "\"one-edited\"");
            assert_ne!(text, baseline, "the fixture must change a value");
            panel.set_json_text_for_test(&text, window, cx);
            text
        })
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.request_refresh(window, cx));
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        0,
        "the refresh must not read the page under unsent JSON edits"
    );
    window.update(|_, app| {
        assert_eq!(
            panel.read(app).json_text_for_test(app),
            text,
            "the typed text survives the refused refresh"
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

/// #769: a page turn is refused while the JSON text cannot be read, as it is
/// for a staged grid edit, and the page and the typed text stay.
#[gpui::test]
fn invalid_json_text_refuses_a_page_change(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("server-one".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.set_json_text_for_test("{ not json", window, cx);
            panel.go_to_next_page(window, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        0,
        "the page turn must not read the next page under unreadable JSON"
    );
    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel
                .source
                .pagination()
                .map(|pagination| pagination.offset()),
            Some(0),
            "the page must not move"
        );
        assert_eq!(
            panel.json_text_for_test(app),
            "{ not json",
            "the typed text survives the refused page turn"
        );
    });
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

/// #769: Find and a filter change are refused while the JSON view holds an
/// edit, as they are for a staged grid edit, and neither the text nor the
/// filter changes.
#[gpui::test]
fn unsent_json_text_refuses_find_and_filter_changes(cx: &mut TestAppContext) {
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("server-one".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = json_collection_panel_in_empty_window(cx, connection.clone(), page);

    let text = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let baseline = panel.json_text_for_test(cx);
            let text = baseline.replace("\"one\"", "\"one-edited\"");
            assert_ne!(text, baseline, "the fixture must change a value");
            panel.set_json_text_for_test(&text, window, cx);
            text
        })
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.filter_bar.filter_input.update(cx, |input, cx| {
                input.set_value("{\"name\":\"one\"}", window, cx);
            });
            panel.find_documents(window, cx);
        });
    });
    window.run_until_parked();

    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        0,
        "Find must not read the page under unsent JSON edits"
    );
    window.update(|_, app| {
        assert_eq!(panel.read(app).json_text_for_test(app), text);
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.replace_filter_and_reload("", window, cx)
        });
    });
    window.run_until_parked();

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.filter_bar.filter_input.read(app).value().to_string(),
            "{\"name\":\"one\"}",
            "a refused filter change leaves the filter the page was loaded with"
        );
        assert_eq!(panel.json_text_for_test(app), text);
    });
    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        0
    );
    assert_eq!(
        last_toast_title(window),
        Some(crate::labels::grid_reload_blocked_by_pending_edits())
    );
}

/// #769: invalid JSON cannot be committed, so Revert is the way out. The
/// button and the toolbar entry are available, the toolbar key restores the
/// loaded text, Commit stays off, and switching and reloading work again.
#[gpui::test]
fn invalid_json_text_revert_is_available_and_restores_the_page(cx: &mut TestAppContext) {
    use crate::data_grid_panel::context_menu::toolbar::ToolbarAction;
    use crate::keyboard_test_support::{host_document, init_keyboard_runtime};
    use datatab_components::components::data_table::selection::CellCoord;

    init_keyboard_runtime(cx);

    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("server-one".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let collection = CollectionRef::new("db", "items");
    let rows = page.clone();

    let (host, window) = host_document(
        cx,
        move |window, cx| {
            cx.new(|cx| {
                let source = DataSource::Collection {
                    profile_id,
                    collection: collection.clone(),
                    pagination: Pagination::default(),
                    total_docs: None,
                };
                let mut panel = DataGridPanel::new_internal(source, app_state, vec![], window, cx);
                panel.apply_collection_result(
                    profile_id,
                    collection,
                    Pagination::default(),
                    None,
                    QueryResult::table(
                        vec![key_column("_id", true), key_column("name", false)],
                        rows,
                        None,
                        Duration::ZERO,
                    ),
                    cx,
                );
                panel.open_json_view_for_test(window, cx);
                panel
            })
        },
        |panel, cx| panel.active_context(cx),
        DataGridPanel::dispatch_command,
    );
    let panel = window.update(|_, cx| host.read(cx).document.clone());

    // The keyboard starts in the grid, as after a click on a cell.
    window.update(|window, cx| {
        let table = panel
            .read(cx)
            .grid_table
            .table_state
            .clone()
            .expect("the grid");
        table.update(cx, |table, cx| table.select_cell(CellCoord::new(0, 1), cx));
        let focus_handle = table.read(cx).focus_handle().clone();
        focus_handle.focus(window, cx);
    });
    window.run_until_parked();

    let baseline = window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let baseline = panel.json_text_for_test(cx);
            assert!(!baseline.is_empty(), "the JSON view opened with the page");
            panel.set_json_text_for_test("{ not json", window, cx);
            baseline
        })
    });

    let revert_label = datatab_i18n::t!("document.data.grid.edit_bar.revert");
    let capture = FrameCapture::observe(window);
    let frame = capture.frame(window);
    assert!(
        !collection_button_is_disabled(&frame, &revert_label),
        "Revert must be available for unreadable JSON"
    );
    assert!(
        commit_button_is_disabled(&frame),
        "Commit cannot send unreadable JSON"
    );

    window.update(|_, app| {
        let actions = panel.read(app).toolbar_actions(app);
        assert!(
            actions.contains(&ToolbarAction::RevertChanges),
            "the toolbar lists Revert for unreadable JSON"
        );
        assert!(
            !actions.contains(&ToolbarAction::SaveChanges),
            "the toolbar does not offer Commit for unreadable JSON"
        );
    });

    // The keyboard route to the toolbar entry is m, k, l, j…, Enter.
    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.focus_table(window, cx));
    });
    window.run_until_parked();
    run_toolbar_entry(&panel, ToolbarAction::RevertChanges, window);

    window.update(|_, app| {
        let panel = panel.read(app);
        assert_eq!(
            panel.json_text_for_test(app),
            baseline,
            "Revert restores the text the page was loaded with"
        );
        assert_eq!(
            panel.collection.json_draft.changed, 0,
            "the reverted text changes no document"
        );
        assert!(
            panel.collection.json_draft.error.is_none(),
            "the reverted text is readable again"
        );
    });

    let frame = capture.frame(window);
    assert!(
        collection_button_is_disabled(&frame, &revert_label),
        "Revert is off once the text matches the page"
    );
    assert!(
        commit_button_is_disabled(&frame),
        "Commit stays off with nothing to send"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| panel.request_refresh(window, cx));
    });
    window.run_until_parked();
    assert_eq!(
        *connection
            .browse_calls
            .lock()
            .expect("recorded browse calls"),
        1,
        "a reload runs once the invalid text is reverted"
    );

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.set_document_view_mode(crate::data_view::DataViewMode::Table, cx);
            assert_eq!(
                panel.view_config.mode,
                crate::data_view::DataViewMode::Table,
                "a view switch runs once the invalid text is reverted"
            );
        });
    });
}

/// #767: blocking row operations inside a nested value leaves Delete on the
/// page itself working, on the row it was pressed on.
#[gpui::test]
fn delete_on_the_page_removes_the_row_it_was_pressed_on(cx: &mut TestAppContext) {
    let page = vec![
        vec![Value::Int(1), Value::Text("one".to_string())],
        vec![Value::Int(2), Value::Text("two".to_string())],
    ];
    let connection = Arc::new(RecordingConnection::default());
    let (panel, window) = collection_panel_in_empty_window(cx, connection.clone(), page);

    window.update(|_, app| {
        panel.update(app, |panel, cx| {
            panel.handle_delete_row(1, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, cx| table.request_save_all(cx));
        });
    });
    window.run_until_parked();

    assert_eq!(
        connection.deletes.lock().expect("deletes").as_slice(),
        &[serde_json::json!({"_id": 2})]
    );
}

// =========================================================================
// #773: typed new-document numbers keep their BSON width
// =========================================================================

/// A page with one integer column, one all-decimal column, one column with no
/// loaded value and one mixing integers and floats.
fn typed_numbers_result() -> QueryResult {
    QueryResult::table(
        vec![
            key_column("_id", true),
            key_column("count", false),
            key_column("amount", false),
            key_column("nothing", false),
            key_column("mixed", false),
        ],
        vec![
            vec![
                Value::Int(1),
                Value::Int(2),
                Value::Decimal("1.50".into()),
                Value::Null,
                Value::Int(3),
            ],
            vec![
                Value::Int(2),
                Value::Int(4),
                Value::Decimal("2.25".into()),
                Value::Null,
                Value::Float(1.5),
            ],
        ],
        None,
        Duration::ZERO,
    )
}

fn panel_with_collection_result(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    result: QueryResult,
) -> (gpui::Entity<DataGridPanel>, Uuid) {
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel = build_panel_for_collection(cx, app_state, profile_id);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                collection,
                Pagination::default(),
                None,
                result,
                cx,
            );
        });
    });

    (panel, profile_id)
}

fn commit_new_row(
    cx: &mut TestAppContext,
    connection: Arc<RecordingConnection>,
    result: QueryResult,
    cells: Vec<CellValue>,
) -> Vec<JsonValue> {
    let (panel, profile_id) = panel_with_collection_result(cx, connection.clone(), result);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.edit_buffer_mut().add_pending_insert(cells);
            });
            panel.commit_insert_collection(profile_id, collection, 0, false, cx);
        });
    });
    cx.run_until_parked();

    connection.inserts.lock().expect("recorded inserts").clone()
}

#[gpui::test]
fn typed_new_numbers_use_extended_json_on_a_driver_that_reads_them(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });

    let inserts = commit_new_row(
        cx,
        connection,
        typed_numbers_result(),
        vec![
            CellValue::text("new-id"),
            CellValue::text("5"),
            CellValue::text("2.50"),
            CellValue::text("5"),
            CellValue::text("5"),
        ],
    );

    assert_eq!(
        inserts,
        vec![json!({
            "_id": "new-id",
            "count": {"$numberInt": "5"},
            "amount": {"$numberDecimal": "2.50"},
            "nothing": "5",
            "mixed": {"$numberInt": "5"},
        })],
        "a typed whole number is Int32, a typed decimal is Decimal128, and a \
         column with no loaded value keeps its text"
    );
}

#[gpui::test]
fn typed_new_numbers_keep_plain_json_without_the_flag(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });

    let inserts = commit_new_row(
        cx,
        connection,
        typed_numbers_result(),
        vec![
            CellValue::text("new-id"),
            CellValue::text("5"),
            CellValue::text("2.50"),
            CellValue::text("5"),
            CellValue::text("5"),
        ],
    );

    assert_eq!(
        inserts,
        vec![json!({
            "_id": "new-id",
            "count": 5,
            "amount": "2.50",
            "nothing": "5",
            "mixed": 5,
        })],
        "a driver without the flag receives exactly the JSON it did before"
    );
}

#[gpui::test]
fn typed_new_numbers_pick_int32_only_inside_its_range(cx: &mut TestAppContext) {
    for (text, expected) in [
        ("5", json!({"$numberInt": "5"})),
        ("3000000000", json!({"$numberLong": "3000000000"})),
        ("-2147483648", json!({"$numberInt": "-2147483648"})),
        ("2147483648", json!({"$numberLong": "2147483648"})),
    ] {
        let connection = Arc::new(RecordingConnection {
            document_capable: true,
            typed_insert_numbers: true,
            ..Default::default()
        });

        let inserts = commit_new_row(
            cx,
            connection,
            typed_numbers_result(),
            vec![
                CellValue::text("new-id"),
                CellValue::text(text),
                CellValue::text("1.50"),
                CellValue::text("1"),
                CellValue::text("1"),
            ],
        );

        assert_eq!(inserts.len(), 1);
        assert_eq!(inserts[0]["count"], expected, "{text} must keep its width");
    }
}

fn duplicate_numbers_result() -> QueryResult {
    QueryResult::table(
        vec![
            key_column("_id", true),
            key_column("count", false),
            key_column("amount", false),
        ],
        vec![vec![
            Value::Int(7),
            Value::Int(5),
            Value::Decimal("1.50".into()),
        ]],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn duplicate_row_keeps_int64_and_copies_a_decimal(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (panel, profile_id) =
        panel_with_collection_result(cx, connection.clone(), duplicate_numbers_result());

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["count"],
        json!(5),
        "a copied whole number keeps Int64"
    );
    assert_eq!(
        inserts[0]["amount"],
        json!({"$numberDecimal": "1.50"}),
        "a copied Decimal128 stays Decimal128"
    );
}

#[gpui::test]
fn duplicate_row_with_a_number_retyped_uses_int32(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (panel, profile_id) =
        panel_with_collection_result(cx, connection.clone(), duplicate_numbers_result());

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, _| {
                table.stage_cell_value(1, 1, CellValue::text("6"));
            });
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["count"],
        json!({"$numberInt": "6"}),
        "a retyped whole number is Int32"
    );
    assert_eq!(
        inserts[0]["amount"],
        json!({"$numberDecimal": "1.50"}),
        "the copied decimal stays Decimal128"
    );
}

#[gpui::test]
fn duplicate_row_copies_a_decimal_in_exponent_form(cx: &mut TestAppContext) {
    let result = QueryResult::table(
        vec![key_column("_id", true), key_column("amount", false)],
        vec![vec![Value::Int(7), Value::Decimal("1E-7".into())]],
        None,
        Duration::ZERO,
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (panel, profile_id) = panel_with_collection_result(cx, connection.clone(), result);

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["amount"],
        json!({"$numberDecimal": "1E-7"}),
        "a copied Decimal128 in exponent form is still sent as a decimal"
    );
}

fn duplicate_nested_decimal_result() -> QueryResult {
    QueryResult::table(
        vec![key_column("_id", true), key_column("nested", false)],
        vec![vec![
            Value::Int(7),
            Value::Document(
                [
                    ("price".to_string(), Value::Decimal("1.50".into())),
                    (
                        "items".to_string(),
                        Value::Array(vec![Value::Decimal("2.50".into()), Value::Int(5)]),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
        ]],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn duplicate_row_copies_nested_decimals_at_any_depth(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (panel, profile_id) =
        panel_with_collection_result(cx, connection.clone(), duplicate_nested_decimal_result());

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "items": [{"$numberDecimal": "2.50"}, 5],
        }),
        "a nested Decimal128 survives the copy and a nested integer keeps Int64"
    );
}

#[gpui::test]
fn duplicate_row_keeps_nested_decimals_as_strings_without_the_flag(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (panel, profile_id) =
        panel_with_collection_result(cx, connection.clone(), duplicate_nested_decimal_result());

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(
        inserts[0]["nested"],
        json!({"price": "1.50", "items": ["2.50", 5]}),
        "without the flag the copied decimal is the string it was before"
    );
}

fn add_document_json() -> &'static str {
    r#"{"_id": "new-id", "count": 5, "big": 3000000000,
        "nested": {"items": [5, {"deep": -2147483648}]},
        "long": {"$numberLong": "5"},
        "malformed": {"$numberInt": 5, "extra": 1},
        "at": {"$date": "2024-03-09T14:30:05.250Z"},
        "ref": {"$oid": "507f1f77bcf86cd799439011"}}"#
}

#[gpui::test]
fn add_document_writes_whole_numbers_as_int32_at_any_depth(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let (panel, window) = collection_panel_in_empty_window(cx, Arc::clone(&connection), page);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(DOC_INDEX_NEW, add_document_json(), window, cx);
        });
    });
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    let insert = &inserts[0];
    assert_eq!(insert["_id"], json!("new-id"));
    assert_eq!(insert["count"], json!({"$numberInt": "5"}));
    assert_eq!(insert["big"], json!(3000000000i64));
    assert_eq!(insert["nested"]["items"][0], json!({"$numberInt": "5"}));
    assert_eq!(
        insert["nested"]["items"][1]["deep"],
        json!({"$numberInt": "-2147483648"})
    );
    assert_eq!(insert["long"], json!({"$numberLong": "5"}));
    assert_eq!(
        insert["malformed"],
        json!({"$numberInt": 5, "extra": 1}),
        "a malformed typed-number object is stored as it was before"
    );
    assert_eq!(insert["at"], json!({"$date": "2024-03-09T14:30:05.250Z"}));
    assert_eq!(insert["ref"], json!({"$oid": "507f1f77bcf86cd799439011"}));
}

#[gpui::test]
fn add_document_keeps_plain_json_without_the_flag(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let (panel, window) = collection_panel_in_empty_window(cx, Arc::clone(&connection), page);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(DOC_INDEX_NEW, add_document_json(), window, cx);
        });
    });
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    let insert = &inserts[0];
    assert_eq!(insert["count"], json!(5));
    assert_eq!(insert["nested"]["items"][0], json!(5));
    assert_eq!(insert["nested"]["items"][1]["deep"], json!(-2147483648i64));
    assert_eq!(insert["long"], json!({"$numberLong": "5"}));
    assert_eq!(insert["at"], json!({"$date": "2024-03-09T14:30:05.250Z"}));
    assert_eq!(insert["ref"], json!({"$oid": "507f1f77bcf86cd799439011"}));
}

#[gpui::test]
fn tree_duplicate_prefill_keeps_decimals_at_any_depth(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();
    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("db", "items"),
                pagination: Pagination::default(),
                total_docs: None,
            };
            DataGridPanel::new_internal(source, app_state, vec![], window, cx)
        });
        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });
    let panel = panel_holder.borrow().clone().expect("panel");

    window.update(|_window, app| {
        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                duplicate_nested_decimal_result(),
                cx,
            );
            panel.set_document_view_mode(crate::data_view::DataViewMode::Document, cx);
        });
    });
    window.run_until_parked();

    let prefill = window.update(|_window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, true, cx);
            panel
                .pending
                .document_preview
                .as_ref()
                .expect("the duplicate opens the Add Document dialog")
                .document_json
                .clone()
        })
    });

    assert!(
        prefill.contains("\"$numberDecimal\": \"1.50\"")
            && prefill.contains("\"$numberDecimal\": \"2.50\""),
        "the pre-filled dialog text carries the nested decimals: {prefill}"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(DOC_INDEX_NEW, &prefill, window, cx);
        });
    });
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "items": [{"$numberDecimal": "2.50"}, {"$numberInt": "5"}],
        }),
        "the pre-filled dialog saves its decimals and its whole numbers typed"
    );
}

#[gpui::test]
fn an_untouched_duplicated_decimal_keeps_its_type_after_the_editor_closes(cx: &mut TestAppContext) {
    for mixed in [false, true] {
        let second_amount = if mixed {
            Value::Int(3)
        } else {
            Value::Decimal("2.5".into())
        };
        let result = QueryResult::table(
            vec![
                key_column("_id", true),
                key_column("amount", false),
                key_column("other", false),
            ],
            vec![
                vec![Value::Int(7), Value::Decimal("1E-7".into()), Value::Int(1)],
                vec![Value::Int(8), second_amount, Value::Float(1.5)],
            ],
            None,
            Duration::ZERO,
        );
        let connection = Arc::new(RecordingConnection {
            document_capable: true,
            typed_insert_numbers: true,
            ..Default::default()
        });
        let (panel, profile_id) = panel_with_collection_result(cx, connection.clone(), result);

        cx.update(|app| {
            panel.update(app, |panel, cx| {
                panel.handle_duplicate_row(0, false, cx);
                let table = panel.grid_table.table_state.clone().expect("the grid");
                table.update(cx, |table, _| {
                    table.stage_cell_value(1, 1, CellValue::text("1E-7"));
                });
                panel.commit_insert_collection(
                    profile_id,
                    CollectionRef::new("db", "items"),
                    0,
                    false,
                    cx,
                );
            });
        });
        cx.run_until_parked();

        let inserts = connection.inserts.lock().expect("recorded inserts");
        assert_eq!(inserts.len(), 1, "mixed={mixed}: the row must be sent");
        assert_eq!(
            inserts[0]["amount"],
            json!({"$numberDecimal": "1E-7"}),
            "mixed={mixed}: closing the editor unchanged must keep the decimal"
        );
    }
}

fn duplicate_non_finite_result() -> QueryResult {
    QueryResult::table(
        vec![key_column("_id", true), key_column("nested", false)],
        vec![vec![
            Value::Int(7),
            Value::Document(
                [
                    ("price".to_string(), Value::Decimal("1.50".into())),
                    ("ratio".to_string(), Value::Float(f64::NAN)),
                    ("limit".to_string(), Value::Float(f64::INFINITY)),
                ]
                .into_iter()
                .collect(),
            ),
        ]],
        None,
        Duration::ZERO,
    )
}

#[gpui::test]
fn duplicate_row_writes_a_non_finite_double_as_before(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (panel, profile_id) =
        panel_with_collection_result(cx, connection.clone(), duplicate_non_finite_result());

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, false, cx);
            panel.commit_insert_collection(
                profile_id,
                CollectionRef::new("db", "items"),
                0,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "ratio": null,
            "limit": null,
        }),
        "only the decimal is extended; the non-finite doubles stay as they were"
    );
}

#[gpui::test]
fn tree_duplicate_prefill_writes_a_non_finite_double_as_before(cx: &mut TestAppContext) {
    use datatab_components::modals::document_preview::DOC_INDEX_NEW;

    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let panel_holder = Rc::new(RefCell::new(None));
    let panel_handle = panel_holder.clone();
    let (_, window) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: CollectionRef::new("db", "items"),
                pagination: Pagination::default(),
                total_docs: None,
            };
            DataGridPanel::new_internal(source, app_state, vec![], window, cx)
        });
        panel_handle.replace(Some(panel.clone()));
        Root::new(panel, window, cx)
    });
    let panel = panel_holder.borrow().clone().expect("panel");

    window.update(|_window, app| {
        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                duplicate_non_finite_result(),
                cx,
            );
            panel.set_document_view_mode(crate::data_view::DataViewMode::Document, cx);
        });
    });
    window.run_until_parked();

    let prefill = window.update(|_window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_duplicate_row(0, true, cx);
            panel
                .pending
                .document_preview
                .as_ref()
                .expect("the duplicate opens the Add Document dialog")
                .document_json
                .clone()
        })
    });

    let prefill_json: JsonValue = serde_json::from_str(&prefill).expect("prefill JSON");
    assert_eq!(
        prefill_json["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "ratio": null,
            "limit": null,
        }),
        "the pre-filled text extends only the decimal"
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_document_preview_save(DOC_INDEX_NEW, &prefill, window, cx);
        });
    });
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "ratio": null,
            "limit": null,
        })
    );
}

// =========================================================================
// #791: copied values keep their BSON type
// =========================================================================

/// A duplicated row is a pending insert whose Decimal128 cell holds the
/// exact text of the source.
fn panel_with_a_duplicated_decimal_pending_row(
    cx: &mut TestAppContext,
) -> gpui::Entity<DataGridPanel> {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection);
    let panel = build_panel_for_collection(cx, app_state, profile_id);

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                CollectionRef::new("db", "items"),
                Pagination::default(),
                None,
                duplicate_numbers_result(),
                cx,
            );
            panel.handle_duplicate_row(0, false, cx);
        });
    });

    panel
}

/// Copy as Query of a pending row writes its copied Decimal128 as
/// `$numberDecimal`, in an insert and in an update.
#[gpui::test]
fn copy_as_query_writes_a_pending_rows_decimal_as_a_decimal(cx: &mut TestAppContext) {
    let panel = panel_with_a_duplicated_decimal_pending_row(cx);
    let collection = CollectionRef::new("db", "items");

    cx.update(|app| {
        panel.update(app, |panel, cx| {
            let Some(MutationRequest::DocumentInsert(insert)) =
                panel.build_document_mutation(1, &collection, ContextMenuAction::CopyAsInsert, cx)
            else {
                panic!("expected an insert for the pending row");
            };
            let doc = insert.documents.first().expect("one copied document");
            assert_eq!(
                doc["amount"],
                json!({"$numberDecimal": "1.50"}),
                "a pending row's copied Decimal128 stays a decimal"
            );

            let Some(MutationRequest::DocumentUpdate(update)) =
                panel.build_document_mutation(1, &collection, ContextMenuAction::CopyAsUpdate, cx)
            else {
                panic!("expected an update for the pending row");
            };
            assert_eq!(
                update.update["$set"]["amount"],
                json!({"$numberDecimal": "1.50"}),
                "a pending row's copied Decimal128 stays a decimal in an update"
            );
        });
    });
}

/// Saving a duplicated nested cell through the cell editor keeps it a nested
/// document rather than storing its JSON text as a string.
#[gpui::test]
fn saving_a_duplicated_nested_cell_in_the_editor_keeps_it_nested(cx: &mut TestAppContext) {
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        typed_insert_numbers: true,
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let collection = CollectionRef::new("db", "items");
    let window = cx.add_empty_window();

    let panel = window.update(|window, app| {
        let panel = app.new(|cx| {
            let source = DataSource::Collection {
                profile_id,
                collection: collection.clone(),
                pagination: Pagination::default(),
                total_docs: None,
            };
            DataGridPanel::new_internal(source, app_state, vec![], window, cx)
        });

        panel.update(app, |panel, cx| {
            panel.apply_collection_result(
                profile_id,
                collection.clone(),
                Pagination::default(),
                None,
                duplicate_nested_decimal_result(),
                cx,
            );
            panel.handle_duplicate_row(0, false, cx);
        });

        panel
    });

    let editor_value = window.update(|_window, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            let state = table.read(cx);
            state
                .edit_buffer()
                .get_pending_insert_by_idx(0)
                .and_then(|cells| cells.get(1))
                .expect("the duplicated nested cell")
                .edit_text()
        })
    });

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.handle_cell_editor_save(1, 1, &editor_value, window, cx);
            panel.commit_insert_collection(profile_id, collection.clone(), 0, false, cx);
        });
    });
    window.run_until_parked();

    let inserts = connection.inserts.lock().expect("recorded inserts");
    assert_eq!(inserts.len(), 1);
    assert_eq!(
        inserts[0]["nested"],
        json!({
            "price": {"$numberDecimal": "1.50"},
            "items": [{"$numberDecimal": "2.50"}, 5],
        }),
        "saving a copied nested cell keeps it a document, not its JSON text"
    );
}

/// The save key `ContextId::TextInput` binds to `Command::SaveQuery`:
/// `Modifiers::primary()` plus `s`, Cmd+S on macOS and Ctrl+S elsewhere.
#[cfg(target_os = "macos")]
const SAVE_KEY: &str = "cmd-s";
#[cfg(not(target_os = "macos"))]
const SAVE_KEY: &str = "ctrl-s";

/// #777: the key does what the Commit button does when the button is off:
/// unreadable JSON and text with nothing changed send nothing and report
/// nothing.
#[gpui::test]
fn ctrl_s_in_the_json_view_editor_does_nothing_when_commit_is_disabled(cx: &mut TestAppContext) {
    use crate::keyboard_test_support::{host_document, init_keyboard_runtime};

    init_keyboard_runtime(cx);

    let loaded = Value::Document(
        [
            ("_id".to_string(), Value::Int(1)),
            ("name".to_string(), Value::Text("one".to_string())),
        ]
        .into_iter()
        .collect(),
    );
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(loaded),
        ..Default::default()
    });
    let (app_state, profile_id) = register_stub_connection(cx, connection.clone());
    let collection = CollectionRef::new("db", "items");

    let (host, window) = host_document(
        cx,
        move |window, cx| {
            cx.new(|cx| {
                let source = DataSource::Collection {
                    profile_id,
                    collection: collection.clone(),
                    pagination: Pagination::default(),
                    total_docs: None,
                };
                let mut panel = DataGridPanel::new_internal(source, app_state, vec![], window, cx);
                panel.apply_collection_result(
                    profile_id,
                    collection,
                    Pagination::default(),
                    None,
                    QueryResult::table(
                        vec![key_column("_id", true), key_column("name", false)],
                        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
                        None,
                        Duration::ZERO,
                    ),
                    cx,
                );
                panel.open_json_view_for_test(window, cx);
                panel
            })
        },
        |panel, cx| panel.active_context(cx),
        DataGridPanel::dispatch_command,
    );
    let panel = window.update(|_, cx| host.read(cx).document.clone());

    window.update(|window, _| window.activate_window());

    let focus_json_editor = |window: &mut VisualTestContext| {
        window.update(|window, app| {
            panel.update(app, |panel, cx| {
                use gpui::Focusable as _;

                let editor = panel.collection.json_editor.clone();
                editor.read(cx).focus_handle(cx).focus(window, cx);
            });
        });
        window.run_until_parked();
    };

    focus_json_editor(window);

    // Nothing changed: the button is off and the key sends nothing.
    window.simulate_keystrokes(SAVE_KEY);
    window.run_until_parked();
    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        0,
        "a save with nothing changed sends nothing"
    );
    assert!(last_toast_title(window).is_none(), "and reports nothing");

    // Unreadable JSON: the button is off, so the key sends and reports
    // nothing either.
    let baseline = window.update(|_, app| panel.read(app).json_text_for_test(app));
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            panel.set_json_text_for_test("{ not json", window, cx);
        });
    });
    window.run_until_parked();
    window.simulate_keystrokes(SAVE_KEY);
    window.run_until_parked();

    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        0,
        "unreadable JSON is never sent"
    );
    assert_eq!(
        *connection.patch_calls.lock().expect("recorded patch calls"),
        0,
        "and never patched either"
    );
    assert!(
        last_toast_title(window).is_none(),
        "the key reports nothing, as the disabled button does"
    );

    // A running save disables the button, and the key takes no second write.
    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let text = baseline.replace("\"one\"", "\"one-edited\"");
            panel.set_json_text_for_test(&text, window, cx);
            panel
                .grid_table
                .table_state
                .clone()
                .expect("the grid")
                .update(cx, |table, _| table.set_editing_suspended(true));
        });
    });
    window.run_until_parked();
    window.simulate_keystrokes(SAVE_KEY);
    window.run_until_parked();
    assert_eq!(
        *connection
            .replace_calls
            .lock()
            .expect("recorded replace calls"),
        0,
        "a running save takes no second write"
    );
}

/// #790: Commit with a new row's cell editor still open must save the value
/// typed into it. A mouse press does not move focus, so the editor is still
/// open when the button runs; the save has to end it the way Enter does.
#[gpui::test]
fn commit_saves_the_value_still_open_in_a_new_rows_editor(cx: &mut TestAppContext) {
    use datatab_components::components::data_table::selection::CellCoord;

    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        ..Default::default()
    });
    let (panel, window) = rendered_collection_panel(
        cx,
        connection.clone(),
        vec![vec![Value::Int(1), Value::Text("one".to_string())]],
    );

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, cx| {
                table
                    .edit_buffer_mut()
                    .add_pending_insert(vec![CellValue::int(10), CellValue::text("")]);
                assert!(
                    table.start_editing(CellCoord::new(1, 1), window, cx),
                    "the new row's name cell takes an editor"
                );
                let input = table.cell_input().cloned().expect("the inline editor");
                input.update(cx, |input, cx| {
                    input.set_value("typed".to_string(), window, cx)
                });
            });
        });
    });
    window.run_until_parked();

    let commit = window
        .debug_bounds("collection-commit")
        .expect("the Commit button is drawn");
    window.simulate_click(commit.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert_eq!(
        connection
            .inserts
            .lock()
            .expect("recorded inserts")
            .as_slice(),
        &[json!({"_id": 10, "name": "typed"})],
        "Commit must save the value typed into the new row"
    );
}

/// #790: Commit with a saved document's cell editor still open must save the
/// value typed into it. Nothing else is pending, so the button itself has to
/// see the open editor as the work it saves.
#[gpui::test]
fn commit_saves_the_value_still_open_in_a_saved_documents_editor(cx: &mut TestAppContext) {
    use datatab_components::components::data_table::selection::CellCoord;

    let page = vec![vec![Value::Int(1), Value::Text("one".to_string())]];
    let connection = Arc::new(RecordingConnection {
        document_capable: true,
        loaded_document: Some(Value::Document(
            [
                ("_id".to_string(), Value::Int(1)),
                ("name".to_string(), Value::Text("one".to_string())),
            ]
            .into_iter()
            .collect(),
        )),
        reloaded: Some(QueryResult::table(
            vec![key_column("_id", true), key_column("name", false)],
            vec![vec![Value::Int(1), Value::Text("typed".to_string())]],
            None,
            Duration::ZERO,
        )),
        ..Default::default()
    });
    let (panel, window) = rendered_collection_panel(cx, connection.clone(), page);

    window.update(|window, app| {
        panel.update(app, |panel, cx| {
            let table = panel.grid_table.table_state.clone().expect("the grid");
            table.update(cx, |table, cx| {
                assert!(
                    table.start_editing(CellCoord::new(0, 1), window, cx),
                    "the saved document's name cell takes an editor"
                );
                let input = table.cell_input().cloned().expect("the inline editor");
                input.update(cx, |input, cx| {
                    input.set_value("typed".to_string(), window, cx)
                });
            });
        });
    });
    window.run_until_parked();

    let commit = window
        .debug_bounds("collection-commit")
        .expect("the Commit button is drawn");
    window.simulate_click(commit.center(), gpui::Modifiers::none());
    window.run_until_parked();

    assert_eq!(
        *connection.patch_sets.lock().expect("recorded patch sets"),
        vec![vec![(
            vec!["name".to_string()],
            Value::Text("typed".to_string())
        )]],
        "Commit must save the value typed over the saved document"
    );
}
