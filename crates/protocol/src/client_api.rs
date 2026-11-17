//! Client API wire types (SPEC §12, ADR-0027): JSON-RPC 2.0 envelopes, the per-Chum event stream, paired
//! clients and the typed method table. Clients in any language speak these JSON shapes; Rust clients use
//! the [`ClientMethod`] markers so a method's name, parameters and result are declared once, here.
use crate::entities::{check, present, record};
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The only JSON-RPC version spoken.
pub const JSONRPC_VERSION: &str = "2.0";
/// The WebSocket path of the Client API.
pub const CLIENT_API_PATH: &str = "/rpc";
/// The largest message a client may send, in bytes.
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 1024 * 1024;
/// The method name of the server's stream notifications; their params are a [`ChumEvent`].
pub const EVENT_NOTIFICATION: &str = "event";

/// JSON-RPC 2.0 error codes, plus one application code whose `data` is an [`ErrorEnvelope`].
pub mod rpc_code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    /// A runtime refusal or failure, described by the `ErrorEnvelope` in `data`.
    pub const APPLICATION_ERROR: i64 = -32000;
}

/// A request identifier: a JSON number or string, echoed in the response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    String(String),
}

/// A request (with `id`) or a notification (without). Unknown members are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcRequest {
    pub jsonrpc: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RpcId")]
    pub id: Option<RpcId>,
    pub method: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "serde_json::Value")]
    pub params: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "ErrorEnvelope")]
    pub data: Option<ErrorEnvelope>,
}

/// A response: exactly one of `result` and `error`. `id` is null only when the request's id was unreadable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: Option<RpcId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "RpcError")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: Option<RpcId>, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: Some(result),
            error: None,
        }
    }
    pub fn err(id: Option<RpcId>, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// A server-to-client notification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RpcNotification {
    pub jsonrpc: String,
    pub method: String,
    pub params: serde_json::Value,
}

record!(ChumEvent, ChumEventWire, |_:&ChumEvent| Ok(()), {
    chum_id:ChumId,
    /// Gap-free and increasing per Chum; a client resumes after the last one it saw (§12.2).
    seq:PositiveInt,
    at:EpochMs,
    /// What changed, as `<entity>.<change>` (for example `task.updated`).
    kind:Text<1,64>,
    /// Identifiers and the changed record; never secrets or payload content (INV-05).
    data:JsonObject,
});

record!(ClientRecord, ClientRecordWire, |v:&ClientRecord| check(v.revoked_at.is_none_or(|r| r >= v.created_at)), {
    id:ClientId,
    name:Text<1,80>,
    /// SHA-256 of the client's bearer token. The token itself is shown once, at pairing, and never stored.
    token_hash:Sha256,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    revoked_at:Option<EpochMs>,
});

record!(ClientInfo, ClientInfoWire, |_:&ClientInfo| Ok(()), {
    id:ClientId,
    name:Text<1,80>,
    created_at:EpochMs,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="EpochMs")]
    revoked_at:Option<EpochMs>,
});

impl From<&ClientRecord> for ClientInfo {
    fn from(c: &ClientRecord) -> Self {
        Self {
            id: c.id.clone(),
            name: c.name.clone(),
            created_at: c.created_at,
            revoked_at: c.revoked_at,
        }
    }
}

/// Parameters of a method that takes none; an omitted `params` means the same.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}
record!(Done, DoneWire, |_:&Done| Ok(()), { ok:bool });
impl Done {
    pub fn yes() -> Self {
        Self { ok: true }
    }
}

record!(SubscribeParams, SubscribeParamsWire, |_:&SubscribeParams| Ok(()), {
    chum_id:ChumId,
    /// The last sequence number the client has; 0 for everything.
    after_seq:NonNegInt,
});
record!(Subscribed, SubscribedWire, |_:&Subscribed| Ok(()), {
    chum_id:ChumId,
    /// The newest sequence number when the subscription started; every later event follows as a notification.
    latest_seq:NonNegInt,
});
record!(ChumRef, ChumRefWire, |_:&ChumRef| Ok(()), { chum_id:ChumId });
record!(PairParams, PairParamsWire, |_:&PairParams| Ok(()), { name:Text<1,80> });
record!(Paired, PairedWire, |_:&Paired| Ok(()), {
    client:ClientInfo,
    /// The new client's bearer token. Shown once; the runtime keeps only its hash.
    token:Text<1,256>,
});
record!(ClientList, ClientListWire, |_:&ClientList| Ok(()), { clients:Vec<ClientInfo> });
record!(ClientRef, ClientRefWire, |_:&ClientRef| Ok(()), { client_id:ClientId });

/// One Client API method: its name, parameters and result, declared once for server and clients.
pub trait ClientMethod {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + JsonSchema + Send + 'static;
    type Result: Serialize + DeserializeOwned + JsonSchema + Send + 'static;
}

/// A method's published contract, for documentation and contract tests.
pub struct MethodSchema {
    pub name: &'static str,
    pub summary: &'static str,
    /// JSON Schema of the parameters.
    pub params: serde_json::Value,
    /// JSON Schema of the result.
    pub result: serde_json::Value,
}

macro_rules! client_methods {
    ($($(#[doc = $doc:literal])+ $marker:ident = $name:literal ($params:ty) -> $result:ty;)*) => {
        $(
            $(#[doc = $doc])+
            pub struct $marker;
            impl ClientMethod for $marker {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )*
        /// Every Client API method, in name order.
        pub fn client_methods() -> Vec<MethodSchema> {
            let mut all = vec![$(MethodSchema {
                name: $name,
                summary: concat!($($doc),+).trim_ascii(),
                params: schema_json(schemars::schema_for!($params)),
                result: schema_json(schemars::schema_for!($result)),
            }),*];
            all.sort_by_key(|m| m.name);
            all
        }
    };
}

client_methods! {
    /// Stream a Chum's events after `afterSeq`, then every new one, as `event` notifications.
    EventsSubscribe = "events.subscribe" (SubscribeParams) -> Subscribed;
    /// Stop streaming a Chum's events on this connection.
    EventsUnsubscribe = "events.unsubscribe" (ChumRef) -> Done;
    /// Pair a new client and return its token, shown once.
    ClientPair = "client.pair" (PairParams) -> Paired;
    /// List paired clients, revoked ones included.
    ClientListMethod = "client.list" (NoParams) -> ClientList;
    /// Revoke a client's token; its open connections close.
    ClientRevoke = "client.revoke" (ClientRef) -> Done;
}

fn schema_json(schema: schemars::schema::RootSchema) -> serde_json::Value {
    serde_json::to_value(schema).expect("schemas serialize")
}

/// Schemas published beside the methods: the stream notification and the stored client record.
pub fn client_api_supporting_schemas() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("ChumEvent", schema_json(schemars::schema_for!(ChumEvent))),
        ("ClientRecord", schema_json(schemars::schema_for!(ClientRecord))),
        ("ErrorEnvelope", schema_json(schemars::schema_for!(ErrorEnvelope))),
        ("RpcRequest", schema_json(schemars::schema_for!(RpcRequest))),
        ("RpcResponse", schema_json(schemars::schema_for!(RpcResponse))),
    ]
}
