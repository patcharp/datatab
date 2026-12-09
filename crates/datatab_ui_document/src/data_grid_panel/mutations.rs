use super::utils::{document_row_filter, value_to_json};
use super::*;
use super::{
    DataGridEvent, DataGridPanel, DataSource, PendingBatchRemaining, PendingDeleteConfirm,
    PendingToast,
};
use datatab_components::components::data_table::model::CellValue;
use datatab_components::components::document_tree::NodeId;
use datatab_core::{
    CollectionRef, ColumnAssignment, DocumentFeatures, DocumentUpdate, Pagination, QueryResult,
    RowDelete, RowIdentity, RowInsert, RowPatch, RowState, TableRef, TaskKind, Value,
    coerce_edited_value, field_path_to_dotted, field_paths_overlap, value_at_path,
};
use datatab_ui_base::AsyncUpdateResultExt;
use datatab_ui_base::toast::{Toast, copy_action, now_hms};
use datatab_ui_base::user_error::{ErrorKind, UserFacingError, report_error, report_error_async};
use gpui::*;
use std::collections::BTreeMap;
use uuid::Uuid;

fn parse_inline_document_value(input: &str) -> serde_json::Value {
    let trimmed = input.trim();

    if trimmed.eq_ignore_ascii_case("null") {
        return serde_json::Value::Null;
    }

    if trimmed.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }

    if trimmed.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }

    if (trimmed.starts_with('{') || trimmed.starts_with('[') || trimmed.starts_with('"'))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        return value;
    }

    if let Ok(value) = trimmed.parse::<i64>() {
        return serde_json::json!(value);
    }

    if let Ok(value) = trimmed.parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(value)
    {
        return serde_json::Value::Number(number);
    }

    serde_json::Value::String(input.to_string())
}

fn is_object_id_hex(text: &str) -> bool {
    text.len() == 24 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// JSON for a cell typed into a new row on a driver that reads extended JSON
/// numbers: a whole number becomes `$numberInt` when it fits in i32 and
/// `$numberLong` otherwise, and a decimal becomes `$numberDecimal`. Every
/// other driver gets the plain JSON it always did.
fn typed_insert_cell_json(value: &Value, typed_numbers: bool) -> serde_json::Value {
    if typed_numbers {
        if let Value::Int(integer) = value {
            return if i32::try_from(*integer).is_ok() {
                serde_json::json!({"$numberInt": integer.to_string()})
            } else {
                serde_json::json!({"$numberLong": integer.to_string()})
            };
        }

        if let Value::Decimal(decimal) = value {
            return serde_json::json!({"$numberDecimal": decimal});
        }
    }

    value_to_json(value)
}

/// Rewrites the whole numbers of a document typed into Add Document as
/// `$numberInt` when they fit in i32, at any depth; larger whole numbers stay
/// plain JSON and are stored as Int64. A document that carries an explicit
/// extended JSON number key is left exactly as typed, so a malformed one is
/// stored as it was before.
pub(super) fn typed_insert_document_json(
    document: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    document
        .into_iter()
        .map(|(key, value)| (key, typed_insert_document_value(value)))
        .collect()
}

fn typed_insert_document_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(integer) if i32::try_from(integer).is_ok() => {
                serde_json::json!({"$numberInt": integer.to_string()})
            }
            _ => serde_json::Value::Number(number),
        },
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(typed_insert_document_value).collect())
        }
        serde_json::Value::Object(fields) => {
            let has_typed_number_key = fields.keys().any(|key| {
                matches!(
                    key.as_str(),
                    "$numberInt" | "$numberLong" | "$numberDecimal"
                )
            });

            if has_typed_number_key {
                serde_json::Value::Object(fields)
            } else {
                serde_json::Value::Object(typed_insert_document_json(fields))
            }
        }
        other => other,
    }
}

pub(super) fn document_cell_value(
    field: &str,
    cell: &CellValue,
    original: Option<&CellValue>,
) -> Value {
    match cell.to_value() {
        Value::Text(text)
            if field != "_id"
                && (cell.has_object_id_origin()
                    || original.is_some_and(CellValue::has_object_id_origin))
                && is_object_id_hex(&text) =>
        {
            Value::ObjectId(text)
        }
        value => value,
    }
}

fn json_to_inline_value(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(boolean) => Value::Bool(*boolean),
        serde_json::Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Value::Int(integer)
            } else if let Some(float) = number.as_f64() {
                Value::Float(float)
            } else {
                Value::Text(number.to_string())
            }
        }
        serde_json::Value::String(text) => Value::Text(text.clone()),
        serde_json::Value::Array(items) => {
            Value::Array(items.iter().map(json_to_inline_value).collect())
        }
        serde_json::Value::Object(object) => {
            if object.len() == 1
                && let Some(serde_json::Value::String(object_id)) = object.get("$oid")
            {
                return Value::ObjectId(object_id.clone());
            }

            let fields: BTreeMap<String, Value> = object
                .iter()
                .map(|(key, val)| (key.clone(), json_to_inline_value(val)))
                .collect();
            Value::Document(fields)
        }
    }
}

/// Writes `value` at a full field `path` of a document being built, creating
/// the objects along the path. Every segment is one field name, so a segment
/// that holds a dot stays one key.
pub(super) fn insert_document_field(
    document: &mut serde_json::Map<String, serde_json::Value>,
    path: &[String],
    value: serde_json::Value,
) {
    let Some((field, parents)) = path.split_last() else {
        return;
    };

    let mut cursor = document;
    for segment in parents {
        let entry = cursor
            .entry(segment.clone())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let serde_json::Value::Object(next) = entry else {
            // The caller refuses a row whose field paths overlap before it
            // builds the document.
            debug_assert!(false, "insert field paths were checked for overlap");
            return;
        };
        cursor = next;
    }

    cursor.insert(field.clone(), value);
}

/// The already written field whose path overlaps `path`. Returns the deeper
/// path, whose typed value would be replaced.
pub(super) fn overlapping_written_field<'a>(
    written_paths: &'a [Vec<String>],
    path: &'a [String],
) -> Option<&'a [String]> {
    written_paths.iter().find_map(|written| {
        if !field_paths_overlap(written, path) {
            return None;
        }

        Some(if written.len() > path.len() {
            written.as_slice()
        } else {
            path
        })
    })
}

fn set_value_at_path(current: &mut Value, path: &[String], new_value: Value) -> bool {
    if path.is_empty() {
        *current = new_value;
        return true;
    }

    let mut cursor = current;

    for (idx, segment) in path.iter().enumerate() {
        let is_last = idx + 1 == path.len();

        if is_last {
            // The Array arm indexes items[item_idx] after the
            // item_idx >= items.len() early return, so the bound is
            // enforced inside the arm.
            #[expect(
                clippy::indexing_slicing,
                reason = "the Array arm indexes items[item_idx] only after item_idx >= items.len() returned false"
            )]
            match cursor {
                Value::Document(fields) => {
                    fields.insert(segment.clone(), new_value);
                    return true;
                }
                Value::Array(items) => {
                    let Ok(item_idx) = segment.parse::<usize>() else {
                        return false;
                    };

                    if item_idx >= items.len() {
                        return false;
                    }

                    items[item_idx] = new_value;
                    return true;
                }
                _ => return false,
            }
        }

        cursor = match cursor {
            Value::Document(fields) => {
                let Some(next) = fields.get_mut(segment) else {
                    return false;
                };
                next
            }
            Value::Array(items) => {
                let Ok(item_idx) = segment.parse::<usize>() else {
                    return false;
                };

                let Some(next) = items.get_mut(item_idx) else {
                    return false;
                };

                next
            }
            _ => return false,
        };
    }

    false
}

impl DataGridPanel {
    // === Row Editing ===

    pub(super) fn queue_refresh_after_mutation_success(
        &mut self,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        if batch_owned {
            self.batch_op_in_flight = false;

            if self.pending_batch_remaining.is_some() {
                self.process_next_batch_op(cx);
                return;
            }

            self.finish_close_after_apply(cx);
        }

        self.queue_reload_after_mutation(cx);
    }

