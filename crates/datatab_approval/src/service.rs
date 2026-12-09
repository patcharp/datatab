use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;
use uuid::Uuid;

use crate::store::{
    ApprovalDecision, ExecutionPlan, PendingExecution, PendingExecutionStore, PendingStatus,
    PendingStoreError,
};

/// Default approval TTL: 24 hours in milliseconds.
pub const DEFAULT_APPROVAL_TTL_MS: i64 = 86_400_000;

/// Longest rejection reason kept, in characters. Longer reasons are truncated.
pub const MAX_REJECTION_REASON_CHARS: usize = 500;

/// Trims the reason a person typed when rejecting, drops it when blank and
/// caps it at [`MAX_REJECTION_REASON_CHARS`] characters.
pub fn normalize_rejection_reason(reason: Option<&str>) -> Option<String> {
    let trimmed = reason?.trim();

    if trimmed.is_empty() {
        return None;
    }

    Some(
        trimmed
            .chars()
            .take(MAX_REJECTION_REASON_CHARS)
            .collect::<String>()
            .trim_end()
            .to_string(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedExecution {
    pub pending: PendingExecution,
    pub replay_plan: ExecutionPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedExecution {
    pub pending: PendingExecution,
}

#[derive(Debug, Error)]
pub enum ApprovalError {
    #[error("pending execution not found: {0}")]
    PendingNotFound(Uuid),
    #[error("pending execution is not in pending state: {0}")]
    InvalidTransition(Uuid),
    #[error(transparent)]
    Store(#[from] PendingStoreError),
}

pub struct ApprovalService {
    store: Box<dyn PendingExecutionStore>,
    ttl_ms: i64,
}

impl ApprovalService {
    pub fn new(store: Box<dyn PendingExecutionStore>) -> Self {
        Self {
            store,
            ttl_ms: DEFAULT_APPROVAL_TTL_MS,
        }
    }

    /// Creates an `ApprovalService` with a custom TTL for pending executions.
    pub fn with_ttl(store: Box<dyn PendingExecutionStore>, ttl_ms: i64) -> Self {
        Self { store, ttl_ms }
    }

    /// Sets the TTL for newly created pending executions.
    pub fn set_ttl_ms(&mut self, ttl_ms: i64) {
        self.ttl_ms = ttl_ms;
    }

    pub fn request_execution(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<PendingExecution, ApprovalError> {
        let expires_at = Some(now_epoch_ms() + self.ttl_ms);
        Ok(self.store.create_pending(plan, expires_at)?)
    }

    pub fn list_pending(&self) -> Result<Vec<PendingExecution>, ApprovalError> {
        Ok(self.store.list_pending()?)
    }

    /// Returns the execution with `pending_id` whatever its status, so a
    /// requester can learn that it was rejected and why.
    pub fn get_execution(
        &self,
        pending_id: Uuid,
    ) -> Result<Option<PendingExecution>, ApprovalError> {
        Ok(self.store.get_execution(pending_id)?)
    }

    /// Uses the approval granted for `plan`, if one exists, so it cannot
    /// authorize a second call.
    pub fn consume_approved(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<Option<PendingExecution>, ApprovalError> {
        Ok(self.store.consume_approved(plan)?)
    }

    /// Removes rejected, consumed and expired rows from the store.
    pub fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, ApprovalError> {
        Ok(self.store.purge_terminal_and_expired(now_ms)?)
    }

    /// Applies a decision without auditing it and returns the entry this call
    /// wrote, or the #621 error explaining why no row changed.
    pub fn decide(
        &mut self,
        pending_id: Uuid,
        decision: ApprovalDecision,
        normalized_rejection_reason: Option<&str>,
    ) -> Result<PendingExecution, ApprovalError> {
        match self
            .store
            .decide(pending_id, decision, normalized_rejection_reason)?
        {
            Some(updated) => Ok(updated),
            None => Err(self.failed_decision(pending_id)?),
        }
    }

    /// Applies a decision and runs `before_commit` before committing it. A
    /// callback error leaves the entry unchanged.
    pub fn decide_atomic(
        &mut self,
        pending_id: Uuid,
        decision: ApprovalDecision,
        normalized_rejection_reason: Option<&str>,
        before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
    ) -> Result<PendingExecution, ApprovalError> {
        match self.store.decide_atomic(
            pending_id,
            decision,
            normalized_rejection_reason,
            before_commit,
        )? {
            Some(updated) => Ok(updated),
            None => Err(self.failed_decision(pending_id)?),
        }
    }

    pub fn approve(&mut self, pending_id: Uuid) -> Result<ApprovedExecution, ApprovalError> {
        let updated = self.decide(pending_id, ApprovalDecision::Approve, None)?;

        Ok(ApprovedExecution {
            replay_plan: updated.plan.clone(),
            pending: updated,
        })
    }

    /// Rejects a pending execution. The reason is normalized with
    /// [`normalize_rejection_reason`] and stored so the requester can read it.
    pub fn reject(
        &mut self,
        pending_id: Uuid,
        reason: Option<&str>,
    ) -> Result<RejectedExecution, ApprovalError> {
        let reason = normalize_rejection_reason(reason);
        let updated = self.decide(pending_id, ApprovalDecision::Reject, reason.as_deref())?;

        Ok(RejectedExecution { pending: updated })
    }

    /// Explains a decision that changed no row. A row that still exists and
    /// has not expired was decided by another caller or process, so the
    /// decision cannot apply. A missing or expired row is reported as absent,
    /// which is the visibility rule `get_pending` has always used.
    fn failed_decision(&self, pending_id: Uuid) -> Result<ApprovalError, ApprovalError> {
        let now_ms = now_epoch_ms();
        let current = self.store.get_execution(pending_id)?;

        Ok(classify_failed_decision(
            pending_id,
            current.as_ref(),
            now_ms,
        ))
    }
}

/// Canonical #621 classification when an atomic `decide` updates 0 rows.
pub fn classify_failed_decision(
    pending_id: Uuid,
    existing: Option<&PendingExecution>,
    now_ms: i64,
) -> ApprovalError {
    match existing {
        Some(entry)
            if entry.status != PendingStatus::Pending
                && entry
                    .expires_at
                    .is_none_or(|expires_at| expires_at > now_ms) =>
        {
            ApprovalError::InvalidTransition(pending_id)
        }
        _ => ApprovalError::PendingNotFound(pending_id),
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use datatab_policy::ExecutionClassification;
    use uuid::Uuid;

    use crate::store::{
        ApprovalDecision, ExecutionPlan, InMemoryPendingExecutionStore, PendingExecution,
        PendingExecutionStore, PendingStatus, PendingStoreError,
    };

    use super::{ApprovalError, ApprovalService};

    fn sample_plan() -> ExecutionPlan {
        ExecutionPlan {
            connection_id: "conn-a".to_string(),
            actor_id: "alice".to_string(),
            tool_id: "request_execution".to_string(),
            classification: ExecutionClassification::Write,
            payload: serde_json::json!({"query": "update users set active = true"}),
        }
    }

    fn service() -> ApprovalService {
        ApprovalService::new(Box::new(InMemoryPendingExecutionStore::default()))
    }

    #[test]
    fn request_takes_snapshot_for_exact_replay() {
        let mut service = service();

        let mut mutable_plan = sample_plan();
        let pending = service
            .request_execution(&mutable_plan)
            .expect("request_execution should succeed");
        mutable_plan.payload = serde_json::json!({"query": "drop table users"});

        let approved = service
            .approve(pending.id)
            .expect("approve should succeed for pending record");

        assert_eq!(approved.pending.status, PendingStatus::Approved);
        assert_eq!(
            approved.replay_plan.payload,
            serde_json::json!({"query": "update users set active = true"})
        );
    }

    #[test]
    fn approve_after_reject_is_invalid_transition_and_keeps_the_reason() {
        let mut service = service();

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service
            .reject(pending.id, Some("not now"))
            .expect("reject should succeed for pending record");

        let result = service.approve(pending.id);
        assert!(
            matches!(result, Err(ApprovalError::InvalidTransition(id)) if id == pending.id),
            "expected InvalidTransition for a rejected record, got {result:?}"
        );

        let stored = service
            .get_execution(pending.id)
            .expect("get_execution should succeed")
            .expect("the rejected row is kept");
        assert_eq!(stored.status, PendingStatus::Rejected);
        assert_eq!(stored.rejection_reason.as_deref(), Some("not now"));
    }

    #[test]
    fn second_approve_is_invalid_transition_and_keeps_the_first_decision() {
        let mut service = service();

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service
            .approve(pending.id)
            .expect("the first approve should succeed");

        let result = service.approve(pending.id);
        assert!(
            matches!(result, Err(ApprovalError::InvalidTransition(id)) if id == pending.id),
            "expected InvalidTransition for an approved record, got {result:?}"
        );

        let stored = service
            .get_execution(pending.id)
            .expect("get_execution should succeed")
            .expect("the approved row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
        assert!(stored.rejection_reason.is_none());
    }

    #[test]
    fn reject_after_approve_is_invalid_transition_and_keeps_the_approval() {
        let mut service = service();

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service.approve(pending.id).expect("approve should succeed");

        let result = service.reject(pending.id, Some("too late"));
        assert!(
            matches!(result, Err(ApprovalError::InvalidTransition(id)) if id == pending.id),
            "expected InvalidTransition for an approved record, got {result:?}"
        );

        let stored = service
            .get_execution(pending.id)
            .expect("get_execution should succeed")
            .expect("the approved row is kept");
        assert_eq!(stored.status, PendingStatus::Approved);
        assert!(stored.rejection_reason.is_none());
    }

    #[test]
    fn unknown_id_is_not_found_for_either_decision() {
        let mut service = service();
        let unknown = uuid::Uuid::new_v4();

        let approve_result = service.approve(unknown);
        let reject_result = service.reject(unknown, Some("no such row"));

        assert!(
            matches!(approve_result, Err(ApprovalError::PendingNotFound(id)) if id == unknown),
            "expected PendingNotFound for approve, got {approve_result:?}"
        );
        assert!(
            matches!(reject_result, Err(ApprovalError::PendingNotFound(id)) if id == unknown),
            "expected PendingNotFound for reject, got {reject_result:?}"
        );
    }

    // W2: request_execution must set a non-null expires_at approximately 24h ahead.
    #[test]
    fn request_execution_sets_expires_at_24h_ahead() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut service = service();

        let before_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");

        let after_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;

        let expires = pending
            .expires_at
            .expect("expires_at must be set by request_execution");

        assert!(
            expires >= before_ms + super::DEFAULT_APPROVAL_TTL_MS,
            "expires_at must be at least 24h from before the call"
        );
        assert!(
            expires <= after_ms + super::DEFAULT_APPROVAL_TTL_MS,
            "expires_at must not be more than 24h from after the call"
        );
    }

    // S1: approving an expired pending id returns PendingNotFound.
    #[test]
    fn approve_expired_pending_returns_not_found() {
        let mut service = service();
        service.set_ttl_ms(1);

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");

        std::thread::sleep(std::time::Duration::from_millis(10));

        let result = service.approve(pending.id);
        assert!(
            matches!(result, Err(super::ApprovalError::PendingNotFound(_))),
            "expected PendingNotFound for expired entry, got {:?}",
            result
        );
    }

    #[test]
    fn reject_expired_pending_returns_not_found() {
        let mut service = service();
        service.set_ttl_ms(1);

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");

        std::thread::sleep(std::time::Duration::from_millis(10));

        let result = service.reject(pending.id, Some("too late"));
        assert!(
            matches!(result, Err(super::ApprovalError::PendingNotFound(id)) if id == pending.id),
            "expected PendingNotFound for expired entry, got {result:?}"
        );
    }

    /// An entry that was decided and then expired is reported as absent, as
    /// `get_pending` has always hidden it, not as a second decision.
    #[test]
    fn expired_decided_entry_returns_not_found() {
        let mut service = service();
        service.set_ttl_ms(250);

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service
            .approve(pending.id)
            .expect("approve should succeed before expiry");

        std::thread::sleep(std::time::Duration::from_millis(300));

        let result = service.reject(pending.id, Some("too late"));
        assert!(
            matches!(result, Err(super::ApprovalError::PendingNotFound(id)) if id == pending.id),
            "expected PendingNotFound for an expired entry, got {result:?}"
        );
    }

    // W2: a pending row with expires_at in the past is purged and not listed.
    #[test]
    fn purge_removes_expired_entries_from_list() {
        let store = InMemoryPendingExecutionStore::default();
        let mut service = ApprovalService::new(Box::new(store));

        // Force TTL of 1ms so the row expires almost immediately.
        service.set_ttl_ms(1);

        let _pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");

        // Sleep briefly so the entry expires.
        std::thread::sleep(std::time::Duration::from_millis(10));

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;

        let purged = service
            .purge_terminal_and_expired(now_ms)
            .expect("purge should succeed");

        assert_eq!(purged, 1, "one expired entry should have been purged");

        let listed = service.list_pending().expect("list should succeed");
        assert!(
            listed.is_empty(),
            "expired entry must not appear after purge"
        );
    }

    #[test]
    fn approved_plan_is_consumed_once_and_rejected_plan_never() {
        let mut service = service();

        let approved = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service
            .approve(approved.id)
            .expect("approve should succeed");

        let consumed = service
            .consume_approved(&sample_plan())
            .expect("consume should succeed")
            .expect("approved plan should be consumable");
        assert_eq!(consumed.id, approved.id);
        assert_eq!(consumed.status, PendingStatus::Consumed);
        assert!(
            service
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_none()
        );

        let rejected = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        service
            .reject(rejected.id, None)
            .expect("reject should succeed");
        assert!(
            service
                .consume_approved(&sample_plan())
                .expect("consume should succeed")
                .is_none(),
            "a rejected plan must never authorize a call"
        );
    }

    #[test]
    fn reject_stores_the_reason_and_keeps_the_entry_readable() {
        let mut service = service();

        let pending = service
            .request_execution(&sample_plan())
            .expect("request_execution should succeed");
        let rejected = service
            .reject(pending.id, Some("  touches production rows  "))
            .expect("reject should succeed");

        assert_eq!(rejected.pending.status, PendingStatus::Rejected);
        assert_eq!(
            rejected.pending.rejection_reason.as_deref(),
            Some("touches production rows")
        );

        let stored = service
            .get_execution(pending.id)
            .expect("get_execution should succeed")
            .expect("a rejected entry stays readable until it is purged");
        assert_eq!(stored.status, PendingStatus::Rejected);
        assert_eq!(
            stored.rejection_reason.as_deref(),
            Some("touches production rows")
        );
    }

    #[test]
    fn rejection_reason_is_dropped_when_blank_and_capped_when_long() {
        assert_eq!(super::normalize_rejection_reason(None), None);
        assert_eq!(super::normalize_rejection_reason(Some("   ")), None);

        let long_reason = "é".repeat(super::MAX_REJECTION_REASON_CHARS + 50);
        let normalized = super::normalize_rejection_reason(Some(&long_reason))
            .expect("a long reason is kept, truncated");
        assert_eq!(
            normalized.chars().count(),
            super::MAX_REJECTION_REASON_CHARS
        );
    }

    /// One store shared by two services, as the app and the `mcp` process
    /// share one database.
    struct SharedStore {
        inner: Arc<Mutex<Box<dyn PendingExecutionStore>>>,
    }

    impl SharedStore {
        fn lock(
            &self,
        ) -> Result<std::sync::MutexGuard<'_, Box<dyn PendingExecutionStore>>, PendingStoreError>
        {
            self.inner
                .lock()
                .map_err(|error| PendingStoreError::Backend(error.to_string()))
        }
    }

    impl PendingExecutionStore for SharedStore {
        fn create_pending(
            &mut self,
            plan: &ExecutionPlan,
            expires_at: Option<i64>,
        ) -> Result<PendingExecution, PendingStoreError> {
            self.lock()?.create_pending(plan, expires_at)
        }

        fn get_pending(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock()?.get_pending(id)
        }

        fn get_execution(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock()?.get_execution(id)
        }

        fn decide(
            &mut self,
            id: Uuid,
            decision: ApprovalDecision,
            rejection_reason: Option<&str>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock()?.decide(id, decision, rejection_reason)
        }

        fn decide_atomic(
            &mut self,
            id: Uuid,
            decision: ApprovalDecision,
            rejection_reason: Option<&str>,
            before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock()?
                .decide_atomic(id, decision, rejection_reason, before_commit)
        }

        fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError> {
            self.lock()?.list_pending()
        }

        fn consume_approved(
            &mut self,
            plan: &ExecutionPlan,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock()?.consume_approved(plan)
        }

        fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, PendingStoreError> {
            self.lock()?.purge_terminal_and_expired(now_ms)
        }
    }

    /// Two callers share one row and both approve it. Only the first decision
    /// may be written (#621).
    #[test]
    fn two_decisions_cannot_both_win() {
        let inner: Arc<Mutex<Box<dyn PendingExecutionStore>>> = Arc::new(Mutex::new(Box::new(
            InMemoryPendingExecutionStore::default(),
        )));
        let pending = inner
            .lock()
            .expect("store lock")
            .create_pending(&sample_plan(), Some(i64::MAX))
            .expect("create_pending should succeed");

        let mut app = ApprovalService::new(Box::new(SharedStore {
            inner: inner.clone(),
        }));
        let mut mcp = ApprovalService::new(Box::new(SharedStore { inner }));

        let app_result = app.approve(pending.id);
        let mcp_result = mcp.approve(pending.id);

        assert!(
            app_result.is_ok() ^ mcp_result.is_ok(),
            "exactly one decision may win: app={app_result:?}, mcp={mcp_result:?}"
        );

        let loser = if app_result.is_ok() {
            mcp_result
        } else {
            app_result
        };
        assert!(
            matches!(loser, Err(ApprovalError::InvalidTransition(id)) if id == pending.id),
            "the losing caller must see InvalidTransition, got {loser:?}"
        );
    }
}
