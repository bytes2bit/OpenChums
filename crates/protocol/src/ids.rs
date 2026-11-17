use crate::{
    PrimitiveError,
    validation::{string_schema, validated_string},
};

fn validate_id(value: &str, prefix: &str) -> Result<(), PrimitiveError> {
    let body = value.strip_prefix(prefix).and_then(|tail| tail.strip_prefix('_'));
    if body.is_some_and(|body| {
        (6..=48).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    }) {
        Ok(())
    } else {
        Err(PrimitiveError(
            "expected an identifier of the right kind with 6–48 lowercase alphanumeric characters",
        ))
    }
}

macro_rules! identifiers {
    ($(($kind:ident, $name:ident, $prefix:literal)),+ $(,)?) => {
        /// Identifier kind. Bodies are opaque and must never be interpreted as authority.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
        pub enum IdKind { $($kind),+ }

        impl IdKind {
            pub const fn prefix(self) -> &'static str {
                match self { $(Self::$kind => $prefix),+ }
            }
        }

        pub const ID_PREFIXES: &[&str] = &[$($prefix),+];

        $(
            validated_string!($name, |value: &str| validate_id(value, $prefix),
                string_schema(Some(concat!("^", $prefix, "_[0-9a-z]{6,48}$")), None));

            impl $name {
                pub fn from_body(body: impl AsRef<str>) -> Result<Self, PrimitiveError> {
                    Self::new(format!("{}_{}", $prefix, body.as_ref()))
                }
            }
            impl TypedId for $name {
                const KIND: IdKind = IdKind::$kind;
                fn from_body(body: &str) -> Result<Self, PrimitiveError> { Self::from_body(body) }
            }
        )+
    };
}

pub trait TypedId: Sized {
    const KIND: IdKind;
    fn from_body(body: &str) -> Result<Self, PrimitiveError>;
}

identifiers! {
    (Chum, ChumId, "chum"),
    (Responsibility, ResponsibilityId, "resp"),
    (Trigger, TriggerId, "trg"),
    (Event, EventId, "evt"),
    (Task, TaskId, "task"),
    (Session, SessionId, "ses"),
    (Turn, TurnId, "turn"),
    (Message, MessageId, "msg"),
    (Memory, MemoryId, "mem"),
    (Action, ActionId, "act"),
    (Grant, GrantId, "grant"),
    (Alert, AlertId, "alert"),
    (Connector, ConnectorInstallId, "conn"),
    (Client, ClientId, "client"),
    (Audit, AuditId, "audit"),
    (Prefix, PrefixVersionId, "pfx"),
    (Route, RouteId, "route"),
    (Lease, LeaseId, "lease"),
}

fn validate_sha256(value: &str) -> Result<(), PrimitiveError> {
    if value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(PrimitiveError("expected a lowercase hex sha256"))
    }
}

validated_string!(
    Sha256,
    validate_sha256,
    string_schema(Some("^[0-9a-f]{64}$"), None)
);
