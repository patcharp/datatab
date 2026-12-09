use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    PathError, PathSession, READ_PATH_SQL, SearchPath, WRITE_PATH_SQL, prepend_schema,
    selected_schema,
};
use datatab_core::{DbError, ExecutionContext, QueryRequest};

struct FakeSession {
    path: String,
    reads: usize,
    write_attempts: usize,
    fail_write_at: Option<usize>,
    fail_reads: bool,
    writes: Vec<String>,
    cancelled: Arc<AtomicBool>,
    cancel_on_write_at: Option<usize>,
}

impl FakeSession {
    fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            reads: 0,
            write_attempts: 0,
            fail_write_at: None,
            fail_reads: false,
            writes: Vec::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
            cancel_on_write_at: None,
        }
    }

    fn with_cancelled(mut self, cancelled: Arc<AtomicBool>) -> Self {
        self.cancelled = cancelled;
        self
    }
}

impl PathSession for FakeSession {
    fn read_path(&mut self) -> Result<String, PathError> {
        self.reads += 1;
        if self.fail_reads {
            return Err(PathError::new(Some("08006".to_string())));
        }
        Ok(self.path.clone())
    }

    fn write_path(&mut self, path: &str) -> Result<String, PathError> {
        self.write_attempts += 1;
        if self.fail_write_at == Some(self.write_attempts) {
            return Err(PathError::new(Some("08006".to_string())));
        }
        self.writes.push(path.to_string());
        self.path = path.to_string();
        if self.cancel_on_write_at == Some(self.write_attempts) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
        Ok(self.path.clone())
    }
}

fn request(schema: Option<&str>) -> QueryRequest {
    QueryRequest {
        sql: "SELECT * FROM orders".to_string(),
        execution_context: Some(ExecutionContext {
            schema: schema.map(str::to_owned),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn request_without_context() -> QueryRequest {
    QueryRequest::new("SELECT 1")
}

#[test]
fn sends_the_documented_path_queries() {
    assert_eq!(
        READ_PATH_SQL,
        "SELECT pg_catalog.current_setting('search_path')"
    );
    assert_eq!(
        WRITE_PATH_SQL,
        "SELECT pg_catalog.set_config('search_path', $1, false)"
    );
}

#[test]
fn quotes_schema_and_keeps_the_base() {
    assert_eq!(
        prepend_schema("odd\"name", "\"$user\", public"),
        "\"odd\"\"name\", \"$user\", public"
    );
    assert_eq!(prepend_schema("other", ""), "\"other\"");
    assert_eq!(prepend_schema("other", "  \t  "), "\"other\"");
}

#[test]
fn skips_missing_empty_and_public_schemas() {
    assert_eq!(selected_schema(None), None);
    for (schema, expected) in [
        (None, None),
        (Some(""), None),
        (Some("public"), None),
        (Some("Public"), Some("Public")),
        (Some("other"), Some("other")),
    ] {
        let context = ExecutionContext {
            schema: schema.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(selected_schema(Some(&context)), expected);
    }
}

#[test]
fn applies_the_picked_schema_in_front_of_the_current_path() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");

    search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .expect("apply should not be cancelled");

    assert_eq!(session.reads, 1);
    assert_eq!(session.writes, vec!["\"sales\", \"$user\", public"]);
    assert_eq!(session.path, "\"sales\", \"$user\", public");
}

#[test]
fn restores_the_base_after_the_request() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");

    search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .expect("apply should not be cancelled");
    search_path.after_request(&mut session);

    assert_eq!(session.reads, 2);
    assert_eq!(
        session.writes,
        vec!["\"sales\", \"$user\", public", "\"$user\", public"]
    );
    assert_eq!(session.path, "\"$user\", public");
}

#[test]
fn leaves_a_path_the_statement_changed() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");

    search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .expect("apply should not be cancelled");
    session.path = "\"user_schema\", public".to_string();
    search_path.after_request(&mut session);

    assert_eq!(session.path, "\"user_schema\", public");
    assert_eq!(session.writes, vec!["\"sales\", \"$user\", public"]);

    // The entry is gone with the path, so a later request sends nothing.
    let writes_before = session.write_attempts;
    let reads_before = session.reads;
    search_path
        .before_request(&mut session, &request_without_context(), &cancelled)
        .expect("a request without a schema cannot be cancelled by path handling");
    assert_eq!(session.reads, reads_before);
    assert_eq!(session.write_attempts, writes_before);
}

#[test]
fn restores_after_the_statement_fails() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");

    let outcome: Result<(), DbError> = search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .and(Err(DbError::QueryFailed("boom".into())));
    search_path.after_request(&mut session);

    assert!(outcome.is_err());
    assert_eq!(
        session.writes,
        vec!["\"sales\", \"$user\", public", "\"$user\", public"]
    );
    assert_eq!(session.path, "\"$user\", public");
}

#[test]
fn restores_after_the_statement_is_cancelled() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");

    let outcome: Result<(), DbError> = search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .and(Err(DbError::Cancelled));
    search_path.after_request(&mut session);

    assert!(matches!(outcome, Err(DbError::Cancelled)));
    assert_eq!(session.path, "\"$user\", public");
}

