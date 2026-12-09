use std::collections::HashMap;

use datatab_approval::{
    ApprovalDecision, ApprovalService, ExecutionPlan, PendingExecution, PendingExecutionStore,
};
use datatab_audit::AuditService;
use datatab_core::observability::{
    EventCategory, EventOrigin, EventOutcome, EventRecord, EventSeverity,
    actions::{MCP_APPROVE_EXECUTION, MCP_REJECT_EXECUTION},
};
use datatab_policy::{
    ConnectionPolicyAssignment, ExecutionClassification, PolicyRole, ToolPolicy,
    TrustedClientRegistry,
};

use crate::governance_service::{
    ApprovalOutcome, ConnectionPolicyAssignmentDto, GovernanceError, McpGovernanceService,
    PendingExecutionDetail, PendingExecutionSummary, PolicyRoleDto, ToolPolicyDto,
    TrustedClientDto,
};
use crate::handlers::approval as approval_handler;
use crate::server::authorization::{
    ApprovalGate, ApprovalResolution, AuthorizationError, AuthorizationOutcome,
    AuthorizationRequest, authorize_request_with_approval,
};

/// Tools an agent uses to put calls into the approval queue or read it.
/// When a policy sends their class to approval they run without being queued
/// themselves: queuing a request for approval would only make a person
/// approve twice, and reading the queue changes nothing.
pub const APPROVAL_QUEUE_TOOLS: &[&str] = &[
    "request_execution",
    "list_pending_executions",
    "get_pending_execution",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpRuntimeEvent {
    TrustedClientsUpdated,
    RolesUpdated,
    PoliciesUpdated,
    ConnectionPolicyUpdated { connection_id: String },
    PendingExecutionsUpdated,
    AuditAppended,
}

pub struct McpRuntime {
    trusted_clients: HashMap<String, TrustedClientDto>,
    roles: HashMap<String, PolicyRoleDto>,
    policies: HashMap<String, ToolPolicyDto>,
    connection_policy_assignments: HashMap<String, ConnectionPolicyAssignmentDto>,
    approval_service: ApprovalService,
    audit_service: AuditService,
    pending_events: Vec<McpRuntimeEvent>,
    mcp_enabled: bool,
}

impl McpRuntime {
    pub fn new(audit_service: AuditService, store: Box<dyn PendingExecutionStore>) -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};

        let mut approval_service = ApprovalService::new(store);

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        if let Err(e) = approval_service.purge_terminal_and_expired(now_ms) {
            eprintln!(
                "[datatab_mcp] Failed to purge terminal/expired pending executions at startup: {e}"
            );
        }

        Self {
            trusted_clients: HashMap::new(),
            roles: HashMap::new(),
            policies: HashMap::new(),
            connection_policy_assignments: HashMap::new(),
            approval_service,
            audit_service,
            pending_events: Vec::new(),
            mcp_enabled: true,
        }
    }

    pub fn trusted_client_registry(&self) -> TrustedClientRegistry {
        let clients = self
            .trusted_clients
            .values()
            .cloned()
            .map(|client| datatab_policy::TrustedClient {
                id: client.id,
                name: client.name,
                issuer: client.issuer,
                active: client.active,
            })
            .collect();

        TrustedClientRegistry::new(clients)
    }

    pub fn drain_events(&mut self) -> Vec<McpRuntimeEvent> {
        std::mem::take(&mut self.pending_events)
    }

    pub fn set_mcp_enabled(&mut self, enabled: bool) {
        self.mcp_enabled = enabled;
    }

    pub fn is_mcp_enabled(&self) -> bool {
        self.mcp_enabled
    }

    /// Clears all runtime state and emits reset events.
    pub fn clear(&mut self) {
        self.trusted_clients.clear();
        self.roles.clear();
        self.policies.clear();
        self.connection_policy_assignments.clear();
        self.pending_events
            .push(McpRuntimeEvent::TrustedClientsUpdated);
        self.pending_events.push(McpRuntimeEvent::RolesUpdated);
        self.pending_events.push(McpRuntimeEvent::PoliciesUpdated);
    }

    fn push_event(&mut self, event: McpRuntimeEvent) {
        self.pending_events.push(event);
    }

    pub fn audit_service(&self) -> &AuditService {
        &self.audit_service
    }

    pub fn approval_service(&self) -> &ApprovalService {
        &self.approval_service
    }

    pub fn approval_service_mut(&mut self) -> &mut ApprovalService {
        &mut self.approval_service
    }

    pub fn roles_for_engine(&self) -> Vec<PolicyRole> {
        self.roles
            .values()
            .map(|dto| PolicyRole::from(dto.clone()))
            .collect()
    }

    pub fn policies_for_engine(&self) -> Vec<ToolPolicy> {
        self.policies
            .values()
            .filter_map(|dto| ToolPolicy::try_from(dto.clone()).ok())
            .collect()
    }
}

impl McpGovernanceService for McpRuntime {
    fn list_trusted_clients(&self) -> Result<Vec<TrustedClientDto>, GovernanceError> {
        let mut clients: Vec<_> = self.trusted_clients.values().cloned().collect();
        clients.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(clients)
    }

    fn upsert_trusted_client(
        &self,
        _client: TrustedClientDto,
    ) -> Result<TrustedClientDto, GovernanceError> {
        Err(GovernanceError::Operation(
            "upsert_trusted_client requires mutable runtime access".to_string(),
        ))
    }

    fn delete_trusted_client(&self, _client_id: &str) -> Result<(), GovernanceError> {
        Err(GovernanceError::Operation(
            "delete_trusted_client requires mutable runtime access".to_string(),
        ))
    }

    fn list_roles(&self) -> Result<Vec<PolicyRoleDto>, GovernanceError> {
        let mut roles: Vec<_> = self.roles.values().cloned().collect();
        roles.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(roles)
    }

    fn list_policies(&self) -> Result<Vec<ToolPolicyDto>, GovernanceError> {
        let mut policies: Vec<_> = self.policies.values().cloned().collect();
        policies.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(policies)
    }

    fn list_connection_policy_assignments(
        &self,
    ) -> Result<Vec<ConnectionPolicyAssignmentDto>, GovernanceError> {
        let mut assignments: Vec<_> = self
            .connection_policy_assignments
            .values()
            .cloned()
            .collect();
        assignments.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(assignments)
    }

