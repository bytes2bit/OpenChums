//! Private daemon/child framing and correlation for the extracted harness (ADR-0035).
use crate::*;
use schemars::{JsonSchema, schema::Schema};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const MAX_BRIDGE_BODY: usize = 8 * 1024 * 1024;

/// A version has exactly one valid representation in this protocol revision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct BridgeVersion;

impl TryFrom<u64> for BridgeVersion {
    type Error = PrimitiveError;
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        if value == ENGINE_PROTOCOL_VERSION {
            Ok(Self)
        } else {
            Err(PrimitiveError("unsupported bridge version"))
        }
    }
}

impl From<BridgeVersion> for u64 {
    fn from(_: BridgeVersion) -> Self {
        ENGINE_PROTOCOL_VERSION
    }
}

impl JsonSchema for BridgeVersion {
    fn schema_name() -> String {
        "BridgeVersion".into()
    }
    fn json_schema(generator: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        let mut schema = u64::json_schema(generator).into_object();
        schema.enum_values = Some(vec![ENGINE_PROTOCOL_VERSION.into()]);
        schema.into()
    }
}

/// A credential string that never appears in Debug output or logs (INV-05).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct Secret(#[schemars(length(min = 1))] String);

impl TryFrom<String> for Secret {
    type Error = PrimitiveError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Secret> for String {
    fn from(secret: Secret) -> Self {
        secret.0
    }
}

impl Secret {
    pub fn new(value: impl Into<String>) -> Result<Self, PrimitiveError> {
        let value = value.into();
        if value.is_empty() {
            return Err(PrimitiveError("empty secret"));
        }
        Ok(Self(value))
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

/// ChatGPT tokens moving between the runtime's secret store and the bridge over the private pipe
/// (SPEC §4.7, ADR-0041). Nothing else carries them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineCredentials {
    pub id_token: Secret,
    pub access_token: Secret,
    pub refresh_token: Secret,
    pub account_id: NonEmpty,
}

/// A configured model role: the transport ID the catalog must list, and the family it serves as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfiguredModel {
    pub family: ModelFamily,
    pub model_id: NonEmpty,
}

/// What the user enters, and where, to sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineSignIn {
    pub verification_url: NonEmpty,
    pub user_code: NonEmpty,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BridgeFrame<T> {
    pub version: BridgeVersion,
    pub request_id: PositiveInt,
    pub body: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BridgeCommand {
    Capabilities {},
    /// The configured model roles; capabilities report those the account's catalog lists.
    Configure {
        models: Vec<ConfiguredModel>,
    },
    /// Signs the bridge in with stored credentials.
    Authenticate {
        credentials: EngineCredentials,
    },
    /// Starts device sign-in: `sign_in_started`, then `signed_in` or an error.
    SignIn {},
    /// Revokes and forgets the credentials.
    SignOut {},
    Start {
        spec: Box<SessionSpec>,
    },
    Send {
        session_id: SessionId,
        input: TurnInput,
    },
    Interrupt {
        session_id: SessionId,
        turn_id: TurnId,
    },
    Answer {
        session_id: SessionId,
        turn_id: TurnId,
        approval_id: NonEmpty,
        decision: ApprovalDecision,
    },
    Close {
        session_id: SessionId,
    },
    /// Runs one command in the session's sandboxed worker for the runtime itself (a skill step,
    /// ADR-0053). The runtime decides before asking; the bridge asks nothing and answers
    /// `worker_result`.
    RunWorker {
        session_id: SessionId,
        #[schemars(length(min = 1))]
        command: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BridgeReply {
    Capabilities {
        capabilities: EngineCapabilities,
    },
    SignInStarted {
        sign_in: EngineSignIn,
    },
    SignedIn {
        credentials: EngineCredentials,
    },
    /// Refreshed credentials for the runtime to keep. It may precede the terminal reply of any
    /// request, and is never terminal itself.
    CredentialsRefreshed {
        credentials: EngineCredentials,
    },
    Ack {},
    WorkerResult {
        result: WorkerResult,
    },
    Event {
        turn_id: TurnId,
        event: EngineEvent,
    },
    Error {
        error: ErrorEnvelope,
    },
}

/// Read the four-byte header first. Check this result before allocating the body.
pub fn bridge_body_length(header: [u8; 4]) -> Result<usize, PrimitiveError> {
    let length = u32::from_be_bytes(header) as usize;
    if !(1..=MAX_BRIDGE_BODY).contains(&length) {
        return Err(PrimitiveError("invalid bridge frame length"));
    }
    Ok(length)
}

impl<T: Serialize> BridgeFrame<T> {
    pub fn encode(&self) -> Result<Vec<u8>, PrimitiveError> {
        let mut bytes = vec![0; 4];
        serde_json::to_writer(&mut bytes, self).map_err(|_| PrimitiveError("invalid bridge frame"))?;
        let length =
            u32::try_from(bytes.len() - 4).map_err(|_| PrimitiveError("invalid bridge frame length"))?;
        let header = length.to_be_bytes();
        bridge_body_length(header)?;
        bytes[..4].copy_from_slice(&header);
        Ok(bytes)
    }
}

impl<T: DeserializeOwned> BridgeFrame<T> {
    pub fn decode(header: [u8; 4], body: &[u8]) -> Result<Self, PrimitiveError> {
        if bridge_body_length(header)? != body.len() {
            return Err(PrimitiveError("incomplete bridge frame"));
        }
        serde_json::from_slice(body).map_err(|_| PrimitiveError("invalid bridge frame"))
    }
}

pub fn bridge_schemas() -> [(&'static str, schemars::schema::RootSchema); 2] {
    [
        ("request", schemars::schema_for!(BridgeFrame<BridgeCommand>)),
        ("reply", schemars::schema_for!(BridgeFrame<BridgeReply>)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bridge_bounds_allocation_and_requires_exact_network_order_length() {
        for length in [0_u32, MAX_BRIDGE_BODY as u32 + 1, u32::MAX] {
            assert!(bridge_body_length(length.to_be_bytes()).is_err());
        }
        assert_eq!(bridge_body_length([0, 0, 1, 0]).unwrap(), 256);
        assert_eq!(
            bridge_body_length((MAX_BRIDGE_BODY as u32).to_be_bytes()).unwrap(),
            MAX_BRIDGE_BODY
        );
        let frame = BridgeFrame {
            version: BridgeVersion,
            request_id: PositiveInt::new(7).unwrap(),
            body: BridgeCommand::Capabilities {},
        };
        let bytes = frame.encode().unwrap();
        let header = bytes[..4].try_into().unwrap();
        assert_eq!(bytes.len() - 4, bridge_body_length(header).unwrap());
        let parsed = BridgeFrame::<BridgeCommand>::decode(header, &bytes[4..]).unwrap();
        assert_eq!(parsed.request_id.get(), 7);
        assert!(BridgeFrame::<BridgeCommand>::decode([0, 0, 0, 1], &bytes[4..]).is_err());
    }

    #[test]
    fn bridge_rejects_other_versions_invalid_ids_and_unknown_fields() {
        let mut request = json!({"version":1,"requestId":1,"body":{"op":"capabilities"}});
        let accepts =
            |v: &serde_json::Value| serde_json::from_value::<BridgeFrame<BridgeCommand>>(v.clone()).is_ok();
        assert!(accepts(&request));
        request["version"] = json!(2);
        assert!(!accepts(&request));
        request["version"] = json!(1);
        request["requestId"] = json!(0);
        assert!(!accepts(&request));
        request["requestId"] = json!(1);
        request["body"]["extra"] = json!(true);
        assert!(!accepts(&request));
        request["body"] = json!({"op":"capabilities"});
        request["extra"] = json!(true);
        assert!(!accepts(&request));
    }

    #[test]
    fn bridge_correlates_events_and_approval_answers_to_the_turn() {
        let body = json!({"op":"answer","sessionId":"ses_000001","turnId":"turn_000001","approvalId":"approval-1","decision":"deny"});
        let answer: BridgeCommand = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(serde_json::to_value(answer).unwrap(), body);
        let reply =
            json!({"type":"event","turnId":"turn_000001","event":{"type":"text_delta","text":"hello"}});
        let event: BridgeReply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(event).unwrap(), reply);
    }

    #[test]
    fn inv_05_credentials_never_show_in_debug_and_reject_empty_secrets() {
        let body = json!({"op":"authenticate","credentials":{"idToken":"synthetic-id","accessToken":"synthetic-access","refreshToken":"synthetic-refresh","accountId":"acct-1"}});
        let command: BridgeCommand = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(serde_json::to_value(&command).unwrap(), body);
        let shown = format!("{command:?}");
        assert!(!shown.contains("synthetic"), "{shown}");
        let mut empty = body;
        empty["credentials"]["accessToken"] = json!("");
        assert!(serde_json::from_value::<BridgeCommand>(empty).is_err());
    }
}
