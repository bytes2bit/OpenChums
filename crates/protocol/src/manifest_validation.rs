//! Validation of the connector package format (SPEC §11.3, ADR-0017).
use crate::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The namespace reserved for runtime tools.
pub const RUNTIME_TOOL_NAMESPACE: &str = "chum";

/// Configuration keys the launch environment uses itself; manifests may not declare them.
pub const RESERVED_CONFIG_KEYS: &[&str] = &[
    "path",
    "home",
    "tmpdir",
    "lang",
    #[cfg(windows)]
    "systemroot",
];
/// Configuration keys with this prefix are reserved for runtime variables such as the event endpoint.
pub const RESERVED_CONFIG_PREFIX: &str = "openchums_";

/// Parse manifest bytes and check all manifest rules without inspecting a package or runtime.
pub fn validate_manifest(bytes: &[u8]) -> Result<ConnectorManifest, ValidationErrors> {
    let manifest = parse_manifest(bytes)?;
    let mut r = Report::default();
    check_rules(&manifest, &mut r);
    r.finish(manifest)
}

/// Also check the target runtime version and referenced package files. The file lookup receives
/// a package-relative path with `/` separators and returns its executable bit, or `None` when
/// the path is absent or is not a regular file in the package.
pub fn validate_manifest_for_package(
    bytes: &[u8],
    runtime: &SemVer,
    file_is_executable: impl Fn(&str) -> Option<bool>,
) -> Result<ConnectorManifest, ValidationErrors> {
    let manifest = parse_manifest(bytes)?;
    let mut r = Report::default();
    check_rules(&manifest, &mut r);
    check_package(&manifest, file_is_executable, &mut r);
    if !manifest.runtime.admits(runtime) {
        r.err(
            "/runtime",
            format!(
                "this runtime is version {runtime}, which `{}` does not admit",
                manifest.runtime
            ),
        );
    }
    r.finish(manifest)
}

/// Syntax, format version and shape. Shape errors stop at the first one, with its location.
pub fn parse_manifest(bytes: &[u8]) -> Result<ConnectorManifest, ValidationErrors> {
    let one = |pointer: &str, message: String| ValidationErrors(vec![ValidationError::new(pointer, message)]);
    // serde_json rejects invalid UTF-8 and unpaired surrogate escapes (D-37, ADR-0014).
    let value: Value = serde_json::from_slice(bytes).map_err(|e| one("", format!("not valid JSON: {e}")))?;
    let Some(object) = value.as_object() else {
        return Err(one("", "expected a JSON object".into()));
    };
    if let Some(v) = object.get("manifestVersion")
        && v.as_f64() != Some(MANIFEST_FORMAT_VERSION as f64)
        && v.is_number()
    {
        return Err(one(
            "/manifestVersion",
            format!("this runtime reads manifest version {MANIFEST_FORMAT_VERSION}, not {v}"),
        ));
    }
    serde_path_to_error::deserialize::<_, ConnectorManifest>(value).map_err(|e| {
        let pointer: String = e
            .path()
            .iter()
            .map(|s| {
                use serde_path_to_error::Segment::*;
                match s {
                    Seq { index } => format!("/{index}"),
                    Map { key } => format!("/{}", escape_pointer_token(key)),
                    Enum { variant } => format!("/{}", escape_pointer_token(variant)),
                    Unknown => "/?".into(),
                }
            })
            .collect();
        one(&pointer, e.into_inner().to_string())
    })
}

#[derive(Default)]
struct Report(Vec<ValidationError>);
impl Report {
    fn err(&mut self, pointer: impl Into<String>, message: impl Into<String>) {
        self.0.push(ValidationError::new(pointer, message));
    }
    fn finish(self, manifest: ConnectorManifest) -> Result<ConnectorManifest, ValidationErrors> {
        if self.0.is_empty() {
            Ok(manifest)
        } else {
            Err(ValidationErrors(self.0))
        }
    }
    /// Report every repeat of a key after its first occurrence.
    fn unique<'a>(&mut self, items: impl IntoIterator<Item = (String, &'a str)>, what: &str) {
        let mut seen = BTreeMap::new();
        for (pointer, key) in items {
            if let Some(first) = seen.get(key) {
                self.err(
                    pointer,
                    format!("duplicate {what} `{key}`, first declared at {first}"),
                );
            } else {
                seen.insert(key.to_owned(), pointer);
            }
        }
    }
}