    fn save_connection_policy_assignment(
        &self,
        _assignment: ConnectionPolicyAssignmentDto,
    ) -> Result<ConnectionPolicyAssignmentDto, GovernanceError> {
        Err(GovernanceError::Operation(
            "save_connection_policy_assignment requires mutable runtime access".to_string(),
        ))
    }

    fn list_pending_executions(&self) -> Result<Vec<PendingExecutionSummary>, GovernanceError> {
        let entries = self
            .approval_service
            .list_pending()
            .map_err(|e| GovernanceError::Operation(e.to_string()))?
            .into_iter()
            .map(|pending| PendingExecutionSummary {
                id: pending.id.to_string(),
                actor_id: pending.plan.actor_id,
                connection_id: pending.plan.connection_id,
                tool_id: pending.plan.tool_id,
                classification: pending.plan.classification,
                status: format!("{:?}", pending.status).to_ascii_lowercase(),
                created_at_epoch_ms: pending.created_at,
            })
            .collect();

        Ok(entries)
    }

    fn get_pending_execution(
        &self,
        pending_id: &str,
    ) -> Result<PendingExecutionDetail, GovernanceError> {
        let pending_id = uuid::Uuid::parse_str(pending_id)
            .map_err(|_| GovernanceError::Validation("invalid pending id".to_string()))?;

        let pending = self
            .approval_service
            .list_pending()
            .map_err(|e| GovernanceError::Operation(e.to_string()))?
            .into_iter()
            .find(|pending| pending.id == pending_id)
            .ok_or_else(|| GovernanceError::NotFound {
                resource: format!("pending execution {pending_id}"),
            })?;

        Ok(PendingExecutionDetail {
            summary: PendingExecutionSummary {
                id: pending.id.to_string(),
                actor_id: pending.plan.actor_id.clone(),
                connection_id: pending.plan.connection_id.clone(),
                tool_id: pending.plan.tool_id.clone(),
                classification: pending.plan.classification,
                status: format!("{:?}", pending.status).to_ascii_lowercase(),
                created_at_epoch_ms: pending.created_at,
            },
            plan: pending.plan.payload,
        })
    }

    fn approve_pending_execution(
        &self,
        _pending_id: &str,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        Err(GovernanceError::Operation(
            "approve_pending_execution requires mutable runtime access".to_string(),
        ))
    }

    fn reject_pending_execution(
        &self,
        _pending_id: &str,
        _reason: Option<&str>,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        Err(GovernanceError::Operation(
            "reject_pending_execution requires mutable runtime access".to_string(),
        ))
    }
}

impl McpRuntime {
    pub fn upsert_trusted_client_mut(
        &mut self,
        client: TrustedClientDto,
    ) -> Result<TrustedClientDto, GovernanceError> {
        if client.id.trim().is_empty() {
            return Err(GovernanceError::Validation(
                "trusted client id must not be empty".to_string(),
            ));
        }

        self.trusted_clients
            .insert(client.id.clone(), client.clone());
        self.push_event(McpRuntimeEvent::TrustedClientsUpdated);
        Ok(client)
    }

    pub fn delete_trusted_client_mut(&mut self, client_id: &str) -> Result<(), GovernanceError> {
        if self.trusted_clients.remove(client_id).is_none() {
            return Err(GovernanceError::NotFound {
                resource: format!("trusted client {client_id}"),
            });
        }

        self.push_event(McpRuntimeEvent::TrustedClientsUpdated);
        Ok(())
    }

    pub fn upsert_role_mut(
        &mut self,
        role: PolicyRoleDto,
    ) -> Result<PolicyRoleDto, GovernanceError> {
        if role.id.trim().is_empty() {
            return Err(GovernanceError::Validation(
                "role id must not be empty".to_string(),
            ));
        }

        self.roles.insert(role.id.clone(), role.clone());
        self.push_event(McpRuntimeEvent::RolesUpdated);
        Ok(role)
    }

    pub fn delete_role_mut(&mut self, role_id: &str) -> Result<(), GovernanceError> {
        if self.roles.remove(role_id).is_none() {
            return Err(GovernanceError::NotFound {
                resource: format!("role {role_id}"),
            });
        }

        self.push_event(McpRuntimeEvent::RolesUpdated);
        Ok(())
    }

    pub fn upsert_policy_mut(
        &mut self,
        policy: ToolPolicyDto,
    ) -> Result<ToolPolicyDto, GovernanceError> {
        if policy.id.trim().is_empty() {
            return Err(GovernanceError::Validation(
                "policy id must not be empty".to_string(),
            ));
        }

        self.policies.insert(policy.id.clone(), policy.clone());
        self.push_event(McpRuntimeEvent::PoliciesUpdated);
        Ok(policy)
    }

    pub fn delete_policy_mut(&mut self, policy_id: &str) -> Result<(), GovernanceError> {
        if self.policies.remove(policy_id).is_none() {
            return Err(GovernanceError::NotFound {
                resource: format!("policy {policy_id}"),
            });
        }

        self.push_event(McpRuntimeEvent::PoliciesUpdated);
        Ok(())
    }

    pub fn save_connection_policy_assignment_mut(
        &mut self,
        assignment: ConnectionPolicyAssignmentDto,
    ) -> Result<ConnectionPolicyAssignmentDto, GovernanceError> {
        // Empty connection_id is valid - it's used for tools without a specific connection
        // (e.g., list_connections, list_scripts, query_audit_logs)
        self.connection_policy_assignments
            .insert(assignment.connection_id.clone(), assignment.clone());
        self.push_event(McpRuntimeEvent::ConnectionPolicyUpdated {
            connection_id: assignment.connection_id.clone(),
        });

        Ok(assignment)
    }

    pub fn approve_pending_execution_mut(
        &mut self,
        pending_id: &str,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        self.approve_pending_execution_as_mut(pending_id, "system")
    }

    pub fn approve_pending_execution_as_mut(
        &mut self,
        pending_id: &str,
        approver_actor_id: &str,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        self.approve_pending_execution_with_origin_mut(
            pending_id,
            approver_actor_id,
            EventOrigin::system(),
        )
    }