    /// Queue the reload that shows a landed mutation. Edits still staged on
    /// other rows are carried over to the reloaded rows by primary key.
    /// Without a primary key they could only be dropped, so the reload is
    /// refused with the same warning as a user refresh instead. Returns
    /// whether the reload was queued.
    pub(super) fn queue_reload_after_mutation(&mut self, cx: &mut Context<Self>) -> bool {
        // The save is over once its reload is queued, so a later failure must
        // not mistake this save's landed writes for its own.
        self.batch_landed_write = false;

        if self.pending_edits_lack_row_identity(cx) && self.reload_blocked_by_pending_edits(cx) {
            return false;
        }

        self.pending.refresh = true;
        self.pending.refresh_keeps_edits = true;
        // The reload shows the write, so its count is asked for again even
        // under the filter the header already counted (#689).
        self.collection.recount_after_reload = true;
        true
    }

    fn apply_inline_value_to_result(&mut self, node_id: &NodeId, new_value: &Value) {
        let Some(doc_index) = node_id.doc_index() else {
            return;
        };

        let Some(row) = self.result.rows.get_mut(doc_index) else {
            return;
        };

        let mut updated = false;

        // doc_index() returned Some, so node_id.path has at least one element
        // and [1..] is in range; the [1] index below is covered by the
        // path.len() == 2 check.
        #[expect(
            clippy::indexing_slicing,
            reason = "doc_index() returned Some, so node_id.path has a leading element and [1..] is in range"
        )]
        if let Some(doc_col_idx) = self
            .result
            .columns
            .iter()
            .position(|c| c.name == "_document")
            && let Some(doc_cell) = row.get_mut(doc_col_idx)
        {
            updated |= set_value_at_path(doc_cell, &node_id.path[1..], new_value.clone());
        }

        if node_id.path.len() == 2 {
            #[expect(
                clippy::indexing_slicing,
                reason = "path.len() == 2 is checked by the enclosing if, so index 1 exists"
            )]
            let field_name = &node_id.path[1];
            if let Some(col_idx) = self
                .result
                .columns
                .iter()
                .position(|c| c.name == *field_name)
                && let Some(cell) = row.get_mut(col_idx)
            {
                *cell = new_value.clone();
                updated = true;
            }
        }

        if !updated {
            log::warn!(
                "[SAVE] Could not update cached row for path: {:?}",
                node_id.path
            );
        }
    }

    pub(super) fn handle_document_tree_inline_edit(
        &mut self,
        node_id: &NodeId,
        new_value: &str,
        cx: &mut Context<Self>,
    ) {
        let DataSource::Collection {
            profile_id,
            collection,
            ..
        } = &self.source
        else {
            return;
        };

        let Some(doc_index) = node_id.doc_index() else {
            return;
        };

        let Some((_, path)) = node_id.path.split_first() else {
            return;
        };
        if path.is_empty() {
            return;
        }

        let Some(row) = self.result.rows.get(doc_index) else {
            return;
        };

        let Some(filter) = document_row_filter(&self.result.columns, row, None) else {
            report_document_identity_error(cx);
            return;
        };

        let original = self
            .document_view
            .document_tree_state
            .as_ref()
            .and_then(|tree_state| tree_state.read(cx).get_raw_document(doc_index))
            .and_then(|document| value_at_path(document, path));
        let parsed_json = if path != ["_id"] && is_object_id_hex(new_value) {
            match original {
                Some(Value::ObjectId(_)) => serde_json::json!({"$oid": new_value}),
                None | Some(Value::Text(_) | Value::Null) => serde_json::json!(new_value),
                _ => parse_inline_document_value(new_value),
            }
        } else {
            parse_inline_document_value(new_value)
        };
        let field_path = path.join(".");
        let inline_value = json_to_inline_value(&parsed_json);
        let node_id = node_id.clone();

        let mut set_fields = serde_json::Map::new();
        set_fields.insert(field_path, parsed_json);

        let update_doc = serde_json::json!({"$set": set_fields});
        let update = DocumentUpdate::new(collection.name.clone(), filter, update_doc)
            .with_database(collection.database.clone());

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_update_document_field_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let profile_id = *profile_id;

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .map(|c| c.connection.clone())
            });

            let Some(conn) = conn else {
                log::error!("[SAVE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        panel.abandon_close_apply_independent(cx);
                    });
                });
                return;
            };

            let result: Result<datatab_core::CrudResult, datatab_core::DbError> = cx
                .background_executor()
                .spawn(async move { conn.update_document(&update) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match result {
                        Ok(mut crud_result) => {
                            crate::result_warnings::handoff_crud_returning_result(
                                &mut crud_result,
                                |warning| report_error(warning, cx),
                            );
                            panel.runner.complete_mutation(task_id, cx);
                            panel.apply_inline_value_to_result(&node_id, &inline_value);

                            if let Some(tree_state) =
                                panel.document_view.document_tree_state.clone()
                            {
                                tree_state.update(cx, |state, cx| {
                                    state.apply_inline_edit_value(
                                        &node_id,
                                        inline_value.clone(),
                                        cx,
                                    );
                                });
                            }

                            panel.pending.toast = Some(PendingToast {
                                message: datatab_i18n::t!(
                                    "document.data.mutation.toast.document_updated"
                                ),
                                is_error: false,
                            });
                        }
                        Err(error) => {
                            panel.runner.fail_mutation(task_id, error.to_string(), cx);
                            report_error(
                                UserFacingError::new(
                                    ErrorKind::Driver,
                                    datatab_i18n::t!(
                                        "document.data.mutation.error.update_document_failed",
                                        error = error
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn handle_save_row(
        &mut self,
        row_idx: usize,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let changes = {
            let state = table_state.read(cx);

            // The save that suspended editing must still write its rows.
            if !state.is_editable_ignoring_suspension() {
                return;
            }

            let row_changes = state.edit_buffer().row_changes(row_idx);
            if row_changes.is_empty() {
                return;
            }

            row_changes
                .into_iter()
                .map(|(idx, cell)| (idx, cell.clone()))
                .collect::<Vec<_>>()
        };

        let changes_ref: Vec<(
            usize,
            &datatab_components::components::data_table::model::CellValue,
        )> = changes.iter().map(|(idx, cell)| (*idx, cell)).collect();

        match &self.source {
            DataSource::Table {
                profile_id,
                database,
                table,
                ..
            } => {
                self.save_table_row(
                    *profile_id,
                    database.clone(),
                    table.clone(),
                    row_idx,
                    &changes_ref,
                    batch_owned,
                    cx,
                );
            }
            DataSource::Collection {
                profile_id,
                collection,
                ..
            } => {
                self.save_document(
                    *profile_id,
                    collection.clone(),
                    row_idx,
                    &changes_ref,
                    batch_owned,
                    cx,
                );
            }
            DataSource::QueryResult { .. } => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_table_row(
        &mut self,
        profile_id: Uuid,
        database: Option<String>,
        table_ref: TableRef,
        row_idx: usize,
        changes: &[(
            usize,
            &datatab_components::components::data_table::model::CellValue,
        )],
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let state = table_state.read(cx);
        let pk_indices = state.pk_columns();
        let model = state.model();

        let mut pk_columns = Vec::with_capacity(pk_indices.len());
        let mut pk_values = Vec::with_capacity(pk_indices.len());

        for &col_idx in pk_indices {
            if let Some(col_spec) = model.columns.get(col_idx) {
                pk_columns.push(col_spec.title.to_string());
            }
            if let Some(cell) = model.cell(row_idx, col_idx) {
                pk_values.push(cell.to_value());
            }
        }

        if pk_values
            .iter()
            .any(|value| matches!(value, Value::Unsupported(_)))
        {
            let message = datatab_i18n::t!("document.data.mutation.error.save_row_unsupported_pk");

            table_state.update(cx, |state, cx| {
                state
                    .edit_buffer_mut()
                    .set_row_state(row_idx, RowState::Error(message.clone()));
                cx.notify();
            });

            if batch_owned {
                self.abandon_row_step_failure(cx);
            }
            report_error(UserFacingError::new(ErrorKind::Driver, message), cx);
            return;
        }

        if pk_columns.len() != pk_indices.len() || pk_values.len() != pk_indices.len() {
            if batch_owned {
                self.abandon_row_step_failure(cx);
            }
            report_error(
                UserFacingError::new(
                    ErrorKind::User,
                    datatab_i18n::t!("document.data.mutation.error.save_row_identity_failed"),
                ),
                cx,
            );
            return;
        }

        let identity = RowIdentity::new(pk_columns, pk_values);

        let change_values: Vec<ColumnAssignment> = changes
            .iter()
            .filter_map(|&(col_idx, cell_value)| {
                model.columns.get(col_idx).map(|col| ColumnAssignment {
                    name: col.title.to_string(),
                    value: cell_value.to_value(),
                    type_name: Some(col.type_name.to_string()),
                })
            })
            .collect();

        if change_values
            .iter()
            .any(|a| matches!(a.value, Value::Unsupported(_)))
        {
            let message =
                datatab_i18n::t!("document.data.mutation.error.save_row_unsupported_values");

            table_state.update(cx, |state, cx| {
                state
                    .edit_buffer_mut()
                    .set_row_state(row_idx, RowState::Error(message.clone()));
                cx.notify();
            });

            if batch_owned {
                self.abandon_row_step_failure(cx);
            }
            report_error(UserFacingError::new(ErrorKind::Driver, message), cx);
            return;
        }

        let patch = RowPatch::with_typed_changes(
            identity,
            table_ref.name.clone(),
            table_ref.schema.clone(),
            change_values,
        );

        let table_state_for_update = table_state.clone();
        table_state_for_update.update(cx, |state, cx| {
            state
                .edit_buffer_mut()
                .set_row_state(row_idx, RowState::Saving);
            cx.notify();
        });

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_save_row_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .and_then(|connected| {
                        connected
                            .resolve_connection_for_execution(database.as_deref())
                            .ok()
                    })
            });

            let Some(conn) = conn else {
                log::error!("[SAVE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        if batch_owned {
                            panel.abandon_row_step_failure(cx);
                        }
                    });
                });
                return;
            };

            let result: Result<datatab_core::CrudResult, datatab_core::DbError> = cx
                .background_executor()
                .spawn(async move { conn.update_row(&patch) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match &result {
                        Ok(_) => panel.runner.complete_mutation(task_id, cx),
                        Err(e) => panel.runner.fail_mutation(task_id, e.to_string(), cx),
                    }
                    panel.handle_save_result(row_idx, result, batch_owned, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn save_document(
        &mut self,
        profile_id: Uuid,
        collection: CollectionRef,
        row_idx: usize,
        changes: &[(
            usize,
            &datatab_components::components::data_table::model::CellValue,
        )],
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let state = table_state.read(cx);
        let model = state.model();

        let filter =
            self.result.rows.get(row_idx).and_then(|row| {
                document_row_filter(&self.result.columns, row, Some((model, row_idx)))
            });
        let Some(filter) = filter else {
            if batch_owned {
                self.abandon_row_step_failure(cx);
            }
            report_document_identity_error(cx);
            return;
        };

        // Build $set update from changes
        let mut set_fields = serde_json::Map::new();
        for &(col_idx, cell_value) in changes {
            if let Some(col) = model.columns.get(col_idx) {
                let value =
                    document_cell_value(&col.title, cell_value, model.cell(row_idx, col_idx));
                set_fields.insert(col.title.to_string(), value_to_json(&value));
            }
        }

        let update_doc = serde_json::json!({"$set": set_fields});

        let update = DocumentUpdate::new(collection.name.clone(), filter, update_doc)
            .with_database(collection.database.clone());

        let table_state_for_update = table_state.clone();
        table_state_for_update.update(cx, |state, cx| {
            state
                .edit_buffer_mut()
                .set_row_state(row_idx, RowState::Saving);
            cx.notify();
        });

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_save_document_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .map(|c| c.connection.clone())
            });

            let Some(conn) = conn else {
                log::error!("[SAVE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        if batch_owned {
                            panel.abandon_row_step_failure(cx);
                        }

                        if let Some(table_state) = &panel.grid_table.table_state {
                            table_state.update(cx, |state, cx| {
                                state.edit_buffer_mut().set_row_state(
                                    row_idx,
                                    RowState::Error("No connection".to_string()),
                                );
                                cx.notify();
                            });
                        }
                    });
                });
                return;
            };

            let result: Result<datatab_core::CrudResult, datatab_core::DbError> = cx
                .background_executor()
                .spawn(async move { conn.update_document(&update) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match &result {
                        Ok(_) => panel.runner.complete_mutation(task_id, cx),
                        Err(e) => panel.runner.fail_mutation(task_id, e.to_string(), cx),
                    }
                    panel.handle_save_result(row_idx, result, batch_owned, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn handle_save_result(
        &mut self,
        row_idx: usize,
        result: Result<datatab_core::CrudResult, datatab_core::DbError>,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        if batch_owned {
            self.batch_op_in_flight = false;
        }

        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        match result {
            Ok(mut crud_result) => {
                crate::result_warnings::handoff_crud_returning_result(
                    &mut crud_result,
                    |warning| report_error(warning, cx),
                );

                let grid_columns: Vec<String> = self
                    .result
                    .columns
                    .iter()
                    .map(|column| column.name.clone())
                    .collect();
                let table_columns: Option<Vec<String>> =
                    self.table_views.profile.as_ref().map(|profile| {
                        profile
                            .columns
                            .iter()
                            .map(|column| column.name.to_string())
                            .collect()
                    });
                let returned_row = crud_result.returning_row.as_deref().and_then(|row| {
                    super::table_views::returned_row_for_grid(
                        row,
                        &grid_columns,
                        table_columns.as_deref(),
                    )
                });

                table_state.update(cx, |state, cx| {
                    match returned_row {
                        Some(returned_row) => state.apply_returning_row(row_idx, &returned_row),
                        None if crud_result.returning_row.is_some() => {
                            state.keep_row_edits(row_idx)
                        }
                        None => {}
                    }
                    state.edit_buffer_mut().clear_row(row_idx);
                    cx.notify();
                });
                if batch_owned {
                    // A later step that fails must reload the page to show the
                    // row that just landed, for a SQL table and a collection
                    // alike.
                    self.batch_landed_write = true;
                }
                self.pending.toast = Some(PendingToast {
                    message: datatab_i18n::t!("document.data.mutation.toast.saved"),
                    is_error: false,
                });
            }
            Err(e) => {
                table_state.update(cx, |state, cx| {
                    state
                        .edit_buffer_mut()
                        .set_row_state(row_idx, RowState::Error(e.to_string()));
                    cx.notify();
                });
                if batch_owned {
                    self.abandon_row_step_failure(cx);
                }
                report_error(
                    UserFacingError::new(
                        ErrorKind::Driver,
                        datatab_i18n::t!("document.data.mutation.error.save_failed", error = e),
                    ),
                    cx,
                );
            }
        }

        // Chain the next batch operation. An independent save (the value
        // panel's Save, the toolbar's Save Row) must not advance or finish a
        // batch it is not part of.
        if batch_owned {
            if self.pending_batch_remaining.is_some() {
                self.process_next_batch_op(cx);
            } else {
                // The row that just landed was the batch's last one.
                self.finish_close_after_apply(cx);
            }
        }

        cx.notify();
    }

    pub(super) fn handle_commit_insert(
        &mut self,
        insert_idx: usize,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        match &self.source {
            DataSource::Collection {
                profile_id,
                collection,
                ..
            } => {
                self.commit_insert_collection(
                    *profile_id,
                    collection.clone(),
                    insert_idx,
                    batch_owned,
                    cx,
                );
            }
            DataSource::Table {
                profile_id,
                database,
                table,
                ..
            } => {
                self.commit_insert_table(
                    *profile_id,
                    database.clone(),
                    table.clone(),
                    insert_idx,
                    batch_owned,
                    cx,
                );
            }
            DataSource::QueryResult { .. } => {}
        }
    }

    /// Whether the connection reads the extended JSON number objects on
    /// insert, so a typed whole number or decimal keeps its BSON type.
    pub(super) fn reads_typed_insert_numbers(&self, cx: &App) -> bool {
        let DataSource::Collection { profile_id, .. } = &self.source else {
            return false;
        };

        self.app_state
            .read(cx)
            .connections()
            .get(profile_id)
            .is_some_and(|connected| {
                connected
                    .connection
                    .document_features()
                    .contains(DocumentFeatures::TYPED_INSERT_NUMBERS)
            })
    }

    /// Types the text of a new row's cell as an edit of a cell in the same
    /// column would, judged by the values loaded in that column: booleans,
    /// whole numbers or doubles, or numbers of both kinds (typed like an edit
    /// of an empty cell). On a driver that reads typed insert numbers, a
    /// column whose loaded values are all decimals types the text as a decimal
    /// too. Any other column, and `_id`, keeps the text.
    fn typed_new_cell(
        &self,
        path: &[String],
        text: String,
        typed_numbers: bool,
    ) -> Result<Value, String> {
        if matches!(path, [field] if field == "_id") {
            return Ok(Value::Text(text));
        }

        let loaded: Vec<&Value> = self
            .collection
            .documents
            .iter()
            .filter_map(|document| value_at_path(document, path))
            .filter(|value| !matches!(value, Value::Null))
            .collect();
        let Some(&first) = loaded.first() else {
            return Ok(Value::Text(text));
        };
        let all = |is_kind: fn(&Value) -> bool| loaded.iter().all(|value| is_kind(value));

        if all(|value| matches!(value, Value::Bool(_)))
            || all(|value| matches!(value, Value::Int(_)))
            || all(|value| matches!(value, Value::Float(_)))
            || (typed_numbers && all(|value| matches!(value, Value::Decimal(_))))
        {
            coerce_edited_value(Some(first), &text)
        } else if all(|value| matches!(value, Value::Int(_) | Value::Float(_))) {
            coerce_edited_value(None, &text)
        } else {
            Ok(Value::Text(text))
        }
    }

    pub(super) fn commit_insert_collection(
        &mut self,
        profile_id: Uuid,
        collection: CollectionRef,
        insert_idx: usize,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let insert_data = {
            let state = table_state.read(cx);
            state
                .edit_buffer()
                .get_pending_insert_by_idx(insert_idx)
                .map(|cells| cells.to_vec())
        };

        let Some(cells) = insert_data else {
            return;
        };

        let mut doc = serde_json::Map::new();
        let mut written_paths: Vec<Vec<String>> = Vec::new();
        let typed_numbers = self.reads_typed_insert_numbers(cx);
        for (col_idx, cell) in cells.iter().enumerate() {
            let Some(col) = self.result.columns.get(col_idx) else {
                continue;
            };

            // An expanded object column reaches the grid as one column per
            // child field. Its path is the same one an update of that cell
            // writes, so the inserted document nests it instead of keeping a
            // key named after the dotted label. Without the flattened view
            // (a panel that was never loaded as documents) the column name is
            // the whole field name.
            let path = self
                .collection
                .flat
                .columns
                .get(col_idx)
                .map(|column| column.path.clone())
                .unwrap_or_else(|| vec![col.name.clone()]);

            let value = document_cell_value(&col.name, cell, None);
            if matches!(value, Value::Null) {
                continue;
            }

            let (value, typed) = match value {
                Value::Text(text) if typed_numbers && cell.has_decimal_origin() => {
                    (Value::Decimal(text), true)
                }
                Value::Text(text) => match self.typed_new_cell(&path, text, typed_numbers) {
                    Ok(value) => (value, true),
                    Err(reason) => {
                        report_error(
                            UserFacingError::new(
                                ErrorKind::User,
                                crate::labels::collection_invalid_edit(
                                    &field_path_to_dotted(&path),
                                    &reason,
                                ),
                            ),
                            cx,
                        );
                        if batch_owned {
                            self.abandon_row_step_failure(cx);
                        }
                        return;
                    }
                },
                value => (value, false),
            };

            // A reload can leave a whole parent column beside a kept child
            // column. Writing both would drop one typed value, whichever
            // order they come in, so the row is refused instead of sent.
            if let Some(field) = overlapping_written_field(&written_paths, &path) {
                report_error(
                    UserFacingError::new(
                        ErrorKind::User,
                        datatab_i18n::t!(
                            "document.data.mutation.error.insert_field_conflict",
                            field = field_path_to_dotted(field)
                        ),
                    ),
                    cx,
                );
                if batch_owned {
                    self.abandon_row_step_failure(cx);
                }
                return;
            }

            insert_document_field(
                &mut doc,
                &path,
                if typed {
                    typed_insert_cell_json(&value, typed_numbers)
                } else {
                    value_to_json(&value)
                },
            );
            written_paths.push(path);
        }

        let insert = datatab_core::DocumentInsert::one(collection.name.clone(), doc.into())
            .with_database(collection.database.clone());

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_insert_document_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .map(|c| c.connection.clone())
            });

            let Some(conn) = conn else {
                log::error!("[INSERT] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        if batch_owned {
                            panel.abandon_row_step_failure(cx);
                        }
                    });
                });
                return;
            };

            let result = cx
                .background_executor()
                .spawn(async move { conn.insert_document(&insert) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match result {
                        Ok(mut crud_result) => {
                            crate::result_warnings::handoff_crud_returning_result(
                                &mut crud_result,
                                |warning| report_error(warning, cx),
                            );
                            panel.runner.complete_mutation(task_id, cx);

                            table_state_clone.update(cx, |state, cx| {
                                state
                                    .edit_buffer_mut()
                                    .remove_pending_insert_by_idx(insert_idx);
                                cx.notify();
                            });
                            panel.renumber_queued_inserts_after_removal(insert_idx);
                            panel.batch_landed_write = true;
                            panel.pending.toast = Some(PendingToast {
                                message: datatab_i18n::t!(
                                    "document.data.mutation.toast.document_inserted"
                                ),
                                is_error: false,
                            });
                            panel.queue_refresh_after_mutation_success(batch_owned, cx);
                        }
                        Err(e) => {
                            panel.runner.fail_mutation(task_id, e.to_string(), cx);
                            if batch_owned {
                                panel.abandon_row_step_failure(cx);
                            }
                            report_error(
                                UserFacingError::new(
                                    ErrorKind::Driver,
                                    datatab_i18n::t!(
                                        "document.data.mutation.error.insert_failed",
                                        error = e
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn commit_insert_table(
        &mut self,
        profile_id: Uuid,
        database: Option<String>,
        table_ref: TableRef,
        insert_idx: usize,
        batch_owned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let insert_data = {
            let state = table_state.read(cx);
            state
                .edit_buffer()
                .get_pending_insert_by_idx(insert_idx)
                .map(|cells| cells.to_vec())
        };

        let Some(cells) = insert_data else {
            return;
        };

        let assignments: Vec<ColumnAssignment> = {
            let state = table_state.read(cx);
            let model = state.model();

            let mut assignments = Vec::new();

            for (col_idx, cell) in cells.iter().enumerate() {
                let value = cell.to_value();

                if matches!(value, Value::Null) {
                    continue;
                }

                if let Some(col) = model.columns.get(col_idx) {
                    assignments.push(ColumnAssignment {
                        name: col.title.to_string(),
                        value,
                        type_name: Some(col.type_name.to_string()),
                    });
                }
            }

            assignments
        };

        if assignments.is_empty() {
            if batch_owned {
                self.abandon_row_step_failure(cx);
            }
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    datatab_i18n::t!("document.data.mutation.error.insert_no_values"),
                ),
                cx,
            );
            return;
        }

        let insert = RowInsert::with_typed_assignments(
            table_ref.name.clone(),
            table_ref.schema.clone(),
            assignments,
        );

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_insert_row_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .and_then(|connected| {
                        connected
                            .resolve_connection_for_execution(database.as_deref())
                            .ok()
                    })
            });

            let Some(conn) = conn else {
                log::error!("[INSERT] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        if batch_owned {
                            panel.abandon_row_step_failure(cx);
                        }
                    });
                });
                return;
            };

            let result = cx
                .background_executor()
                .spawn(async move { conn.insert_row(&insert) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match result {
                        Ok(mut crud_result) => {
                            crate::result_warnings::handoff_crud_returning_result(
                                &mut crud_result,
                                |warning| report_error(warning, cx),
                            );
                            panel.runner.complete_mutation(task_id, cx);

                            table_state_clone.update(cx, |state, cx| {
                                state
                                    .edit_buffer_mut()
                                    .remove_pending_insert_by_idx(insert_idx);
                                cx.notify();
                            });
                            panel.renumber_queued_inserts_after_removal(insert_idx);
                            if batch_owned {
                                // A later step that fails must reload the page
                                // to show the row that just landed.
                                panel.batch_landed_write = true;
                            }
                            panel.pending.toast = Some(PendingToast {
                                message: datatab_i18n::t!(
                                    "document.data.mutation.toast.row_inserted"
                                ),
                                is_error: false,
                            });
                            panel.queue_refresh_after_mutation_success(batch_owned, cx);
                        }
                        Err(e) => {
                            panel.runner.fail_mutation(task_id, e.to_string(), cx);
                            if batch_owned {
                                panel.abandon_row_step_failure(cx);
                            }
                            report_error(
                                UserFacingError::new(
                                    ErrorKind::Driver,
                                    datatab_i18n::t!(
                                        "document.data.mutation.error.insert_failed",
                                        error = e
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn handle_commit_delete(&mut self, row_idx: usize, cx: &mut Context<Self>) {
        match &self.source {
            DataSource::Collection {
                profile_id,
                collection,
                ..
            } => {
                self.commit_delete_collection(*profile_id, collection.clone(), row_idx, cx);
            }
            DataSource::Table { .. } => {
                // Show confirmation before deleting from SQL tables
                self.pending_delete_confirm = Some(PendingDeleteConfirm {
                    row_indices: vec![row_idx],
                    is_table: true,
                });
                cx.notify();
            }
            DataSource::QueryResult { .. } => {}
        }
    }

    pub fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_delete_confirm.take() else {
            return;
        };

        if confirm.is_table {
            if let DataSource::Table {
                profile_id,
                database,
                table,
                ..
            } = &self.source
            {
                self.batch_op_in_flight = true;
                self.commit_bulk_deletes_table(
                    *profile_id,
                    database.clone(),
                    table.clone(),
                    confirm.row_indices,
                    cx,
                );
            }
        } else if let DataSource::Collection {
            profile_id,
            collection,
            ..
        } = &self.source
        {
            self.batch_op_in_flight = true;
            self.commit_bulk_deletes_collection(
                *profile_id,
                collection.clone(),
                confirm.row_indices,
                cx,
            );
        }

        self.focus_active_view(window, cx);
        cx.notify();
    }

    pub fn cancel_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_delete_confirm.is_some() {
            self.pending_delete_confirm = None;
            // A close waiting on these deletes cannot be satisfied by a
            // confirmation the user dismissed: the tab stays open with its edits.
            self.abandon_close_apply(cx);
            self.focus_active_view(window, cx);
            cx.notify();
        }
    }

    #[allow(dead_code)]
    pub fn has_delete_confirm(&self) -> bool {
        self.pending_delete_confirm.is_some()
    }

    pub(super) fn commit_delete_collection(
        &mut self,
        profile_id: Uuid,
        collection: CollectionRef,
        row_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let model = table_state.read(cx).model();
        let filter =
            self.result.rows.get(row_idx).and_then(|row| {
                document_row_filter(&self.result.columns, row, Some((model, row_idx)))
            });
        let Some(filter) = filter else {
            report_document_identity_error(cx);
            return;
        };

        let delete = datatab_core::DocumentDelete::new(collection.name.clone(), filter)
            .with_database(collection.database.clone());

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_delete_document_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .map(|c| c.connection.clone())
            });

            let Some(conn) = conn else {
                log::error!("[DELETE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        panel.abandon_close_apply_independent(cx);
                    });
                });
                return;
            };

            let result = cx
                .background_executor()
                .spawn(async move { conn.delete_document(&delete) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match result {
                        Ok(mut crud_result) => {
                            crate::result_warnings::handoff_crud_returning_result(
                                &mut crud_result,
                                |warning| report_error(warning, cx),
                            );
                            panel.runner.complete_mutation(task_id, cx);

                            table_state_clone.update(cx, |state, cx| {
                                state.edit_buffer_mut().unmark_delete(row_idx);
                                cx.notify();
                            });
                            panel.pending.toast = Some(PendingToast {
                                message: datatab_i18n::t!(
                                    "document.data.mutation.toast.document_deleted"
                                ),
                                is_error: false,
                            });
                            panel.queue_reload_after_mutation(cx);
                        }
                        Err(e) => {
                            panel.runner.fail_mutation(task_id, e.to_string(), cx);
                            report_error(
                                UserFacingError::new(
                                    ErrorKind::Driver,
                                    datatab_i18n::t!(
                                        "document.data.mutation.error.delete_failed",
                                        error = e
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    #[allow(dead_code)]
    pub(super) fn commit_delete_table(
        &mut self,
        profile_id: Uuid,
        database: Option<String>,
        table_ref: TableRef,
        row_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let (pk_columns, pk_values, pk_count) = {
            let state = table_state.read(cx);
            let pk_indices = state.pk_columns();
            let model = state.model();

            if pk_indices.is_empty() {
                (Vec::new(), Vec::new(), 0)
            } else {
                let mut pk_columns = Vec::with_capacity(pk_indices.len());
                let mut pk_values = Vec::with_capacity(pk_indices.len());
                let pk_count = pk_indices.len();

                for &col_idx in pk_indices {
                    if let Some(col_spec) = model.columns.get(col_idx) {
                        pk_columns.push(col_spec.title.to_string());
                    }
                    if let Some(cell) = model.cell(row_idx, col_idx) {
                        pk_values.push(cell.to_value());
                    }
                }

                (pk_columns, pk_values, pk_count)
            }
        };

        if pk_count == 0 {
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    datatab_i18n::t!("document.data.mutation.error.delete_no_primary_key"),
                ),
                cx,
            );
            return;
        }

        if pk_columns.len() != pk_count || pk_values.len() != pk_count {
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    datatab_i18n::t!("document.data.mutation.error.delete_identity_failed"),
                ),
                cx,
            );
            return;
        }

        let identity = RowIdentity::new(pk_columns, pk_values);
        let delete = RowDelete::new(identity, table_ref.name.clone(), table_ref.schema.clone());

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_delete_row_task_label(),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .and_then(|connected| {
                        connected
                            .resolve_connection_for_execution(database.as_deref())
                            .ok()
                    })
            });

            let Some(conn) = conn else {
                log::error!("[DELETE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        panel.abandon_close_apply_independent(cx);
                    });
                });
                return;
            };

            let result = cx
                .background_executor()
                .spawn(async move { conn.delete_row(&delete) })
                .await;

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    match result {
                        Ok(mut crud_result) => {
                            crate::result_warnings::handoff_crud_returning_result(
                                &mut crud_result,
                                |warning| report_error(warning, cx),
                            );
                            panel.runner.complete_mutation(task_id, cx);

                            table_state_clone.update(cx, |state, cx| {
                                state.edit_buffer_mut().unmark_delete(row_idx);
                                cx.notify();
                            });
                            panel.pending.toast = Some(PendingToast {
                                message: datatab_i18n::t!(
                                    "document.data.mutation.toast.row_deleted"
                                ),
                                is_error: false,
                            });
                            panel.queue_reload_after_mutation(cx);
                        }
                        Err(e) => {
                            panel.runner.fail_mutation(task_id, e.to_string(), cx);
                            report_error(
                                UserFacingError::new(
                                    ErrorKind::Driver,
                                    datatab_i18n::t!(
                                        "document.data.mutation.error.delete_failed",
                                        error = e
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Handle the SaveAllRequested event by dispatching all pending operations.
    ///
    /// Pipeline order: deletes -> inserts -> updates.
    /// Each stage completes before the next starts, and pending_refresh is only
    /// set after all operations finish.
    pub(super) fn handle_save_all(
        &mut self,
        pending_deletes: Vec<usize>,
        pending_inserts: Vec<usize>,
        dirty_rows: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let has_remaining = !pending_inserts.is_empty() || !dirty_rows.is_empty();

        // Handle all pending deletes as a batch
        if !pending_deletes.is_empty() {
            // Store remaining ops for after deletes complete
            if has_remaining {
                self.pending_batch_remaining = Some(PendingBatchRemaining {
                    pending_inserts,
                    dirty_rows,
                });
            }

            if matches!(self.source, DataSource::Collection { .. }) {
                self.suspend_document_editing(cx);
            }

            match &self.source {
                DataSource::Collection {
                    profile_id,
                    collection,
                    ..
                } => {
                    self.batch_op_in_flight = true;
                    self.commit_bulk_deletes_collection(
                        *profile_id,
                        collection.clone(),
                        pending_deletes,
                        cx,
                    );
                }
                DataSource::Table { .. } => {
                    self.pending_delete_confirm = Some(PendingDeleteConfirm {
                        row_indices: pending_deletes,
                        is_table: true,
                    });
                    cx.notify();
                }
                DataSource::QueryResult { .. } => {}
            }
            return;
        }

        // No deletes — start pipeline from inserts/dirty directly
        if has_remaining {
            if matches!(self.source, DataSource::Collection { .. }) {
                self.suspend_document_editing(cx);
            }
            self.pending_batch_remaining = Some(PendingBatchRemaining {
                pending_inserts,
                dirty_rows,
            });
            self.process_next_batch_op(cx);
        }
    }

    /// Advance the batch save pipeline by one step.
    ///
    /// Processes the next pending insert or dirty row. If none remain,
    /// sets pending_refresh to trigger a table reload.
    ///
    /// This is called from async completion callbacks (insert/delete/save)
    /// to chain the next operation in the pipeline without triggering an
    /// intermediate refresh that would destroy the edit buffer.
    pub(super) fn process_next_batch_op(&mut self, cx: &mut Context<Self>) {
        let Some(mut remaining) = self.pending_batch_remaining.take() else {
            self.queue_reload_after_mutation(cx);
            cx.notify();
            return;
        };

        loop {
            if let Some(insert_idx) = remaining.pending_inserts.first().copied() {
                remaining.pending_inserts.remove(0);
                if !self.queued_insert_is_pending(insert_idx, cx) {
                    // The insert was removed before the pump reached it. It has
                    // nothing to write, so it must not park the batch.
                    continue;
                }
                if !remaining.pending_inserts.is_empty() || !remaining.dirty_rows.is_empty() {
                    self.pending_batch_remaining = Some(remaining);
                }
                self.batch_op_in_flight = true;
                self.handle_commit_insert(insert_idx, true, cx);
                return;
            }

            if let Some(row_idx) = remaining.dirty_rows.first().copied() {
                remaining.dirty_rows.remove(0);
                if !self.queued_row_has_changes(row_idx, cx) {
                    // The row's edits were cleared before the pump reached it.
                    // It has nothing to write, so it must not park the batch.
                    continue;
                }
                if !remaining.dirty_rows.is_empty() {
                    self.pending_batch_remaining = Some(remaining);
                }
                self.batch_op_in_flight = true;
                self.handle_save_row(row_idx, true, cx);
                return;
            }

            self.finish_close_after_apply(cx);

            self.queue_reload_after_mutation(cx);
            cx.notify();
            return;
        }
    }

    /// Whether a queued insert still carries data to write.
    fn queued_insert_is_pending(&self, insert_idx: usize, cx: &App) -> bool {
        self.grid_table
            .table_state
            .as_ref()
            .is_some_and(|table_state| {
                table_state
                    .read(cx)
                    .edit_buffer()
                    .get_pending_insert_by_idx(insert_idx)
                    .is_some()
            })
    }

    /// Whether a queued row still holds unsaved edits to write.
    fn queued_row_has_changes(&self, row_idx: usize, cx: &App) -> bool {
        self.grid_table
            .table_state
            .as_ref()
            .is_some_and(|table_state| {
                let state = table_state.read(cx);
                state.is_editable_ignoring_suspension()
                    && !state.edit_buffer().row_changes(row_idx).is_empty()
            })
    }

    /// Keeps the queued insert indices valid after one insert leaves the edit
    /// buffer.
    ///
    /// `remove_pending_insert_by_idx` shifts every later insert down one, so the
    /// indices the batch still holds would otherwise point at the wrong insert
    /// or past the end.
    pub(super) fn renumber_queued_inserts_after_removal(&mut self, removed_idx: usize) {
        let Some(remaining) = self.pending_batch_remaining.as_mut() else {
            return;
        };

        // The removed insert may still be queued (the user deleted a row the
        // batch had not started). Drop it, then shift the ones above it.
        remaining
            .pending_inserts
            .retain(|queued| *queued != removed_idx);

        for queued in &mut remaining.pending_inserts {
            if *queued > removed_idx {
                *queued -= 1;
            }
        }
    }

    /// Reports a close that was waiting on the staged edits, once the batch has
    /// nothing left to run.
    ///
    /// Called from every place a successful operation can find the batch empty,
    /// because the last operation of a batch is not reached through the drain: a
    /// batch of one parks no remaining work at all, so the save's own tail is what
    /// has to report it. A no-op when no close is waiting.
    fn finish_close_after_apply(&mut self, cx: &mut Context<Self>) {
        // Only reached with the intent still armed when no operation abandoned it,
        // so nothing failed by the time the batch ran out of work.
        if std::mem::take(&mut self.close_after_apply) {
            cx.emit(DataGridEvent::MutationFinished { landed: true });
            cx.emit(DataGridEvent::RequestClose);
        }
    }

    /// Reports a close waiting on a document commit or an Add Document insert
    /// once that write ends, applying any staged edits it did not carry first.
    pub(super) fn finish_close_after_document_save(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.close_after_document_save) {
            return;
        }

        if self.document_commit_running() {
            // Another document write started; keep waiting for it.
            self.close_after_document_save = true;
            return;
        }

        if self.apply_for_close(cx) {
            return;
        }

        cx.emit(DataGridEvent::RequestClose);
    }

    /// Execute multiple row deletes for a SQL table in a single async block.
    /// Reads all PK identities upfront, executes deletes sequentially, then
    /// triggers a single refresh at the end.
    pub(super) fn commit_bulk_deletes_table(
        &mut self,
        profile_id: Uuid,
        database: Option<String>,
        table_ref: TableRef,
        row_indices: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let count = row_indices.len();
        let pk_indices = {
            let state = table_state.read(cx);
            state.pk_columns()
        };

        if pk_indices.is_empty() {
            self.abandon_close_apply(cx);
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    datatab_i18n::t!("document.data.mutation.error.delete_no_primary_key"),
                ),
                cx,
            );
            return;
        }

        // Collect PK identity for every row upfront before any async work
        let mut identities = Vec::with_capacity(count);
        let mut skipped_rows = Vec::new();
        {
            let state = table_state.read(cx);
            let model = state.model();

            for &row_idx in &row_indices {
                let mut pk_columns = Vec::with_capacity(pk_indices.len());
                let mut pk_values = Vec::with_capacity(pk_indices.len());

                for &col_idx in pk_indices.iter() {
                    if let Some(col_spec) = model.columns.get(col_idx) {
                        pk_columns.push(col_spec.title.to_string());
                    }
                    if let Some(cell) = model.cell(row_idx, col_idx) {
                        pk_values.push(cell.to_value());
                    }
                }

                if pk_columns.len() != pk_indices.len() || pk_values.len() != pk_indices.len() {
                    log::warn!(
                        "[BULK DELETE] Failed to build row identity for row {}",
                        row_idx
                    );
                    skipped_rows.push(row_idx);
                    continue;
                }

                identities.push((row_idx, RowIdentity::new(pk_columns, pk_values)));
            }
        }

        if identities.is_empty() {
            self.abandon_close_apply(cx);
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    datatab_i18n::t!("document.data.mutation.error.bulk_delete_no_rows_identified"),
                ),
                cx,
            );
            return;
        }

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_delete_task_label(
                crate::labels::MutationItemKind::Row,
                identities.len(),
            ),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();
        let table_name = table_ref.name.clone();
        let schema_name = table_ref.schema.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .and_then(|connected| {
                        connected
                            .resolve_connection_for_execution(database.as_deref())
                            .ok()
                    })
            });

            let Some(conn) = conn else {
                log::error!("[BULK DELETE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        panel.abandon_close_apply(cx);
                    });
                });
                return;
            };

            let mut successful_results = Vec::new();
            let mut last_error: Option<datatab_core::DbError> = None;

            for (_row_idx, identity) in &identities {
                let delete =
                    RowDelete::new(identity.clone(), table_name.clone(), schema_name.clone());

                let conn = conn.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { conn.delete_row(&delete) })
                    .await;

                match result {
                    Ok(crud_result) => {
                        successful_results.push(crud_result);
                    }
                    Err(e) => {
                        last_error = Some(e);
                        // Stop on first error — remaining rows may depend on consistency
                        break;
                    }
                }
            }

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    crate::result_warnings::handoff_bulk_crud_returning_results(
                        &mut successful_results,
                        |warning| report_error(warning, cx),
                    );

                    let outcome = BulkDeleteOutcome {
                        kind: crate::labels::MutationItemKind::Row,
                        task_id,
                        attempted_rows: identities.iter().map(|(row_idx, _)| *row_idx).collect(),
                        deleted: successful_results.len(),
                        error: last_error,
                        skipped_rows,
                    };
                    panel.finish_bulk_delete(&table_state_clone, outcome, cx);
                });
            });
        })
        .detach();
    }

    /// Execute multiple document deletes for a collection in a single async block.
    pub(super) fn commit_bulk_deletes_collection(
        &mut self,
        profile_id: Uuid,
        collection: CollectionRef,
        row_indices: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(table_state) = &self.grid_table.table_state else {
            return;
        };

        let model = table_state.read(cx).model();
        let mut filters = Vec::with_capacity(row_indices.len());
        let mut skipped_rows = Vec::new();
        for &row_idx in &row_indices {
            let filter = self.result.rows.get(row_idx).and_then(|row| {
                document_row_filter(&self.result.columns, row, Some((model, row_idx)))
            });
            if let Some(filter) = filter {
                filters.push((row_idx, filter));
            } else {
                skipped_rows.push(row_idx);
            }
        }
        let unidentified = skipped_rows.len();

        if filters.is_empty() {
            self.abandon_row_step_failure(cx);
            if unidentified > 0 {
                report_unidentified_deletes(
                    crate::labels::MutationItemKind::Document,
                    0,
                    unidentified,
                    0,
                    cx,
                );
            } else {
                report_error(
                    UserFacingError::new(
                        ErrorKind::User,
                        datatab_i18n::t!(
                            "document.data.mutation.error.bulk_delete_no_documents_identified"
                        ),
                    ),
                    cx,
                );
            }
            return;
        }

        let (task_id, _cancel_token) = self.runner.start_mutation(
            TaskKind::Query,
            crate::labels::mutation_delete_task_label(
                crate::labels::MutationItemKind::Document,
                filters.len(),
            ),
            cx,
        );

        let app_state = self.app_state.clone();
        let entity = cx.entity().clone();
        let table_state_clone = table_state.clone();
        let collection_name = collection.name.clone();
        let collection_db = collection.database.clone();

        cx.spawn(async move |_this, cx| {
            let conn = cx.update(|cx| {
                app_state
                    .read(cx)
                    .connections()
                    .get(&profile_id)
                    .map(|c| c.connection.clone())
            });

            let Some(conn) = conn else {
                log::error!("[BULK DELETE] No connection for profile {}", profile_id);
                cx.update(|cx| {
                    entity.update(cx, |panel, cx| {
                        panel.runner.fail_mutation(task_id, "No connection", cx);
                        panel.abandon_row_step_failure(cx);
                    });
                });
                return;
            };

            let mut successful_results = Vec::new();
            let mut last_error: Option<datatab_core::DbError> = None;

            for (_row_idx, filter) in &filters {
                let delete =
                    datatab_core::DocumentDelete::new(collection_name.clone(), filter.clone())
                        .with_database(collection_db.clone());

                let conn = conn.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { conn.delete_document(&delete) })
                    .await;

                match result {
                    Ok(crud_result) => {
                        successful_results.push(crud_result);
                    }
                    Err(e) => {
                        last_error = Some(e);
                        break;
                    }
                }
            }

            cx.update(|cx| {
                entity.update(cx, |panel, cx| {
                    crate::result_warnings::handoff_bulk_crud_returning_results(
                        &mut successful_results,
                        |warning| report_error(warning, cx),
                    );

                    let outcome = BulkDeleteOutcome {
                        kind: crate::labels::MutationItemKind::Document,
                        task_id,
                        attempted_rows: filters.iter().map(|(row_idx, _)| *row_idx).collect(),
                        deleted: successful_results.len(),
                        error: last_error,
                        skipped_rows,
                    };
                    panel.finish_bulk_delete(&table_state_clone, outcome, cx);
                });
            });
        })
        .detach();
    }
}

