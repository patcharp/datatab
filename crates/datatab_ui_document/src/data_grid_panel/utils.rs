use super::DataGridPanel;
use datatab_components::components::data_table::model::TableModel;
use datatab_core::{ColumnMeta, DocumentFilter, QueryResult, Value};
use gpui::{App, Context};

/// Returns `(column_index, column_name)` for every column marked as a primary key.
/// Used by mutations and context-menu handlers to build document filters generically.
pub(super) fn extract_pk_columns(result: &QueryResult) -> Vec<(usize, String)> {
    result
        .columns
        .iter()
        .enumerate()
        .filter(|(_, col)| col.is_primary_key)
        .map(|(idx, col)| (idx, col.name.clone()))
        .collect()
}

pub(super) fn document_key_columns(
    columns: &[ColumnMeta],
) -> impl Iterator<Item = (usize, &ColumnMeta)> {
    let has_marked_keys = columns.iter().any(|column| column.is_primary_key);
    columns.iter().enumerate().filter(move |(_, column)| {
        if has_marked_keys {
            column.is_primary_key
        } else {
            column.name == "_id"
        }
    })
}

/// Builds a filter only when every key has a supported, non-null value.
pub(super) fn document_row_filter(
    columns: &[ColumnMeta],
    row: &[Value],
    grid_row: Option<(&TableModel, usize)>,
) -> Option<DocumentFilter> {
    let mut filter = serde_json::Map::new();
    for (index, column) in document_key_columns(columns) {
        if column.name.is_empty() || column.name.starts_with('$') {
            return None;
        }
        let value = row.get(index)?;
        let encoded = match value {
            Value::ObjectId(id) => serde_json::json!({"$oid": id}),
            Value::Text(text) => serde_json::json!(text),
            Value::Int(number) => serde_json::json!(number),
            Value::Float(number) => serde_json::Number::from_f64(*number)?.into(),
            Value::Bool(boolean) => serde_json::json!(boolean),
            _ => return None,
        };

        let encoded = if let Some((model, row_index)) = grid_row {
            // The grid stores ObjectIds as text. Keep its filter bytes after
            // checking the cell against the original, typed key.
            let cell = model.cell(row_index, index)?.to_value();
            match (value, cell) {
                (Value::ObjectId(id), Value::Text(text)) if id == &text => text.into(),
                (value, cell) if value == &cell => encoded,
                _ => return None,
            }
        } else {
            encoded
        };

        if filter.insert(column.name.clone(), encoded).is_some() {
            return None;
        }
    }
    (!filter.is_empty()).then(|| DocumentFilter::new(filter.into()))
}

/// Joins a multi-line query onto one line, collapsing every whitespace run to
/// a single space, so it fits a one-row toolbar label.
pub(super) fn single_line(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn value_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::json!(*i),
        Value::Float(f) => serde_json::json!(*f),
        Value::Text(s) => serde_json::Value::String(s.clone()),
        Value::Bytes(b) => {
            let hex: String = b.iter().map(|byte| format!("{:02x}", byte)).collect();
            serde_json::json!({"$binary": {"hex": hex}})
        }
        Value::Json(j) => serde_json::from_str(j).unwrap_or(serde_json::Value::String(j.clone())),
        Value::Decimal(d) => serde_json::Value::String(d.clone()),
        Value::DateTime(dt) => serde_json::json!({"$date": dt.to_rfc3339()}),
        Value::Date(d) => serde_json::Value::String(d.to_string()),
        Value::Time(t) => serde_json::Value::String(t.to_string()),
        Value::Array(arr) => serde_json::Value::Array(arr.iter().map(value_to_json).collect()),
        Value::Document(doc) => {
            let map: serde_json::Map<String, serde_json::Value> = doc
                .iter()
                .map(|(k, v)| (k.clone(), value_to_json(v)))
                .collect();
            serde_json::Value::Object(map)
        }
        Value::ObjectId(oid) => serde_json::json!({"$oid": oid}),
        Value::Unsupported(type_name) => serde_json::json!({"$unsupported": type_name}),
    }
}

