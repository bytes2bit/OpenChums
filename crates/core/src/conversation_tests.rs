use super::*;
use serde_json::json;

fn msg(seq: u64, role: &str, text: &str) -> Message {
    serde_json::from_value(
        json!({"id": format!("msg_{seq:06}"), "chumId": "chum_000001", "seq": seq,
        "sessionId": "ses_000001", "role": role, "content": {"text": text}, "createdAt": 1}),
    )
    .unwrap()
}

#[test]
fn pending_user_messages_are_those_after_the_last_reply() {
    let all = vec![
        msg(1, "user", "hi"),
        msg(2, "chum", "Which sheet?"),
        msg(4, "user", "the second"),
        msg(3, "user", "hm"),
    ];
    let texts: Vec<String> = pending_user_messages(&all).iter().map(message_text).collect();
    assert_eq!(texts, ["hm", "the second"]);
    assert!(pending_user_messages(&[msg(1, "user", "a"), msg(2, "system", "x")]).is_empty());
    assert_eq!(pending_user_messages(&[msg(1, "user", "a")]).len(), 1);
    assert!(pending_user_messages(&[]).is_empty());
}

#[test]
fn the_answer_prompt_carries_every_pending_message() {
    let p = answered_task_prompt(&[msg(1, "user", "the second"), msg(2, "user", "and hurry")]);
    assert!(p.starts_with(TASK_CONTINUE_PROMPT));
    assert!(p.ends_with("the second\nand hurry"));
}

#[test]
fn message_bodies_are_cut_to_the_stored_limit() {
    assert_eq!(
        message_body(&"é".repeat(40000)).to_string().chars().count(),
        32000
    );
    assert_eq!(message_body("short").to_string(), "short");
}
