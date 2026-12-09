use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use datatab_approval::{
    ApprovalDecision, ApprovalError, ExecutionPlan, PendingExecution, PendingExecutionStore,
    PendingStatus, PendingStoreError, approval_matches_plan,
};
use rusqlite::{Connection, TransactionBehavior};
use uuid::Uuid;

use crate::error::RepositoryError;
use crate::repositories::audit::{AuditRepository, OwnedAuditEventExtended};

/// SQLite-backed store for pending MCP executions awaiting human approval.
///
/// Holds a shared `Arc<Mutex<Connection>>` so it can be created cheaply from
/// the unified `StorageRuntime` connection without opening an extra file handle.
/// Access is serialized through the mutex; this matches the pattern used by
/// the viz repositories.
pub struct SqlitePendingExecutionStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqlitePendingExecutionStore {
    /// Creates a new store backed by the given shared connection.
    ///
    /// Migration 018 must have been applied before this is called (migration
    /// registry handles this during `StorageRuntime::for_path`).
    pub fn new(conn: Arc<Mutex<Connection>>) -> Result<Self, PendingStoreError> {
        Ok(Self { conn })
    }

    /// Applies a decision and its audit row on this store's own connection.
    ///
    /// Production callers get the same transaction through the typed
    /// `SqliteDecisionWriter` bound into `AuditService`; this method exists for
    /// callers that already hold the store alone.
    pub fn decide_with_audit<E, F>(
        &self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
        prepare_audit: F,
    ) -> Result<(PendingExecution, Option<i64>), SqliteDecideAuditError<E>>
    where
        F: FnOnce(&PendingExecution) -> Result<Option<OwnedAuditEventExtended>, E>,
    {
        SqliteDecisionWriter::new(self.conn.clone()).decide_with_audit(
            id,
            decision,
            rejection_reason,
            prepare_audit,
        )
    }

    /// [`PendingExecutionStore::consume_approved`] with the clock injected, so
    /// a test can make an approval expire between the candidate read and the
    /// consuming write.
    fn consume_approved_with_clock(
        &mut self,
        plan: &ExecutionPlan,
        mut now: impl FnMut() -> i64,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        // Take the write lock before reading the clock: another process may
        // hold it for up to the busy timeout, and an approval that expires
        // while this call waits must not be consumed.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let read_now = now();

        let mut stmt = tx
            .prepare(
                "SELECT id, tool_id, connection_id, actor_id, classification, payload_json,
                        status, created_at, expires_at, rejection_reason
                 FROM app_pending_executions
                 WHERE status = 'approved'
                   AND actor_id = ?1
                   AND connection_id = ?2
                   AND tool_id = ?3
                   AND (expires_at IS NULL OR expires_at > ?4)
                 ORDER BY created_at",
            )
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let rows = stmt
            .query_map(
                rusqlite::params![plan.actor_id, plan.connection_id, plan.tool_id, read_now],
                read_raw_row,
            )
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let mut candidates = Vec::new();
        for row in rows {
            let raw = row.map_err(|e| PendingStoreError::Backend(e.to_string()))?;
            candidates.push(row_to_execution(raw)?);
        }
        drop(stmt);

        let mut consumed = None;
        for mut candidate in candidates {
            if !approval_matches_plan(&candidate.plan, plan) {
                continue;
            }

            // The status and expiry guards make the transition atomic against
            // another process consuming the same approval and against this
            // approval expiring between the read and here. The clock is read
            // while the write lock is held. A candidate that expired meanwhile
            // is skipped so a later still-valid match is not lost.
            let write_now = now();
            let rows_changed = tx
                .execute(
                    "UPDATE app_pending_executions SET status = 'consumed'
                     WHERE id = ?1 AND status = 'approved'
                       AND (expires_at IS NULL OR expires_at > ?2)",
                    rusqlite::params![candidate.id.to_string(), write_now],
                )
                .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

            if rows_changed == 1 {
                candidate.status = PendingStatus::Consumed;
                consumed = Some(candidate);
                break;
            }
        }

        tx.commit()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        Ok(consumed)
    }
}