impl DataGridPanel {
    // === Panel Events ===

    pub fn request_hide(&mut self, cx: &mut Context<Self>) {
        cx.emit(DataGridEvent::RequestHide);
    }

    pub fn request_toggle_maximize(&mut self, cx: &mut Context<Self>) {
        cx.emit(DataGridEvent::RequestToggleMaximize);
    }

    /// Starts applying the staged edits because a close is waiting on them.
    ///
    /// Returns `true` when an apply is in flight, which is also when the caller
    /// must leave the tab open: the grid asks for the close itself once the edits
    /// land (`DataGridEvent::RequestClose`). `false` means there was nothing to
    /// apply, so the caller may close the tab now — or that what is pending
    /// cannot be sent, and the tab must stay open with its edits.
    pub fn apply_for_close(&mut self, cx: &mut Context<Self>) -> bool {
        // A document write already running is the apply: wait for it instead
        // of starting a second one beside it.
        if self.document_commit_running() {
            self.close_after_document_save = true;
            return true;
        }

        // The JSON view's edits live in the editor text, not in the grid's edit
        // buffer. A close over them sends the typed documents, and waits for
        // that write the way a tree edit's close does (#755).
        if self.view_config.mode == crate::DataViewMode::Json && self.has_unsent_json_edits() {
            // Unreadable text has no document to send, and a conflict is the
            // user's to resolve first: say so instead of claiming a save that
            // would never report back. The workspace then keeps the tab open
            // with the text.
            if self.collection.json_draft.error.is_some()
                || self.collection.conflict.is_some()
                || self.document_save_running(cx)
            {
                return false;
            }

            self.close_after_document_save = true;
            self.commit_document_edits(cx);

            // A commit that could not start (no identity, no connection) must
            // not leave a close armed for a `RequestClose` that never comes.
            if !self.document_commit_running() {
                self.close_after_document_save = false;
                return false;
            }

            return true;
        }

        if self.pending_edit_counts(cx) == (0, 0, 0) {
            return false;
        }

        // A live delete confirmation resumes the batch it was held for, and a
        // batch already in flight or parked is the same apply. Re-requesting
        // either would duplicate the rows they already carry. Arm the close
        // and let that write answer it.
        if self.batch_op_in_flight
            || self.pending_delete_confirm.is_some()
            || self.pending_batch_remaining.is_some()
        {
            self.close_after_apply = true;
            return true;
        }

        // A reload from an earlier save owns the grid until it lands: the save
        // requested below would be dropped by the grid's gate, so no write
        // would ever answer this close. Report it as not landed and keep the
        // tab with the work the reload kept, rather than leaving the close
        // armed for a later save to trip over.
        if self.document_save_running(cx) {
            cx.emit(DataGridEvent::MutationFinished { landed: false });
            return true;
        }

        // Armed before the apply starts: a source that answers synchronously can
        // drain the whole batch inside `request_save_all`.
        self.close_after_apply = true;

        let Some(table_state) = self.grid_table.table_state.clone() else {
            self.close_after_apply = false;
            return false;
        };

        table_state.update(cx, |state, cx| state.request_save_all(cx));
        true
    }

