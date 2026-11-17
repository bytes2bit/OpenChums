//! The per-Chum change feed (§12.2, ADR-0027): every published event is appended to the store's gap-free
//! stream first, then subscriptions are woken. Subscriptions read the store, never the wake-up signal, so a
//! client that resumes from a sequence number receives exactly the events after it.
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct ChangeFeed {
    stream: Arc<dyn EventStream>,
    clock: Arc<dyn Clock>,
    wake: broadcast::Sender<ChumId>,
}

fn invalid(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

fn wire(e: StreamEvent) -> PortResult<ChumEvent> {
    Ok(ChumEvent {
        chum_id: e.chum_id,
        seq: PositiveInt::new(e.seq).map_err(|_| invalid("A stored event has sequence 0."))?,
        at: e.at,
        kind: Text::new(e.kind).map_err(|_| invalid("A stored event kind is invalid."))?,
        data: e.data,
    })
}

impl ChangeFeed {
    pub fn new(stream: Arc<dyn EventStream>, clock: Arc<dyn Clock>) -> Arc<Self> {
        let (wake, _) = broadcast::channel(256);
        Arc::new(Self { stream, clock, wake })
    }

    /// Append an event to the Chum's stream and wake its subscribers. `kind` is `<entity>.<change>`.
    pub fn publish(&self, chum: &ChumId, kind: &str, data: JsonObject) -> PortResult<ChumEvent> {
        Text::<1, 64>::new(kind).map_err(|_| invalid("An event kind must be 1 to 64 characters."))?;
        let event = self.stream.publish(chum, kind, &data, self.clock.now())?;
        // No receiver is fine: nobody is subscribed right now, and later subscribers read the store.
        let _ = self.wake.send(chum.clone());
        wire(event)
    }

    /// Publish, logging nothing and failing quietly: for observers that must not break the change itself.
    pub fn publish_quietly(&self, chum: &ChumId, kind: &str, data: JsonObject) {
        let _ = self.publish(chum, kind, data);
    }

    /// Events after `after`, oldest first, at most `limit`.
    pub fn since(&self, chum: &ChumId, after: u64, limit: usize) -> PortResult<Vec<ChumEvent>> {
        self.stream
            .since(chum, after, Some(limit))?
            .into_iter()
            .map(wire)
            .collect()
    }

    pub fn latest(&self, chum: &ChumId) -> PortResult<u64> {
        self.stream.latest_seq(chum)
    }

    /// A wake-up signal naming the Chum that just published. Lagging receivers re-read the store.
    pub fn signal(&self) -> broadcast::Receiver<ChumId> {
        self.wake.subscribe()
    }
}