    pub fn approve_pending_execution_with_origin_mut(
        &mut self,
        pending_id: &str,
        approver_actor_id: &str,
        origin: EventOrigin,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        // Keep the runtime's pre-read answer (#621): a request that is already
        // decided or expired is reported as absent. The transaction below still
        // makes the actual decision and supplies the entry its audit row describes.
        let pending = approval_handler::get_pending_execution(&self.approval_service, pending_id)
            .map_err(|error| GovernanceError::Operation(error.to_string()))?;
        let id = pending.id;

        let (_, recorded) = self
            .audit_service
            .decide_and_record(
                &mut self.approval_service,
                id,
                ApprovalDecision::Approve,
                None,
                |decided| build_approval_event(decided, pending_id, approver_actor_id, origin),
            )
            .map_err(|error| GovernanceError::Operation(error.to_string()))?;

        if recorded.id.is_some() {
            self.push_event(McpRuntimeEvent::AuditAppended);
        }
        self.push_event(McpRuntimeEvent::PendingExecutionsUpdated);

        Ok(self.approval_outcome_from_recorded(recorded, "approved"))
    }

    pub fn reject_pending_execution_mut(
        &mut self,
        pending_id: &str,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        self.reject_pending_execution_as_mut(pending_id, "system", None)
    }

    pub fn reject_pending_execution_as_mut(
        &mut self,
        pending_id: &str,
        rejector_actor_id: &str,
        reason: Option<&str>,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        self.reject_pending_execution_with_origin_mut(
            pending_id,
            rejector_actor_id,
            reason,
            EventOrigin::system(),
        )
    }

    pub fn reject_pending_execution_with_origin_mut(
        &mut self,
        pending_id: &str,
        rejector_actor_id: &str,
        reason: Option<&str>,
        origin: EventOrigin,
    ) -> Result<ApprovalOutcome, GovernanceError> {
        // Keep the runtime's pre-read answer (#621); the decision transaction
        // below still decides and supplies the entry the audit row describes.
        let pending = approval_handler::get_pending_execution(&self.approval_service, pending_id)
            .map_err(|error| GovernanceError::Operation(error.to_string()))?;
        let id = pending.id;
        let given_reason = datatab_approval::normalize_rejection_reason(reason);
        let rejection_reason = given_reason.as_deref().unwrap_or("rejected by approver");

        let (_, recorded) = self
            .audit_service
            .decide_and_record(
                &mut self.approval_service,
                id,
                ApprovalDecision::Reject,
                given_reason.as_deref(),
                |decided| {
                    build_rejection_event(
                        decided,
                        pending_id,
                        rejector_actor_id,
                        rejection_reason,
                        origin,
                    )
                },
            )
            .map_err(|error| GovernanceError::Operation(error.to_string()))?;

        if recorded.id.is_some() {
            self.push_event(McpRuntimeEvent::AuditAppended);
        }
        self.push_event(McpRuntimeEvent::PendingExecutionsUpdated);

        Ok(self.approval_outcome_from_recorded(recorded, "rejected"))
    }

    pub fn request_execution_mut(
        &mut self,
        plan: ExecutionPlan,
    ) -> Result<PendingExecutionSummary, GovernanceError> {
        let pending = approval_handler::request_execution(&mut self.approval_service, &plan)
            .map_err(|e| GovernanceError::Operation(e.to_string()))?;

        self.push_event(McpRuntimeEvent::PendingExecutionsUpdated);

        Ok(PendingExecutionSummary {
            id: pending.id.to_string(),
            actor_id: pending.plan.actor_id,
            connection_id: pending.plan.connection_id,
            tool_id: pending.plan.tool_id,
            classification: pending.plan.classification,
            status: format!("{:?}", pending.status).to_ascii_lowercase(),
            created_at_epoch_ms: pending.created_at,
        })
    }

    /// Uses the approval a person granted for `plan`, if any, so it cannot
    /// authorize a second call.
    pub fn consume_approved_execution_mut(
        &mut self,
        plan: &ExecutionPlan,
    ) -> Result<Option<PendingExecutionSummary>, GovernanceError> {
        let consumed = self
            .approval_service
            .consume_approved(plan)
            .map_err(|error| GovernanceError::Operation(error.to_string()))?;

        let Some(consumed) = consumed else {
            return Ok(None);
        };

        self.push_event(McpRuntimeEvent::PendingExecutionsUpdated);

        Ok(Some(PendingExecutionSummary {
            id: consumed.id.to_string(),
            actor_id: consumed.plan.actor_id,
            connection_id: consumed.plan.connection_id,
            tool_id: consumed.plan.tool_id,
            classification: consumed.plan.classification,
            status: format!("{:?}", consumed.status).to_ascii_lowercase(),
            created_at_epoch_ms: consumed.created_at,
        }))
    }

    /// Authorizes a tool call with this runtime's approval queue behind any
    /// policy decision that requires approval.
    ///
    /// `payload` is the call's arguments. A call that matches an approved
    /// pending execution (same actor, connection, tool and payload) consumes
    /// it and runs; any other call that needs approval is queued as a new
    /// pending execution and reported as not allowed.
    pub fn authorize_with_approval_mut(
        &mut self,
        trusted_clients: &TrustedClientRegistry,
        policy_engine: &datatab_policy::PolicyEngine,
        request: &AuthorizationRequest,
        payload: serde_json::Value,
        created_at_epoch_ms: i64,
    ) -> Result<AuthorizationOutcome, AuthorizationError> {
        let audit_service = self.audit_service.clone();
        let mut gate = RuntimeApprovalGate {
            runtime: self,
            payload,
        };

        authorize_request_with_approval(
            trusted_clients,
            policy_engine,
            &audit_service,
            request,
            Some(&mut gate),
            created_at_epoch_ms,
        )
    }

    pub fn policy_assignments_for_engine(&self) -> Vec<ConnectionPolicyAssignment> {
        self.connection_policy_assignments
            .values()
            .flat_map(|assignment| {
                assignment
                    .assignments
                    .iter()
                    .map(move |binding| ConnectionPolicyAssignment {
                        actor_id: binding.actor_id.clone(),
                        scope: datatab_policy::PolicyBindingScope {
                            connection_id: assignment.connection_id.clone(),
                        },
                        role_ids: binding.role_ids.clone(),
                        policy_ids: binding.policy_ids.clone(),
                    })
            })
            .collect()
    }

    pub fn classify_plan(
        &self,
        classification: ExecutionClassification,
        payload: serde_json::Value,
        actor_id: String,
        connection_id: String,
        tool_id: String,
    ) -> ExecutionPlan {
        ExecutionPlan {
            connection_id,
            actor_id,
            tool_id,
            classification,
            payload,
        }
    }