    /// Shows the result of a bulk delete in the grid and reports it.
    ///
    /// Deletes run one by one and stop at the first error, so a failed run can
    /// already have deleted rows. Those rows lose their mark, so saving again
    /// does not retry a row that no longer exists, and a reload drops them from
    /// the grid while carrying the marks of the rows that were not deleted over
    /// by identity.
    fn finish_bulk_delete(
        &mut self,
        table_state: &Entity<DataTableState>,
        outcome: BulkDeleteOutcome,
        cx: &mut Context<Self>,
    ) {
        let BulkDeleteOutcome {
            kind,
            task_id,
            attempted_rows,
            deleted,
            error,
            skipped_rows,
        } = outcome;

        let unidentified = skipped_rows.len();
        // A reload is queued below whenever the delete landed at least one row
        // (and always when no error stopped the run). Without one, every mark
        // stays exactly where it was.
        let reload_follows = error.is_none() || deleted > 0;
        let lost_marks = if reload_follows {
            table_state.read(cx).rows_without_identity(&skipped_rows)
        } else {
            0
        };

        table_state.update(cx, |state, cx| {
            for row_idx in attempted_rows.iter().take(deleted) {
                state.edit_buffer_mut().unmark_delete(*row_idx);
            }
            cx.notify();
        });

        if let Some(error) = error {
            self.runner.fail_mutation(task_id, error.to_string(), cx);
            // A run that deleted some rows drops them from the grid through a
            // reload, and that reload owns the gate until it lands or fails. A
            // run that deleted nothing has no reload to wait for, so editing
            // comes back now.
            if deleted > 0 && self.queue_reload_after_mutation(cx) {
                self.abandon_close_apply_before_reload(cx);
            } else {
                self.abandon_row_step_failure(cx);
            }
            report_error(
                UserFacingError::new(
                    ErrorKind::Driver,
                    crate::labels::partial_delete_label(
                        kind,
                        deleted,
                        attempted_rows.len(),
                        &error.to_string(),
                    ),
                ),
                cx,
            );
            if unidentified > 0 {
                report_unidentified_deletes(kind, deleted, unidentified, lost_marks, cx);
            }
            cx.notify();
            return;
        }

        self.runner.complete_mutation(task_id, cx);

        if unidentified > 0 {
            // The rows left out are still staged, so a close waiting on this
            // apply must keep the tab instead of closing over them.
            self.abandon_close_apply_independent(cx);
            report_unidentified_deletes(kind, deleted, unidentified, lost_marks, cx);
        } else {
            self.pending.toast = Some(PendingToast {
                message: crate::labels::bulk_delete_success_label(kind, deleted),
                is_error: false,
            });
        }

        self.batch_op_in_flight = false;
        if self.pending_batch_remaining.is_some() {
            if deleted > 0 {
                // A later step's failure must reload the page to show the rows
                // this run deleted.
                self.batch_landed_write = true;
            }
            self.process_next_batch_op(cx);
        } else {
            // A batch of deletes parks on the confirmation instead of staging
            // remaining work, so the pump never runs and this tail is what
            // reports the batch.
            self.finish_close_after_apply(cx);
            self.queue_reload_after_mutation(cx);
        }
        cx.notify();
    }