/// How a decision written through a [`SqliteDecisionWriter`] failed.
#[derive(Debug)]
pub enum SqliteDecideAuditError<E> {
    Approval(ApprovalError),
    Store(PendingStoreError),
    AuditRepository(RepositoryError),
    PrepareAudit(E),
}

/// Writes one decision and its audit row in one `BEGIN IMMEDIATE` transaction.
///
/// The writer shares its connection with the `SqlitePendingExecutionStore`
/// returned beside it by `StorageRuntime::audit_and_pending_executions`, so the
/// two never write through separate connections. It is bound into
/// `AuditService` when the app and the `mcp` server construct their stores.
#[derive(Clone)]
pub struct SqliteDecisionWriter {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteDecisionWriter {
    pub(crate) fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { conn }
    }

    /// Applies `decision` and, when `prepare_audit` returns an event, inserts
    /// that audit row before committing both. The clock is read only after
    /// `BEGIN IMMEDIATE` holds the write lock, so expiry and the classification
    /// of a lost decision use the same snapshot the decision writes to.
    ///
    /// A skipped audit insert is an error: `INSERT ... RETURNING id` returns no
    /// row instead of leaving a stale `last_insert_rowid` to report.
    pub fn decide_with_audit<E, F>(
        &self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
        prepare_audit: F,
    ) -> Result<(PendingExecution, Option<i64>), SqliteDecideAuditError<E>>
    where
        F: FnOnce(&PendingExecution) -> Result<Option<OwnedAuditEventExtended>, E>,
    {
        let (status, rejection_reason) = match decision {
            ApprovalDecision::Approve => (PendingStatus::Approved, None),
            ApprovalDecision::Reject => (PendingStatus::Rejected, rejection_reason),
        };
        let mut conn = self.conn.lock().map_err(|e| {
            SqliteDecideAuditError::Store(PendingStoreError::Backend(e.to_string()))
        })?;

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                SqliteDecideAuditError::Store(PendingStoreError::Backend(e.to_string()))
            })?;

        // The decision clock is read while the write lock is held.
        let now = now_epoch_ms();

        let updated = match tx.query_one(
            "UPDATE app_pending_executions
             SET status = ?1, rejection_reason = ?2
             WHERE id = ?3
               AND status = 'pending'
               AND (expires_at IS NULL OR expires_at > ?4)
             RETURNING id, tool_id, connection_id, actor_id, classification, payload_json,
                       status, created_at, expires_at, rejection_reason",
            rusqlite::params![status_to_str(status), rejection_reason, id.to_string(), now],
            read_raw_row,
        ) {
            Ok(row) => row_to_execution(row).map_err(SqliteDecideAuditError::Store)?,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                let error = match tx.query_row(
                    "SELECT id, tool_id, connection_id, actor_id, classification, payload_json,
                            status, created_at, expires_at, rejection_reason
                     FROM app_pending_executions
                     WHERE id = ?1",
                    rusqlite::params![id.to_string()],
                    read_raw_row,
                ) {
                    Ok(row) => {
                        let existing =
                            row_to_execution(row).map_err(SqliteDecideAuditError::Store)?;
                        datatab_approval::service::classify_failed_decision(
                            id,
                            Some(&existing),
                            now,
                        )
                    }
                    Err(rusqlite::Error::QueryReturnedNoRows) => {
                        datatab_approval::service::classify_failed_decision(id, None, now)
                    }
                    Err(error) => {
                        return Err(SqliteDecideAuditError::Store(PendingStoreError::Backend(
                            error.to_string(),
                        )));
                    }
                };

                return Err(SqliteDecideAuditError::Approval(error));
            }
            Err(error) => {
                return Err(SqliteDecideAuditError::Store(PendingStoreError::Backend(
                    error.to_string(),
                )));
            }
        };

        let audit_id = match prepare_audit(&updated) {
            Ok(Some(event)) => {
                let event = event.as_append();
                Some(
                    AuditRepository::append_extended_on(&tx, &event)
                        .map_err(SqliteDecideAuditError::AuditRepository)?,
                )
            }
            Ok(None) => None,
            Err(error) => return Err(SqliteDecideAuditError::PrepareAudit(error)),
        };

        tx.commit().map_err(|e| {
            SqliteDecideAuditError::Store(PendingStoreError::Backend(e.to_string()))
        })?;

        Ok((updated, audit_id))
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn status_to_str(c: PendingStatus) -> &'static str {
    match c {
        PendingStatus::Pending => "pending",
        PendingStatus::Approved => "approved",
        PendingStatus::Rejected => "rejected",
        PendingStatus::Consumed => "consumed",
    }
}

