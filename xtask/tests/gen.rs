//! S-012 generator contract: missing entities, nondeterministic output, or stale checks must fail.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct TempRoot(PathBuf);
impl TempRoot {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "openchums-gen-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(args)
            .arg("--root")
            .arg(&self.0)
            .output()
            .unwrap()
    }
}
impl Drop for TempRoot {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn read(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join("docs/generated").join(name)).unwrap()
}

#[test]
fn renders_deterministically_and_covers_every_entity() {
    let root = TempRoot::new();
    success(root.run(&["gen"]));
    let json_text = read(&root.0, "entities.schema.json");
    let markdown = read(&root.0, "entities.md");
    success(root.run(&["gen"]));
    assert_eq!(read(&root.0, "entities.schema.json"), json_text);
    assert_eq!(read(&root.0, "entities.md"), markdown);
    let document: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(document["protocolVersion"], json!(1));
    let names = [
        "Action",
        "Alert",
        "Artifact",
        "AuditEntry",
        "Chum",
        "ConnectorEventBatch",
        "ConnectorInstall",
        "ConnectorManifest",
        "ContinuationState",
        "Event",
        "Grant",
        "Lease",
        "MemoryRecord",
        "Message",
        "ModelRoute",
        "PollResult",
        "PromptPrefixVersion",
        "Responsibility",
        "Session",
        "SkillVersion",
        "Task",
        "Trigger",
        "UsageRecord",
    ];
    assert_eq!(
        document["entities"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        names
    );
    for name in names {
        assert!(markdown.contains(&format!("## {name}\n")), "{name}");
    }
    // Resolve local references to test the documented wire enum, independent of schemars layout.
    let task = &document["entities"]["Task"];
    let mut state = &task["properties"]["state"];
    while let Some(reference) = state["$ref"].as_str() {
        state = task.pointer(reference.strip_prefix('#').unwrap()).unwrap();
    }
    assert!(
        state["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("waiting_approval"))
    );
    assert!(markdown.contains("| `state` | `queued`"));
    assert!(markdown.contains("`waiting_approval`"));
}

#[test]
fn check_fails_missing_and_stale_and_passes_after_regeneration() {
    let root = TempRoot::new();
    let missing = root.run(&["gen", "--check"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("docs/generated/entities.schema.json"));
    assert!(!root.0.join("docs").exists());
    success(root.run(&["gen"]));
    success(root.run(&["gen", "--check"]));
    for name in ["entities.md", "entities.schema.json"] {
        let path = root.0.join("docs/generated").join(name);
        let edited = format!("{}\nhand edit\n", read(&root.0, name));
        fs::write(&path, &edited).unwrap();
        let stale = root.run(&["gen", "--check"]);
        assert_eq!(stale.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&stale.stderr).contains(&format!("docs/generated/{name}")));
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        success(root.run(&["gen"]));
        success(root.run(&["gen", "--check"]));
    }
}

// Characterizes the S-011 public schemas at the generator boundary. Losing these annotations would
// document a looser wire format even while Rust deserialization still rejected the value.
#[test]
fn generated_schemas_preserve_input_constraints_and_non_null_optional_fields() {
    let [json_text, _] = xtask::schema_docs::render_entity_docs().unwrap();
    let document: Value = serde_json::from_str(&json_text).unwrap();
    let entities = &document["entities"];
    assert_eq!(document.as_object().unwrap().len(), 2);
    assert_eq!(
        entities["Chum"]["properties"]["id"]["pattern"],
        json!("^chum_[0-9a-z]{6,48}$")
    );
    assert_eq!(entities["Chum"]["properties"]["name"]["minLength"], json!(1));
    assert_eq!(entities["Chum"]["properties"]["name"]["maxLength"], json!(80));
    assert_eq!(
        entities["Chum"]["properties"]["name"]["x-length-unit"],
        json!("utf16")
    );
    for (name, field, minimum) in [
        ("Chum", "createdAt", 0.0),
        ("Artifact", "size", 0.0),
        ("Message", "seq", 1.0),
        ("Grant", "dailyLimit", 1.0),
    ] {
        let property = &entities[name]["properties"][field];
        assert_eq!(property["type"], json!("integer"));
        assert_eq!(property["minimum"].as_f64(), Some(minimum));
        assert_eq!(property["maximum"].as_u64(), Some(9007199254740991));
    }
    let trigger = &entities["Trigger"];
    for (field, default) in [
        ("dedupeKey", json!("externalId")),
        ("batchWindowMs", json!(0)),
        ("triage", json!("none")),
        ("enabled", json!(true)),
    ] {
        assert_eq!(trigger["properties"][field]["default"], default);
        assert!(!trigger["required"].as_array().unwrap().contains(&json!(field)));
    }
    fn walk(schema: &Value) {
        if let Some(object) = schema.as_object() {
            assert!(
                !object.contains_key("$ref"),
                "references must not escape into the envelope"
            );
            assert!(!object.contains_key("definitions"));
            if let Some(properties) = schema["properties"].as_object() {
                // Every declared record, including union alternatives, is strict.
                assert_eq!(schema["additionalProperties"], json!(false));
                let required = schema["required"].as_array();
                for (field, property) in properties {
                    if !required.is_some_and(|r| r.contains(&json!(field))) {
                        assert!(
                            !allows_null(property),
                            "optional field {field} admits explicit null"
                        );
                    }
                }
            }
            for value in object.values() {
                walk(value);
            }
        } else if let Some(array) = schema.as_array() {
            for value in array {
                walk(value);
            }
        }
    }
    fn allows_null(schema: &Value) -> bool {
        if let Some(values) = schema["enum"].as_array() {
            return values.contains(&Value::Null);
        }
        for keyword in ["anyOf", "oneOf"] {
            if let Some(alts) = schema[keyword].as_array() {
                return alts.iter().any(allows_null);
            }
        }
        if let Some(alts) = schema["allOf"].as_array() {
            return alts.iter().all(allows_null);
        }
        match &schema["type"] {
            Value::String(name) => name == "null",
            Value::Array(names) => names.contains(&json!("null")),
            _ => true,
        }
    }
    for schema in entities.as_object().unwrap().values() {
        walk(schema);
    }
    assert_eq!(
        entities["Task"]["properties"]["routePolicy"]["properties"]["allowedRoles"]["minItems"],
        json!(1)
    );
    assert_eq!(
        entities["MemoryRecord"]["properties"]["provenance"]["minItems"],
        json!(1)
    );
    assert_eq!(
        entities["ModelRoute"]["properties"]["resolvedModelId"]["not"]["pattern"],
        json!("[aA][sS][tT][rR][aA]")
    );
    assert_eq!(
        entities["ContinuationState"]["properties"]["cacheKey"]["pattern"],
        json!("^oc_[0-9a-f]{40}$")
    );
}

#[test]
fn gen_rejects_unknown_arguments_and_missing_root_without_writing() {
    for args in [vec!["gen", "--unknown"], vec!["gen", "--root"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn bridge_schema_is_required_by_the_offline_gate() {
    let root = TempRoot::new();
    success(root.run(&["gen"]));
    let file = "engine-bridge.schema.json";
    let schema: Value = serde_json::from_str(&read(&root.0, file)).unwrap();
    for side in ["request", "reply"] {
        assert_eq!(schema[side]["properties"]["version"]["enum"], json!([1]));
        assert_eq!(schema[side]["additionalProperties"], false);
    }
    fs::remove_file(root.0.join("docs/generated").join(file)).unwrap();
    let stale = root.run(&["gen", "--check"]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains(file));
}
