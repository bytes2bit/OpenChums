//! Pure capability surfaces and approval payload projections (§4.4, §7.6).
use crate::{ActionContent, DenyRule, canonical_json, classify_effect, deny_rule_matches, hash_canonical};
use openchums_protocol::{AccountRef, EffectClass, OutputTrust, Sha256, ToolName};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    pub name: ToolName,
    pub description: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub effect: Option<EffectClass>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub destination_params: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub account: Option<AccountRef>,
    /// Whether the tool's output may carry third-party content (§10.5, ADR-0016); absent means untrusted.
    /// Part of the tool's identity in a capability surface, never listed to the model.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub output_trust: Option<OutputTrust>,
}
/// Whether delivering this tool's output taints the receiving session (§10.5, ADR-0016). Only an explicit
/// `trusted` declaration keeps the session clean; undeclared and unmanifested tools are untrusted.
pub fn output_taints_session(t: &ToolDescriptor) -> bool {
    t.output_trust != Some(OutputTrust::Trusted)
}
pub fn tool_namespace(name: &ToolName) -> &str {
    name.as_str().split('.').next().unwrap_or("")
}
pub use openchums_protocol::manifest_validation::RUNTIME_TOOL_NAMESPACE;
pub fn is_runtime_tool(name: &ToolName) -> bool {
    name.as_str().starts_with("chum.")
}
pub fn listed_schema(t: &ToolDescriptor) -> Value {
    serde_json::json!({"name":t.name,"description":t.description,"inputSchema":t.input_schema})
}
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSurface {
    pub version: u64,
    pub tools: Vec<ToolDescriptor>,
    pub schema_hash: Sha256,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceDiff {
    pub added: Vec<ToolName>,
    pub removed: Vec<ToolName>,
}

pub fn action_content_of(tool: &ToolDescriptor, args: &Value) -> ActionContent {
    let mut parts = Vec::new();
    for p in tool.destination_params.iter().flatten() {
        if let Some(v) = args.get(p) {
            let values = if let Some(a) = v.as_array() {
                a.clone()
            } else if v.is_null() {
                vec![]
            } else {
                vec![v.clone()]
            };
            for x in values {
                parts.push(
                    x.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| canonical_json(&x)),
                );
            }
        }
    }
    ActionContent {
        tool: tool.name.clone(),
        account: tool.account.clone(),
        destination: (!parts.is_empty()).then(|| parts.join(",")),
        payload: args.clone(),
    }
}
fn same_tool(a: &ToolDescriptor, b: &ToolDescriptor) -> bool {
    canonical_json(&serde_json::to_value(a).expect("tool descriptor"))
        == canonical_json(&serde_json::to_value(b).expect("tool descriptor"))
}
pub fn permitted_tools(
    enabled: &[ToolDescriptor],
    needs: Option<&[ToolName]>,
    rules: &[DenyRule],
) -> Result<Vec<ToolDescriptor>, String> {
    let mut seen = BTreeMap::new();
    for t in enabled {
        if let Some(prev) = seen.insert(t.name.clone(), t.clone())
            && !same_tool(&prev, t)
        {
            return Err(format!("two different tools are both named {}", t.name));
        }
    }
    Ok(seen
        .into_values()
        .filter(|t| needs.is_none_or(|n| is_runtime_tool(&t.name) || n.contains(&t.name)))
        .filter(|t| {
            !rules.iter().any(|r| {
                deny_rule_matches(
                    r,
                    &t.name,
                    classify_effect(&crate::ClassifyInput {
                        declared: t.effect,
                        observed: None,
                    }),
                )
            })
        })
        .collect())
}
pub fn pin_surface(tools: &[ToolDescriptor], version: u64) -> Result<ToolSurface, String> {
    if version < 1 {
        return Err("capability versions start at 1".into());
    }
    let mut sorted = tools.to_vec();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let schema_hash = hash_canonical(&serde_json::json!(
        sorted.iter().map(listed_schema).collect::<Vec<_>>()
    ));
    Ok(ToolSurface {
        version,
        tools: sorted,
        schema_hash,
    })
}
pub fn visible_tools(surface: &ToolSurface, current: &[ToolDescriptor]) -> Vec<ToolDescriptor> {
    surface
        .tools
        .iter()
        .filter(|t| current.iter().any(|c| same_tool(c, t)))
        .cloned()
        .collect()
}
pub fn diff_surface(surface: &ToolSurface, current: &[ToolDescriptor]) -> SurfaceDiff {
    let mut added = current
        .iter()
        .filter(|t| !surface.tools.iter().any(|p| same_tool(p, t)))
        .map(|t| t.name.clone())
        .collect::<Vec<_>>();
    let mut removed = surface
        .tools
        .iter()
        .filter(|t| !current.iter().any(|c| same_tool(c, t)))
        .map(|t| t.name.clone())
        .collect::<Vec<_>>();
    added.sort();
    removed.sort();
    SurfaceDiff { added, removed }
}
pub fn next_surface(surface: &ToolSurface, current: &[ToolDescriptor]) -> ToolSurface {
    let d = diff_surface(surface, current);
    if d.added.is_empty() && d.removed.is_empty() {
        surface.clone()
    } else {
        pin_surface(current, surface.version + 1).expect("positive next version")
    }
}

