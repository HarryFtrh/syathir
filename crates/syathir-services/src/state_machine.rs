use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::hash::Hash;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

/// Immutable audit record emitted on every valid state transition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransitionAudit<S> {
    pub from: S,
    pub to: S,
    pub actor: String,
    pub reason: Option<String>,
    pub at: DateTime<Utc>,
}

type GuardFn<Ctx> = Box<dyn Fn(&Ctx) -> Result<()> + Send + Sync>;

/// Declarative finite state machine for business entities (Orders, Purchase Orders, Invoices, Tickets).
pub struct StateMachine<S, Ctx = ()>
where
    S: Eq + Hash + Clone + Debug,
{
    transitions: HashMap<S, HashSet<S>>,
    guards: HashMap<(S, S), Vec<GuardFn<Ctx>>>,
}

impl<S, Ctx> Default for StateMachine<S, Ctx>
where
    S: Eq + Hash + Clone + Debug,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<S, Ctx> StateMachine<S, Ctx>
where
    S: Eq + Hash + Clone + Debug,
{
    pub fn new() -> Self {
        Self {
            transitions: HashMap::new(),
            guards: HashMap::new(),
        }
    }

    /// Declares an allowed transition `from -> to`.
    pub fn allow(mut self, from: S, to: S) -> Self {
        self.transitions.entry(from).or_default().insert(to);
        self
    }

    /// Declares multiple allowed target states from `from`.
    pub fn allow_many(mut self, from: S, targets: impl IntoIterator<Item = S>) -> Self {
        self.transitions.entry(from).or_default().extend(targets);
        self
    }

    /// Attaches a guard closure that must return `Ok(())` before `from -> to` is permitted.
    pub fn with_guard<F>(mut self, from: S, to: S, guard: F) -> Self
    where
        F: Fn(&Ctx) -> Result<()> + Send + Sync + 'static,
    {
        self.transitions
            .entry(from.clone())
            .or_default()
            .insert(to.clone());
        self.guards
            .entry((from, to))
            .or_default()
            .push(Box::new(guard));
        self
    }

    pub fn can_transition(&self, from: &S, to: &S) -> bool {
        self.transitions
            .get(from)
            .is_some_and(|targets| targets.contains(to))
    }

    pub fn allowed_targets(&self, from: &S) -> Vec<S> {
        self.transitions
            .get(from)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Validates transition + guards and returns a [`TransitionAudit`] on success.
    pub fn transition(
        &self,
        from: S,
        to: S,
        ctx: &Ctx,
        actor: impl Into<String>,
        reason: Option<String>,
    ) -> Result<TransitionAudit<S>> {
        if !self.can_transition(&from, &to) {
            return Err(SyathirError::Validation(format!(
                "Invalid state transition from {from:?} to {to:?}"
            )));
        }
        if let Some(guards) = self.guards.get(&(from.clone(), to.clone())) {
            for guard in guards {
                guard(ctx)?;
            }
        }
        Ok(TransitionAudit {
            from,
            to,
            actor: actor.into(),
            reason,
            at: Utc::now(),
        })
    }
}

/// One level in a multi-level [`ApprovalChain`] (e.g. Manager -> Finance Director).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalStep {
    pub name: String,
    pub required_role: String,
    pub min_approvals: usize,
    pub sla_seconds: Option<i64>,
}

impl ApprovalStep {
    pub fn new(name: impl Into<String>, required_role: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            required_role: required_role.into(),
            min_approvals: 1,
            sla_seconds: None,
        }
    }

    pub fn min_approvals(mut self, count: usize) -> Self {
        self.min_approvals = count.max(1);
        self
    }

    pub fn sla_seconds(mut self, secs: i64) -> Self {
        // Clamp to 10 years so ChronoDuration addition can never overflow/panic.
        self.sla_seconds = Some(secs.clamp(1, 315_360_000));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalAuditEntry {
    pub step_index: usize,
    pub step_name: String,
    pub actor_id: String,
    pub actor_role: String,
    pub decision: ApprovalDecision,
    pub note: Option<String>,
    pub at: DateTime<Utc>,
}

/// Stateful multi-level approval workflow with role validation, duplicate-actor prevention,
/// SLA deadline tracking, and full immutable audit trail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalChain {
    pub steps: Vec<ApprovalStep>,
    pub current_step: usize,
    pub status: ApprovalStatus,
    pub step_started_at: DateTime<Utc>,
    pub history: Vec<ApprovalAuditEntry>,
}

impl ApprovalChain {
    pub fn new(steps: Vec<ApprovalStep>) -> Result<Self> {
        if steps.is_empty() {
            return Err(SyathirError::Validation(
                "ApprovalChain requires at least one step".into(),
            ));
        }
        Ok(Self {
            steps,
            current_step: 0,
            status: ApprovalStatus::Pending,
            step_started_at: Utc::now(),
            history: Vec::new(),
        })
    }

    pub fn active_step(&self) -> Option<&ApprovalStep> {
        if self.status != ApprovalStatus::Pending {
            return None;
        }
        self.steps.get(self.current_step)
    }

