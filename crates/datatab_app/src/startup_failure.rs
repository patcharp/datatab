//! The report for a startup that a configuration read stopped.
//!
//! A desktop user whose window never opens needs the failure on screen, not
//! only on a console they may not be looking at.

use datatab_audit::AuditService;
use datatab_core::observability::actions::SYSTEM_STARTUP_FAILED;
use datatab_core::observability::{EventCategory, EventOutcome, EventRecord, EventSeverity};
use datatab_storage::error::StorageError;

/// Title of the native error dialog.
pub const STARTUP_FAILURE_TITLE: &str = "DataTab could not start";

/// The title and text for the native error dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupFailureReport {
    pub title: &'static str,
    pub message: String,
}

/// Builds the failure text; the error names the list that could not be read.
pub fn startup_failure_message(error: &StorageError) -> String {
    format!("DataTab could not start: {error}")
}

/// Builds the audit event for a startup failure.
pub fn startup_failure_event(message: &str) -> EventRecord {
    EventRecord::new(
        datatab_core::chrono::Utc::now().timestamp_millis(),
        EventSeverity::Error,
        EventCategory::System,
        EventOutcome::Failure,
    )
    .with_typed_action(SYSTEM_STARTUP_FAILED)
    .with_summary(message)
    .with_actor_id("system")
}

/// Records the failure in `audit_service`.
pub fn record_startup_failure(
    audit_service: &AuditService,
    message: &str,
) -> Result<(), datatab_audit::AuditError> {
    audit_service
        .record(startup_failure_event(message))
        .map(|_| ())
}

/// Prints the failure and records it when the audit store opens. Returns the
/// text the caller shows in the native dialog, so the record comes first.
pub fn report_startup_failure(error: &StorageError) -> StartupFailureReport {
    let message = startup_failure_message(error);
    eprintln!("{message}");
    eprintln!("Check that the DataTab data directory is accessible and not corrupted.");

    let opened_audit = datatab_storage::paths::datatab_db_path()
        .map_err(|error| error.to_string())
        .and_then(|path| AuditService::new_sqlite(path).map_err(|error| error.to_string()));
    match opened_audit {
        Ok(audit_service) => {
            if let Err(audit_error) = record_startup_failure(&audit_service, &message) {
                eprintln!(
                    "DataTab: the startup failure was not written to the audit log: {audit_error}"
                );
            }
        }
        Err(audit_error) => {
            eprintln!(
                "DataTab: the startup failure was not written to the audit log: {audit_error}"
            );
        }
    }

    StartupFailureReport {
        title: STARTUP_FAILURE_TITLE,
        message,
    }
}

#[cfg(test)]
mod tests {
    use datatab_audit::query::AuditQueryFilter;
    use datatab_audit::store::sqlite::SqliteAuditStore;

    use super::*;

    fn config_read_error() -> StorageError {
        StorageError::ConfigRead {
            list: "connection profiles",
            source: Box::new(StorageError::Data("database is locked".to_string())),
        }
    }

    #[test]
    fn startup_failure_message_names_the_failed_list() {
        let message = startup_failure_message(&config_read_error());

        assert!(message.contains("DataTab could not start"), "{message}");
        assert!(message.contains("connection profiles"), "{message}");
    }

    #[test]
    fn startup_failure_is_recorded_with_the_failed_list() {
        let audit =
            AuditService::new(SqliteAuditStore::in_memory().expect("in-memory audit store"));

        record_startup_failure(&audit, &startup_failure_message(&config_read_error()))
            .expect("record the startup failure");

        let events = audit
            .query_extended(&AuditQueryFilter {
                tool_id: Some("system_startup_failed".to_string()),
                ..Default::default()
            })
            .expect("query the audit log");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action.as_deref(), Some("system_startup_failed"));
        assert_eq!(events[0].outcome.as_deref(), Some("failure"));
        let summary = events[0].summary.as_deref().unwrap_or_default();
        assert!(summary.contains("connection profiles"), "{summary}");
    }
}
