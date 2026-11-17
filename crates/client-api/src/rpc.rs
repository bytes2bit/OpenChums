//! The method table: typed handlers keyed by [`ClientMethod::NAME`], with strict parameter decoding.
use openchums_core::*;
use openchums_protocol::*;
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, sync::Arc};

/// Who is calling: the authenticated client (§12.1). Its id is the authority behind approvals and grants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub client_id: ClientId,
}

impl Caller {
    /// The audit actor for changes this client makes.
    pub fn actor(&self) -> AuditActor {
        AuditActor {
            kind: AuditActorKind::Client,
            id: Some(Text::new(self.client_id.as_str()).expect("client ids fit")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MethodError {
    /// The parameters do not match the method's schema. The message names the place, never the value.
    InvalidParams(String),
    Failed(ErrorEnvelope),
}

pub type Handler = Arc<dyn Fn(Caller, Value) -> BoxFuture<'static, Result<Value, MethodError>> + Send + Sync>;

/// Decode parameters strictly; an omitted `params` is an empty object.
pub fn decode_params<P: serde::de::DeserializeOwned>(method: &str, params: Value) -> Result<P, MethodError> {
    let params = if params.is_null() {
        Value::Object(Default::default())
    } else {
        params
    };
    if !params.is_object() {
        return Err(MethodError::InvalidParams(format!(
            "{method} takes its parameters as an object."
        )));
    }
    serde_path_to_error::deserialize(params).map_err(|e| {
        let path = e.path().to_string();
        MethodError::InvalidParams(if path == "." {
            format!("The parameters of {method} do not match its schema.")
        } else {
            format!("The parameters of {method} do not match its schema at `{path}`.")
        })
    })
}

#[derive(Clone, Default)]
pub struct MethodTable {
    handlers: BTreeMap<&'static str, Handler>,
}

impl MethodTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `M` with a typed handler. A later registration of the same method replaces the earlier one.
    pub fn add<M, F, Fut>(&mut self, f: F) -> &mut Self
    where
        M: ClientMethod,
        F: Fn(Caller, M::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PortResult<M::Result>> + Send + 'static,
    {
        let f = Arc::new(f);
        self.handlers.insert(
            M::NAME,
            Arc::new(move |caller, params| {
                let f = f.clone();
                Box::pin(async move {
                    let p: M::Params = decode_params(M::NAME, params)?;
                    let r = f(caller, p).await.map_err(MethodError::Failed)?;
                    serde_json::to_value(r).map_err(|_| {
                        MethodError::Failed(
                            ErrorEnvelope::new(ErrorCode::Internal, "A result could not be encoded.")
                                .expect("non-empty message"),
                        )
                    })
                })
            }),
        );
        self
    }

    pub fn merge(&mut self, other: MethodTable) -> &mut Self {
        self.handlers.extend(other.handlers);
        self
    }

    pub fn get(&self, name: &str) -> Option<Handler> {
        self.handlers.get(name).cloned()
    }

    /// Registered method names, in order.
    pub fn names(&self) -> Vec<&'static str> {
        self.handlers.keys().copied().collect()
    }
}
