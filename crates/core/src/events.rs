//! Connector events entering the trigger pipeline (SPEC §6.2, §11.2, ADR-0019): the normalize stage, and
//! the task an event creates or joins. Dedupe keys, filters and batch windows come from `trigger`.
use crate::{batch_window_start, dedupe_value_at, event_idempotency_key};
use openchums_protocol::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256 as Hash};

/// Task input key that marks third-party content: sessions for such a task start tainted (§10.5).
pub const UNTRUSTED_INPUT_KEY: &str = "untrusted";
/// The most events one event task lists; later ones in the same batch are counted in `omitted`.
pub const MAX_EVENTS_PER_TASK: usize = 100;
/// Media type of an event payload stored as an artifact.
pub const EVENT_PAYLOAD_MEDIA_TYPE: &str = "application/json";

fn invalid(message: String) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message).expect("non-empty message")
}

/// Normalize: check a connector's event against its manifest and give it its runtime identity.
///
/// The source is always the connector's own id, so a connector cannot speak for another. The stored
/// external id is the value at the declared event's dedupe key, so redeliveries collide on
/// `(source, externalId)` (§15.1); values longer than 512 UTF-16 units are replaced by their hash.
pub fn normalize_connector_event(
    manifest: &ConnectorManifest,
    event: &ConnectorEvent,
    id: EventId,
    now: EpochMs,
) -> Result<Event, ErrorEnvelope> {
    let declared = manifest
        .events
        .iter()
        .find(|e| e.r#type == event.r#type)
        .ok_or_else(|| {
            invalid(format!(
                "Connector {} does not declare the event type {}.",
                manifest.id, event.r#type
            ))
        })?;
    if let Some(payload) = &event.payload {
        let size = serde_json::to_vec(payload).map_or(usize::MAX, |b| b.len());
        if size > MAX_EVENT_PAYLOAD_BYTES {
            return Err(invalid(format!(
                "A {} event payload is larger than {} bytes.",
                event.r#type, MAX_EVENT_PAYLOAD_BYTES
            )));
        }
    }
    let key = dedupe_value_at(
        declared.dedupe_key.as_str(),
        event.external_id.as_str(),
        event.payload.as_ref(),
    )
    .filter(|v| !v.is_empty())
    .ok_or_else(|| {
        invalid(format!(
            "A {} event has no value at its dedupe key {}.",
            event.r#type, declared.dedupe_key
        ))
    })?;
    let external_id = if key.encode_utf16().count() <= 512 {
        key
    } else {
        format!("h{}", hex::encode(Hash::digest(key.as_bytes())))
    };
    let text = |s: &str| NonEmpty::new(s).expect("validated non-empty value");
    Ok(Event {
        id,
        source: text(manifest.id.as_str()),
        r#type: text(event.r#type.as_str()),
        external_id: text(&external_id),
        payload: event.payload.clone(),
        payload_ref: None,
        received_at: now,
    })
}

/// One event, as an event task lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventTaskRef {
    pub event_id: EventId,
    pub source: String,
    pub r#type: String,
    pub external_id: String,
    pub received_at: EpochMs,
    /// The payload, stored as a tainted artifact of the task's Chum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Sha256>,
}

/// The input of a task created by an event or file trigger.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventTaskInput {
    pub trigger_id: TriggerId,
    /// Always true: event payloads are third-party content (§10.5, ADR-0016).
    pub untrusted: bool,
    pub events: Vec<EventTaskRef>,
    /// Events of the same batch beyond [`MAX_EVENTS_PER_TASK`].
    #[serde(default)]
    pub omitted: u64,
    /// A batched task does not start before its window closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<EpochMs>,
}

impl EventTaskInput {
    pub fn from_task(task: &Task) -> Option<Self> {
        serde_json::from_value(serde_json::Value::Object(task.input.clone()?)).ok()
    }
    fn into_object(self) -> JsonObject {
        match serde_json::to_value(self).expect("serializable input") {
            serde_json::Value::Object(o) => o,
            _ => unreachable!("struct serializes to an object"),
        }
    }
}

/// Whether a task's input carries third-party content, so its sessions must start tainted (§10.5).
pub fn task_has_untrusted_input(task: &Task) -> bool {
    task.input
        .as_ref()
        .and_then(|i| i.get(UNTRUSTED_INPUT_KEY))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// The end of the batch window an event falls in, when the trigger batches.
pub fn batch_window_end(trigger: &Trigger, event: &Event) -> Option<EpochMs> {
    let window = trigger.batch_window_ms.get();
    if window == 0 {
        return None;
    }
    let start = batch_window_start(event.received_at, trigger.batch_window_ms) as i64;
    EpochMs::new(start.saturating_add(window)).ok()
}

/// Create stage: the queued task an event creates for a matching trigger. Its idempotency key comes
/// from the trigger, the batch window and the dedupe key, so redelivery cannot create it twice (INV-08).
pub fn plan_event_task(
    trigger: &Trigger,
    event: &Event,
    item: EventTaskRef,
    id: TaskId,
    now: EpochMs,
) -> Task {
    let input = EventTaskInput {
        trigger_id: trigger.id.clone(),
        untrusted: true,
        events: vec![item],
        omitted: 0,
        not_before: batch_window_end(trigger, event),
    };
    Task {
        id,
        chum_id: trigger.chum_id.clone(),
        trigger_id: Some(trigger.id.clone()),
        parent_id: None,
        idempotency_key: Text::new(event_idempotency_key(trigger, event)).expect("bounded idempotency key"),
        title: trigger.title.clone(),
        state: TaskState::Queued,
        blocked: None,
        skill_pin: None,
        owner_session_id: None,
        leases: vec![],
        budget: serde_json::from_value(serde_json::json!({})).expect("empty budget"),
        route_policy: serde_json::from_value(serde_json::json!({})).expect("default route policy"),
        input: Some(input.into_object()),
        outcome: None,
        created_at: now,
        updated_at: now,
    }
}

/// Batch stage: add an event to the task its trigger already created for the same key. Only a task that
/// has not started takes more events; returns `None` when the task is unchanged.
pub fn join_event_task(task: &Task, item: EventTaskRef, now: EpochMs) -> Option<Task> {
    if task.state != TaskState::Queued {
        return None;
    }
    let mut input = EventTaskInput::from_task(task)?;
    if input.events.iter().any(|e| e.event_id == item.event_id) {
        return None;
    }
    if input.events.len() < MAX_EVENTS_PER_TASK {
        input.events.push(item);
    } else {
        input.omitted = input.omitted.saturating_add(1);
    }
    let mut next = task.clone();
    next.input = Some(input.into_object());
    next.updated_at = now;
    Some(next)
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
