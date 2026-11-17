use crate::ErrorEnvelope;

/// Expected failure or a value. Panics are reserved for bugs and unchecked failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outcome<T, E = ErrorEnvelope>(pub Result<T, E>);

impl<T, E> Outcome<T, E> {
    pub fn ok(value: T) -> Self {
        Self(Ok(value))
    }
    pub fn err(error: E) -> Self {
        Self(Err(error))
    }
}

impl<T, E: std::fmt::Display> Outcome<T, E> {
    pub fn unwrap(self) -> T {
        match self.0 {
            Ok(value) => value,
            Err(error) => panic!("unwrap on error result: {error}"),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum OutcomeWire<T, E> {
    Success { ok: Bool<true>, value: T },
    Failure { ok: Bool<false>, error: E },
}

struct Bool<const VALUE: bool>;
impl<const VALUE: bool> serde::Serialize for Bool<VALUE> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(VALUE)
    }
}
impl<'de, const VALUE: bool> serde::Deserialize<'de> for Bool<VALUE> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if <bool as serde::Deserialize>::deserialize(deserializer)? == VALUE {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("unexpected outcome discriminator"))
        }
    }
}

impl<T: serde::Serialize, E: serde::Serialize> serde::Serialize for Outcome<T, E> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire: OutcomeWire<&T, &E> = match &self.0 {
            Ok(value) => OutcomeWire::Success { ok: Bool, value },
            Err(error) => OutcomeWire::Failure { ok: Bool, error },
        };
        wire.serialize(serializer)
    }
}
impl<'de, T: serde::Deserialize<'de>, E: serde::Deserialize<'de>> serde::Deserialize<'de> for Outcome<T, E> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match OutcomeWire::deserialize(deserializer)? {
            OutcomeWire::Success { value, .. } => Self::ok(value),
            OutcomeWire::Failure { error, .. } => Self::err(error),
        })
    }
}
