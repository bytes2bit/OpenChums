//! Session taint tracking (§10.5, ADR-0016). Untrusted content is recorded on its session before the
//! content is delivered, and the record is never cleared.
use crate::pipeline::{decode, fault};
use openchums_core::*;
use openchums_protocol::*;
use serde_json::json;
use std::sync::Arc;

/// The untrusted content about to enter a session.
#[derive(Clone, Copy, Debug)]
pub enum TaintSource<'a> {
    /// Output of a tool that does not declare trusted output, including connector error text.
    ToolOutput(&'a ToolName),
    /// Content of an artifact that a tainted session wrote.
    Artifact(&'a Sha256),
}

#[derive(Clone)]
pub struct TaintTracker {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub tx: Arc<dyn Transactor>,
    pub sessions: Arc<dyn SessionRepository>,
    pub audit: Arc<dyn AuditLog>,
}

impl TaintTracker {
    /// Whether the session has read untrusted content. A session the store does not know counts as
    /// tainted, so grants never apply to it (fail closed).
    pub fn is_tainted(&self, id: &SessionId) -> PortResult<bool> {
        Ok(self.sessions.get(id)?.is_none_or(|s| s.tainted))
    }

    /// Records that untrusted content enters the session. Call it before delivering the content. On
    /// failure, the caller withholds the content. The first mark of a session is audited (refs only).
    pub fn mark(&self, id: &SessionId, source: TaintSource<'_>) -> PortResult<()> {
        let (key, value) = match source {
            TaintSource::ToolOutput(t) => ("tool", t.as_str()),
            TaintSource::Artifact(h) => ("artifact", h.as_str()),
        };
        self.tx.transaction(&mut || {
            if self.sessions.mark_tainted(id)? {
                let mut refs = json!({"sessionId":id});
                refs[key] = json!(value);
                self.audit.append(&decode(json!({"id":self.ids.next::<AuditId>().map_err(|_|fault("invalid id"))?,"at":self.clock.now(),"actor":{"kind":"runtime"},"what":"session.taint","refs":refs,"hashes":[]}))?)?;
            }
            Ok(())
        })
    }
}
