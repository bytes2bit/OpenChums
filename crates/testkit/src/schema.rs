//! A checker for the JSON Schema subset the protocol publishes (draft-07 as `schemars` writes it, with
//! references inlined by `cargo xtask gen`). Contract tests use it to hold live Client API traffic to the
//! published documents. An unknown keyword is an error, so the checker never silently ignores a rule.
use serde_json::Value;

const IGNORED: &[&str] = &[
    "$schema",
    "title",
    "description",
    "format",
    "default",
    "examples",
    "x-length-unit",
    "definitions",
];

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

fn type_matches(t: &str, v: &Value) -> bool {
    match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => {
            v.as_i64().is_some() || v.as_u64().is_some() || v.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        _ => false,
    }
}

/// Check `value` against `schema`; the error names the JSON pointer and the rule that failed.
pub fn check_schema(schema: &Value, value: &Value) -> Result<(), String> {
    check(schema, value, "")
}

fn check(schema: &Value, v: &Value, at: &str) -> Result<(), String> {
    let fail = |rule: &str| Err(format!("{}: {rule}", if at.is_empty() { "/" } else { at }));
    let s = match schema {
        Value::Bool(true) => return Ok(()),
        Value::Bool(false) => return fail("no value is allowed"),
        Value::Object(s) => s,
        _ => return fail("the schema is not an object"),
    };
    for (k, rule) in s {
        match k.as_str() {
            k if IGNORED.contains(&k) => {}
            "type" => {
                let ok = match rule {
                    Value::String(t) => type_matches(t, v),
                    Value::Array(ts) => ts.iter().any(|t| t.as_str().is_some_and(|t| type_matches(t, v))),
                    _ => false,
                };
                if !ok {
                    return fail(&format!("expected type {rule}"));
                }
            }
            "enum" => {
                if !rule.as_array().is_some_and(|e| e.contains(v)) {
                    return fail(&format!("not one of {rule}"));
                }
            }
            "const" => {
                if rule != v {
                    return fail(&format!("not {rule}"));
                }
            }
            "pattern" => {
                if let Some(text) = v.as_str() {
                    let re = regex::Regex::new(rule.as_str().unwrap_or("")).map_err(|e| e.to_string())?;
                    if !re.is_match(text) {
                        return fail(&format!("does not match {rule}"));
                    }
                }
            }
            "minLength" | "maxLength" => {
                if let Some(text) = v.as_str() {
                    let n = utf16_len(text) as u64;
                    let bound = rule.as_u64().unwrap_or(0);
                    if (k == "minLength" && n < bound) || (k == "maxLength" && n > bound) {
                        return fail(&format!("{k} {bound}"));
                    }
                }
            }
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                if let (Some(n), Some(b)) = (v.as_f64(), rule.as_f64()) {
                    let bad = match k.as_str() {
                        "minimum" => n < b,
                        "maximum" => n > b,
                        "exclusiveMinimum" => n <= b,
                        _ => n >= b,
                    };
                    if bad {
                        return fail(&format!("{k} {b}"));
                    }
                }
            }
            "minItems" | "maxItems" => {
                if let Some(a) = v.as_array() {
                    let b = rule.as_u64().unwrap_or(0) as usize;
                    if (k == "minItems" && a.len() < b) || (k == "maxItems" && a.len() > b) {
                        return fail(&format!("{k} {b}"));
                    }
                }
            }
            "uniqueItems" => {
                if let (Some(a), Some(true)) = (v.as_array(), rule.as_bool()) {
                    for (i, x) in a.iter().enumerate() {
                        if a[..i].contains(x) {
                            return fail("items are not unique");
                        }
                    }
                }
            }
            "items" => {
                if let Some(a) = v.as_array() {
                    for (i, item) in a.iter().enumerate() {
                        check(rule, item, &format!("{at}/{i}"))?;
                    }
                }
            }
            "required" => {
                if let Some(o) = v.as_object() {
                    for name in rule.as_array().into_iter().flatten().filter_map(Value::as_str) {
                        if !o.contains_key(name) {
                            return fail(&format!("missing required member {name}"));
                        }
                    }
                }
            }
            "properties" => {
                if let Some(o) = v.as_object() {
                    for (name, sub) in rule.as_object().into_iter().flatten() {
                        if let Some(x) = o.get(name) {
                            check(sub, x, &format!("{at}/{name}"))?;
                        }
                    }
                }
            }
            "additionalProperties" => {
                if let Some(o) = v.as_object() {
                    let known = s.get("properties").and_then(Value::as_object);
                    for (name, x) in o {
                        if known.is_some_and(|p| p.contains_key(name)) {
                            continue;
                        }
                        check(rule, x, &format!("{at}/{name}"))
                            .map_err(|e| format!("{e} (member {name} is not in the schema)"))?;
                    }
                }
            }
            "propertyNames" => {
                if let Some(o) = v.as_object() {
                    for name in o.keys() {
                        check(rule, &Value::String(name.clone()), &format!("{at}/{name}"))?;
                    }
                }
            }
            "anyOf" | "oneOf" => {
                let alts = rule.as_array().cloned().unwrap_or_default();
                let passing = alts.iter().filter(|a| check(a, v, at).is_ok()).count();
                if passing == 0 || (k == "oneOf" && passing > 1) {
                    return fail(&format!("{k}: {passing} alternatives match"));
                }
            }
            "allOf" => {
                for a in rule.as_array().into_iter().flatten() {
                    check(a, v, at)?;
                }
            }
            "not" => {
                if check(rule, v, at).is_ok() {
                    return fail(&format!("matches the excluded schema {rule}"));
                }
            }
            other => return Err(format!("{at}: the checker does not know the keyword {other}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn the_checker_enforces_each_rule_it_knows_and_refuses_unknown_keywords() {
        let s = json!({"type": "object", "required": ["a"], "additionalProperties": false,
            "properties": {"a": {"type": "string", "pattern": "^x", "maxLength": 3},
                "b": {"type": ["integer", "null"], "minimum": 1},
                "c": {"type": "array", "items": {"enum": ["p", "q"]}},
                "d": {"anyOf": [{"type": "string"}, {"type": "boolean"}]},
                "e": {"type": "string", "not": {"pattern": "[aA]stra"}}}});
        assert!(
            check_schema(
                &s,
                &json!({"a": "xy", "b": 2, "c": ["p"], "d": true, "e": "luna"})
            )
            .is_ok()
        );
        for bad in [
            json!({}),
            json!({"a": "yx"}),
            json!({"a": "xyzw"}),
            json!({"a": "x", "b": 0}),
            json!({"a": "x", "b": 1.5}),
            json!({"a": "x", "c": ["r"]}),
            json!({"a": "x", "d": 1}),
            json!({"a": "x", "e": "gpt-astra"}),
            json!({"a": "x", "z": 1}),
        ] {
            assert!(check_schema(&s, &bad).is_err(), "{bad}");
        }
        assert!(check_schema(&json!({"type": "string", "contains": {}}), &json!("x")).is_err());
    }
}
