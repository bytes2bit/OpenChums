//! Connector package manifest, `connector.json` (SPEC §11.3, ADR-0017).
//!
//! These types fix the manifest's shape and the syntax of each value. Rules that relate fields to one
//! another or to the package files (roles and tools, transport fields, unique names, defaults) are
//! checked by the connector host, which reports every problem with a JSON Pointer to its location.
use std::cmp::Ordering;

use crate::entities::{check, dotted, identifier, present, record, slug};
use crate::validation::{string_schema, validated_string};
use crate::*;
use schemars::{JsonSchema, schema::Schema};
use serde::{Deserialize, Serialize};

/// The manifest format version this runtime reads.
pub const MANIFEST_FORMAT_VERSION: u64 = 1;
/// The manifest's file name at the root of a connector package.
pub const MANIFEST_FILE_NAME: &str = "connector.json";

fn bounded(mut schema: Schema, max: u32) -> Schema {
    if let Schema::Object(o) = &mut schema {
        o.string().max_length = Some(max);
    }
    schema
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreRelease {
    Numeric(u64),
    Alphanumeric(String),
}

fn numeric(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0')))
        .then(|| s.parse().ok())
        .flatten()
}

fn semver_parts(s: &str) -> Option<([u64; 3], Vec<PreRelease>)> {
    if s.is_empty() || s.len() > 64 {
        return None;
    }
    let (rest, build) = match s.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (s, None),
    };
    let ident = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if build.is_some_and(|b| !b.split('.').all(ident)) {
        return None;
    }
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let mut nums = core.split('.').map(numeric);
    let parts = [nums.next()??, nums.next()??, nums.next()??];
    if nums.next().is_some() {
        return None;
    }
    let mut ids = vec![];
    for p in pre.map(|p| p.split('.').collect::<Vec<_>>()).unwrap_or_default() {
        if !ident(p) {
            return None;
        }
        if p.bytes().all(|b| b.is_ascii_digit()) {
            ids.push(PreRelease::Numeric(numeric(p)?));
        } else {
            ids.push(PreRelease::Alphanumeric(p.to_owned()));
        }
    }
    Some((parts, ids))
}

validated_string!(
    SemVer,
    |s: &str| semver_parts(s)
        .map(|_| ())
        .ok_or(PrimitiveError("expected a semantic version such as 1.2.0")),
    bounded(
        string_schema(
            Some(
                r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
            ),
            None
        ),
        64
    )
);

impl SemVer {
    /// Semantic Versioning 2.0.0 precedence; build metadata is ignored.
    pub fn precedence(&self, other: &SemVer) -> Ordering {
        let (a, ap) = semver_parts(self.as_str()).expect("validated");
        let (b, bp) = semver_parts(other.as_str()).expect("validated");
        a.cmp(&b).then_with(|| match (ap.is_empty(), bp.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (x, y) in ap.iter().zip(&bp) {
                    let o = match (x, y) {
                        (PreRelease::Numeric(x), PreRelease::Numeric(y)) => x.cmp(y),
                        (PreRelease::Numeric(_), PreRelease::Alphanumeric(_)) => Ordering::Less,
                        (PreRelease::Alphanumeric(_), PreRelease::Numeric(_)) => Ordering::Greater,
                        (PreRelease::Alphanumeric(x), PreRelease::Alphanumeric(y)) => x.cmp(y),
                    };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                ap.len().cmp(&bp.len())
            }
        })
    }
}

const OPERATORS: [&str; 5] = [">=", "<=", ">", "<", "="];

fn comparators(s: &str) -> Option<Vec<(&'static str, SemVer)>> {
    if s.len() > 256 {
        return None;
    }
    s.split(',')
        .map(|c| {
            let c = c.trim_matches(' ');
            let op = OPERATORS.into_iter().find(|op| c.starts_with(op))?;
            Some((op, SemVer::new(c[op.len()..].trim_start_matches(' ')).ok()?))
        })
        .collect()
}

validated_string!(
    VersionRange,
    |s: &str| comparators(s).map(|_| ()).ok_or(PrimitiveError(
        "expected comma-separated comparators such as \">=0.1.0, <0.2.0\""
    )),
    bounded(
        string_schema(
            Some(r"^ *(>=|<=|>|<|=) *[0-9][0-9A-Za-z.+-]* *(, *(>=|<=|>|<|=) *[0-9][0-9A-Za-z.+-]* *)*$"),
            None
        ),
        256
    )
);