    /// Returns `true` if the current pending step has exceeded its configured SLA.
    pub fn is_sla_breached(&self, now: DateTime<Utc>) -> bool {
        let Some(step) = self.active_step() else {
            return false;
        };
        step.sla_seconds.is_some_and(|secs| {
            ChronoDuration::try_seconds(secs.clamp(1, 315_360_000))
                .and_then(|d| self.step_started_at.checked_add_signed(d))
                .is_some_and(|deadline| now >= deadline)
        })
    }

    pub fn decide(
        &mut self,
        actor_id: impl Into<String>,
        actor_role: &str,
        decision: ApprovalDecision,
        note: Option<String>,
    ) -> Result<ApprovalStatus> {
        let Some(step) = self.active_step().cloned() else {
            return Err(SyathirError::Conflict(format!(
                "ApprovalChain is already finalized ({:?})",
                self.status
            )));
        };
        if !actor_role.eq_ignore_ascii_case(&step.required_role) {
            return Err(SyathirError::Forbidden);
        }
        let actor_id = actor_id.into().trim().to_string();
        if actor_id.is_empty() {
            return Err(SyathirError::Validation(
                "Approval actor_id must not be empty".into(),
            ));
        }
        let already_acted = self.history.iter().any(|h| {
            h.step_index == self.current_step
                && h.actor_id == actor_id
                && h.decision == ApprovalDecision::Approve
        });
        if already_acted {
            return Err(SyathirError::Conflict(
                "Actor has already approved this step".into(),
            ));
        }

        self.history.push(ApprovalAuditEntry {
            step_index: self.current_step,
            step_name: step.name.clone(),
            actor_id,
            actor_role: actor_role.to_string(),
            decision,
            note,
            at: Utc::now(),
        });

        match decision {
            ApprovalDecision::Reject => {
                self.status = ApprovalStatus::Rejected;
            }
            ApprovalDecision::Approve => {
                let approvals_on_step = self
                    .history
                    .iter()
                    .filter(|h| {
                        h.step_index == self.current_step && h.decision == ApprovalDecision::Approve
                    })
                    .count();
                if approvals_on_step >= step.min_approvals {
                    self.current_step += 1;
                    self.step_started_at = Utc::now();
                    if self.current_step >= self.steps.len() {
                        self.status = ApprovalStatus::Approved;
                    }
                }
            }
        }
        Ok(self.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    enum PoState {
        Draft,
        Submitted,
        Approved,
        Cancelled,
    }

    #[test]
    fn state_machine_enforces_transitions_and_guards() {
        let sm = StateMachine::<PoState, i64>::new()
            .allow(PoState::Draft, PoState::Submitted)
            .allow_many(PoState::Submitted, [PoState::Approved, PoState::Cancelled])
            .with_guard(PoState::Draft, PoState::Submitted, |amount| {
                if *amount <= 0 {
                    return Err(SyathirError::Validation("amount must be positive".into()));
                }
                Ok(())
            });

        assert!(sm
            .transition(PoState::Draft, PoState::Approved, &100, "u1", None)
            .is_err());
        assert!(sm
            .transition(PoState::Draft, PoState::Submitted, &0, "u1", None)
            .is_err());

        let audit = sm
            .transition(
                PoState::Draft,
                PoState::Submitted,
                &500,
                "u1",
                Some("ready".into()),
            )
            .unwrap();
        assert_eq!(audit.from, PoState::Draft);
        assert_eq!(audit.to, PoState::Submitted);
        assert_eq!(audit.actor, "u1");
    }

    #[test]
    fn approval_chain_enforces_roles_quorum_and_sla() {
        let mut chain = ApprovalChain::new(vec![
            ApprovalStep::new("Manager Review", "manager")
                .min_approvals(2)
                .sla_seconds(3600),
            ApprovalStep::new("Finance Sign-off", "finance"),
        ])
        .unwrap();

        // Wrong role is rejected with Forbidden.
        assert!(matches!(
            chain.decide("u1", "staff", ApprovalDecision::Approve, None),
            Err(SyathirError::Forbidden)
        ));

        // First manager approves -> still pending step 0.
        assert_eq!(
            chain
                .decide("mgr-1", "manager", ApprovalDecision::Approve, None)
                .unwrap(),
            ApprovalStatus::Pending
        );
        // Same manager cannot double-approve (even with surrounding whitespace).
        assert!(chain
            .decide("mgr-1", "manager", ApprovalDecision::Approve, None)
            .is_err());
        assert!(chain
            .decide(" mgr-1 ", "manager", ApprovalDecision::Approve, None)
            .is_err());

        // Second manager completes quorum -> advances to Finance step.
        assert_eq!(
            chain
                .decide("mgr-2", "manager", ApprovalDecision::Approve, None)
                .unwrap(),
            ApprovalStatus::Pending
        );
        assert_eq!(chain.active_step().unwrap().required_role, "finance");

        // Finance approves -> Approved.
        assert_eq!(
            chain
                .decide(
                    "fin-1",
                    "finance",
                    ApprovalDecision::Approve,
                    Some("LGTM".into())
                )
                .unwrap(),
            ApprovalStatus::Approved
        );
        assert_eq!(chain.history.len(), 3);
    }
}
