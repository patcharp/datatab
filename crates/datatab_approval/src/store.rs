use datatab_policy::ExecutionClassification;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub connection_id: String,
    pub actor_id: String,
    pub tool_id: String,
    pub classification: ExecutionClassification,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingStatus {
    Pending,
    /// Approved and not yet used: the next identical call may run once.
    Approved,
    Rejected,
    /// Approved and already used by the call it authorized.
    Consumed,
}

/// The decision a person makes on a pending execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingExecution {
    pub id: Uuid,
    pub status: PendingStatus,
    pub plan: ExecutionPlan,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    /// Reason the person gave when rejecting, returned to the requesting agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Error)]
pub enum PendingStoreError {
    #[error("pending store backend error: {0}")]
    Backend(String),
    #[error("failed to (de)serialize pending payload: {0}")]
    Serialization(String),
}

/// Pluggable storage for pending executions awaiting approval.
///
/// All methods are fallible so that backend failures (SQLite I/O, serde) surface
/// explicitly rather than being swallowed. Implementations must be `Send + Sync` so
/// they can be placed inside `Box<dyn PendingExecutionStore>` and shared across
/// async runtimes that require `Sync` (e.g. `rmcp`).
pub trait PendingExecutionStore: Send + Sync {
    fn create_pending(
        &mut self,
        plan: &ExecutionPlan,
        expires_at: Option<i64>,
    ) -> Result<PendingExecution, PendingStoreError>;

