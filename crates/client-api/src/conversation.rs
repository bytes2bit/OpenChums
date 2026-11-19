//! `conversation.*` (SPEC §7.3, §12.2, ADR-0028). Routing lives behind a port the composition root
//! implements with the conversation service; this crate only decodes, calls and answers.
use crate::{Caller, MethodTable};
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

/// The conversation service as the Client API sees it.
pub trait ConversationControl: Send + Sync {
    /// Route and store the user's message; a reply from a session follows on the event stream.
    fn send(
        &self,
        client: &ClientId,
        p: ConversationSendParams,
    ) -> BoxFuture<'_, PortResult<ConversationSent>>;
    /// Apply or clarify an authenticated user's correction.
    fn correct(
        &self,
        client: &ClientId,
        p: ConversationCorrectParams,
    ) -> BoxFuture<'_, PortResult<ConversationSent>>;
    /// Resume a parked session into the foreground.
    fn resume(
        &self,
        client: &ClientId,
        p: ConversationResumeParams,
    ) -> BoxFuture<'_, PortResult<ConversationResumed>>;
    fn history(&self, p: &ConversationHistoryParams) -> PortResult<ConversationHistory>;
}

/// Register `conversation.*`.
pub fn conversation_methods(c: Arc<dyn ConversationControl>) -> MethodTable {
    let mut t = MethodTable::new();
    let x = c.clone();
    t.add::<ConversationSend, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.send(&caller.client_id, p).await }
    });
    let x = c.clone();
    t.add::<ConversationCorrect, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.correct(&caller.client_id, p).await }
    });
    let x = c.clone();
    t.add::<ConversationHistoryMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.history(&p) }
    });
    let x = c;
    t.add::<ConversationResume, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.resume(&caller.client_id, p).await }
    });
    t
}
