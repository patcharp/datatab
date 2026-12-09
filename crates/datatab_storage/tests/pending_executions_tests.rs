use datatab_approval::{ApprovalDecision, ExecutionPlan, PendingExecutionStore, PendingStatus};
use datatab_core::observability::{EventCategory, EventOutcome, EventRecord, EventSeverity};
use datatab_policy::ExecutionClassification;
use datatab_storage::{OwnedAuditEventExtended, StorageRuntime};

fn sample_plan() -> ExecutionPlan {
    ExecutionPlan {
        connection_id: "conn-test".to_string(),
        actor_id: "agent-a".to_string(),
        tool_id: "delete_rows".to_string(),
        classification: ExecutionClassification::Destructive,
        payload: serde_json::json!({"table": "users", "where": "id = 1"}),
    }
}

/// An AFTER UPDATE trigger inserts an orphan under a DEFERRABLE INITIALLY
/// DEFERRED foreign key, so the commit fails after SQLite has produced the
/// updated row.
const COMMIT_GUARD_SCHEMA: &str = "CREATE TABLE commit_guard_parent (id INTEGER PRIMARY KEY);
     CREATE TABLE commit_guard_child (
         id INTEGER PRIMARY KEY,
         parent_id INTEGER NOT NULL,
         FOREIGN KEY (parent_id) REFERENCES commit_guard_parent(id)
             DEFERRABLE INITIALLY DEFERRED
     );
     CREATE TRIGGER pending_commit_guard
     AFTER UPDATE ON app_pending_executions
     BEGIN
         INSERT INTO commit_guard_child (id, parent_id) VALUES (1, 999);
     END;";

#[expect(
    clippy::expect_used,
    reason = "non-#[test] fixture helper: setup failures must abort the test run with context"
)]
fn runtime() -> StorageRuntime {
    StorageRuntime::in_memory().expect("in_memory runtime should succeed")
}

#[test]
fn create_and_get_round_trip() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");

    assert_eq!(entry.status, PendingStatus::Pending);
    assert!(entry.created_at > 0);
    assert!(entry.expires_at.is_none());
    assert_eq!(entry.plan.tool_id, "delete_rows");
    assert_eq!(
        entry.plan.classification,
        ExecutionClassification::Destructive
    );

    let fetched = store
        .get_pending(entry.id)
        .expect("get_pending should succeed")
        .expect("entry should be found");

    assert_eq!(fetched.id, entry.id);
    assert_eq!(fetched.plan.connection_id, "conn-test");
    assert_eq!(
        fetched.plan.payload,
        serde_json::json!({"table": "users", "where": "id = 1"})
    );
}

#[test]
fn decide_approve_changes_stored_row() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");

    let updated = store
        .decide(entry.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed")
        .expect("entry should be found after the decision");

    assert_eq!(updated.status, PendingStatus::Approved);

    // get_pending only returns entries that are still in Pending status and not expired.
    // A row whose status was just set to Approved must no longer be returned.
    let re_fetched = store
        .get_pending(entry.id)
        .expect("get_pending should succeed");
    assert!(
        re_fetched.is_none(),
        "approved entry must not be returned by get_pending"
    );
}

#[test]
fn list_pending_excludes_expired_entries() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let past_ms = 1_000i64;
    store
        .create_pending(&sample_plan(), Some(past_ms))
        .expect("create_pending should succeed");

    let list = store.list_pending().expect("list_pending should succeed");
    assert!(
        list.is_empty(),
        "expired entry must not appear in list_pending"
    );
}

#[test]
fn list_pending_excludes_non_pending_status() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(entry.id, ApprovalDecision::Reject, None)
        .expect("decide should succeed");

    let list = store.list_pending().expect("list_pending should succeed");
    assert!(
        list.is_empty(),
        "rejected entry must not appear in list_pending"
    );
}

#[test]
fn list_pending_includes_non_expired_entries() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let far_future_ms = i64::MAX;
    store
        .create_pending(&sample_plan(), Some(far_future_ms))
        .expect("create_pending should succeed");

    let list = store.list_pending().expect("list_pending should succeed");
    assert_eq!(list.len(), 1, "non-expired pending entry must be listed");
}

#[test]
fn restart_survival_same_db_retains_pending_entry() {
    let rt = StorageRuntime::in_memory().expect("in_memory runtime should succeed");

    let entry = {
        let mut store_a = rt.pending_executions().expect("store A should open");
        store_a
            .create_pending(&sample_plan(), None)
            .expect("create_pending should succeed")
    };

    // Simulate restart: open a second store over the same underlying DB path.
    // Both stores open independent connections to the same file, verifying
    // that the row survives across store-instance boundaries.
    let store_b = rt.pending_executions().expect("store B should open");
    let list = store_b
        .list_pending()
        .expect("list_pending on store B should succeed");

    assert_eq!(
        list.len(),
        1,
        "pending entry must survive store-instance restart"
    );
    assert_eq!(list[0].id, entry.id);
    assert_eq!(list[0].plan.tool_id, "delete_rows");
}