/// How a connector call's string argument names one of the Chum's artifacts (S-102j, ADR-0060). The
/// gateway replaces each `{{artifact:<sha256>}}` with that artifact's text before the call is classified,
/// hashed, shown on its approval card and run, so a skill's output reaches an action byte for byte.
pub const ARTIFACT_REF_PREFIX: &str = "{{artifact:";
pub const ARTIFACT_REF_SUFFIX: &str = "}}";
/// The most distinct artifacts one call may reference.
pub const MAX_ARTIFACT_REFS: usize = 8;
/// The most bytes of artifact text one call may take in, all references together.
pub const MAX_RESOLVED_ARTIFACT_BYTES: usize = 1 << 20;

/// The references in `s`: (start, end, artifact). Text that only looks like a reference stays text.
fn references_in(s: &str) -> Vec<(usize, usize, Sha256)> {
    let mut found = vec![];
    let mut from = 0;
    while let Some(i) = s[from..].find(ARTIFACT_REF_PREFIX) {
        let at = from + i + ARTIFACT_REF_PREFIX.len();
        let end = at + 64;
        match s.get(at..end).and_then(|h| Sha256::new(h).ok()) {
            Some(hash) if s[end..].starts_with(ARTIFACT_REF_SUFFIX) => {
                found.push((from + i, end + ARTIFACT_REF_SUFFIX.len(), hash));
                from = end + ARTIFACT_REF_SUFFIX.len();
            }
            _ => from = at,
        }
    }
    found
}

fn each_string(v: &Value, f: &mut impl FnMut(&str)) {
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|x| each_string(x, f)),
        Value::Object(o) => o.values().for_each(|x| each_string(x, f)),
        _ => {}
    }
}

/// The distinct artifacts that string values in `args` reference, in order of first appearance. Object
/// keys are never references.
pub fn artifact_references(args: &Value) -> Vec<Sha256> {
    let mut refs: Vec<Sha256> = vec![];
    each_string(args, &mut |s| {
        for (_, _, h) in references_in(s) {
            if !refs.contains(&h) {
                refs.push(h);
            }
        }
    });
    refs
}

