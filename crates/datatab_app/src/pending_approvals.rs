//! The cached view of MCP executions waiting for a decision.
//!
//! The status bar and the notification list draw every frame, so they read
//! this snapshot. A background reader refreshes it from its own local store
//! connection on [`PENDING_APPROVALS_REFRESH_INTERVAL`], and an in-app
//! decision or request asks for an immediate refresh. Drawing never touches
//! the store, so a slow or locked database cannot stall a frame.
//!
//! The reader uses its own SQLite connection rather than the runtime's store:
//! SQLite lets it read alongside the writer, and a read that waits on the
//! database lock never blocks a decision the person makes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use datatab_approval::{PendingExecution, PendingExecutionStore};
use datatab_mcp::PendingExecutionSummary;

/// How often the background reader refreshes the pending approvals snapshot.
pub const PENDING_APPROVALS_REFRESH_INTERVAL: Duration = Duration::from_secs(3);

/// One read of the pending store. `entries` is empty whenever `error` is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingApprovalsSnapshot {
    entries: Vec<PendingExecutionSummary>,
    error: Option<String>,
}

impl PendingApprovalsSnapshot {
    pub fn entries(&self) -> &[PendingExecutionSummary] {
        &self.entries
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The snapshot and the ticket of the newest read applied to it.
struct PendingApprovalsState {
    snapshot: PendingApprovalsSnapshot,
    applied_ticket: u64,
}

/// A shareable snapshot of the pending executions, refreshed off the UI thread.
///
/// Reads may overlap: a periodic read and the one an in-app decision asks for
/// can be in flight together. Each read takes a ticket before it touches the
/// store, and only a read newer than the last applied one may replace the
/// snapshot. An older read that finishes last is dropped, so a decision can
/// never be undone by a read that started before it.
#[derive(Clone)]
pub struct PendingApprovalsCache {
    state: Arc<RwLock<PendingApprovalsState>>,
    store: Arc<RwLock<Option<Arc<dyn PendingExecutionStore>>>>,
    next_ticket: Arc<AtomicU64>,
}

impl PendingApprovalsCache {
    pub fn new(store: Arc<dyn PendingExecutionStore>) -> Self {
        Self {
            state: Arc::new(RwLock::new(PendingApprovalsState {
                snapshot: PendingApprovalsSnapshot::default(),
                applied_ticket: 0,
            })),
            store: Arc::new(RwLock::new(Some(store))),
            next_ticket: Arc::new(AtomicU64::new(0)),
        }
    }

    /// A cache with no reader, for an app whose pending store could not be
    /// opened. It stays empty and every refresh is a no-op.
    pub fn empty() -> Self {
        Self {
            state: Arc::new(RwLock::new(PendingApprovalsState {
                snapshot: PendingApprovalsSnapshot::default(),
                applied_ticket: 0,
            })),
            store: Arc::new(RwLock::new(None)),
            next_ticket: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The current snapshot. This never reads the store.
    pub fn snapshot(&self) -> PendingApprovalsSnapshot {
        self.state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .snapshot
            .clone()
    }

    /// Replaces the store the next refresh reads and clears the snapshot.
    /// Intended for tests and embeds that name their own store. Reads already
    /// in flight against the old store cannot apply afterwards.
    pub fn set_store(&self, store: Arc<dyn PendingExecutionStore>) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        *self
            .store
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(store);

        let barrier = self.next_ticket.fetch_add(1, Ordering::Relaxed) + 1;
        state.snapshot = PendingApprovalsSnapshot::default();
        state.applied_ticket = barrier;
    }

    /// Reads the pending store and replaces the snapshot. Returns whether the
    /// snapshot changed. Safe to call from a background thread.
    pub fn refresh(&self) -> bool {
        // The ticket is taken before the read starts, so a read that started
        // earlier always loses to one that started later, however they finish.
        let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed) + 1;

        let Some(store) = self
            .store
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return false;
        };

        let next = match store.list_pending() {
            Ok(pending) => PendingApprovalsSnapshot {
                entries: pending.iter().map(summary).collect(),
                error: None,
            },
            Err(error) => PendingApprovalsSnapshot {
                entries: Vec::new(),
                error: Some(error.to_string()),
            },
        };

        let mut state = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if ticket <= state.applied_ticket {
            return false;
        }

        state.applied_ticket = ticket;

        // Log a failure once, when it starts, not on every interval it lasts.
        if let Some(error) = &next.error
            && state.snapshot.error.as_deref() != Some(error.as_str())
        {
            log::debug!("Failed to list pending MCP approvals: {error}");
        }

        let changed = state.snapshot != next;

        if changed {
            state.snapshot = next;
        }

        changed
    }
}

fn summary(pending: &PendingExecution) -> PendingExecutionSummary {
    PendingExecutionSummary {
        id: pending.id.to_string(),
        actor_id: pending.plan.actor_id.clone(),
        connection_id: pending.plan.connection_id.clone(),
        tool_id: pending.plan.tool_id.clone(),
        classification: pending.plan.classification,
        status: format!("{:?}", pending.status).to_ascii_lowercase(),
        created_at_epoch_ms: pending.created_at,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use datatab_approval::{
        ApprovalDecision, ExecutionPlan, PendingExecution, PendingExecutionStore, PendingStatus,
        PendingStoreError,
    };
    use uuid::Uuid;

    use super::PendingApprovalsCache;

    /// A store whose reads can be held, so a test can finish a later read
    /// before an earlier one. Call 1 seeds the snapshot, call 2 blocks, and
    /// every call after that reports the decided state.
    struct GatedStore {
        calls: Mutex<usize>,
        started: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<Option<mpsc::Receiver<()>>>,
        before: Vec<PendingExecution>,
        after: Vec<PendingExecution>,
    }

    impl GatedStore {
        fn lock_calls(&self) -> std::sync::MutexGuard<'_, usize> {
            self.calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }
    }

    impl PendingExecutionStore for GatedStore {
        fn create_pending(
            &mut self,
            _plan: &ExecutionPlan,
            _expires_at: Option<i64>,
        ) -> Result<PendingExecution, PendingStoreError> {
            Err(PendingStoreError::Backend(
                "the gated test store is read-only".to_string(),
            ))
        }

        fn get_pending(&self, _id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            Ok(None)
        }

        fn get_execution(&self, _id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            Ok(None)
        }

        fn decide(
            &mut self,
            _id: Uuid,
            _decision: ApprovalDecision,
            _rejection_reason: Option<&str>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            Ok(None)
        }

        fn decide_atomic(
            &mut self,
            _id: Uuid,
            _decision: ApprovalDecision,
            _rejection_reason: Option<&str>,
            _before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            Ok(None)
        }

        fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError> {
            let call = {
                let mut calls = self.lock_calls();
                *calls += 1;
                *calls
            };

            if call == 1 {
                return Ok(self.before.clone());
            }

            if call == 2 {
                if let Some(started) = self
                    .started
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    let _ = started.send(());
                }

                if let Some(release) = self
                    .release
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    let _ = release.recv();
                }

                return Ok(self.before.clone());
            }

            Ok(self.after.clone())
        }