fn status_from_str(s: &str) -> Result<PendingStatus, PendingStoreError> {
    match s {
        "pending" => Ok(PendingStatus::Pending),
        "approved" => Ok(PendingStatus::Approved),
        "rejected" => Ok(PendingStatus::Rejected),
        "consumed" => Ok(PendingStatus::Consumed),
        other => Err(PendingStoreError::Serialization(format!(
            "unknown pending status: {other}"
        ))),
    }
}

type RawRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
);

fn read_raw_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, String>(1)?,
        row.get::<_, String>(2)?,
        row.get::<_, String>(3)?,
        row.get::<_, String>(4)?,
        row.get::<_, String>(5)?,
        row.get::<_, String>(6)?,
        row.get::<_, i64>(7)?,
        row.get::<_, Option<i64>>(8)?,
        row.get::<_, Option<String>>(9)?,
    ))
}

fn row_to_execution(raw: RawRow) -> Result<PendingExecution, PendingStoreError> {
    let (
        id_str,
        tool_id,
        connection_id,
        actor_id,
        class_json,
        payload_json,
        status_str,
        created_at,
        expires_at,
        rejection_reason,
    ) = raw;

    let id = Uuid::parse_str(&id_str)
        .map_err(|e| PendingStoreError::Serialization(format!("invalid uuid in store: {e}")))?;

    let classification = serde_json::from_str(&class_json).map_err(|e| {
        PendingStoreError::Serialization(format!("classification parse error: {e}"))
    })?;

    let payload: serde_json::Value = serde_json::from_str(&payload_json)
        .map_err(|e| PendingStoreError::Serialization(format!("payload parse error: {e}")))?;

    let status = status_from_str(&status_str)?;

    Ok(PendingExecution {
        id,
        status,
        plan: ExecutionPlan {
            connection_id,
            actor_id,
            tool_id,
            classification,
            payload,
        },
        created_at,
        expires_at,
        rejection_reason,
    })
}