    /// Gives up on the apply a close is waiting on, because one of its operations
    /// failed.
    ///
    /// The batch never chains past a failure, so waiting for it to drain would
    /// leave the intent armed over a batch that can never finish — and the next
    /// unrelated row save would drain that batch and close a tab nobody asked to
    /// close. Reporting the run as not landed here is what keeps the tab open with
    /// the rows that did not land.
    pub(super) fn abandon_close_apply(&mut self, cx: &mut Context<Self>) {
        self.batch_op_in_flight = false;
        // The batch never chains past a failure, so the rows it still held are
        // gone with it. Leaving them queued would make the next close mistake
        // them for a write still in flight and park instead of applying.
        self.pending_batch_remaining = None;
        self.batch_landed_write = false;
        // The failure has nothing to wait for, so editing comes back now.
        self.enable_document_editing(cx);

        if std::mem::take(&mut self.close_after_apply) {
            cx.emit(DataGridEvent::MutationFinished { landed: false });
        }
    }

    /// Gives up on a failed row step of a save.
    ///
    /// A step that landed before this one changed the server, so the page is
    /// reloaded to show it and the grid stays gated until that reload lands or
    /// fails. When nothing landed there is nothing to reload, so editing comes
    /// back at once, as before. Rows without a readable key cannot survive a
    /// reload, and a blocked reload reports itself instead.
    fn abandon_row_step_failure(&mut self, cx: &mut Context<Self>) {
        if self.batch_landed_write && self.queue_reload_after_mutation(cx) {
            self.abandon_close_apply_before_reload(cx);
        } else {
            self.abandon_close_apply(cx);
        }

        // Row steps that fail before a write is sent run inside
        // `finish_document_commits`, which has not moved a waiting close to
        // `close_after_apply` yet. Tell it here so it is not left armed.
        if std::mem::take(&mut self.close_after_document_save) {
            cx.emit(DataGridEvent::MutationFinished { landed: false });
        }
    }