#[test]
fn get_pending_returns_none_for_unknown_id() {
    let rt = runtime();
    let store = rt.pending_executions().expect("store should open");
    let result = store
        .get_pending(uuid::Uuid::new_v4())
        .expect("get_pending should succeed for unknown id");
    assert!(result.is_none());
}

#[test]
fn payload_with_nested_json_survives_round_trip() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let plan = ExecutionPlan {
        connection_id: "conn-a".to_string(),
        actor_id: "agent".to_string(),
        tool_id: "complex_tool".to_string(),
        classification: ExecutionClassification::Write,
        payload: serde_json::json!({
            "nested": {"key": "value", "arr": [1, 2, 3]},
            "flag": true
        }),
    };

    let entry = store
        .create_pending(&plan, None)
        .expect("create_pending should succeed");
    let fetched = store
        .get_pending(entry.id)
        .expect("get_pending should succeed")
        .expect("entry should be found");

    assert_eq!(fetched.plan.payload, plan.payload);
}

#[test]
fn approved_plan_is_consumed_exactly_once() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(entry.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed");

    let consumed = store
        .consume_approved(&sample_plan())
        .expect("consume_approved should succeed")
        .expect("the approved row should match the plan");

    assert_eq!(consumed.id, entry.id);
    assert_eq!(consumed.status, PendingStatus::Consumed);
    assert!(
        store
            .consume_approved(&sample_plan())
            .expect("consume_approved should succeed")
            .is_none(),
        "a consumed approval must not authorize a second call"
    );
}

#[test]
fn consume_approved_skips_pending_rejected_and_other_payloads() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    let rejected = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(rejected.id, ApprovalDecision::Reject, None)
        .expect("decide should succeed");

    let mut other = sample_plan();
    other.payload = serde_json::json!({"table": "users", "where": "id = 2"});
    let approved_other = store
        .create_pending(&other, None)
        .expect("create_pending should succeed");
    store
        .decide(approved_other.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed");

    assert!(
        store
            .consume_approved(&sample_plan())
            .expect("consume_approved should succeed")
            .is_none()
    );
}

#[test]
fn purge_keeps_live_approvals_and_drops_consumed_and_rejected_rows() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let consumed = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(consumed.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed")
        .expect("the row is pending");
    store
        .consume_approved(&sample_plan())
        .expect("consume_approved should succeed")
        .expect("the approved row matches");
    let approved = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(approved.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed");
    let rejected = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(rejected.id, ApprovalDecision::Reject, None)
        .expect("decide should succeed");

    let purged = store
        .purge_terminal_and_expired(i64::MAX - 1)
        .expect("purge should succeed");

    assert_eq!(purged, 2);
    assert!(
        store
            .consume_approved(&sample_plan())
            .expect("consume_approved should succeed")
            .is_some(),
        "the approved row must survive the purge"
    );
}

#[test]
fn approval_given_by_one_process_is_consumed_by_another() {
    let path = std::env::temp_dir().join(format!(
        "datatab_pending_cross_process_{}_{}.sqlite",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));

    let app_runtime = StorageRuntime::for_path(path.clone()).expect("app runtime should open");
    let server_runtime =
        StorageRuntime::for_path(path.clone()).expect("server runtime should open");
    let mut app_store = app_runtime
        .pending_executions()
        .expect("app store should open");
    let mut server_store = server_runtime
        .pending_executions()
        .expect("server store should open");

    let queued = server_store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    let listed = app_store
        .list_pending()
        .expect("list_pending should succeed");
    assert!(listed.iter().any(|entry| entry.id == queued.id));

    app_store
        .decide(queued.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed")
        .expect("the queued row is pending");

    // The other connection still sees the row as pending in a stale read, but
    // its guarded update changes nothing and keeps the first decision.
    let losing = server_store
        .decide(queued.id, ApprovalDecision::Reject, Some("late reject"))
        .expect("the losing decide should not error");
    assert!(
        losing.is_none(),
        "a decided row must not accept a second decision"
    );
    let after_race = server_store
        .get_execution(queued.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(after_race.status, PendingStatus::Approved);
    assert!(after_race.rejection_reason.is_none());

    let consumed = server_store
        .consume_approved(&sample_plan())
        .expect("consume_approved should succeed")
        .expect("the server should see the approval given by the app");
    assert_eq!(consumed.id, queued.id);

    for suffix in ["", "-wal", "-shm"] {
        let file = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("failed to remove {}: {error}", file.display()),
        }
    }
}

#[test]
fn decide_reject_stores_the_reason_for_the_requester() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    let rejected = store
        .decide(entry.id, ApprovalDecision::Reject, Some("wrong table"))
        .expect("decide should succeed")
        .expect("entry should be found");

    assert_eq!(rejected.status, PendingStatus::Rejected);
    assert_eq!(rejected.rejection_reason.as_deref(), Some("wrong table"));

    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("a rejected entry stays readable");
    assert_eq!(fetched.status, PendingStatus::Rejected);
    assert_eq!(fetched.rejection_reason.as_deref(), Some("wrong table"));
    assert!(
        store
            .get_pending(entry.id)
            .expect("get_pending should succeed")
            .is_none(),
        "a rejected entry is no longer pending"
    );
}

#[test]
fn decide_reject_without_reason_keeps_it_empty() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    let rejected = store
        .decide(entry.id, ApprovalDecision::Reject, None)
        .expect("decide should succeed")
        .expect("entry should be found");

    assert_eq!(rejected.status, PendingStatus::Rejected);
    assert!(rejected.rejection_reason.is_none());
}

