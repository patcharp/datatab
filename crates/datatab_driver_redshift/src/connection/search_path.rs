use std::sync::atomic::{AtomicBool, Ordering};

use datatab_core::{DbError, ExecutionContext, QueryRequest, SqlDialect};
use postgres::Client;

use crate::dialect::REDSHIFT_DIALECT;

/// SQL that reads the session's current `search_path`.
pub(super) const READ_PATH_SQL: &str = "SELECT pg_catalog.current_setting('search_path')";

/// SQL that writes the session's `search_path` without opening a transaction.
pub(super) const WRITE_PATH_SQL: &str = "SELECT pg_catalog.set_config('search_path', $1, false)";

/// A failure from one of the two path queries, carrying only its SQLSTATE.
///
/// The seam has its own error type so a test fake can fail without
/// constructing a `postgres::Error`, which has no public constructor.
#[derive(Debug)]
pub(super) struct PathError {
    sqlstate: Option<String>,
}

impl PathError {
    #[cfg(test)]
    pub(super) fn new(sqlstate: Option<String>) -> Self {
        Self { sqlstate }
    }

    fn sqlstate(&self) -> Option<&str> {
        self.sqlstate.as_deref()
    }

    fn is_cancelled(&self) -> bool {
        self.sqlstate() == Some(postgres::error::SqlState::QUERY_CANCELED.code())
    }
}

impl From<postgres::Error> for PathError {
    fn from(error: postgres::Error) -> Self {
        Self {
            sqlstate: error.code().map(|code| code.code().to_owned()),
        }
    }
}

/// The two path queries the search-path handling sends.
///
/// Production runs them on the locked [`Client`]; the tests use a fake that
/// records the path written and can fail or cancel on a chosen call.
pub(super) trait PathSession {
    fn read_path(&mut self) -> Result<String, PathError>;
    fn write_path(&mut self, path: &str) -> Result<String, PathError>;
}

impl PathSession for Client {
    fn read_path(&mut self) -> Result<String, PathError> {
        let row = self
            .query_one(READ_PATH_SQL, &[])
            .map_err(PathError::from)?;
        row.try_get(0).map_err(PathError::from)
    }

    fn write_path(&mut self, path: &str) -> Result<String, PathError> {
        let row = self
            .query_one(WRITE_PATH_SQL, &[&path])
            .map_err(PathError::from)?;
        row.try_get(0).map_err(PathError::from)
    }
}

#[derive(Default)]
pub(crate) struct SearchPath {
    /// The path this driver last wrote, paired with the base to restore.
    ///
    /// One entry is enough: Redshift has no user transaction that could bring
    /// an older value back. The entry stays until a restore has really
    /// written its base, so a cancel that hits the restore is settled by the
    /// next request.
    ours: Option<(String, String)>,
}

impl SearchPath {
    /// Applies the picked schema and settles any earlier write, returning
    /// [`DbError::Cancelled`] only when a path query was cancelled.
    ///
    /// A request that needs no path query returns `Ok(())` without consulting
    /// the cancel flag, exactly as it ran before schema handling existed.
    pub(super) fn before_request<Session: PathSession + ?Sized>(
        &mut self,
        session: &mut Session,
        request: &QueryRequest,
        cancelled: &AtomicBool,
    ) -> Result<(), DbError> {
        let schema = selected_schema(request.execution_context.as_ref());
        if schema.is_none() && self.ours.is_none() {
            return Ok(());
        }

        check_cancelled(cancelled)?;

        if self.ours.is_some()
            && let Err(error) = self.restore(session)
        {
            if error.is_cancelled() {
                return Err(DbError::Cancelled);
            }
            log_failure("restore", &error);
        }

        check_cancelled(cancelled)?;

        if let Some(schema) = schema
            && let Err(error) = self.set_schema(session, schema)
        {
            if error.is_cancelled() {
                return Err(DbError::Cancelled);
            }
            log_failure("apply", &error);
        }

        check_cancelled(cancelled)
    }

    pub(super) fn after_request<Session: PathSession + ?Sized>(&mut self, session: &mut Session) {
        if self.ours.is_some()
            && let Err(error) = self.restore(session)
        {
            log_failure("restore", &error);
        }
    }

    fn restore<Session: PathSession + ?Sized>(
        &mut self,
        session: &mut Session,
    ) -> Result<(), PathError> {
        let current = session.read_path()?;

        let Some((written, base)) = self.ours.as_ref() else {
            return Ok(());
        };

        if written != &current {
            // The statement changed the path itself, so the value this driver
            // set is gone and the user's choice is left alone.
            self.ours = None;
            return Ok(());
        }

        let base = base.clone();
        session.write_path(&base)?;
        self.ours = None;
        Ok(())
    }

    fn set_schema<Session: PathSession + ?Sized>(
        &mut self,
        session: &mut Session,
        schema: &str,
    ) -> Result<(), PathError> {
        let current = session.read_path()?;
        let base = self.base(&current).unwrap_or(&current).to_owned();
        let written = session.write_path(&prepend_schema(schema, &base))?;
        if self.base(&written).is_none() {
            self.ours = Some((written, base));
        }
        Ok(())
    }

    fn base(&self, value: &str) -> Option<&str> {
        self.ours
            .as_ref()
            .and_then(|(written, base)| (written == value).then_some(base.as_str()))
    }
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), DbError> {
    if cancelled.load(Ordering::SeqCst) {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}

fn selected_schema(context: Option<&ExecutionContext>) -> Option<&str> {
    context?
        .schema
        .as_deref()
        .filter(|schema| !schema.is_empty() && *schema != "public")
}

fn prepend_schema(schema: &str, base: &str) -> String {
    let schema = REDSHIFT_DIALECT.quote_identifier(schema);
    if base.trim().is_empty() {
        schema
    } else {
        format!("{schema}, {base}")
    }
}

fn log_failure(operation: &str, error: &PathError) {
    log::warn!(
        "Redshift could not {operation} the editor search_path (SQLSTATE {:?})",
        error.sqlstate()
    );
}

#[cfg(test)]
mod tests;
