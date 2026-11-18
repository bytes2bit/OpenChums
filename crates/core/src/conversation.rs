//! Conversation rules (SPEC §7.3): which stored user messages a session has not answered yet, and the
//! prompt that hands them over. Plain code (INV-15).
use crate::TASK_CONTINUE_PROMPT;
use openchums_protocol::*;

/// The marker stored after delivered user messages when the turn produced no text of its own, so they are
/// never delivered twice.
pub const ANSWER_DELIVERED_NOTE: &str = "The user's message was delivered to this session.";

/// The text of a message as a session reads it; a stored reference is named, not inlined (§7.4).
pub fn message_text(m: &Message) -> String {
    match &m.content {
        MessageContent::Text { text } => text.to_string(),
        MessageContent::Ref { reference } => format!("[attachment {reference}]"),
    }
}

/// The user messages a session has not answered: those after its last message from anyone else, in order.
pub fn pending_user_messages(messages: &[Message]) -> Vec<Message> {
    let mut sorted: Vec<&Message> = messages.iter().collect();
    sorted.sort_by_key(|m| m.seq.get());
    let start = sorted
        .iter()
        .rposition(|m| m.role != MessageRole::User)
        .map_or(0, |i| i + 1);
    sorted[start..].iter().map(|m| (*m).clone()).collect()
}

/// The prompt that continues a task with the user's answer to its question (§6.1 `waiting_input`).
pub fn answered_task_prompt(pending: &[Message]) -> String {
    let answer: Vec<String> = pending.iter().map(message_text).collect();
    format!(
        "{TASK_CONTINUE_PROMPT}\n\nThe user answered your question:\n{}",
        answer.join("\n")
    )
}

/// Cut text to what a stored message holds (32,000 UTF-16 code units).
pub fn message_body(text: &str) -> Text<0, 32000> {
    let mut n = 0;
    let cut: String = text
        .chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= 32000
        })
        .collect();
    Text::new(cut).expect("bounded message text")
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
