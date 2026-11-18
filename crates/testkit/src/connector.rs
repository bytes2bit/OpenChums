//! A fake connector for the external boundary (SPEC §16). It records every call and can succeed, refuse,
//! lose a call before or after its effect (an unknown outcome to the runtime, INV-08), answer slowly or
//! hold calls until released, and reconcile truthfully from the effects it recorded.
use openchums_core::*;
use openchums_protocol::*;
use serde_json::json;
use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::watch;

/// What happens to one call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakeOutcome {
    /// The effect happens and the call answers `did <tool>`, or the scripted reply.
    #[default]
    Succeed,
    /// The provider refuses: an error result, and the effect does not happen.
    Refuse,
    /// The connection fails before the provider sees the call: `unavailable`, and no effect.
    Lost,
    /// The effect happens but the answer is lost: `unavailable`, so the runtime cannot know the outcome.
    LostAfterEffect,
}

/// How `reconcile` answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakeReconcile {
    /// From the recorded effects: `succeeded` when an effect with the call's idempotency key happened,
    /// otherwise `not_found`.
    #[default]
    Truthful,
    /// Always `unknown`, like a connector that cannot reconcile.
    Unknown,
    /// The check itself fails (the provider is unreachable).
    Error,
}

#[derive(Default)]
struct State {
    calls: Vec<ConnectorToolCall>,
    effects: Vec<ConnectorToolCall>,
    reconciled: Vec<ConnectorToolCall>,
    outcome: FakeOutcome,
    script: VecDeque<FakeOutcome>,
    reply: Option<String>,
    result: Option<ToolCallResult>,
    delay: Option<Duration>,
    reconcile: FakeReconcile,
}

/// A scriptable `ConnectorClient`. Calls are recorded when they arrive, before any hold or delay, so a
/// test can see a call in flight.
pub struct FakeConnector {
    state: Mutex<State>,
    open: watch::Sender<bool>,
}

impl Default for FakeConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeConnector {
    pub fn new() -> Self {
        Self {
            state: Mutex::default(),
            open: watch::Sender::new(true),
        }
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// The outcome of every call that has no scripted outcome left.
    pub fn set_outcome(&self, outcome: FakeOutcome) {
        self.state().outcome = outcome;
    }
    /// Outcomes for the next calls, one each, before the default applies again.
    pub fn script(&self, outcomes: impl IntoIterator<Item = FakeOutcome>) {
        self.state().script.extend(outcomes);
    }
    /// Text returned instead of `did <tool>`, `provider refused` or `connection reset`, such as
    /// third-party content carrying an injected instruction.
    pub fn set_reply(&self, reply: Option<String>) {
        self.state().reply = reply;
    }
    /// The whole result a succeeding call returns, such as content blocks with embedded resources.
    pub fn set_result(&self, result: Option<ToolCallResult>) {
        self.state().result = result;
    }
    /// Answer each call only after this long.
    pub fn set_delay(&self, delay: Option<Duration>) {
        self.state().delay = delay;
    }
    pub fn set_reconcile(&self, reconcile: FakeReconcile) {
        self.state().reconcile = reconcile;
    }
    /// Hold every call, new and in flight, until `resume`.
    pub fn pause(&self) {
        self.open.send_replace(false);
    }
    pub fn resume(&self) {
        self.open.send_replace(true);
    }
    /// Every call received, in arrival order.
    pub fn calls(&self) -> Vec<ConnectorToolCall> {
        self.state().calls.clone()
    }
    /// The calls whose effect happened.
    pub fn effects(&self) -> Vec<ConnectorToolCall> {
        self.state().effects.clone()
    }
    /// The calls passed to `reconcile`.
    pub fn reconciled(&self) -> Vec<ConnectorToolCall> {
        self.state().reconciled.clone()
    }
}

impl ConnectorClient for FakeConnector {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        Box::pin(async move {
            let delay = {
                let mut s = self.state();
                s.calls.push(call.clone());
                s.delay
            };
            let mut open = self.open.subscribe();
            let _ = open.wait_for(|o| *o).await;
            if let Some(d) = delay {
                tokio::time::sleep(d).await;
            }
            let mut s = self.state();
            let outcome = s.script.pop_front().unwrap_or(s.outcome);
            let reply = s.reply.clone();
            let scripted = s.result.clone();
            if matches!(outcome, FakeOutcome::Succeed | FakeOutcome::LostAfterEffect) {
                s.effects.push(call.clone());
            }
            drop(s);
            let result = |text: String, is_error: bool| ToolCallResult {
                content: vec![json!({"type": "text", "text": text})],
                is_error,
                structured_content: None,
            };
            match outcome {
                FakeOutcome::Succeed => Ok(scripted
                    .unwrap_or_else(|| result(reply.unwrap_or_else(|| format!("did {}", call.tool)), false))),
                FakeOutcome::Refuse => Ok(result(reply.unwrap_or_else(|| "provider refused".into()), true)),
                FakeOutcome::Lost | FakeOutcome::LostAfterEffect => Err(ErrorEnvelope::new(
                    ErrorCode::Unavailable,
                    reply.unwrap_or_else(|| "connection reset".into()),
                )
                .expect("non-empty message")),
            }
        })
    }

    fn reconcile(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async move {
            let mut s = self.state();
            let happened = s
                .effects
                .iter()
                .any(|e| e.idempotency_key == call.idempotency_key);
            let mode = s.reconcile;
            s.reconciled.push(call);
            Ok(match (mode, happened) {
                (FakeReconcile::Error, _) => {
                    return Err(ErrorEnvelope::new(ErrorCode::Unavailable, "provider unreachable")
                        .expect("non-empty message"));
                }
                (FakeReconcile::Unknown, _) => ReconcileOutcome::Unknown,
                (FakeReconcile::Truthful, true) => ReconcileOutcome::Succeeded,
                (FakeReconcile::Truthful, false) => ReconcileOutcome::NotFound,
            })
        })
    }
}