impl VersionRange {
    /// Whether every comparator admits the version, by Semantic Versioning precedence. As in Cargo and
    /// npm, a pre-release version is admitted only when a comparator names a pre-release of the same
    /// major.minor.patch, so `<0.2.0` does not admit `0.2.0-rc.1`.
    pub fn admits(&self, version: &SemVer) -> bool {
        let list = comparators(self.as_str()).expect("validated");
        let (core, pre) = semver_parts(version.as_str()).expect("validated");
        if !pre.is_empty()
            && !list.iter().any(|(_, bound)| {
                let (c, p) = semver_parts(bound.as_str()).expect("validated");
                c == core && !p.is_empty()
            })
        {
            return false;
        }
        list.iter().all(|(op, bound)| {
            let o = version.precedence(bound);
            match *op {
                ">=" => o != Ordering::Less,
                "<=" => o != Ordering::Greater,
                ">" => o == Ordering::Greater,
                "<" => o == Ordering::Less,
                _ => o == Ordering::Equal,
            }
        })
    }
}

validated_string!(
    ConnectorToolName,
    |s: &str| if s.len() <= 128 && (identifier(s) || dotted(s, identifier)) {
        Ok(())
    } else {
        Err(PrimitiveError(
            "expected a tool name of lowercase letters, digits, \"_\" or \"-\", in dot-separated parts each starting with a letter",
        ))
    },
    bounded(
        string_schema(Some(r"^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$"), None),
        128
    )
);

impl ConnectorToolName {
    /// The runtime's name for this tool: the connector id is its namespace (§4.4).
    pub fn qualified(&self, connector: &ConnectorName) -> ToolName {
        ToolName::new(format!("{connector}.{self}")).expect("both parts are valid identifiers")
    }
}

validated_string!(
    EventTypeName,
    |s: &str| if s.len() <= 128 && (identifier(s) || dotted(s, identifier)) {
        Ok(())
    } else {
        Err(PrimitiveError(
            "expected an event type of lowercase letters, digits, \"_\" or \"-\", in dot-separated parts each starting with a letter",
        ))
    },
    bounded(
        string_schema(Some(r"^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$"), None),
        128
    )
);

validated_string!(
    ConfigKey,
    |s: &str| check(slug(
        s,
        1,
        64,
        |b| b.is_ascii_lowercase(),
        |b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
    ))
    .map_err(|_| PrimitiveError("expected 1-64 lowercase letters, digits or \"_\", starting with a letter")),
    string_schema(Some(r"^[a-z][a-z0-9_]{0,63}$"), None)
);

/// What a connector package does (§11.2). One package may have several roles.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectorRole {
    Capability,
    EventSource,
    Notification,
    Device,
    WorkflowBundle,
}

/// How the runtime reaches the connector's standard MCP server (§11.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    /// A child process speaking MCP over stdin/stdout.
    Stdio,
    /// A server reachable at a URL with the standard Streamable HTTP transport.
    StreamableHttp,
}

/// How the connector authenticates to its service. Credentials are supplied to the runtime, never
/// written in the manifest (INV-05).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAuthMethod {
    None,
    ApiKey,
    Oauth2,
}

/// The kind of value a configuration field takes. `secret` values go to the secret store only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFieldType {
    String,
    StringList,
    Integer,
    Boolean,
    Secret,
}

record!(ManifestLaunch, ManifestLaunchWire, |_:&ManifestLaunch| Ok(()), {
    transport:McpTransport,
    /// `stdio` only: a package-relative path starting with `./`, or a program name without `/`.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,4096>")]
    command:Option<Text<1,4096>>,
    /// `stdio` only.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    args:Vec<Text<0,4096>>,
    /// `streamable_http` only: an `http` or `https` URL without embedded credentials.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,2048>")]
    url:Option<Text<1,2048>>,
});