    /// Gives up on the apply a close is waiting on after a failure whose reload
    /// is already queued, leaving editing suspended: that reload turns it back
    /// on when it lands, or when it fails. Enabling it here would let the grid
    /// take edits while a reload that replaces its rows is still on its way.
    fn abandon_close_apply_before_reload(&mut self, cx: &mut Context<Self>) {
        self.batch_op_in_flight = false;
        self.pending_batch_remaining = None;
        self.batch_landed_write = false;

        if std::mem::take(&mut self.close_after_apply) {
            cx.emit(DataGridEvent::MutationFinished { landed: false });
        }
    }

    /// Reports a failed mutation that is not part of the close-apply batch.
    ///
    /// It may still be the failure the user is looking at, so a waiting close is
    /// told the run did not land. It must not clear the batch state, which
    /// belongs to the batch operation still in flight: doing so would let the
    /// next close start a second write beside it.
    fn abandon_close_apply_independent(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.close_after_apply) {
            cx.emit(DataGridEvent::MutationFinished { landed: false });
        }
    }
}

/// What a bulk delete did, as the grid needs it to show the result.
struct BulkDeleteOutcome {
    kind: crate::labels::MutationItemKind,
    task_id: Uuid,
    /// Rows the delete ran against, in the order it ran them.
    attempted_rows: Vec<usize>,
    /// How many of `attempted_rows`, from the first, were deleted.
    deleted: usize,
    /// The error that stopped the run.
    error: Option<datatab_core::DbError>,
    /// Marked rows left out because their identity could not be read.
    skipped_rows: Vec<usize>,
}

