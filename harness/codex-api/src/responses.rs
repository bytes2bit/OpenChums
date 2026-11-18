//! Extracted from codex-api/src/sse/responses.rs at the pin in docs/upstream.
//! OpenChums retains reported counters individually and exposes only gateway function calls.
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, PartialEq, Deserialize)]
pub struct ResponseCompleted {
    pub id: String,
    pub usage: Option<ResponseCompletedUsage>,
    pub end_turn: Option<bool>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ResponseCompletedUsage {
    pub input_tokens: Option<u64>,
    pub input_tokens_details: Option<ResponseCompletedInputTokensDetails>,
    pub output_tokens: Option<u64>,
    pub output_tokens_details: Option<ResponseCompletedOutputTokensDetails>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ResponseCompletedInputTokensDetails {
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ResponseCompletedOutputTokensDetails {
    pub reasoning_tokens: Option<u64>,
}

/// One JSON data field from the Responses stream. Parsing the full value validates UTF-8
/// and escaped Unicode even for provider fields that OpenChums does not consume.
pub struct ResponsesStreamEvent {
    value: Value,
}

#[derive(Debug, PartialEq)]
pub enum ResponseEvent {
    TextDelta(String),
    /// A completed assistant message or reasoning item, as the provider sent it.
    OutputItem(Value),
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    Completed(ResponseCompleted),
    Interrupted(ResponseCompleted),
    Incomplete(ResponseCompleted),
    Failed {
        code: Option<String>,
        resets_at: Option<u64>,
    },
    RateLimits(crate::RateLimitSnapshot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidResponse;

impl ResponsesStreamEvent {
    pub fn parse(bytes: &[u8]) -> Result<Self, InvalidResponse> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| InvalidResponse)?;
        value.get("type").and_then(Value::as_str).ok_or(InvalidResponse)?;
        Ok(Self { value })
    }

    pub fn response_model(&self) -> Option<&str> {
        self.value
            .pointer("/response/headers")
            .and_then(header_openai_model_value)
            .or_else(|| self.value.get("headers").and_then(header_openai_model_value))
    }

    pub fn into_event(mut self) -> Result<Option<ResponseEvent>, InvalidResponse> {
        let value = &mut self.value;
        let kind = value["type"].as_str().ok_or(InvalidResponse)?;
        let event = match kind {
            "response.output_text.delta" => ResponseEvent::TextDelta(required(value, "delta")?),
            "response.output_item.done" => {
                let item = &mut value["item"];
                match item["type"].as_str().ok_or(InvalidResponse)? {
                    "function_call" => ResponseEvent::FunctionCall {
                        call_id: required(item, "call_id")?,
                        name: required(item, "name")?,
                        arguments: required(item, "arguments")?,
                    },
                    // Kept for replay within the turn; their text was streamed separately.
                    "message" | "reasoning" => ResponseEvent::OutputItem(item.take()),
                    // Hosted and local tool items are never dispatched.
                    _ => return Ok(None),
                }
            }
            "response.completed" | "response.incomplete" => {
                let incomplete = kind == "response.incomplete";
                let interrupted = value
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    == Some("interrupted");
                let completed =
                    serde_json::from_value(value["response"].take()).map_err(|_| InvalidResponse)?;
                if incomplete && interrupted {
                    ResponseEvent::Interrupted(completed)
                } else if incomplete {
                    ResponseEvent::Incomplete(completed)
                } else {
                    ResponseEvent::Completed(completed)
                }
            }
            "error" | "response.failed" => {
                let error = if kind == "error" {
                    &value["error"]
                } else {
                    &value["response"]["error"]
                };
                ResponseEvent::Failed {
                    code: error["code"]
                        .as_str()
                        .or_else(|| error["type"].as_str())
                        .map(str::to_owned),
                    resets_at: error["resets_at"].as_u64(),
                }
            }
            "codex.rate_limits" => ResponseEvent::RateLimits(
                crate::rate_limits::parse_rate_limit_value(value.take()).ok_or(InvalidResponse)?,
            ),
            _ => return Ok(None),
        };
        Ok(Some(event))
    }
}

fn required(value: &Value, field: &str) -> Result<String, InvalidResponse> {
    Ok(value[field].as_str().ok_or(InvalidResponse)?.to_owned())
}

fn header_openai_model_value(value: &Value) -> Option<&str> {
    value.as_object()?.iter().find_map(|(name, value)| {
        if name.eq_ignore_ascii_case("openai-model") || name.eq_ignore_ascii_case("x-openai-model") {
            value.as_str().or_else(|| value.as_array()?.first()?.as_str())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(value: Value) -> Result<Option<ResponseEvent>, InvalidResponse> {
        ResponsesStreamEvent::parse(&serde_json::to_vec(&value).unwrap())?.into_event()
    }

    #[test]
    fn sc_31_completed_usage_preserves_absence_and_reported_zero() {
        let usage = json!({"input_tokens":12,"input_tokens_details":{"cache_write_tokens":0},"output_tokens_details":{}});
        let Some(ResponseEvent::Completed(response)) =
            decode(json!({"type":"response.completed","response":{"id":"resp-1","usage":usage}})).unwrap()
        else {
            panic!()
        };
        let usage = response.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.output_tokens_details.unwrap().reasoning_tokens, None);
        let details = usage.input_tokens_details.unwrap();
        assert_eq!(details.cache_write_tokens, Some(0));
        assert_eq!(details.cached_tokens, None);
        assert!(
            decode(json!({"type":"response.completed","response":{"id":"r","usage":{"output_tokens":-1}}}))
                .is_err()
        );
    }

    #[test]
    fn inv_18_model_reads_provider_headers_in_precedence_order() {
        let mut value = json!({"type":"response.created","response":{"model":"ignored","headers":{"X-OpenAI-Model":["nested"]}},"headers":{"openai-model":"top"}});
        for expected in [Some("nested"), Some("top"), None] {
            let event = ResponsesStreamEvent::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(event.response_model(), expected);
            if value["response"].get("headers").is_some() {
                value["response"].as_object_mut().unwrap().remove("headers");
            } else {
                value.as_object_mut().unwrap().remove("headers");
            }
        }
    }

    #[test]
    fn inv_01_only_completed_function_calls_reach_dispatch() {
        let mut value = json!({"type":"response.output_item.added","item":{"type":"function_call","name":"chum_status","call_id":"call-1","arguments":"{}"}});
        assert_eq!(decode(value.clone()).unwrap(), None);
        value["type"] = json!("response.output_item.done");
        assert_eq!(
            decode(value.clone()).unwrap(),
            Some(ResponseEvent::FunctionCall {
                call_id: "call-1".into(),
                name: "chum_status".into(),
                arguments: "{}".into()
            })
        );
        value["item"]["type"] = json!("reasoning");
        assert!(matches!(
            decode(value.clone()).unwrap(),
            Some(ResponseEvent::OutputItem(_))
        ));
        for kind in [
            "local_shell_call",
            "custom_tool_call",
            "web_search_call",
            "mcp_call",
        ] {
            value["item"]["type"] = json!(kind);
            assert_eq!(decode(value.clone()).unwrap(), None);
        }
    }

    #[test]
    fn sc_31_terminal_failures_keep_reset_time_and_interrupts_stay_distinct() {
        assert_eq!(decode(json!({"type":"response.failed","response":{"error":{"type":"usage_limit_reached","resets_at":4321,"message":"untrusted"}}})).unwrap(),Some(ResponseEvent::Failed{code:Some("usage_limit_reached".into()),resets_at:Some(4321)}));
        let mut value = json!({"type":"response.incomplete","response":{"id":"r","incomplete_details":{"reason":"interrupted"}}});
        assert!(matches!(
            decode(value.clone()),
            Ok(Some(ResponseEvent::Interrupted(_)))
        ));
        value["response"]["incomplete_details"]["reason"] = json!("content_filter");
        assert!(matches!(decode(value), Ok(Some(ResponseEvent::Incomplete(_)))));
    }

    #[test]
    fn stream_decodes_text_and_quota_and_rejects_malformed_unicode_anywhere() {
        assert_eq!(
            decode(json!({"type":"response.output_text.delta","delta":"hello"})).unwrap(),
            Some(ResponseEvent::TextDelta("hello".into()))
        );
        assert!(matches!(
            decode(json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":1}}})),
            Ok(Some(ResponseEvent::RateLimits(_)))
        ));
        assert!(ResponsesStreamEvent::parse(br#"{"type":"response.metadata","unused":"\ud800"}"#).is_err());
    }
}