/// A `/`-separated relative path without empty, `.` or `..` parts.
fn normalized_relative(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains('\\')
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// The JSON type a configuration value of this type must have, or `None` when it matches.
pub fn config_type_mismatch(ty: ConfigFieldType, v: &Value) -> Option<&'static str> {
    let ok = match ty {
        ConfigFieldType::String => v.is_string(),
        ConfigFieldType::Secret => v.as_str().is_some_and(|s| !s.is_empty()),
        ConfigFieldType::StringList => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        ConfigFieldType::Boolean => v.is_boolean(),
        ConfigFieldType::Integer => v
            .as_f64()
            .is_some_and(|n| n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER as f64),
    };
    (!ok).then_some(match ty {
        ConfigFieldType::String => "expected a string",
        ConfigFieldType::Secret => "expected a non-empty string",
        ConfigFieldType::StringList => "expected a list of strings",
        ConfigFieldType::Boolean => "expected true or false",
        ConfigFieldType::Integer => "expected a whole number",
    })
}

fn check_rules(m: &ConnectorManifest, r: &mut Report) {
    if m.id.as_str() == RUNTIME_TOOL_NAMESPACE {
        r.err("/id", "`chum` is reserved for the runtime's own tools");
    }
    if m.roles.is_empty() {
        r.err("/roles", "declare at least one role");
    }
    let role_names: Vec<_> = m
        .roles
        .iter()
        .map(|x| serde_json::to_value(x).expect("role"))
        .collect();
    r.unique(
        role_names
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("/roles/{i}"), v.as_str().expect("role"))),
        "role",
    );
    check_launch(m, r);

    let serves_tools = [
        ConnectorRole::Capability,
        ConnectorRole::Device,
        ConnectorRole::Notification,
        ConnectorRole::EventSource,
    ]
    .iter()
    .any(|x| m.has_role(*x));
    if !m.tools.is_empty() && !serves_tools {
        r.err(
            "/tools",
            "tools need a capability, device, notification or event-source role",
        );
    }
    r.unique(
        m.tools
            .iter()
            .enumerate()
            .map(|(i, t)| (format!("/tools/{i}/name"), t.name.as_str())),
        "tool",
    );
    for (i, t) in m.tools.iter().enumerate() {
        r.unique(
            t.destination_params
                .iter()
                .enumerate()
                .map(|(k, p)| (format!("/tools/{i}/destinationParams/{k}"), p.as_str())),
            "destination parameter",
        );
        if t.reconcile && matches!(t.effect, EffectClass::Read | EffectClass::Internal) {
            r.err(
                format!("/tools/{i}/reconcile"),
                "only external.reversible and external.irreversible tools can be reconciled",
            );
        }
    }
    if m.has_role(ConnectorRole::Notification) && !m.tools.iter().any(|t| t.name.as_str() == "notify.send") {
        r.err("/tools", "the notification role needs a tool named `notify.send`");
    }

    let source = m.has_role(ConnectorRole::EventSource);
    if source && m.events.is_empty() {
        r.err("/events", "the event-source role needs at least one event type");
    }
    if !source && !m.events.is_empty() {
        r.err("/events", "events need the event-source role");
    }
    r.unique(
        m.events
            .iter()
            .enumerate()
            .map(|(i, e)| (format!("/events/{i}/type"), e.r#type.as_str())),
        "event type",
    );
    for (i, e) in m.events.iter().enumerate() {
        let key = e.dedupe_key.as_str();
        let path_ok = key
            .strip_prefix("payload.")
            .is_some_and(|p| p.split('.').all(|s| !s.is_empty()));
        if key != "externalId" && !path_ok {
            r.err(
                format!("/events/{i}/dedupeKey"),
                "expected `externalId` or a payload path such as `payload.messageId`",
            );
        }
    }
    let http = m
        .launch
        .as_ref()
        .is_some_and(|l| l.transport == McpTransport::StreamableHttp);
    if source && http && m.poll_tool.is_none() {
        // The emit token reaches a connector only through its launch environment (ADR-0019).
        r.err(
            "/pollTool",
            "an event source on Streamable HTTP cannot emit, so it must name a poll tool",
        );
    }
    if let Some(poll) = &m.poll_tool {
        if !source {
            r.err("/pollTool", "only an event source can be polled");
        }
        match m.tools.iter().find(|t| &t.name == poll) {
            None => r.err("/pollTool", format!("`{poll}` is not a declared tool")),
            Some(t) if t.effect != EffectClass::Read => r.err(
                "/pollTool",
                format!("the poll tool `{poll}` must have effect `read`"),
            ),
            Some(_) => {}
        }
    }

    if let Some(auth) = &m.auth {
        if auth.method == ConnectorAuthMethod::None && !auth.scopes.is_empty() {
            r.err("/auth/scopes", "the `none` method takes no scopes");
        }
        r.unique(
            auth.scopes
                .iter()
                .enumerate()
                .map(|(i, s)| (format!("/auth/scopes/{i}"), s.as_str())),
            "scope",
        );
    }

    r.unique(
        m.config
            .iter()
            .enumerate()
            .map(|(i, c)| (format!("/config/{i}/key"), c.key.as_str())),
        "configuration key",
    );
    for (i, c) in m.config.iter().enumerate() {
        if RESERVED_CONFIG_KEYS.contains(&c.key.as_str())
            || c.key.as_str().starts_with(RESERVED_CONFIG_PREFIX)
        {
            r.err(
                format!("/config/{i}/key"),
                format!("`{}` is reserved for the launch environment", c.key),
            );
        }
        match (&c.default, c.r#type) {
            (Some(_), ConfigFieldType::Secret) => r.err(
                format!("/config/{i}/default"),
                "a secret field cannot have a default",
            ),
            (Some(v), ty) => {
                if let Some(expected) = config_type_mismatch(ty, v) {
                    r.err(format!("/config/{i}/default"), expected);
                }
            }
            (None, _) => {}
        }
    }

    r.unique(
        m.skills
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("/skills/{i}/name"), s.name.as_str())),
        "skill",
    );
    let paths = m
        .skills
        .iter()
        .enumerate()
        .map(|(i, s)| (format!("/skills/{i}/path"), s.path.as_str()))
        .chain(
            m.templates
                .iter()
                .enumerate()
                .map(|(i, t)| (format!("/templates/{i}"), t.as_str())),
        )
        .collect::<Vec<_>>();
    for (pointer, path) in &paths {
        if !normalized_relative(path) {
            r.err(
                pointer.clone(),
                "expected a package-relative path such as `skills/name`, without `.` or `..` parts",
            );
        }
    }
    r.unique(paths, "package path");
}