/// `args` with each reference replaced by its artifact's text, in one pass: text that comes in from an
/// artifact is never read for further references. A reference missing from `texts` is left as it is.
pub fn resolve_artifact_references(args: &Value, texts: &BTreeMap<Sha256, String>) -> Value {
    match args {
        Value::String(s) => {
            let mut out = String::with_capacity(s.len());
            let mut last = 0;
            for (start, end, h) in references_in(s) {
                if let Some(t) = texts.get(&h) {
                    out.push_str(&s[last..start]);
                    out.push_str(t);
                    last = end;
                }
            }
            out.push_str(&s[last..]);
            Value::String(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| resolve_artifact_references(x, texts)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), resolve_artifact_references(x, texts)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha256_hex;
    use serde_json::json;
    fn t(n: &str) -> ToolDescriptor {
        ToolDescriptor {
            name: ToolName::new(n).unwrap(),
            description: n.into(),
            input_schema: json!({"type":"object"}),
            effect: Some(EffectClass::Read),
            destination_params: None,
            account: None,
            output_trust: None,
        }
    }
    #[test]
    fn output_trust_defaults_untrusted_and_is_part_of_tool_identity() {
        let mut a = t("web.fetch");
        assert!(output_taints_session(&a));
        a.output_trust = Some(OutputTrust::Untrusted);
        assert!(output_taints_session(&a));
        let mut b = a.clone();
        b.output_trust = Some(OutputTrust::Trusted);
        assert!(!output_taints_session(&b));
        assert!(listed_schema(&b).get("outputTrust").is_none());
        let s = pin_surface(std::slice::from_ref(&a), 1).unwrap();
        assert!(visible_tools(&s, std::slice::from_ref(&b)).is_empty());
        assert_eq!(next_surface(&s, &[b]).version, 2);
    }
    #[test]
    fn equivalent_json_number_spellings_keep_tool_capabilities() {
        let mut a = t("files.read");
        a.input_schema = json!({"type":"object", "maximum": 1});
        let mut b = a.clone();
        b.input_schema = json!({"type":"object", "maximum": 1.0});
        assert_eq!(
            permitted_tools(&[a.clone(), b.clone()], None, &[]).unwrap().len(),
            1
        );
        let surface = pin_surface(&[a], 1).unwrap();
        assert_eq!(visible_tools(&surface, std::slice::from_ref(&b)).len(), 1);
        assert_eq!(next_surface(&surface, &[b]).version, 1);
    }
    #[test]
    fn sorted_independent_of_input_order() {
        let mut all = vec![
            t("mail.send"),
            t("chum.memory.search"),
            t("files.read"),
            t("files.write"),
            t("chum.task.update"),
        ];
        let a = permitted_tools(&all, None, &[]).unwrap();
        all.reverse();
        assert_eq!(a, permitted_tools(&all, None, &[]).unwrap());
        assert_eq!(
            a.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            [
                "chum.memory.search",
                "chum.task.update",
                "files.read",
                "files.write",
                "mail.send"
            ]
        );
    }
    #[test]
    fn deny_rules_use_declared_effect_and_unmanifested_is_irreversible() {
        let mut a = t("files.write");
        a.effect = Some(EffectClass::ExternalReversible);
        let mut b = t("web.fetch");
        b.effect = None;
        let rules = vec![
            DenyRule {
                tool: "files.*".into(),
                min_effect: Some(EffectClass::ExternalReversible),
            },
            DenyRule {
                tool: "mail.send".into(),
                min_effect: None,
            },
        ];
        let out = permitted_tools(&[a, t("files.read"), t("mail.send"), b.clone()], None, &rules).unwrap();
        assert_eq!(
            out.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["files.read", "web.fetch"]
        );
        assert!(
            permitted_tools(
                &[b],
                None,
                &[DenyRule {
                    tool: "web.*".into(),
                    min_effect: Some(EffectClass::ExternalIrreversible)
                }]
            )
            .unwrap()
            .is_empty()
        );
    }
    #[test]
    fn surface_hash_matches_context_fingerprint() {
        let s = pin_surface(&[t("files.read")], 1).unwrap();
        let input = crate::ContextInputs {
            session_kind: openchums_protocol::SessionKind::Task,
            instructions: crate::ContextInstructions {
                version: "1".into(),
                text: "x".into(),
            },
            tool_schemas: s
                .tools
                .iter()
                .map(|t| serde_json::from_value(listed_schema(t)).unwrap())
                .collect(),
            tools_listed_separately: false,
            identity: crate::ContextIdentity {
                chum_name: "Ada".into(),
                profile: String::new(),
                preferences: vec![],
                responsibilities: vec![],
            },
            policy: crate::ContextPolicy {
                allowed: vec![],
                requires_approval: vec![],
            },
            skills: vec![],
            skill_pins: vec![],
            task: None,
            pinned_skill: None,
            now: "2026-11-17".into(),
            memories: vec![],
            dialogue: vec![],
        };
        assert_eq!(
            crate::assemble_context(
                &input,
                crate::DEFAULT_CONTEXT_BUDGETS,
                &crate::APPROX_TOKEN_ESTIMATOR
            )
            .fingerprint
            .tool_schema_hash,
            s.schema_hash
        );
    }
    #[test]
    fn skill_tools_cannot_expand_enabled_and_runtime_remains() {
        let a = t("files.read");
        let b = t("chum.ask_user");
        let c = t("files.write");
        let got = permitted_tools(
            &[a.clone(), b.clone(), c],
            Some(&[a.name.clone(), ToolName::new("mail.send").unwrap()]),
            &[],
        )
        .unwrap();
        assert_eq!(got, vec![b, a]);
    }
    #[test]
    fn duplicate_identical_descriptors_collapse() {
        let a = t("files.read");
        assert_eq!(
            permitted_tools(&[a.clone(), a.clone()], None, &[]).unwrap(),
            vec![a]
        );
    }
    #[test]
    fn duplicate_different_descriptors_fail() {
        let a = t("files.read");
        let mut b = a.clone();
        b.description = "different".into();
        assert!(permitted_tools(&[a, b], None, &[]).is_err());
    }
    #[test]
    fn schemas_sorted_and_metadata_not_listed() {
        let a = t("files.read");
        let b = t("chum.ask_user");
        let s = pin_surface(&[a.clone(), b.clone()], 1).unwrap();
        assert_eq!(s.tools, vec![b, a]);
        assert_eq!(
            s.schema_hash,
            hash_canonical(&json!(s.tools.iter().map(listed_schema).collect::<Vec<_>>()))
        );
        assert!(listed_schema(&s.tools[0]).get("effect").is_none());
        assert!(pin_surface(&[], 0).is_err());
    }
    #[test]
    fn revocations_immediate_additions_wait() {
        let a = t("files.read");
        let b = t("files.write");
        let s = pin_surface(std::slice::from_ref(&a), 1).unwrap();
        assert_eq!(visible_tools(&s, &[a.clone(), b.clone()]), vec![a]);
        assert!(visible_tools(&s, &[b]).is_empty());
    }
    #[test]
    fn changed_tool_needs_new_version() {
        let a = t("files.read");
        let mut b = a.clone();
        b.description = "changed".into();
        let s = pin_surface(&[a], 1).unwrap();
        assert!(visible_tools(&s, std::slice::from_ref(&b)).is_empty());
        let d = diff_surface(&s, std::slice::from_ref(&b));
        assert_eq!(d.added, vec![b.name.clone()]);
        assert_eq!(d.removed, vec![b.name.clone()]);
        assert_eq!(next_surface(&s, &[b]).version, 2);
    }
    #[test]
    fn unchanged_surface_reuses_version_and_hash() {
        let a = t("files.read");
        let s = pin_surface(std::slice::from_ref(&a), 1).unwrap();
        assert_eq!(next_surface(&s, &[a]), s);
    }
    #[test]
    fn action_destination_projection_preserves_order_and_full_payload() {
        let mut a = t("mail.send");
        a.destination_params = Some(vec!["to".into(), "cc".into(), "skip".into(), "num".into()]);
        a.account = Some(AccountRef::new("acct:mail.work").unwrap());
        let args = json!({"to":["a","b"],"cc":"c","skip":null,"num":4,"body":"hello"});
        let c = action_content_of(&a, &args);
        assert_eq!(c.destination.as_deref(), Some("a,b,c,4"));
        assert_eq!(c.account, a.account);
        assert_eq!(c.payload, args);
    }
    #[test]
    fn namespace_and_empty_destinations() {
        assert_eq!(
            tool_namespace(&ToolName::new("chum.memory.search").unwrap()),
            "chum"
        );
        let a = t("files.read");
        assert!(action_content_of(&a, &json!({})).destination.is_none());
    }

    #[test]
    fn s_102j_artifact_references_resolve_once_in_string_values_only() {
        let a = sha256_hex("report");
        let b = sha256_hex("anomalies");
        let args = json!({
            "path": "/out/report.csv",
            "content": format!("{{{{artifact:{a}}}}}"),
            "body": format!("Hi,\n\n{{{{artifact:{a}}}}}\nAnomalies:\n{{{{artifact:{b}}}}}\nBye"),
            "list": [format!("{{{{artifact:{b}}}}}"), 3],
            format!("{{{{artifact:{a}}}}}"): "keys are not references",
            "near": format!("{{{{artifact:{}}}}} {{{{artifact:{a}}} {{{{artifact:XYZ}}}}", &a.as_str()[..63]),
        });
        assert_eq!(artifact_references(&args), [a.clone(), b.clone()]);
        // Text from an artifact is not read for references.
        let texts = BTreeMap::from([
            (a.clone(), format!("period,TOTAL\n{{{{artifact:{b}}}}}")),
            (b.clone(), "pallets: 2 more out".to_owned()),
        ]);
        let r = resolve_artifact_references(&args, &texts);
        assert_eq!(r["path"], "/out/report.csv");
        assert_eq!(r["content"], format!("period,TOTAL\n{{{{artifact:{b}}}}}"));
        assert_eq!(
            r["body"],
            format!("Hi,\n\nperiod,TOTAL\n{{{{artifact:{b}}}}}\nAnomalies:\npallets: 2 more out\nBye")
        );
        assert_eq!(r["list"], json!(["pallets: 2 more out", 3]));
        assert_eq!(r[format!("{{{{artifact:{a}}}}}")], "keys are not references");
        assert_eq!(r["near"], args["near"]);
        // A reference with no text stays as written.
        let only_a = BTreeMap::from([(a.clone(), "A".to_owned())]);
        assert_eq!(
            resolve_artifact_references(
                &json!(format!("{{{{artifact:{a}}}}}{{{{artifact:{b}}}}}")),
                &only_a
            ),
            json!(format!("A{{{{artifact:{b}}}}}"))
        );
        assert!(artifact_references(&json!({"n": 1, "s": "plain"})).is_empty());
    }
}
