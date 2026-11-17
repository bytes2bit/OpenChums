use schemars::{JsonSchema, schema::Schema};

/// A validation failure. Messages never include the rejected input (INV-05).
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct PrimitiveError(pub(crate) &'static str);

pub(crate) fn string_schema(pattern: Option<&str>, format: Option<&str>) -> Schema {
    let mut schema = <String>::json_schema(&mut schemars::r#gen::SchemaGenerator::default()).into_object();
    if let Some(pattern) = pattern {
        schema.string().pattern = Some(pattern.into());
    }
    schema.format = format.map(str::to_owned);
    schema.into()
}

macro_rules! validated_string {
    ($name:ident, $validate:expr, $schema:expr) => {
        #[derive(
            Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::PrimitiveError> {
                let value = value.into();
                ($validate)(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::PrimitiveError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::PrimitiveError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> String {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
                $schema
            }
        }
    };
}

pub(crate) use validated_string;