    fn get_pending(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError>;

    /// Returns the entry with `id` whatever its status or expiry, so a caller
    /// can report how a request was resolved.
    fn get_execution(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError>;

    /// Applies a person's decision in one atomic step. Only an entry that is
    /// still `Pending` and not expired changes; every other entry is left as
    /// it is and `None` is returned. A rejection stores its reason in the same
    /// statement that writes the status, and an approval clears it. The entry
    /// returned is the one this call wrote, not a later read.
    ///
    /// When auditing is enabled, a decision and its audit row are committed
    /// together at decision time. A decision accepted before that guarantee
    /// existed, or made while auditing was off, is not re-checked when it is
    /// consumed. A volatile store has the weaker crash contract documented on
    /// the store itself.
    fn decide(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
    ) -> Result<Option<PendingExecution>, PendingStoreError>;

    /// Applies `decision` to an unexpired `Pending` entry and calls
    /// `before_commit` with the post-decision entry before committing the
    /// mutation. If the entry is missing, not `Pending`, or expired,
    /// `before_commit` is not called and `Ok(None)` is returned. If
    /// `before_commit` returns `Err`, the entry is left unchanged.
    ///
    /// A store that cannot make the mutation and the callback's write durable
    /// together must fail closed instead of committing the mutation first.
    fn decide_atomic(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
        before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
    ) -> Result<Option<PendingExecution>, PendingStoreError>;

    /// Returns only entries whose status is `Pending` AND whose `expires_at` is
    /// either absent or in the future relative to the current wall-clock time.
    fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError>;

    /// Finds the oldest approved, unexpired entry whose actor, connection,
    /// tool and payload equal `plan`'s and marks it `Consumed`, so one approval
    /// authorizes exactly one call. Expiry is checked again inside the write
    /// that marks the entry consumed, with the clock read at that point: an
    /// entry that expires after the candidate read is refused, and the next
    /// still-valid match is used instead of being lost. The classification is
    /// not compared: an approval requested through `request_execution` carries
    /// the escalated class of that tool, not the class of the call it approves.
    ///
    /// Consumption does not re-check the audit row. The guarantee belongs to
    /// the decision: an approval accepted while auditing was enabled committed
    /// with its row at that moment. Approvals committed before that guarantee,
    /// or while auditing was off, stay consumable as they were.
    fn consume_approved(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<Option<PendingExecution>, PendingStoreError>;

    /// Removes rows that are rejected or consumed OR whose `expires_at` is at
    /// or before `now_ms`. Approved rows that have not expired are kept,
    /// because they still authorize the call they were approved for. Call
    /// once at startup to prevent unbounded table growth.
    fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, PendingStoreError>;
}

/// Whether an approved entry authorizes `plan`: same actor, connection,
/// tool and payload.
pub fn approval_matches_plan(approved: &ExecutionPlan, plan: &ExecutionPlan) -> bool {
    approved.actor_id == plan.actor_id
        && approved.connection_id == plan.connection_id
        && approved.tool_id == plan.tool_id
        && approved.payload == plan.payload
}

fn now_epoch_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// An in-process pending execution store.
///
/// Its crash contract is weaker than a durable store's: `decide_atomic` writes
/// the audit row before it changes the in-memory entry, but a crash after the
/// audit write loses the entry with the process. An approval therefore cannot
/// survive without its audit row, and cannot execute after a restart because
/// the row is gone too.
#[derive(Debug, Clone, Default)]
pub struct InMemoryPendingExecutionStore {
    entries: Vec<PendingExecution>,
}

impl InMemoryPendingExecutionStore {
    /// [`PendingExecutionStore::consume_approved`] with the clock injected, so
    /// a test can make an approval expire between the candidate read and the
    /// consuming write.
    fn consume_approved_with_clock(
        &mut self,
        plan: &ExecutionPlan,
        mut now: impl FnMut() -> i64,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        let read_now = now();
        let mut candidates: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.status == PendingStatus::Approved
                    && entry.expires_at.is_none_or(|exp| exp > read_now)
                    && approval_matches_plan(&entry.plan, plan)
            })
            .map(|(index, entry)| (entry.created_at, index))
            .collect();
        candidates.sort_by_key(|&(created_at, _)| created_at);

        for (_, index) in candidates {
            // The expiry guard is part of the write, with the clock read now,
            // so an approval that expires after the read is not consumed. The
            // next still-valid candidate is tried instead.
            let write_now = now();
            let Some(entry) = self.entries.get_mut(index) else {
                continue;
            };
            if entry.status != PendingStatus::Approved
                || entry.expires_at.is_some_and(|exp| exp <= write_now)
            {
                continue;
            }

            entry.status = PendingStatus::Consumed;
            return Ok(Some(entry.clone()));
        }

        Ok(None)
    }

    /// [`PendingExecutionStore::decide_atomic`] with the clock injected. The
    /// clock is read again after the audit callback, at the write, so an entry
    /// that expires while the callback runs is not decided (#721).
    fn decide_atomic_with_clock(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
        before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
        mut now: impl FnMut() -> i64,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        let read_now = now();
        let Some(index) = self.entries.iter().position(|entry| {
            entry.id == id
                && entry.status == PendingStatus::Pending
                && entry
                    .expires_at
                    .is_none_or(|expires_at| expires_at > read_now)
        }) else {
            return Ok(None);
        };

        let Some(mut candidate) = self.entries.get(index).cloned() else {
            return Ok(None);
        };
        match decision {
            ApprovalDecision::Approve => {
                candidate.status = PendingStatus::Approved;
                candidate.rejection_reason = None;
            }
            ApprovalDecision::Reject => {
                candidate.status = PendingStatus::Rejected;
                candidate.rejection_reason = rejection_reason.map(str::to_string);
            }
        }

        // The callback writes the audit row first; the entry changes only after
        // that write succeeded, so a failure leaves it pending.
        before_commit(&candidate)?;

        // Re-check at the write, with the clock read there: an entry that
        // expired while the audit row was written must not be decided.
        let write_now = now();
        let Some(slot) = self.entries.get_mut(index) else {
            return Ok(None);
        };
        if slot.id != id
            || slot.status != PendingStatus::Pending
            || slot
                .expires_at
                .is_some_and(|expires_at| expires_at <= write_now)
        {
            return Ok(None);
        }
        *slot = candidate.clone();

        Ok(Some(candidate))
    }
}

impl PendingExecutionStore for InMemoryPendingExecutionStore {
    fn create_pending(
        &mut self,
        plan: &ExecutionPlan,
        expires_at: Option<i64>,
    ) -> Result<PendingExecution, PendingStoreError> {
        let pending = PendingExecution {
            id: Uuid::new_v4(),
            status: PendingStatus::Pending,
            plan: plan.clone(),
            created_at: now_epoch_ms(),
            expires_at,
            rejection_reason: None,
        };

        self.entries.push(pending.clone());
        Ok(pending)
    }

