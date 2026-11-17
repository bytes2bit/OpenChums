//! The event router: the dedupe, filter, batch and create stages of the trigger pipeline for connector
//! events (SPEC §6.2, ADR-0019). Plain code (INV-15).
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

#[derive(Clone)]
pub struct EventRouterDeps {
    pub tx: Arc<dyn Transactor>,
    pub triggers: Arc<dyn TriggerRepository>,
    pub events: Arc<dyn EventRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
}

/// Records normalized events and creates or extends the tasks of matching triggers, in one transaction
/// per event, so a failure leaves nothing behind and a redelivery can succeed later.
pub struct EventRouter {
    d: EventRouterDeps,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

impl EventRouter {
    pub fn new(d: EventRouterDeps) -> Self {
        Self { d }
    }

    fn route(&self, event: &Event) -> PortResult<IngestOutcome> {
        // Dedupe: (source, externalId) is unique, so a redelivered event changes nothing (§15.1).
        if !self.d.events.insert_if_new(event)? {
            let existing = self
                .d
                .events
                .get_by_source_external_id(event.source.as_str(), event.external_id.as_str())?
                .ok_or_else(|| internal("A duplicate event could not be read."))?;
            return Ok(IngestOutcome {
                duplicate: true,
                event_id: existing.id,
                created: vec![],
                joined: vec![],
            });
        }
        let now = self.d.clock.now();
        let mut outcome = IngestOutcome {
            duplicate: false,
            event_id: event.id.clone(),
            created: vec![],
            joined: vec![],
        };
        // Filter: enabled event and file triggers whose source, type and filter match.
        for trigger in self.d.triggers.list_enabled()? {
            if !event_matches_trigger(&trigger, event) {
                continue;
            }
            let payload = match &event.payload {
                Some(p) => {
                    let bytes = serde_json::to_vec(p)
                        .map_err(|_| internal("An event payload could not be stored."))?;
                    let meta = ArtifactMetadata {
                        media_type: MediaType::new(EVENT_PAYLOAD_MEDIA_TYPE).expect("constant media type"),
                        // Third-party content (§10.5, ADR-0016): reading it taints the reader.
                        provenance: ArtifactProvenance {
                            inputs: vec![],
                            skill: None,
                            script_hash: None,
                            task_id: None,
                            tainted: true,
                        },
                        created_at: now,
                    };
                    Some(self.d.artifacts.put(&trigger.chum_id, &bytes, &meta)?.sha256)
                }
                None => None,
            };
            let item = EventTaskRef {
                event_id: event.id.clone(),
                source: event.source.as_str().into(),
                r#type: event.r#type.as_str().into(),
                external_id: event.external_id.as_str().into(),
                received_at: event.received_at,
                payload,
            };
            let id = self
                .d
                .ids
                .next::<TaskId>()
                .map_err(|_| internal("A task id could not be generated."))?;
            // Create, or batch: the idempotency key collides for the same trigger window or dedupe key.
            let inserted =
                self.d
                    .tasks
                    .insert_if_new(&plan_event_task(&trigger, event, item.clone(), id, now))?;
            if inserted.created {
                outcome.created.push(inserted.task.id);
            } else if let Some(next) = join_event_task(&inserted.task, item, now) {
                self.d.tasks.update(&next)?;
                outcome.joined.push(next.id);
            }
        }
        Ok(outcome)
    }
}

impl EventSink for EventRouter {
    fn ingest(&self, event: &Event) -> PortResult<IngestOutcome> {
        let mut outcome = None;
        self.d.tx.transaction(&mut || {
            outcome = Some(self.route(event)?);
            Ok(())
        })?;
        outcome.ok_or_else(|| internal("An event was not routed."))
    }
}