fn report_document_identity_error(cx: &mut App) {
    report_error(
        UserFacingError::new(
            ErrorKind::User,
            datatab_i18n::t!("document.data.mutation.error.document_identity_failed"),
        ),
        cx,
    );
}

/// Tells the user that marked rows were left out of a delete, as a warning:
/// the rest of the delete may have landed. `lost_marks` is how many of them
/// cannot keep their delete mark across the reload that follows.
fn report_unidentified_deletes(
    kind: crate::labels::MutationItemKind,
    deleted: usize,
    unidentified: usize,
    lost_marks: usize,
    cx: &mut App,
) {
    report_error(
        UserFacingError::new(
            ErrorKind::Driver,
            crate::labels::bulk_delete_unidentified_label(kind, deleted, unidentified, lost_marks),
        )
        .with_severity(datatab_core::observability::EventSeverity::Warn),
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::overlapping_written_field;

    fn path(segments: &[&str]) -> Vec<String> {
        segments.iter().map(|segment| segment.to_string()).collect()
    }

    #[test]
    fn a_whole_parent_and_its_child_overlap_in_either_column_order() {
        let parent = path(&["home"]);
        let child = path(&["home", "city"]);

        assert_eq!(
            overlapping_written_field(std::slice::from_ref(&parent), &child),
            Some(child.as_slice()),
            "a parent written first would block the child"
        );
        assert_eq!(
            overlapping_written_field(std::slice::from_ref(&child), &parent),
            Some(child.as_slice()),
            "a child written first would be overwritten by the parent"
        );
        assert_eq!(
            overlapping_written_field(std::slice::from_ref(&parent), &parent),
            Some(parent.as_slice()),
            "the same field cannot be written twice"
        );
    }

    #[test]
    fn a_literal_dotted_field_does_not_overlap_a_nested_field() {
        let literal = path(&["a.b"]);
        let nested = path(&["a", "b"]);

        assert_eq!(
            overlapping_written_field(std::slice::from_ref(&literal), &nested),
            None
        );
        assert_eq!(overlapping_written_field(&[nested], &literal), None);
    }

    /// M5-T1: Stubs documenting the mutation error paths that are now routed
    /// through `report_error`. Full integration assertions require a GPUI test
    /// harness with a live `AppStateGlobal` and `ToastGlobal` — deferred until
    /// the test-support crate gains that infrastructure.

    #[test]
    #[ignore = "requires GPUI harness with AppStateGlobal and ToastGlobal"]
    fn insert_failure_routed_through_report_error() {
        // When an INSERT fails the error path calls report_error(ErrorKind::Driver, …)
        // which increments AppStateEntity::unread_error_count and emits a toast.
        // Verified manually: trigger a duplicate-key INSERT and confirm toast + audit row.
    }

    #[test]
    #[ignore = "requires GPUI harness with AppStateGlobal and ToastGlobal"]
    fn update_failure_routed_through_report_error() {
        // When a row UPDATE (save) fails the error path calls report_error.
        // Verified manually: edit a read-only column and confirm toast + audit row.
    }

    #[test]
    #[ignore = "requires GPUI harness with AppStateGlobal and ToastGlobal"]
    fn delete_failure_routed_through_report_error() {
        // When a DELETE fails the error path calls report_error.
        // Verified manually: delete a row with a FK violation and confirm toast + audit row.
    }
}