#[test]
fn decide_refuses_a_second_decision_and_keeps_the_first() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(entry.id, ApprovalDecision::Reject, Some("first reason"))
        .expect("decide should succeed")
        .expect("entry should be found");

    let second = store
        .decide(entry.id, ApprovalDecision::Approve, None)
        .expect("the losing decide should not error");

    assert!(second.is_none(), "a decided row must not change again");
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("a decided entry stays readable");
    assert_eq!(fetched.status, PendingStatus::Rejected);
    assert_eq!(fetched.rejection_reason.as_deref(), Some("first reason"));
}

#[test]
fn decide_refuses_an_expired_pending_row() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");

    let entry = store
        .create_pending(&sample_plan(), Some(1_000i64))
        .expect("create_pending should succeed");
    let result = store
        .decide(entry.id, ApprovalDecision::Approve, None)
        .expect("decide should not error");

    assert!(result.is_none(), "an expired row must not change");
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept until purge");
    assert_eq!(fetched.status, PendingStatus::Pending);
}

/// A decision commits before it returns. An AFTER UPDATE trigger inserts an
/// orphan under a DEFERRABLE INITIALLY DEFERRED foreign key, so the commit
/// fails after SQLite has produced the RETURNING row. The failure must reach
/// the caller, and the row must stay pending because the commit rolled back.
#[test]
fn decide_surfaces_a_commit_failure_and_leaves_the_row_pending() {
    let rt = runtime();
    rt.datatab_db()
        .execute_batch(COMMIT_GUARD_SCHEMA)
        .expect("the guard schema should be created");

    let mut store = rt.pending_executions().expect("store should open");
    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");

    let result = store.decide(entry.id, ApprovalDecision::Approve, None);

    assert!(
        result.is_err(),
        "a failed commit must not be reported as a successful decision: {result:?}"
    );
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(
        fetched.status,
        PendingStatus::Pending,
        "the rolled-back decision must leave the row pending"
    );
}

/// `consume_approved` writes with `execute`, which checks the statement reset
/// where autocommit reports a failed commit. The failure must reach the caller
/// and the approval must stay unconsumed.
#[test]
fn consume_approved_surfaces_a_commit_failure_and_keeps_the_approval() {
    let rt = runtime();
    let mut store = rt.pending_executions().expect("store should open");
    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");
    store
        .decide(entry.id, ApprovalDecision::Approve, None)
        .expect("decide should succeed")
        .expect("the row is pending");

    rt.datatab_db()
        .execute_batch(COMMIT_GUARD_SCHEMA)
        .expect("the guard schema should be created");

    let result = store.consume_approved(&sample_plan());

    assert!(
        result.is_err(),
        "a failed commit must not be reported as a consumed approval: {result:?}"
    );
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(
        fetched.status,
        PendingStatus::Approved,
        "the rolled-back consume must leave the approval in place"
    );
}

fn audit_event() -> OwnedAuditEventExtended {
    let event = EventRecord::new(
        1_700_000_000_000,
        EventSeverity::Info,
        EventCategory::Mcp,
        EventOutcome::Success,
    )
    .with_action("mcp_approve_execution")
    .with_summary("MCP execution approved")
    .with_actor_id("reviewer-a")
    .with_object_ref("pending_execution", "test-pending-id");

    OwnedAuditEventExtended::from_event(&event)
}