impl PendingExecutionStore for SqlitePendingExecutionStore {
    fn create_pending(
        &mut self,
        plan: &ExecutionPlan,
        expires_at: Option<i64>,
    ) -> Result<PendingExecution, PendingStoreError> {
        let id = Uuid::new_v4();
        let created_at = now_epoch_ms();
        let classification_json = serde_json::to_string(&plan.classification)
            .map_err(|e| PendingStoreError::Serialization(e.to_string()))?;
        let payload_json = serde_json::to_string(&plan.payload)
            .map_err(|e| PendingStoreError::Serialization(e.to_string()))?;

        let conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        conn.execute(
            "INSERT INTO app_pending_executions
                (id, tool_id, connection_id, actor_id, classification, payload_json,
                 status, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
            rusqlite::params![
                id.to_string(),
                plan.tool_id,
                plan.connection_id,
                plan.actor_id,
                classification_json,
                payload_json,
                created_at,
                expires_at,
            ],
        )
        .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        Ok(PendingExecution {
            id,
            status: PendingStatus::Pending,
            plan: plan.clone(),
            created_at,
            expires_at,
            rejection_reason: None,
        })
    }

    fn get_pending(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
        let now = now_epoch_ms();
        let conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let result = conn.query_row(
            "SELECT id, tool_id, connection_id, actor_id, classification, payload_json,
                    status, created_at, expires_at, rejection_reason
             FROM app_pending_executions
             WHERE id = ?1
               AND status = 'pending'
               AND (expires_at IS NULL OR expires_at > ?2)",
            rusqlite::params![id.to_string(), now],
            read_raw_row,
        );

        match result {
            Ok(row) => Ok(Some(row_to_execution(row)?)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(PendingStoreError::Backend(e.to_string())),
        }
    }

    fn decide(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        // Reuse the #721 writer: it takes the write lock before reading the
        // clock, so a decision that expires while another process holds the
        // lock is refused just as a consumed approval is.
        let result = SqliteDecisionWriter::new(self.conn.clone()).decide_with_audit(
            id,
            decision,
            rejection_reason,
            |_| Ok::<Option<OwnedAuditEventExtended>, std::convert::Infallible>(None),
        );

        match result {
            Ok((decided, _audit_id)) => Ok(Some(decided)),
            Err(SqliteDecideAuditError::Approval(_)) => Ok(None),
            Err(SqliteDecideAuditError::Store(error)) => Err(error),
            Err(SqliteDecideAuditError::AuditRepository(error)) => {
                Err(PendingStoreError::Backend(error.to_string()))
            }
            Err(SqliteDecideAuditError::PrepareAudit(never)) => match never {},
        }
    }

    fn decide_atomic(
        &mut self,
        _id: Uuid,
        _decision: ApprovalDecision,
        _rejection_reason: Option<&str>,
        _before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        // A decision and its audit row must share one transaction. This store
        // alone cannot write the audit row, so it fails closed rather than
        // committing an unaudited decision.
        Err(PendingStoreError::Backend(
            "atomic decisions require the decision writer from \
             StorageRuntime::audit_and_pending_executions"
                .to_string(),
        ))
    }

    fn get_execution(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let result = conn.query_row(
            "SELECT id, tool_id, connection_id, actor_id, classification, payload_json,
                    status, created_at, expires_at, rejection_reason
             FROM app_pending_executions
             WHERE id = ?1",
            rusqlite::params![id.to_string()],
            read_raw_row,
        );

        match result {
            Ok(row) => Ok(Some(row_to_execution(row)?)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(PendingStoreError::Backend(e.to_string())),
        }
    }

    fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError> {
        let now = now_epoch_ms();
        let conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, tool_id, connection_id, actor_id, classification, payload_json,
                        status, created_at, expires_at, rejection_reason
                 FROM app_pending_executions
                 WHERE status = 'pending'
                   AND (expires_at IS NULL OR expires_at > ?1)",
            )
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let rows = stmt
            .query_map(rusqlite::params![now], read_raw_row)
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let mut executions = Vec::new();
        for row in rows {
            let raw = row.map_err(|e| PendingStoreError::Backend(e.to_string()))?;
            executions.push(row_to_execution(raw)?);
        }

        Ok(executions)
    }

    fn consume_approved(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        self.consume_approved_with_clock(plan, now_epoch_ms)
    }

    fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, PendingStoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        let rows_deleted = conn
            .execute(
                "DELETE FROM app_pending_executions
                 WHERE status IN ('rejected', 'consumed')
                    OR (expires_at IS NOT NULL AND expires_at <= ?1)",
                rusqlite::params![now_ms],
            )
            .map_err(|e| PendingStoreError::Backend(e.to_string()))?;

        Ok(rows_deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageRuntime;
    use datatab_policy::ExecutionClassification;

    fn sample_plan() -> ExecutionPlan {
        ExecutionPlan {
            connection_id: "conn-test".to_string(),
            actor_id: "agent-a".to_string(),
            tool_id: "delete_rows".to_string(),
            classification: ExecutionClassification::Destructive,
            payload: serde_json::json!({"table": "users", "where": "id = 1"}),
        }
    }

    fn scripted_clock(times: Vec<i64>) -> impl FnMut() -> i64 {
        let mut times = times.into_iter();
        move || {
            times
                .next()
                .expect("the store read the clock more often than the test scripted")
        }
    }

    fn set_times(store: &SqlitePendingExecutionStore, id: Uuid, created_at: i64, expires_at: i64) {
        store
            .conn
            .lock()
            .expect("the store connection should lock")
            .execute(
                "UPDATE app_pending_executions
                 SET created_at = ?2, expires_at = ?3
                 WHERE id = ?1",
                rusqlite::params![id.to_string(), created_at, expires_at],
            )
            .expect("the row times should be set");
    }

    #[test]
    fn consume_approved_reads_the_clock_after_taking_the_write_lock() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let rt = StorageRuntime::in_memory().expect("in_memory runtime should succeed");
        let mut store = rt.pending_executions().expect("store should open");
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create_pending should succeed");
        store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed")
            .expect("the row is pending");
        set_times(&store, entry.id, 0, 2_000);

        let mut other = rt.open_datatab_db().expect("second connection should open");
        other
            .busy_timeout(Duration::from_millis(20))
            .expect("the second connection should accept a busy timeout");
        let lock_held = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&lock_held);
        let mut first = true;

        let consumed = store
            .consume_approved_with_clock(&sample_plan(), move || {
                if first {
                    first = false;
                    // While this store holds the write lock, another
                    // connection cannot take it. Code that reads the clock
                    // before the lock sees this succeed. If the lock is held,
                    // the clock is now past the approval's expiry.
                    let locked = other
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .is_err();
                    observed.store(locked, Ordering::SeqCst);
                    return if locked { 2_000 } else { 1_000 };
                }
                1_000
            })
            .expect("consume should not error");

        assert!(
            lock_held.load(Ordering::SeqCst),
            "the clock must be read after the write lock is taken"
        );
        assert!(
            consumed.is_none(),
            "an approval that expired while the lock was held must not be consumed"
        );
        let stored = store
            .get_execution(entry.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
    }

    #[test]
    fn consume_approved_rejects_an_approval_that_expires_after_the_read() {
        let rt = StorageRuntime::in_memory().expect("in_memory runtime should succeed");
        let mut store = rt.pending_executions().expect("store should open");
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create_pending should succeed");
        store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed")
            .expect("the row is pending");
        set_times(&store, entry.id, 0, 2_000);

        let consumed = store
            .consume_approved_with_clock(&sample_plan(), scripted_clock(vec![1_000, 2_000]))
            .expect("consume should not error");

        assert!(
            consumed.is_none(),
            "an approval that expired between the read and the write must not be consumed"
        );
        let stored = store
            .get_execution(entry.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
    }

    #[test]
    fn consume_approved_uses_a_later_match_when_the_oldest_expires_after_the_read() {
        let rt = StorageRuntime::in_memory().expect("in_memory runtime should succeed");
        let mut store = rt.pending_executions().expect("store should open");
        let oldest = store
            .create_pending(&sample_plan(), None)
            .expect("create_pending should succeed");
        let later = store
            .create_pending(&sample_plan(), None)
            .expect("create_pending should succeed");
        for entry in [oldest.id, later.id] {
            store
                .decide(entry, ApprovalDecision::Approve, None)
                .expect("decide should succeed")
                .expect("the row is pending");
        }
        set_times(&store, oldest.id, 1, 2_000);
        set_times(&store, later.id, 2, i64::MAX);

        let consumed = store
            .consume_approved_with_clock(&sample_plan(), scripted_clock(vec![1_000, 2_000, 2_000]))
            .expect("consume should not error")
            .expect("the later still-valid approval should be consumed");

        assert_eq!(consumed.id, later.id);
        assert_eq!(consumed.status, PendingStatus::Consumed);
        let stored = store
            .get_execution(oldest.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
    }
}