#[test]
fn a_cancel_during_apply_skips_the_statement_and_still_restores() {
    let mut search_path = SearchPath::default();
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut session = FakeSession::new("\"$user\", public").with_cancelled(cancelled.clone());
    session.cancel_on_write_at = Some(1);

    let mut statement_ran = false;
    let outcome: Result<(), DbError> = search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .map(|()| {
            statement_ran = true;
        });
    search_path.after_request(&mut session);

    assert!(matches!(outcome, Err(DbError::Cancelled)));
    assert!(!statement_ran);
    assert_eq!(
        session.writes,
        vec!["\"sales\", \"$user\", public", "\"$user\", public"]
    );
    assert_eq!(session.path, "\"$user\", public");
}

#[test]
fn a_failed_restore_is_settled_by_the_next_request_without_a_schema() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");
    session.fail_write_at = Some(2);

    search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .expect("apply should not be cancelled");
    search_path.after_request(&mut session);

    assert_eq!(session.path, "\"sales\", \"$user\", public");
    assert_eq!(session.writes, vec!["\"sales\", \"$user\", public"]);

    search_path
        .before_request(&mut session, &request_without_context(), &cancelled)
        .expect("settling should not be cancelled");

    assert_eq!(session.path, "\"$user\", public");
    assert_eq!(
        session.writes,
        vec!["\"sales\", \"$user\", public", "\"$user\", public"]
    );
}

#[test]
fn a_failed_restore_is_settled_before_applying_another_schema() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");
    session.fail_write_at = Some(2);

    search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .expect("apply should not be cancelled");
    search_path.after_request(&mut session);

    assert_eq!(session.path, "\"sales\", \"$user\", public");

    search_path
        .before_request(&mut session, &request(Some("reporting")), &cancelled)
        .expect("apply should not be cancelled");
    search_path.after_request(&mut session);

    assert_eq!(session.path, "\"$user\", public");
    assert_eq!(
        session.writes,
        vec![
            "\"sales\", \"$user\", public",
            "\"$user\", public",
            "\"reporting\", \"$user\", public",
            "\"$user\", public"
        ]
    );
}

#[test]
fn no_schema_selected_sends_no_path_query() {
    let mut search_path = SearchPath::default();
    // A cancel flag already set must not turn this into a path cancellation:
    // the request sends no path query and behaves exactly as before.
    let cancelled = AtomicBool::new(true);
    let mut session = FakeSession::new("\"$user\", public");

    search_path
        .before_request(&mut session, &request_without_context(), &cancelled)
        .expect("a request without a schema cannot be cancelled by path handling");
    search_path.after_request(&mut session);

    assert_eq!(session.reads, 0);
    assert_eq!(session.write_attempts, 0);
    assert_eq!(session.path, "\"$user\", public");
}

#[test]
fn a_failed_apply_still_runs_the_request() {
    let mut search_path = SearchPath::default();
    let cancelled = AtomicBool::new(false);
    let mut session = FakeSession::new("\"$user\", public");
    session.fail_write_at = Some(1);

    let outcome: Result<i32, DbError> = search_path
        .before_request(&mut session, &request(Some("sales")), &cancelled)
        .map(|()| 7);
    search_path.after_request(&mut session);

    assert!(matches!(outcome, Ok(7)));
    assert_eq!(session.reads, 1);
    assert_eq!(session.write_attempts, 1);
    assert_eq!(session.path, "\"$user\", public");
}