/// Both the decision and the audit row are written inside the transaction. A
/// deferred foreign-key failure at `COMMIT` must roll both back and leave the
/// shared connection ready for the next decision.
#[test]
fn decide_with_audit_rolls_back_both_tables_when_commit_fails() {
    let rt = runtime();
    let (_, mut store, _writer) = rt
        .audit_and_pending_executions()
        .expect("the unified audit and pending store should open");
    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");

    rt.datatab_db()
        .execute_batch(COMMIT_GUARD_SCHEMA)
        .expect("the guard schema should be created");

    let result = store.decide_with_audit(entry.id, ApprovalDecision::Approve, None, |_| {
        Ok::<_, ()>(Some(audit_event()))
    });

    assert!(
        result.is_err(),
        "a failed commit must not be reported as a successful decision: {result:?}"
    );
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(
        fetched.status,
        PendingStatus::Pending,
        "the rolled-back decision must leave the row pending"
    );

    let audit_count: i64 = rt
        .datatab_db()
        .query_row("SELECT COUNT(*) FROM aud_audit_events", [], |row| {
            row.get(0)
        })
        .expect("the audit count should be readable");
    assert_eq!(audit_count, 0, "the rolled-back audit row must be gone");

    rt.datatab_db()
        .execute_batch(
            "DROP TRIGGER pending_commit_guard;
             DROP TABLE commit_guard_child;
             DROP TABLE commit_guard_parent;",
        )
        .expect("the guard schema should be dropped");

    let retried = store
        .decide_with_audit(entry.id, ApprovalDecision::Approve, None, |_| {
            Ok::<_, ()>(Some(audit_event()))
        })
        .expect("the connection is not left inside the failed transaction");
    assert!(
        retried.1.is_some(),
        "the retry must prove it inserted its audit row"
    );

    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(fetched.status, PendingStatus::Approved);
    let audit_count: i64 = rt
        .datatab_db()
        .query_row("SELECT COUNT(*) FROM aud_audit_events", [], |row| {
            row.get(0)
        })
        .expect("the audit count should be readable");
    assert_eq!(audit_count, 1);
}

/// A `BEFORE INSERT` trigger that skips the insert must fail the decision, not
/// report a stale `last_insert_rowid` while the request stays pending.
#[test]
fn decide_with_audit_fails_when_the_audit_insert_is_skipped() {
    let rt = runtime();
    let (_, mut store, writer) = rt
        .audit_and_pending_executions()
        .expect("the unified audit and pending store should open");
    let entry = store
        .create_pending(&sample_plan(), None)
        .expect("create_pending should succeed");

    // Seed a row so reporting `last_insert_rowid` would return this stale id.
    rt.datatab_db()
        .execute_batch(
            "INSERT INTO aud_audit_events
                 (actor_id, tool_id, decision, created_at_epoch_ms)
             VALUES ('seed', 'seed', 'allow', 1);",
        )
        .expect("the seed audit row should be inserted");

    rt.datatab_db()
        .execute_batch(
            "CREATE TRIGGER skip_audit_insert
             BEFORE INSERT ON aud_audit_events
             BEGIN
                 SELECT RAISE(IGNORE);
             END;",
        )
        .expect("the skip trigger should be created");

    let result =
        writer.decide_with_audit(entry.id, ApprovalDecision::Reject, Some("unsafe"), |_| {
            Ok::<_, ()>(Some(audit_event()))
        });

    assert!(
        result.is_err(),
        "a skipped audit insert must fail the decision: {result:?}"
    );
    let fetched = store
        .get_execution(entry.id)
        .expect("get_execution should succeed")
        .expect("the row is kept");
    assert_eq!(fetched.status, PendingStatus::Pending);
    assert!(
        fetched.rejection_reason.is_none(),
        "the rolled-back rejection must not store its reason"
    );

    let audit_count: i64 = rt
        .datatab_db()
        .query_row("SELECT COUNT(*) FROM aud_audit_events", [], |row| {
            row.get(0)
        })
        .expect("the audit count should be readable");
    assert_eq!(
        audit_count, 1,
        "the failed decision must not reuse the seed row's id or add a row"
    );

    rt.datatab_db()
        .execute_batch("DROP TRIGGER skip_audit_insert")
        .expect("the skip trigger should be dropped");

    writer
        .decide_with_audit(entry.id, ApprovalDecision::Reject, Some("unsafe"), |_| {
            Ok::<_, ()>(Some(audit_event()))
        })
        .expect("the retry should succeed once the insert is not skipped");

    let audit_count: i64 = rt
        .datatab_db()
        .query_row("SELECT COUNT(*) FROM aud_audit_events", [], |row| {
            row.get(0)
        })
        .expect("the audit count should be readable");
    assert_eq!(audit_count, 2);
}