    fn get_pending(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
        let now = now_epoch_ms();
        Ok(self
            .entries
            .iter()
            .find(|entry| {
                entry.id == id
                    && entry.status == PendingStatus::Pending
                    && entry.expires_at.is_none_or(|exp| exp > now)
            })
            .cloned())
    }

    fn decide(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        let now = now_epoch_ms();
        let Some(pending) = self.entries.iter_mut().find(|entry| {
            entry.id == id
                && entry.status == PendingStatus::Pending
                && entry.expires_at.is_none_or(|expires_at| expires_at > now)
        }) else {
            return Ok(None);
        };

        match decision {
            ApprovalDecision::Approve => {
                pending.status = PendingStatus::Approved;
                pending.rejection_reason = None;
            }
            ApprovalDecision::Reject => {
                pending.status = PendingStatus::Rejected;
                pending.rejection_reason = rejection_reason.map(str::to_string);
            }
        }

        Ok(Some(pending.clone()))
    }

    fn decide_atomic(
        &mut self,
        id: Uuid,
        decision: ApprovalDecision,
        rejection_reason: Option<&str>,
        before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        self.decide_atomic_with_clock(id, decision, rejection_reason, before_commit, now_epoch_ms)
    }

    fn get_execution(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
        Ok(self.entries.iter().find(|entry| entry.id == id).cloned())
    }

    fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError> {
        let now = now_epoch_ms();
        Ok(self
            .entries
            .iter()
            .filter(|entry| {
                entry.status == PendingStatus::Pending
                    && entry.expires_at.is_none_or(|exp| exp > now)
            })
            .cloned()
            .collect())
    }

    fn consume_approved(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<Option<PendingExecution>, PendingStoreError> {
        self.consume_approved_with_clock(plan, now_epoch_ms)
    }

    fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, PendingStoreError> {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            let is_finished = matches!(
                entry.status,
                PendingStatus::Rejected | PendingStatus::Consumed
            );
            let is_expired = entry.expires_at.is_some_and(|exp| exp <= now_ms);
            !is_finished && !is_expired
        });
        Ok(before - self.entries.len())
    }
}

#[cfg(test)]
mod tests {
    use datatab_policy::ExecutionClassification;

    use super::{
        ApprovalDecision, ExecutionPlan, InMemoryPendingExecutionStore, PendingExecutionStore,
        PendingStatus,
    };

    fn sample_plan() -> ExecutionPlan {
        ExecutionPlan {
            connection_id: "conn-a".to_string(),
            actor_id: "alice".to_string(),
            tool_id: "request_execution".to_string(),
            classification: ExecutionClassification::Write,
            payload: serde_json::json!({"query": "update users set active = true"}),
        }
    }

    #[test]
    fn create_pending_populates_created_at_and_id() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");