fn check_launch(m: &ConnectorManifest, r: &mut Report) {
    let bundle_only = !m.roles.is_empty() && m.roles.iter().all(|x| *x == ConnectorRole::WorkflowBundle);
    let Some(launch) = &m.launch else {
        if !bundle_only {
            r.err(
                "/launch",
                "missing: every role except workflow-bundle needs an MCP server to launch or reach",
            );
        }
        return;
    };
    if bundle_only {
        r.err("/launch", "a workflow bundle runs no code; remove launch");
    }
    match launch.transport {
        McpTransport::Stdio => {
            if launch.url.is_some() {
                r.err(
                    "/launch/url",
                    "the stdio transport takes command and args, not url",
                );
            }
            match &launch.command {
                None => r.err("/launch/command", "the stdio transport needs a command"),
                Some(c) => {
                    let c = c.as_str();
                    let ok = match c.strip_prefix("./") {
                        Some(rest) => normalized_relative(rest),
                        None => {
                            !c.contains('/')
                                && !c.starts_with('-')
                                && !c.chars().any(|ch| ch.is_whitespace() || ch.is_control())
                        }
                    };
                    if !ok {
                        r.err(
                            "/launch/command",
                            "expected a program name without `/`, or a path inside the package starting with `./`",
                        );
                    }
                }
            }
        }
        McpTransport::StreamableHttp => {
            if launch.command.is_some() {
                r.err(
                    "/launch/command",
                    "the streamable_http transport takes url, not command",
                );
            }
            if !launch.args.is_empty() {
                r.err(
                    "/launch/args",
                    "the streamable_http transport takes url, not args",
                );
            }
            match &launch.url {
                None => r.err("/launch/url", "the streamable_http transport needs a url"),
                Some(u) => match url::Url::parse(u.as_str()) {
                    Ok(u) if !matches!(u.scheme(), "http" | "https") || !u.has_host() => {
                        r.err("/launch/url", "expected an http or https URL with a host")
                    }
                    Ok(u) if !u.username().is_empty() || u.password().is_some() => r.err(
                        "/launch/url",
                        "must not embed credentials; the runtime supplies them",
                    ),
                    Ok(u) if u.fragment().is_some() => r.err("/launch/url", "must not have a fragment"),
                    Ok(_) => {}
                    Err(_) => r.err("/launch/url", "expected an http or https URL with a host"),
                },
            }
        }
    }
}

