//! The event interface of event-source connectors (SPEC §11.2, ADR-0019). It sits beside MCP, not inside
//! it: a stdio connector posts events to the runtime's loopback endpoint, and a polled connector returns
//! them from its declared `read` tool.
use crate::entities::{check, present, record};
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The most events one emit request or one poll result may carry.
pub const MAX_EVENTS_PER_BATCH: usize = 100;
/// The largest serialized `payload` of one event, in bytes.
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 64 * 1024;
/// The largest emit request body, in bytes.
pub const MAX_EMIT_BODY_BYTES: usize = 1024 * 1024;
/// Environment variable holding the URL a stdio event source posts its events to.
pub const EVENTS_URL_ENV: &str = "OPENCHUMS_EVENTS_URL";
/// Environment variable holding the bearer token for that URL. It is valid for one connection only.
pub const EVENTS_TOKEN_ENV: &str = "OPENCHUMS_EVENTS_TOKEN";

record!(ConnectorEvent, ConnectorEventWire, |_:&ConnectorEvent| Ok(()), {
    /// One of the event types the connector's manifest declares.
    r#type:EventTypeName,
    /// The connector's identifier for this occurrence. A redelivery carries the same identifier.
    external_id:Text<1,512>,
    /// Third-party content: untrusted, whatever the connector (§10.5). At most 64 KiB serialized.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="JsonObject")]
    payload:Option<JsonObject>,
});

record!(ConnectorEventBatch, ConnectorEventBatchWire, |v:&ConnectorEventBatch| check(!v.events.is_empty() && v.events.len() <= MAX_EVENTS_PER_BATCH), {
    /// The body of an emit request: 1 to 100 events.
    #[schemars(length(min=1, max=100))]
    events:Vec<ConnectorEvent>,
});

record!(PollResult, PollResultWire, |v:&PollResult| check(v.events.len() <= MAX_EVENTS_PER_BATCH), {
    /// What a poll tool returns, as structured content or as JSON text: up to 100 events.
    #[schemars(length(max=100))]
    events:Vec<ConnectorEvent>,
    /// Passed back as the `cursor` argument of the next poll, when present.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,1024>")]
    cursor:Option<Text<1,1024>>,
});