    fn approval_outcome_from_recorded(
        &self,
        recorded: EventRecord,
        status: &str,
    ) -> ApprovalOutcome {
        ApprovalOutcome {
            id: recorded.id.map(|id| id.to_string()).unwrap_or_default(),
            status: status.to_string(),
            actor_id: recorded.actor_id.unwrap_or_default(),
            timestamp_ms: recorded.ts_ms,
        }
    }
}

fn build_approval_event(
    decided: &PendingExecution,
    pending_id: &str,
    approver_actor_id: &str,
    origin: EventOrigin,
) -> EventRecord {
    let plan = &decided.plan;
    let ts_ms = now_epoch_ms();
    EventRecord::new(
        ts_ms,
        EventSeverity::Info,
        EventCategory::Mcp,
        EventOutcome::Success,
    )
    .with_typed_action(MCP_APPROVE_EXECUTION)
    .with_origin(origin)
    .with_summary(format!(
        "MCP execution approved: tool={} requester={} approver={}",
        plan.tool_id, plan.actor_id, approver_actor_id
    ))
    .with_actor_id(approver_actor_id)
    .with_object_ref("pending_execution", pending_id)
    .with_connection_context(
        &plan.connection_id,
        "", // database_name not available
        "", // driver_id not available
    )
    .with_details_json(
        serde_json::json!({
            "requested_by": plan.actor_id,
            "approved_by": approver_actor_id,
            "tool_id": plan.tool_id,
        })
        .to_string(),
    )
}

fn build_rejection_event(
    decided: &PendingExecution,
    pending_id: &str,
    rejector_actor_id: &str,
    rejection_reason: &str,
    origin: EventOrigin,
) -> EventRecord {
    let plan = &decided.plan;
    let ts_ms = now_epoch_ms();
    EventRecord::new(
        ts_ms,
        EventSeverity::Warn,
        EventCategory::Mcp,
        EventOutcome::Failure,
    )
    .with_typed_action(MCP_REJECT_EXECUTION)
    .with_origin(origin)
    .with_summary(format!(
        "MCP execution rejected: tool={} requester={} rejector={}",
        plan.tool_id, plan.actor_id, rejector_actor_id
    ))
    .with_actor_id(rejector_actor_id)
    .with_object_ref("pending_execution", pending_id)
    .with_connection_context(
        &plan.connection_id,
        "", // database_name not available
        "", // driver_id not available
    )
    .with_error("rejected", rejection_reason)
    .with_details_json(
        serde_json::json!({
            "requested_by": plan.actor_id,
            "rejected_by": rejector_actor_id,
            "tool_id": plan.tool_id,
            "reason": rejection_reason,
        })
        .to_string(),
    )
}

/// Approval gate backed by the runtime's pending execution queue.
struct RuntimeApprovalGate<'a> {
    runtime: &'a mut McpRuntime,
    payload: serde_json::Value,
}

impl ApprovalGate for RuntimeApprovalGate<'_> {
    fn resolve(
        &mut self,
        request: &AuthorizationRequest,
    ) -> Result<ApprovalResolution, AuthorizationError> {
        if APPROVAL_QUEUE_TOOLS.contains(&request.tool_id.as_str()) {
            return Ok(ApprovalResolution::Exempt);
        }

        let plan = ExecutionPlan {
            connection_id: request.connection_id.clone(),
            actor_id: request.identity.client_id.clone(),
            tool_id: request.tool_id.clone(),
            classification: request.classification,
            payload: self.payload.clone(),
        };

        let consumed = self
            .runtime
            .consume_approved_execution_mut(&plan)
            .map_err(|error| AuthorizationError::Approval(error.to_string()))?;

        if let Some(consumed) = consumed {
            return Ok(ApprovalResolution::Granted {
                pending_id: consumed.id,
            });
        }

        let queued = self
            .runtime
            .request_execution_mut(plan)
            .map_err(|error| AuthorizationError::Approval(error.to_string()))?;

        Ok(ApprovalResolution::Queued {
            pending_id: queued.id,
        })
    }
}