fn check_package(m: &ConnectorManifest, file_is_executable: impl Fn(&str) -> Option<bool>, r: &mut Report) {
    if let Some(command) = m
        .launch
        .as_ref()
        .filter(|l| l.transport == McpTransport::Stdio)
        .and_then(|l| l.command.as_ref())
        .and_then(|c| c.as_str().strip_prefix("./"))
        .filter(|c| normalized_relative(c))
    {
        match file_is_executable(command) {
            Some(true) => {}
            Some(false) => r.err("/launch/command", format!("`{command}` is not executable")),
            _ => r.err(
                "/launch/command",
                format!("`{command}` is not a file in the package"),
            ),
        }
    }
    for (i, s) in m.skills.iter().enumerate() {
        let path = s.path.as_str();
        if normalized_relative(path) && file_is_executable(&format!("{path}/SKILL.md")).is_none() {
            r.err(
                format!("/skills/{i}/path"),
                format!("`{path}` is not a directory with a SKILL.md in the package"),
            );
        }
    }
    for (i, t) in m.templates.iter().enumerate() {
        let path = t.as_str();
        if normalized_relative(path) && file_is_executable(path).is_none() {
            r.err(
                format!("/templates/{i}"),
                format!("`{path}` is not a file in the package"),
            );
        }
    }
}

/// One problem, located by a JSON Pointer (RFC 6901) into the document that was checked. An empty
/// pointer means the whole document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationError {
    pub pointer: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(pointer: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.pointer.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.pointer, self.message)
        }
    }
}

/// Every problem found, in document order. Never empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationErrors(pub Vec<ValidationError>);

impl std::fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<_> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&parts.join("; "))
    }
}

impl std::error::Error for ValidationErrors {}

impl ValidationErrors {
    /// An `invalid_argument` envelope naming the first problem; `details.errors` lists all of them.
    pub fn into_envelope(self, subject: &str) -> ErrorEnvelope {
        let first = self.0.first().map(ToString::to_string).unwrap_or_default();
        let more = match self.0.len() {
            0 | 1 => String::new(),
            2 => " (and 1 more problem)".into(),
            n => format!(" (and {} more problems)", n - 1),
        };
        let errors = self
            .0
            .iter()
            .map(|e| json!({"pointer": e.pointer, "message": e.message}))
            .collect::<Vec<_>>();
        let mut details = serde_json::Map::new();
        details.insert("errors".into(), errors.into());
        ErrorEnvelope::new(
            ErrorCode::InvalidArgument,
            format!("The {subject} is invalid: {first}{more}."),
        )
        .expect("messages are not empty")
        .with_details(details)
    }
}

/// Escape one JSON Pointer reference token.
pub fn escape_pointer_token(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}