        assert_eq!(entry.status, PendingStatus::Pending);
        assert!(entry.created_at > 0, "created_at must be a real epoch ms");
        assert!(entry.expires_at.is_none());
    }

    #[test]
    fn list_pending_excludes_expired_entries() {
        let mut store = InMemoryPendingExecutionStore::default();

        let past_ms = 1_000i64;
        store
            .create_pending(&sample_plan(), Some(past_ms))
            .expect("create should succeed");

        let pending = store.list_pending().expect("list should succeed");
        assert!(
            pending.is_empty(),
            "expired entry must not appear in list_pending"
        );
    }

    #[test]
    fn list_pending_includes_non_expired_entries() {
        let mut store = InMemoryPendingExecutionStore::default();

        let far_future_ms = i64::MAX;
        store
            .create_pending(&sample_plan(), Some(far_future_ms))
            .expect("create should succeed");

        let pending = store.list_pending().expect("list should succeed");
        assert_eq!(
            pending.len(),
            1,
            "non-expired entry must appear in list_pending"
        );
    }

    #[test]
    fn decide_approve_round_trips() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");

        let updated = store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed")
            .expect("should find the entry");

        assert_eq!(updated.status, PendingStatus::Approved);
        assert!(updated.rejection_reason.is_none());
    }

    #[test]
    fn decide_reject_stores_the_reason_in_the_same_write() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");

        let updated = store
            .decide(entry.id, ApprovalDecision::Reject, Some("wrong table"))
            .expect("decide should succeed")
            .expect("should find the entry");

        assert_eq!(updated.status, PendingStatus::Rejected);
        assert_eq!(updated.rejection_reason.as_deref(), Some("wrong table"));
    }

    #[test]
    fn decide_leaves_an_already_decided_row_alone() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(entry.id, ApprovalDecision::Reject, Some("first reason"))
            .expect("decide should succeed")
            .expect("should find the entry");

        let second = store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        assert!(second.is_none(), "a decided row must not change again");
        let stored = store
            .get_execution(entry.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Rejected);
        assert_eq!(stored.rejection_reason.as_deref(), Some("first reason"));
    }

    #[test]
    fn decide_leaves_an_expired_pending_row_alone() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), Some(1_000i64))
            .expect("create should succeed");

        let result = store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        assert!(result.is_none(), "an expired row must not change");
        let stored = store
            .get_execution(entry.id)
            .expect("get_execution should succeed")
            .expect("the row is kept until purge");
        assert_eq!(stored.status, PendingStatus::Pending);
    }

    #[test]
    fn get_pending_returns_none_for_unknown_id() {
        let store = InMemoryPendingExecutionStore::default();
        let result = store
            .get_pending(uuid::Uuid::new_v4())
            .expect("get should succeed");
        assert!(result.is_none());
    }

    // S1: get_pending must return None for expired entries.
    #[test]
    fn get_pending_returns_none_for_expired_entry() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), Some(1_000i64))
            .expect("create should succeed");

        let result = store.get_pending(entry.id).expect("get should not error");
        assert!(
            result.is_none(),
            "expired entry must not be returned by get_pending"
        );
    }

    // S1: get_pending must return None for terminal (approved/rejected) entries.
    #[test]
    fn get_pending_returns_none_for_terminal_entry() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");

        store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        let result = store.get_pending(entry.id).expect("get should not error");
        assert!(
            result.is_none(),
            "approved entry must not be returned by get_pending"
        );
    }

    #[test]
    fn consume_approved_uses_a_matching_approval_once() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        let consumed = store
            .consume_approved(&sample_plan())
            .expect("consume should succeed")
            .expect("the approved entry should match");

        assert_eq!(consumed.id, entry.id);
        assert_eq!(consumed.status, PendingStatus::Consumed);
        assert!(
            store
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_none(),
            "an approval must authorize exactly one call"
        );
    }

    #[test]
    fn consume_approved_ignores_pending_rejected_and_different_payloads() {
        let mut store = InMemoryPendingExecutionStore::default();
        store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        let rejected = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(rejected.id, ApprovalDecision::Reject, None)
            .expect("decide should succeed");

        let mut other_payload = sample_plan();
        other_payload.payload = serde_json::json!({"query": "drop table users"});
        let approved_other = store
            .create_pending(&other_payload, None)
            .expect("create should succeed");
        store
            .decide(approved_other.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        assert!(
            store
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_none()
        );
    }

    #[test]
    fn consume_approved_ignores_classification_and_expired_approvals() {
        let mut store = InMemoryPendingExecutionStore::default();

        let expired = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(expired.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed")
            .expect("the row is pending");
        let expired_entry = store
            .entries
            .iter_mut()
            .find(|entry| entry.id == expired.id)
            .expect("the approved row exists");
        expired_entry.expires_at = Some(1_000i64);
        assert!(
            store
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_none(),
            "an expired approval must not authorize a call"
        );

        let mut escalated = sample_plan();
        escalated.classification = ExecutionClassification::Admin;
        let approved = store
            .create_pending(&escalated, None)
            .expect("create should succeed");
        store
            .decide(approved.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");

        let consumed = store
            .consume_approved(&sample_plan())
            .expect("consume should succeed")
            .expect("classification is not part of the match");
        assert_eq!(consumed.id, approved.id);
    }

    fn scripted_clock(times: Vec<i64>) -> impl FnMut() -> i64 {
        let mut times = times.into_iter();
        move || {
            times
                .next()
                .expect("the store read the clock more often than the test scripted")
        }
    }

    #[test]
    fn consume_approved_rejects_an_approval_that_expires_after_the_read() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(entry.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");
        store
            .entries
            .iter_mut()
            .find(|stored| stored.id == entry.id)
            .expect("the approved row exists")
            .expires_at = Some(2_000);

        let consumed = store
            .consume_approved_with_clock(&sample_plan(), scripted_clock(vec![1_000, 2_000]))
            .expect("consume should succeed");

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
        let mut store = InMemoryPendingExecutionStore::default();
        let oldest = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        let later = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        for id in [oldest.id, later.id] {
            store
                .decide(id, ApprovalDecision::Approve, None)
                .expect("decide should succeed");
        }
        for entry in &mut store.entries {
            match entry.id {
                id if id == oldest.id => {
                    entry.created_at = 1;
                    entry.expires_at = Some(2_000);
                }
                id if id == later.id => entry.created_at = 2,
                _ => {}
            }
        }

        let consumed = store
            .consume_approved_with_clock(&sample_plan(), scripted_clock(vec![1_000, 2_000, 2_000]))
            .expect("consume should succeed")
            .expect("the later still-valid approval should be consumed");

        assert_eq!(consumed.id, later.id);
        assert_eq!(consumed.status, PendingStatus::Consumed);
        let stored = store
            .get_execution(oldest.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
    }

    #[test]
    fn decide_atomic_rejects_an_entry_that_expires_during_the_audit_write() {
        let mut store = InMemoryPendingExecutionStore::default();
        let entry = store
            .create_pending(&sample_plan(), Some(2_000))
            .expect("create should succeed");

        let mut callback_ran = false;
        let result = store
            .decide_atomic_with_clock(
                entry.id,
                ApprovalDecision::Approve,
                None,
                &mut |_| {
                    callback_ran = true;
                    Ok(())
                },
                scripted_clock(vec![1_000, 2_000]),
            )
            .expect("decide_atomic should not error");

        assert!(callback_ran, "the audit callback runs before the write");
        assert!(
            result.is_none(),
            "an entry that expires while its audit row is written must not be decided"
        );
        let stored = store
            .get_execution(entry.id)
            .expect("get_execution should succeed")
            .expect("the row is kept");
        assert_eq!(stored.status, PendingStatus::Pending);
    }

    #[test]
    fn purge_keeps_live_approvals_and_drops_finished_entries() {
        let mut store = InMemoryPendingExecutionStore::default();
        let consumed = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(consumed.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed")
            .expect("the row is pending");
        store
            .consume_approved(&sample_plan())
            .expect("consume should succeed")
            .expect("the approved row matches");
        let approved = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(approved.id, ApprovalDecision::Approve, None)
            .expect("decide should succeed");
        let rejected = store
            .create_pending(&sample_plan(), None)
            .expect("create should succeed");
        store
            .decide(rejected.id, ApprovalDecision::Reject, None)
            .expect("decide should succeed");

        let purged = store
            .purge_terminal_and_expired(now_epoch_ms_for_tests())
            .expect("purge should succeed");

        assert_eq!(purged, 2);
        assert!(
            store
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_some(),
            "the live approval must survive the purge"
        );
    }

    fn now_epoch_ms_for_tests() -> i64 {
        super::now_epoch_ms()
    }
}