record!(ManifestTool, ManifestToolWire, |_:&ManifestTool| Ok(()), {
    /// The tool's MCP name; the runtime lists it as `<connector id>.<name>`.
    name:ConnectorToolName,
    effect:EffectClass,
    /// Absent means `untrusted` (§10.5, ADR-0016).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="OutputTrust")]
    output_trust:Option<OutputTrust>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    destination_params:Vec<Text<1,128>>,
    /// The tool accepts the action's idempotency key and passes it to the provider (§13).
    #[serde(default)]
    idempotency_key:bool,
    /// The connector can resolve an `in_doubt` call of this tool (§10.6).
    #[serde(default)]
    reconcile:bool,
});

record!(ManifestEvent, ManifestEventWire, |_:&ManifestEvent| Ok(()), {
    r#type:EventTypeName,
    /// `externalId`, or a dotted `payload.` path, as for triggers (§6.2).
    #[serde(default="default_event_dedupe_key")]
    dedupe_key:NonEmpty,
});

fn default_event_dedupe_key() -> NonEmpty {
    NonEmpty::new("externalId").expect("constant")
}

record!(ManifestAuth, ManifestAuthWire, |_:&ManifestAuth| Ok(()), {
    method:ConnectorAuthMethod,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    scopes:Vec<Text<1,256>>,
});

record!(ManifestConfigField, ManifestConfigFieldWire, |_:&ManifestConfigField| Ok(()), {
    key:ConfigKey,
    label:Text<1,80>,
    r#type:ConfigFieldType,
    #[serde(default)]
    required:bool,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,1000>")]
    description:Option<Text<0,1000>>,
    /// Must match the type; not allowed for `secret`.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present_value")]
    #[schemars(with="NonNullValue")]
    default:Option<serde_json::Value>,
});

/// Any JSON value except `null`, which optional fields reject.
struct NonNullValue;
impl JsonSchema for NonNullValue {
    fn schema_name() -> String {
        "NonNullValue".into()
    }
    fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> Schema {
        use schemars::schema::{InstanceType::*, SchemaObject, SingleOrVec};
        SchemaObject {
            instance_type: Some(SingleOrVec::Vec(vec![Boolean, Number, String, Array, Object])),
            ..Default::default()
        }
        .into()
    }
}

fn present_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => Err(serde::de::Error::custom("invalid type: null, expected a value")),
        v => Ok(Some(v)),
    }
}

record!(ManifestSkill, ManifestSkillWire, |_:&ManifestSkill| Ok(()), {
    name:SkillName,
    /// A package-relative directory containing `SKILL.md`.
    path:Text<1,512>,
});

record!(ConnectorManifest, ConnectorManifestWire, |_:&ConnectorManifest| Ok(()), {
    /// Always 1 for this runtime.
    manifest_version:PositiveInt,
    /// The connector id, which is also its tool namespace; `chum` is reserved.
    id:ConnectorName,
    name:Text<1,80>,
    publisher:Text<1,120>,
    version:SemVer,
    /// The OpenChums runtime versions this package supports.
    runtime:VersionRange,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<0,1000>")]
    description:Option<Text<0,1000>>,
    roles:Vec<ConnectorRole>,
    /// Required unless the package is only a workflow bundle.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ManifestLaunch")]
    launch:Option<ManifestLaunch>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    tools:Vec<ManifestTool>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    events:Vec<ManifestEvent>,
    /// An event source that does not emit events names a `read` tool the runtime polls (S-056).
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ConnectorToolName")]
    poll_tool:Option<ConnectorToolName>,
    /// Absent means no authentication.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="ManifestAuth")]
    auth:Option<ManifestAuth>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    config:Vec<ManifestConfigField>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    skills:Vec<ManifestSkill>,
    /// Package-relative template files.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    templates:Vec<Text<1,512>>,
    /// Setup guidance shown to the user.
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,8000>")]
    setup:Option<Text<1,8000>>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="present")]
    #[schemars(with="Text<1,4000>")]
    failure_behavior:Option<Text<1,4000>>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    limitations:Vec<Text<1,1000>>,
});

impl ConnectorManifest {
    /// The runtime tool names this package declares, in manifest order.
    pub fn tool_names(&self) -> Vec<ToolName> {
        self.tools.iter().map(|t| t.name.qualified(&self.id)).collect()
    }
    pub fn has_role(&self, role: ConnectorRole) -> bool {
        self.roles.contains(&role)
    }
}