        fn consume_approved(
            &mut self,
            _plan: &ExecutionPlan,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            Ok(None)
        }

        fn purge_terminal_and_expired(&mut self, _now_ms: i64) -> Result<usize, PendingStoreError> {
            Ok(0)
        }
    }

    fn sample_pending() -> PendingExecution {
        PendingExecution {
            id: Uuid::new_v4(),
            status: PendingStatus::Pending,
            plan: ExecutionPlan {
                connection_id: "conn-a".to_string(),
                actor_id: "agent".to_string(),
                tool_id: "delete_records".to_string(),
                classification: serde_json::from_value(serde_json::json!("destructive"))
                    .expect("destructive classification"),
                payload: serde_json::json!({}),
            },
            created_at: 1,
            expires_at: None,
            rejection_reason: None,
        }
    }

    /// A read that started before a decision must not bring the request back
    /// when it finishes after the decision's read.
    #[test]
    fn an_older_read_never_replaces_a_newer_snapshot() {
        let pending = sample_pending();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let store = Arc::new(GatedStore {
            calls: Mutex::new(0),
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(Some(release_rx)),
            before: vec![pending],
            after: Vec::new(),
        });
        let cache = PendingApprovalsCache::new(store);

        assert!(cache.refresh(), "the seed read fills the snapshot");
        assert_eq!(cache.snapshot().len(), 1);

        let older = {
            let cache = cache.clone();
            thread::spawn(move || cache.refresh())
        };
        started_rx.recv().expect("the older read starts");

        assert!(
            cache.refresh(),
            "the newer read sees the request decided and applies"
        );
        assert!(cache.snapshot().is_empty(), "the newer read has applied");

        release_tx.send(()).expect("release the older read");
        assert!(
            !older.join().expect("the older read thread"),
            "the older read must not apply"
        );
        assert!(
            cache.snapshot().is_empty(),
            "an older read must not restore a request that a newer read removed"
        );
    }
}
