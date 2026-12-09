use datatab_core::{ExecutionContext, QueryRequest};
use postgres::Client;

use super::{ensure_outside_transaction_block, pg_quote_ident};

#[derive(Default)]
pub(super) struct SearchPath {
    // A later ROLLBACK can bring back a value even after we restore its base.
    ours: Vec<(String, String)>,
    block_possible: bool,
}

impl SearchPath {
    /// Applies the editor's schema when no transaction is open, and otherwise
    /// reports the pick it cannot apply. The caller attaches the warning to
    /// the result only when the request succeeds.
    pub(super) fn before_request(
        &mut self,
        client: &mut Client,
        request: &QueryRequest,
    ) -> Option<String> {
        let schema = selected_schema(request.execution_context.as_ref());
        let mut warning = None;
        if schema.is_some() || !self.ours.is_empty() {
            if self.outside_block(client) {
                self.settle(client);
                if let Some(schema) = schema
                    && let Err(error) = self.set_schema(client, schema)
                {
                    log_failure("apply", &error);
                }
            } else {
                warning = self.skipped_schema_warning(client, schema);
            }
        }
        self.block_possible |= may_open_block(&request.sql);
        warning
    }

    /// The warning for a pick the open transaction keeps out of the path in
    /// effect, or `None` when the bar already says what runs. A failed read
    /// (an aborted transaction) sends no warning and leaves the request to
    /// fail as before.
    fn skipped_schema_warning(&self, client: &mut Client, schema: Option<&str>) -> Option<String> {
        let path = read_path(client).ok()?;
        match schema {
            Some(schema) if first_path_entry(&path).as_deref() != Some(schema) => Some(format!(
                "Schema {} was not applied: the open transaction still uses search_path {path}. It applies after COMMIT or ROLLBACK.",
                pg_quote_ident(schema)
            )),
            None if self.base(&path).is_some() => Some(format!(
                "No schema was applied: the open transaction still uses search_path {path}. It applies after COMMIT or ROLLBACK."
            )),
            _ => None,
        }
    }

    pub(super) fn after_request(&mut self, client: &mut Client) {
        if !self.ours.is_empty() && self.outside_block(client) {
            self.settle(client);
        }
    }

    fn outside_block(&mut self, client: &mut Client) -> bool {
        // The savepoint probe leaves the first snapshot to the user's SQL.
        if self.block_possible && ensure_outside_transaction_block(client).is_ok() {
            self.block_possible = false;
        }
        !self.block_possible
    }

    fn settle(&self, client: &mut Client) {
        if !self.ours.is_empty()
            && let Err(error) = self.restore(client)
        {
            log_failure("restore", &error);
        }
    }

    fn restore(&self, client: &mut Client) -> Result<(), postgres::Error> {
        let current = read_path(client)?;
        if let Some(base) = self.base(&current) {
            write_path(client, base)?;
        }
        Ok(())
    }

    fn set_schema(&mut self, client: &mut Client, schema: &str) -> Result<(), postgres::Error> {
        let current = read_path(client)?;
        let base = self.base(&current).unwrap_or(&current).to_owned();
        let value = write_path(client, &prepend_schema(schema, &base))?;
        if self.base(&value).is_none() {
            self.ours.push((value, base));
        }
        Ok(())
    }

    fn base(&self, value: &str) -> Option<&str> {
        self.ours
            .iter()
            .find(|(ours, _)| ours == value)
            .map(|(_, base)| base.as_str())
    }
}

fn may_open_block(sql: &str) -> bool {
    sql.as_bytes()
        .windows(5)
        .any(|word| word.eq_ignore_ascii_case(b"begin") || word.eq_ignore_ascii_case(b"start"))
}

fn selected_schema(context: Option<&ExecutionContext>) -> Option<&str> {
    context?
        .schema
        .as_deref()
        .filter(|schema| !schema.is_empty() && *schema != "public")
}

fn prepend_schema(schema: &str, base: &str) -> String {
    let schema = pg_quote_ident(schema);
    if base.trim().is_empty() {
        schema
    } else {
        format!("{schema}, {base}")
    }
}

fn read_path(client: &mut Client) -> Result<String, postgres::Error> {
    // A utility statement: it reads the setting without taking a snapshot, so
    // a warning raised before the user's first statement cannot stop that
    // statement from setting the isolation level.
    client.query_one("SHOW search_path", &[])?.try_get(0)
}

/// The first identifier in a `search_path` value, as the engine reads it: an
/// unquoted entry is folded to lowercase, and a quoted one keeps its case with
/// `""` read as one `"`.
fn first_path_entry(path: &str) -> Option<String> {
    let trimmed = path.trim_start();
    let mut chars = trimmed.chars();
    if chars.next()? != '"' {
        let entry = trimmed.split(',').next()?.trim();
        return (!entry.is_empty()).then(|| entry.to_ascii_lowercase());
    }

    let mut name = String::new();
    loop {
        match chars.next()? {
            '"' if chars.as_str().starts_with('"') => {
                chars.next();
                name.push('"');
            }
            '"' => return Some(name),
            character => name.push(character),
        }
    }
}

fn write_path(client: &mut Client, path: &str) -> Result<String, postgres::Error> {
    client
        .query_one(
            "SELECT pg_catalog.set_config('search_path', $1, false)",
            &[&path],
        )?
        .try_get(0)
}

fn log_failure(operation: &str, error: &postgres::Error) {
    log::warn!(
        "PostgreSQL could not {operation} the editor search_path (SQLSTATE {:?})",
        error.code().map(postgres::error::SqlState::code)
    );
}

#[cfg(test)]
mod tests;