/// `value_to_json`, except that a `Decimal128` is written as the extended JSON
/// object the insert path reads, at any depth. Every other value keeps the JSON
/// [`value_to_json`] writes, so a copy sends only its decimals differently: a
/// non-finite double stays `null` as before.
pub(super) fn value_to_duplicate_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Decimal(decimal) => serde_json::json!({"$numberDecimal": decimal}),
        Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(value_to_duplicate_json).collect())
        }
        Value::Document(doc) => {
            let map: serde_json::Map<String, serde_json::Value> = doc
                .iter()
                .map(|(key, value)| (key.clone(), value_to_duplicate_json(value)))
                .collect();
            serde_json::Value::Object(map)
        }
        other => value_to_json(other),
    }
}

impl DataGridPanel {
    /// Database the connection's `table_details` cache is keyed by for the table
    /// this panel shows.
    ///
    /// The table's own database leads — a table opened from the sidebar carries
    /// it even when the connection recorded no active database, because
    /// connecting leaves `active_database` unset and only clicking the database
    /// node sets it. This is the key the fetch that fills the cache writes with,
    /// so every reader must build it the same way.
    pub(super) fn table_details_database(
        connected: &datatab_core::ConnectedProfile,
        database: Option<&str>,
    ) -> String {
        database
            .or(connected.active_database.as_deref())
            .unwrap_or("default")
            .to_string()
    }

    /// Cached details of the table this panel shows, keyed exactly as
    /// [`DataGridPanel::table_details_database`] documents.
    ///
    /// Readers that build the key tuple themselves can drift from the writer —
    /// that drift is what left a reopened table read-only — so they read the
    /// entry through here instead.
    pub(super) fn table_details_for<'a>(
        &'a self,
        cx: &'a App,
    ) -> Option<&'a datatab_core::TableInfo> {
        let (profile_id, table_ref, database) = match &self.source {
            super::DataSource::Table {
                profile_id,
                database,
                table,
                ..
            } => (*profile_id, table, database.as_deref()),
            super::DataSource::Collection { .. } | super::DataSource::QueryResult { .. } => {
                return None;
            }
        };

        let state = self.app_state.read(cx);
        let connected = state.connections().get(&profile_id)?;
        let cache_key = (
            Self::table_details_database(connected, database),
            table_ref.schema.clone(),
            table_ref.name.clone(),
        );
        connected.table_details.get(&cache_key)
    }

    pub(super) fn get_column_default(&self, col: usize, cx: &Context<Self>) -> Option<String> {
        let col_name = self.result.columns.get(col)?.name.clone();
        let columns = self.table_details_for(cx)?.columns.as_deref()?;

        columns
            .iter()
            .find(|c| c.name == col_name)
            .and_then(|c| c.default_value.clone())
    }

    /// Returns the cached `ColumnInfo` list for the current table, if available.
    pub(super) fn get_column_details(
        &self,
        cx: &Context<Self>,
    ) -> Option<Vec<datatab_core::ColumnInfo>> {
        self.table_details_for(cx)?.columns.clone()
    }

    /// Returns the set of local column names that are FK source columns for the
    /// current table, using the cached `TableInfo.foreign_keys`.
    pub(super) fn get_fk_column_names(
        &self,
        cx: &Context<Self>,
    ) -> std::collections::HashSet<String> {
        let Some(details) = self.table_details_for(cx) else {
            return std::collections::HashSet::new();
        };

        details
            .foreign_keys
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .flat_map(|fk| fk.columns.iter().cloned())
            .collect()
    }

    pub(super) fn get_all_column_defaults(&self, cx: &Context<Self>) -> Vec<Option<String>> {
        let Some(columns) = self
            .table_details_for(cx)
            .and_then(|d| d.columns.as_deref())
        else {
            return vec![None; self.result.columns.len()];
        };

        // Map result columns to their defaults
        self.result
            .columns
            .iter()
            .map(|col| {
                columns
                    .iter()
                    .find(|c| c.name == col.name)
                    .and_then(|c| c.default_value.clone())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::single_line;

    #[test]
    fn single_line_collapses_a_multi_line_query() {
        let flux = "from(bucket: \"metrics\")\n  |> range(start: -24h)\n  |> limit(n: 100)";

        assert_eq!(
            single_line(flux),
            "from(bucket: \"metrics\") |> range(start: -24h) |> limit(n: 100)"
        );
    }
}