fn now_epoch_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};

    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();

    duration.as_millis() as i64
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use datatab_core::observability::{
        EventCategory,
        actions::{MCP_APPROVE_EXECUTION, MCP_REJECT_EXECUTION},
    };
    use datatab_policy::{
        ConnectionPolicyAssignment, ExecutionClassification, PolicyBindingScope, PolicyDecision,
        PolicyDecisionReason, PolicyEngine, PolicyEvaluationRequest,
    };

    use crate::{
        ConnectionPolicyAssignmentDto, McpGovernanceService, ToolPolicyDto, TrustedClientDto,
    };

    use datatab_approval::{
        ApprovalDecision, ExecutionPlan, InMemoryPendingExecutionStore, PendingExecution,
        PendingExecutionStore, PendingStoreError,
    };
    use uuid::Uuid;

    use super::{GovernanceError, McpRuntime, McpRuntimeEvent};

    fn audit_path_for_tests(file_name: &str) -> std::path::PathBuf {
        let path = datatab_audit::temp_sqlite_path(file_name);
        let _ = std::fs::remove_file(&path);
        path
    }

    fn runtime_for_tests(file_name: &str) -> McpRuntime {
        let path = audit_path_for_tests(file_name);
        let audit = datatab_audit::AuditService::new_sqlite(&path)
            .expect("audit service should initialize for runtime tests");

        McpRuntime::new(audit, Box::new(InMemoryPendingExecutionStore::default()))
    }

    fn sqlite_runtime_for_tests(rt: &datatab_storage::StorageRuntime) -> McpRuntime {
        let (repo, store, writer) = rt
            .audit_and_pending_executions()
            .expect("the unified audit and pending store should open");
        let audit =
            datatab_audit::AuditService::from_repository(repo, rt.datatab_db_path().to_path_buf())
                .with_decision_writer(writer);

        McpRuntime::new(audit, Box::new(store))
    }

    const FAIL_AUDIT_INSERT_TRIGGER: &str = "CREATE TRIGGER fail_audit_insert
         BEFORE INSERT ON aud_audit_events
         BEGIN
             SELECT RAISE(ABORT, 'audit write failed');
         END;";

    fn fail_audit_inserts(rt: &datatab_storage::StorageRuntime) {
        rt.datatab_db()
            .execute_batch(FAIL_AUDIT_INSERT_TRIGGER)
            .expect("fail-audit trigger should be created");
    }

    fn fail_audit_inserts_at(path: &std::path::Path) {
        let conn = datatab_storage::sqlite::open_database(path)
            .expect("audit database should open for the trigger");
        conn.execute_batch(FAIL_AUDIT_INSERT_TRIGGER)
            .expect("fail-audit trigger should be created");
    }

    fn drop_fail_audit_trigger(rt: &datatab_storage::StorageRuntime) {
        rt.datatab_db()
            .execute_batch("DROP TRIGGER fail_audit_insert")
            .expect("fail-audit trigger should be dropped");
    }

    fn pending_plan() -> ExecutionPlan {
        ExecutionPlan {
            connection_id: "conn-a".to_string(),
            actor_id: "agent-a".to_string(),
            tool_id: "delete_rows".to_string(),
            classification: ExecutionClassification::Write,
            payload: serde_json::json!({ "sql": "DELETE FROM users" }),
        }
    }

    /// Serves the queue as it was before another process decided the row, so
    /// a rejection can pass its pre-read and still lose the decision.
    struct StaleListPendingStore {
        inner: Arc<Mutex<Box<dyn PendingExecutionStore>>>,
        stale_list: Mutex<Option<Vec<PendingExecution>>>,
    }

    impl StaleListPendingStore {
        fn new(
            inner: Arc<Mutex<Box<dyn PendingExecutionStore>>>,
            stale_list: Vec<PendingExecution>,
        ) -> Self {
            Self {
                inner,
                stale_list: Mutex::new(Some(stale_list)),
            }
        }

        fn lock_inner(
            &self,
        ) -> Result<std::sync::MutexGuard<'_, Box<dyn PendingExecutionStore>>, PendingStoreError>
        {
            self.inner
                .lock()
                .map_err(|error| PendingStoreError::Backend(error.to_string()))
        }

        fn lock_stale_list(
            &self,
        ) -> Result<std::sync::MutexGuard<'_, Option<Vec<PendingExecution>>>, PendingStoreError>
        {
            self.stale_list
                .lock()
                .map_err(|error| PendingStoreError::Backend(error.to_string()))
        }
    }

    impl PendingExecutionStore for StaleListPendingStore {
        fn create_pending(
            &mut self,
            plan: &ExecutionPlan,
            expires_at: Option<i64>,
        ) -> Result<PendingExecution, PendingStoreError> {
            self.lock_inner()?.create_pending(plan, expires_at)
        }

        fn get_pending(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock_inner()?.get_pending(id)
        }

        fn get_execution(&self, id: Uuid) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock_inner()?.get_execution(id)
        }

        fn decide(
            &mut self,
            id: Uuid,
            decision: ApprovalDecision,
            rejection_reason: Option<&str>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock_inner()?.decide(id, decision, rejection_reason)
        }

        fn decide_atomic(
            &mut self,
            id: Uuid,
            decision: ApprovalDecision,
            rejection_reason: Option<&str>,
            before_commit: &mut dyn FnMut(&PendingExecution) -> Result<(), PendingStoreError>,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock_inner()?
                .decide_atomic(id, decision, rejection_reason, before_commit)
        }

        fn list_pending(&self) -> Result<Vec<PendingExecution>, PendingStoreError> {
            let mut stale = self.lock_stale_list()?;
            if let Some(list) = stale.take() {
                return Ok(list);
            }
            drop(stale);
            self.lock_inner()?.list_pending()
        }

        fn consume_approved(
            &mut self,
            plan: &ExecutionPlan,
        ) -> Result<Option<PendingExecution>, PendingStoreError> {
            self.lock_inner()?.consume_approved(plan)
        }

        fn purge_terminal_and_expired(&mut self, now_ms: i64) -> Result<usize, PendingStoreError> {
            self.lock_inner()?.purge_terminal_and_expired(now_ms)
        }
    }

    #[test]
    fn trait_mutating_methods_report_sanctioned_mutation_path() {
        let runtime = runtime_for_tests("datatab-mcp-runtime-trait-mutations.sqlite");

        let upsert_error = runtime
            .upsert_trusted_client(TrustedClientDto {
                id: "agent-a".to_string(),
                name: "Agent A".to_string(),
                issuer: None,
                active: true,
            })
            .expect_err("trait upsert path should be rejected");

        let save_policy_error = runtime
            .save_connection_policy_assignment(ConnectionPolicyAssignmentDto {
                connection_id: "conn-a".to_string(),
                assignments: vec![ConnectionPolicyAssignment {
                    actor_id: "agent-a".to_string(),
                    scope: datatab_policy::PolicyBindingScope {
                        connection_id: "conn-a".to_string(),
                    },
                    role_ids: Vec::new(),
                    policy_ids: vec!["policy-a".to_string()],
                }],
            })
            .expect_err("trait save policy path should be rejected");

        assert!(matches!(upsert_error, GovernanceError::Operation(_)));
        assert!(matches!(save_policy_error, GovernanceError::Operation(_)));
    }

    #[test]
    fn mutable_runtime_methods_apply_changes_and_emit_events() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-mutable-mutations.sqlite");

        runtime
            .upsert_trusted_client_mut(TrustedClientDto {
                id: "agent-a".to_string(),
                name: "Agent A".to_string(),
                issuer: None,
                active: true,
            })
            .expect("mutable trusted client upsert should succeed");

        runtime
            .save_connection_policy_assignment_mut(ConnectionPolicyAssignmentDto {
                connection_id: "conn-a".to_string(),
                assignments: vec![ConnectionPolicyAssignment {
                    actor_id: "agent-a".to_string(),
                    scope: datatab_policy::PolicyBindingScope {
                        connection_id: "conn-a".to_string(),
                    },
                    role_ids: Vec::new(),
                    policy_ids: vec!["policy-a".to_string()],
                }],
            })
            .expect("mutable policy assignment save should succeed");

        let clients = runtime
            .list_trusted_clients()
            .expect("trusted clients should be listable");
        assert_eq!(clients.len(), 1);

        let assignments = runtime
            .list_connection_policy_assignments()
            .expect("policy assignments should be listable");
        assert_eq!(assignments.len(), 1);

        let events = runtime.drain_events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, McpRuntimeEvent::TrustedClientsUpdated))
        );
        assert!(events.iter().any(|event| matches!(
            event,
            McpRuntimeEvent::ConnectionPolicyUpdated { connection_id }
            if connection_id == "conn-a"
        )));
    }

    #[test]
    fn approval_audit_events_store_pending_execution_object_id() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-approval-audit.sqlite");

        let pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        runtime
            .approve_pending_execution_as_mut(&pending.id, "reviewer-a")
            .expect("approval should record an audit event");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_APPROVE_EXECUTION.as_str().to_string()),
                category: Some(EventCategory::Mcp.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");

        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].object_type.as_deref(), Some("pending_execution"));
        assert_eq!(stored[0].object_id.as_deref(), Some(pending.id.as_str()));
        assert_eq!(stored[0].actor_id, "reviewer-a");
    }

    #[test]
    fn rejection_audit_events_store_rejector_identity_and_reason() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-rejection-audit.sqlite");

        let pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        runtime
            .reject_pending_execution_as_mut(&pending.id, "reviewer-b", Some("unsafe change"))
            .expect("rejection should record an audit event");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                category: Some(EventCategory::Mcp.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");

        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].actor_id, "reviewer-b");
        assert_eq!(stored[0].error_message.as_deref(), Some("unsafe change"));
        assert_eq!(stored[0].actor_type.as_deref(), Some("system"));
        assert_eq!(stored[0].source_id.as_deref(), Some("system"));
    }

    #[test]
    fn rejection_reason_is_capped_audited_and_kept_for_the_requester() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-rejection-reason.sqlite");

        let pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        let long_reason = format!("  {}", "do not touch production rows ".repeat(30));
        runtime
            .reject_pending_execution_with_origin_mut(
                &pending.id,
                "local",
                Some(&long_reason),
                datatab_core::observability::EventOrigin::local(),
            )
            .expect("rejection should succeed");

        let expected_reason = datatab_approval::normalize_rejection_reason(Some(&long_reason))
            .expect("the reason is not blank");
        assert!(expected_reason.chars().count() <= datatab_approval::MAX_REJECTION_REASON_CHARS);
        assert!(expected_reason.starts_with("do not touch production rows"));

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0].error_message.as_deref(),
            Some(expected_reason.as_str())
        );

        let pending_id = uuid::Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let rejected = runtime
            .approval_service()
            .get_execution(pending_id)
            .expect("get_execution should succeed")
            .expect("the rejected execution stays readable");
        assert_eq!(rejected.status, datatab_approval::PendingStatus::Rejected);
        assert_eq!(
            rejected.rejection_reason.as_deref(),
            Some(expected_reason.as_str())
        );
    }

    #[test]
    fn blank_rejection_reason_audits_the_default_and_stores_none() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-rejection-blank.sqlite");

        let pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        runtime
            .reject_pending_execution_as_mut(&pending.id, "local", Some("   "))
            .expect("rejection should succeed");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert_eq!(
            stored[0].error_message.as_deref(),
            Some("rejected by approver")
        );

        let pending_id = uuid::Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let rejected = runtime
            .approval_service()
            .get_execution(pending_id)
            .expect("get_execution should succeed")
            .expect("the rejected execution stays readable");
        assert!(rejected.rejection_reason.is_none());
    }

    /// A rejection whose pre-read saw the row pending, but whose decision lost
    /// to another process, must not leave an audit row for a rejection that
    /// never happened.
    #[test]
    fn a_losing_rejection_is_not_audited() {
        let inner: Arc<Mutex<Box<dyn PendingExecutionStore>>> = Arc::new(Mutex::new(Box::new(
            InMemoryPendingExecutionStore::default(),
        )));
        let pending = inner
            .lock()
            .expect("store lock")
            .create_pending(&pending_plan(), Some(i64::MAX))
            .expect("create_pending should succeed");

        let store = StaleListPendingStore::new(inner.clone(), vec![pending.clone()]);
        let path = datatab_audit::temp_sqlite_path("datatab-mcp-runtime-losing-rejection.sqlite");
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("failed to remove {}: {error}", path.display()),
        }
        let audit = datatab_audit::AuditService::new_sqlite(&path)
            .expect("audit service should initialize for runtime tests");
        let mut runtime = McpRuntime::new(audit, Box::new(store));

        // The other process decides the row after this runtime read the queue.
        inner
            .lock()
            .expect("store lock")
            .decide(
                pending.id,
                ApprovalDecision::Reject,
                Some("decided elsewhere"),
            )
            .expect("the other process rejects the row")
            .expect("the row is still pending for the other process");

        let result = runtime.reject_pending_execution_with_origin_mut(
            &pending.id.to_string(),
            "local",
            Some("late reject"),
            datatab_core::observability::EventOrigin::local(),
        );

        assert!(result.is_err(), "the rejection that lost must fail");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert!(
            stored.is_empty(),
            "a rejection that did not happen must not leave an audit row"
        );

        drop(runtime);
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
    fn approval_audit_events_use_local_and_mcp_origins_when_requested() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-origin-audit.sqlite");

        let local_pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        runtime
            .approve_pending_execution_with_origin_mut(
                &local_pending.id,
                "local-reviewer",
                datatab_core::observability::EventOrigin::local(),
            )
            .expect("local approval should record an audit event");

        let mcp_pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-b".to_string(),
                "conn-b".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        runtime
            .reject_pending_execution_with_origin_mut(
                &mcp_pending.id,
                "mcp-reviewer",
                Some("unsafe change"),
                datatab_core::observability::EventOrigin::mcp(),
            )
            .expect("mcp rejection should record an audit event");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                category: Some(EventCategory::Mcp.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");

        assert_eq!(stored.len(), 2);

        let local_event = stored
            .iter()
            .find(|event| event.actor_id == "local-reviewer")
            .expect("local event should exist");
        assert_eq!(local_event.actor_type.as_deref(), Some("user"));
        assert_eq!(local_event.source_id.as_deref(), Some("local"));

        let mcp_event = stored
            .iter()
            .find(|event| event.actor_id == "mcp-reviewer")
            .expect("mcp event should exist");
        assert_eq!(mcp_event.actor_type.as_deref(), Some("mcp_client"));
        assert_eq!(mcp_event.source_id.as_deref(), Some("mcp"));
    }

    #[test]
    fn disabled_audit_does_not_emit_audit_appended_or_fake_id() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-audit-disabled.sqlite");
        runtime.audit_service().set_enabled(false);

        let pending = runtime
            .request_execution_mut(runtime.classify_plan(
                datatab_policy::ExecutionClassification::Write,
                serde_json::json!({ "sql": "DELETE FROM users" }),
                "agent-a".to_string(),
                "conn-a".to_string(),
                "delete_rows".to_string(),
            ))
            .expect("request_execution_mut should succeed");

        let recorded = runtime
            .approve_pending_execution_as_mut(&pending.id, "reviewer-a")
            .expect("approval should still succeed");

        assert!(recorded.id.is_empty());

        let events = runtime.drain_events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, McpRuntimeEvent::PendingExecutionsUpdated))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, McpRuntimeEvent::AuditAppended))
        );
    }

    #[test]
    fn approval_state_is_not_mutated_when_audit_persistence_fails() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.drain_events();

        let plan = pending_plan();
        let pending = runtime
            .request_execution_mut(plan.clone())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();

        fail_audit_inserts(&rt);

        let result = runtime.approve_pending_execution_as_mut(&pending.id, "reviewer-a");

        assert!(
            result.is_err(),
            "a failed audit insert must fail the approval"
        );
        assert!(
            runtime.drain_events().is_empty(),
            "a failed approval must emit no runtime events"
        );

        let id = Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let mut observer = rt
            .pending_executions()
            .expect("a second connection to the pending queue should open");
        let stored = observer
            .get_execution(id)
            .expect("get_execution should succeed")
            .expect("the request stays in the table");
        assert_eq!(
            stored.status,
            datatab_approval::PendingStatus::Pending,
            "a failed approval must leave the request pending"
        );
        assert_eq!(
            observer
                .list_pending()
                .expect("list_pending should succeed")
                .len(),
            1,
            "the request must still be pending on a second connection"
        );
        assert!(
            observer
                .consume_approved(&plan)
                .expect("consume_approved should not error")
                .is_none(),
            "nothing may execute after a failed approval"
        );

        let stored_events = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter::default())
            .expect("audit query should succeed");
        assert!(
            stored_events.is_empty(),
            "a failed approval must write no audit row"
        );
    }

    #[test]
    fn rejection_state_is_not_mutated_when_audit_persistence_fails() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.drain_events();

        let pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();

        fail_audit_inserts(&rt);

        let result =
            runtime.reject_pending_execution_as_mut(&pending.id, "reviewer-b", Some("unsafe"));

        assert!(
            result.is_err(),
            "a failed audit insert must fail the rejection"
        );
        assert!(
            runtime.drain_events().is_empty(),
            "a failed rejection must emit no runtime events"
        );

        let id = Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let observer = rt
            .pending_executions()
            .expect("a second connection to the pending queue should open");
        let stored = observer
            .get_execution(id)
            .expect("get_execution should succeed")
            .expect("the request stays in the table");
        assert_eq!(
            stored.status,
            datatab_approval::PendingStatus::Pending,
            "a failed rejection must leave the request pending"
        );
        assert!(
            stored.rejection_reason.is_none(),
            "a failed rejection must not store its reason"
        );
        assert_eq!(
            observer
                .list_pending()
                .expect("list_pending should succeed")
                .len(),
            1,
            "the request must still be listed as pending"
        );

        drop_fail_audit_trigger(&rt);

        let outcome = runtime
            .reject_pending_execution_as_mut(&pending.id, "reviewer-b", Some("unsafe"))
            .expect("the retry should succeed once the audit insert works");
        assert!(
            !outcome.id.is_empty(),
            "the retry must record its audit row"
        );

        let stored = observer
            .get_execution(id)
            .expect("get_execution should succeed")
            .expect("the request stays in the table");
        assert_eq!(stored.status, datatab_approval::PendingStatus::Rejected);
        assert_eq!(stored.rejection_reason.as_deref(), Some("unsafe"));

        let stored_events = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert_eq!(stored_events.len(), 1);
    }

    #[test]
    fn in_memory_pending_store_is_not_mutated_when_audit_persistence_fails() {
        let path = audit_path_for_tests("datatab-mcp-runtime-audit-failure-in-memory-store.sqlite");
        let audit = datatab_audit::AuditService::new_sqlite(&path)
            .expect("audit service should initialize for runtime tests");
        let mut runtime =
            McpRuntime::new(audit, Box::new(InMemoryPendingExecutionStore::default()));
        runtime.drain_events();

        fail_audit_inserts_at(&path);

        let approve_pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();
        let approve_result =
            runtime.approve_pending_execution_as_mut(&approve_pending.id, "reviewer-a");
        assert!(
            approve_result.is_err(),
            "a failed audit insert must fail the approval"
        );
        assert!(
            runtime.drain_events().is_empty(),
            "a failed approval must emit no runtime events"
        );
        let approve_id = Uuid::parse_str(&approve_pending.id).expect("pending id is a uuid");
        let stored = runtime
            .approval_service()
            .get_execution(approve_id)
            .expect("get_execution should succeed")
            .expect("the request stays in the store");
        assert_eq!(
            stored.status,
            datatab_approval::PendingStatus::Pending,
            "the in-memory request must stay pending"
        );

        let reject_pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();
        let reject_result =
            runtime.reject_pending_execution_as_mut(&reject_pending.id, "reviewer-b", Some("no"));
        assert!(
            reject_result.is_err(),
            "a failed audit insert must fail the rejection"
        );
        assert!(
            runtime.drain_events().is_empty(),
            "a failed rejection must emit no runtime events"
        );
        let reject_id = Uuid::parse_str(&reject_pending.id).expect("pending id is a uuid");
        let stored = runtime
            .approval_service()
            .get_execution(reject_id)
            .expect("get_execution should succeed")
            .expect("the request stays in the store");
        assert_eq!(stored.status, datatab_approval::PendingStatus::Pending);
        assert!(stored.rejection_reason.is_none());
    }

    #[test]
    fn approval_state_is_not_mutated_when_audit_validation_fails() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.drain_events();

        let pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();

        let result = runtime.approve_pending_execution_as_mut(&pending.id, "   ");

        assert!(result.is_err(), "a blank approver must fail the approval");
        assert!(
            runtime.drain_events().is_empty(),
            "a rejected audit event must emit no runtime events"
        );

        let id = Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let observer = rt
            .pending_executions()
            .expect("a second connection to the pending queue should open");
        let stored = observer
            .get_execution(id)
            .expect("get_execution should succeed")
            .expect("the request stays in the table");
        assert_eq!(
            stored.status,
            datatab_approval::PendingStatus::Pending,
            "an invalid audit event must leave the request pending"
        );

        let stored_events = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter::default())
            .expect("audit query should succeed");
        assert!(
            stored_events.is_empty(),
            "an invalid audit event must write no audit row"
        );
    }

    #[test]
    fn unified_decision_writes_the_same_audit_fields_as_the_old_writer() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.drain_events();

        let approved = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime
            .approve_pending_execution_with_origin_mut(
                &approved.id,
                "reviewer-a",
                datatab_core::observability::EventOrigin::local(),
            )
            .expect("approval should record its audit row");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_APPROVE_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].actor_id, "reviewer-a");
        assert_eq!(stored[0].tool_id, "approve_execution");
        assert_eq!(stored[0].decision, "allow");
        assert_eq!(stored[0].outcome.as_deref(), Some("success"));
        assert_eq!(stored[0].actor_type.as_deref(), Some("user"));
        assert_eq!(stored[0].source_id.as_deref(), Some("local"));
        assert_eq!(stored[0].object_type.as_deref(), Some("pending_execution"));
        assert_eq!(stored[0].object_id.as_deref(), Some(approved.id.as_str()));

        let rejected = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime
            .reject_pending_execution_as_mut(&rejected.id, "reviewer-b", Some("unsafe"))
            .expect("rejection should record its audit row");

        let stored = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter {
                action: Some(MCP_REJECT_EXECUTION.as_str().to_string()),
                ..Default::default()
            })
            .expect("audit query should succeed");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].tool_id, "reject_execution");
        assert_eq!(stored[0].decision, "deny");
        assert_eq!(stored[0].outcome.as_deref(), Some("failure"));
        assert_eq!(stored[0].error_code.as_deref(), Some("rejected"));
        assert_eq!(stored[0].error_message.as_deref(), Some("unsafe"));
        assert_eq!(stored[0].reason.as_deref(), Some("unsafe"));
    }

    #[test]
    fn unified_disabled_audit_still_decides_without_an_audit_row() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.audit_service().set_enabled(false);
        runtime.drain_events();

        let pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();

        let outcome = runtime
            .approve_pending_execution_as_mut(&pending.id, "reviewer-a")
            .expect("approval should succeed with auditing disabled");
        assert!(outcome.id.is_empty(), "no audit row means no audit id");

        let events = runtime.drain_events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, McpRuntimeEvent::PendingExecutionsUpdated))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, McpRuntimeEvent::AuditAppended))
        );

        let id = Uuid::parse_str(&pending.id).expect("pending id is a uuid");
        let observer = rt
            .pending_executions()
            .expect("a second connection to the pending queue should open");
        let stored = observer
            .get_execution(id)
            .expect("get_execution should succeed")
            .expect("the request stays in the table");
        assert_eq!(stored.status, datatab_approval::PendingStatus::Approved);

        let stored_events = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter::default())
            .expect("audit query should succeed");
        assert!(stored_events.is_empty());
    }

    #[test]
    fn second_decision_on_runtime_reports_not_found_and_writes_one_audit_row() {
        let rt = datatab_storage::StorageRuntime::in_memory()
            .expect("in-memory storage runtime should succeed");
        let mut runtime = sqlite_runtime_for_tests(&rt);
        runtime.drain_events();

        let pending = runtime
            .request_execution_mut(pending_plan())
            .expect("request_execution_mut should succeed");
        runtime.drain_events();

        runtime
            .approve_pending_execution_as_mut(&pending.id, "reviewer-a")
            .expect("the first approval should succeed");

        let second =
            runtime.reject_pending_execution_as_mut(&pending.id, "reviewer-b", Some("too late"));

        let error = second.expect_err("the second decision must fail");
        assert!(
            error.to_string().contains("pending execution not found"),
            "the runtime keeps #621's not-found answer, got: {error}"
        );

        let stored_events = runtime
            .audit_service()
            .query_extended(&datatab_audit::query::AuditQueryFilter::default())
            .expect("audit query should succeed");
        assert_eq!(
            stored_events.len(),
            1,
            "only the first decision may write an audit row"
        );
    }

    /// A row in storage can still carry the incoherent shape that the save path
    /// now refuses, so the engine refuses to build it: the classes it lists are
    /// never granted, and a call that composes to an allowed class is denied
    /// instead of running (#490).
    #[test]
    fn an_incoherent_stored_policy_grants_no_class() {
        let mut runtime = runtime_for_tests("datatab-mcp-runtime-incoherent-policy.sqlite");
        let ids = |classes: [&str; 5]| classes.iter().map(|id| id.to_string()).collect();

        runtime
            .upsert_policy_mut(ToolPolicyDto {
                id: "custom".to_string(),
                allowed_tools: vec!["drop_table".to_string()],
                allowed_classes: ids([
                    "metadata",
                    "read",
                    "write",
                    "destructive",
                    "admin_destructive",
                ]),
                approval_classes: vec!["admin_safe".to_string(), "admin".to_string()],
            })
            .expect("the stored row is kept so Settings can show it");

        assert!(
            runtime.policies_for_engine().is_empty(),
            "the engine must not be built from an incoherent policy"
        );

        let engine = PolicyEngine::new(
            vec![ConnectionPolicyAssignment {
                actor_id: "agent-a".to_string(),
                scope: PolicyBindingScope {
                    connection_id: "conn-a".to_string(),
                },
                role_ids: Vec::new(),
                policy_ids: vec!["custom".to_string()],
            }],
            Vec::new(),
            runtime.policies_for_engine(),
        );

        let decision = engine
            .evaluate(&PolicyEvaluationRequest {
                actor_id: "agent-a".to_string(),
                connection_id: "conn-a".to_string(),
                tool_id: "drop_table".to_string(),
                classification: ExecutionClassification::AdminDestructive,
            })
            .expect("evaluation should succeed");

        assert_eq!(
            decision,
            PolicyDecision::Deny(PolicyDecisionReason::NoPolicy)
        );
    }
}
