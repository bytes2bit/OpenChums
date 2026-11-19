//! Conversation rules (SPEC §7.3, ADR-0028): what a user message asks for, which parked lesson it names,
//! the status answer read from the store, which stored user messages a session has not answered yet, and
//! the prompt that hands them over. Only ambiguous teaching candidates need model inference.
use crate::{ActivityKind, ChumStatus, TASK_CONTINUE_PROMPT};
use openchums_protocol::*;

/// What a user message asks the runtime for, decided by rules alone (§7.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageIntent {
    /// "What are you working on?": answered from the store, with no model call.
    StatusQuery,
    /// "Let's continue the report lesson": resume a parked learning session. The topic words, if any.
    ResumeLesson { topic: Vec<String> },
    /// "Let's stop the lesson": park the learning session in the foreground.
    PauseLesson,
    /// "By the way, …": an explicit change of subject.
    TopicChange,
    /// "Let me teach you …": start a learning session.
    StartLesson,
    /// "Yes" or "no": resolves a live lesson offer, otherwise goes to the foreground session.
    LessonOfferReply { accept: bool },
    /// Everything else goes to the foreground session.
    Ordinary,
}

/// Openers that announce a change of subject.
pub const TOPIC_CHANGE_MARKERS: &[&str] = &[
    "by the way",
    "btw",
    "unrelated",
    "on another note",
    "on a different note",
    "different topic",
    "change of topic",
    "changing the subject",
    "change the subject",
    "new topic",
    "something else",
    "quick question",
    "different question",
    "side question",
    "anyway",
    "anyways",
    "switching topics",
    "switching gears",
    "off topic",
    "off-topic",
];

const STATUS_QUESTIONS: &[&str] = &[
    "what are you working on",
    "what are you doing",
    "what are you up to",
    "what are you busy with",
    "what's your status",
    "what is your status",
    "status",
    "are you busy",
    "what's going on",
    "what is going on",
    "what's happening",
    "what is happening",
    "what's on your plate",
    "what is on your plate",
    "what's pending",
    "what is pending",
    "what do you need from me",
    "is anything waiting for me",
    "anything waiting for me",
];
const FILLER_OPENERS: &[&str] = &["hey", "hi", "so", "ok", "okay", "and", "chum"];
const TIME_TAILS: &[&str] = &["right now", "now", "today", "at the moment"];
const LESSON_WORDS: &[&str] = &["lesson", "lessons", "learning", "teaching", "training"];
const RESUME_OPENERS: &[&str] = &[
    "let's continue",
    "let us continue",
    "continue",
    "let's resume",
    "resume",
    "let's get back to",
    "let's go back to",
    "go back to",
    "get back to",
    "back to",
];
const PAUSE_VERBS: &[&str] = &["stop", "pause", "park", "end"];
const PAUSE_PHRASES: &[&str] = &[
    "let's take a break",
    "take a break",
    "enough for now",
    "enough for today",
    "that's enough for now",
    "that's enough for today",
];
const TOPIC_STOP_WORDS: &[&str] = &[
    "the", "a", "an", "our", "my", "that", "this", "with", "on", "about", "of", "for", "please", "again",
    "where", "we", "left", "off", "it", "to", "now", "lesson", "lessons", "learning", "teaching", "training",
    "session",
];

/// Lower-case, straight apostrophes, single spaces, no closing punctuation.
fn normalize(text: &str) -> String {
    let lower = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let joined = lower
        .split_whitespace()
        .map(|w| match w {
            "lets" => "let's",
            "whats" => "what's",
            "thats" => "that's",
            w => w,
        })
        .collect::<Vec<_>>()
        .join(" ");
    joined
        .trim_end_matches(['?', '!', '.', ',', ';', ':', ' '])
        .to_owned()
}

/// `text` without `prefix` when the prefix is a whole word (or words) at its start.
fn strip_word_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(prefix)?;
    if rest.is_empty() {
        return Some(rest);
    }
    const SEPARATORS: [char; 9] = [' ', ',', ':', ';', '-', '.', '!', '?', '\u{2014}'];
    let first = rest.chars().next()?;
    SEPARATORS
        .contains(&first)
        .then(|| rest.trim_start_matches(SEPARATORS))
}

/// Words of `text`: lower-case letters and digits.
pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_status(n: &str) -> bool {
    let mut q = n.trim();
    loop {
        let before = q;
        for f in FILLER_OPENERS {
            if let Some(rest) = strip_word_prefix(q, f) {
                q = rest;
            }
        }
        for t in TIME_TAILS {
            if let Some(rest) = q.strip_suffix(t)
                && (rest.is_empty() || rest.ends_with(' '))
            {
                q = rest.trim_end();
            }
        }
        if q == before {
            break;
        }
    }
    STATUS_QUESTIONS.contains(&q)
}

fn is_pause(n: &str) -> bool {
    if PAUSE_PHRASES.contains(&n) {
        return true;
    }
    let q = strip_word_prefix(n, "let's").unwrap_or(n);
    let Some((verb, rest)) = q.split_once(' ') else {
        return false;
    };
    if !PAUSE_VERBS.contains(&verb) {
        return false;
    }
    let mut ws: Vec<&str> = rest.split(' ').collect();
    if ws.first().is_some_and(|w| ["the", "this", "our"].contains(w)) {
        ws.remove(0);
    }
    let Some(head) = ws.first() else {
        return false;
    };
    LESSON_WORDS.contains(head)
        && ["", "for now", "for today", "here", "there"].contains(&ws[1..].join(" ").as_str())
}

fn resume_topic(n: &str) -> Option<Vec<String>> {
    let rest = RESUME_OPENERS.iter().find_map(|o| strip_word_prefix(n, o))?;
    let ws = words(rest);
    if !ws.iter().any(|w| LESSON_WORDS.contains(&w.as_str())) {
        return None;
    }
    Some(
        ws.into_iter()
            .filter(|w| !TOPIC_STOP_WORDS.contains(&w.as_str()))
            .collect(),
    )
}

fn classify_plain(n: &str) -> MessageIntent {
    if is_status(n) {
        MessageIntent::StatusQuery
    } else if is_pause(n) {
        MessageIntent::PauseLesson
    } else if let Some(topic) = resume_topic(n) {
        MessageIntent::ResumeLesson { topic }
    } else if [
        "learn this",
        "learn how i",
        "let me teach you",
        "i want to teach you",
        "i'd like to teach you",
        "start a learning session",
    ]
    .iter()
    .any(|opener| strip_word_prefix(strip_word_prefix(n, "please").unwrap_or(n), opener).is_some())
    {
        MessageIntent::StartLesson
    } else {
        MessageIntent::Ordinary
    }
}

/// Classify a user message by rules (§7.3). A change-of-subject opener followed by a status question,
/// or a lesson command is that request, not a topic change. An offer reply must stand on its own.
pub fn classify_message(text: &str) -> MessageIntent {
    let n = normalize(text);
    if !text.trim_end().ends_with('?') {
        match n.as_str() {
            "yes" | "yes please" | "yes, please" | "yes, learn it" => {
                return MessageIntent::LessonOfferReply { accept: true };
            }
            "no" | "no thanks" | "no, thanks" => {
                return MessageIntent::LessonOfferReply { accept: false };
            }
            _ => {}
        }
    }
    for m in TOPIC_CHANGE_MARKERS {
        if let Some(rest) = strip_word_prefix(&n, m) {
            return match classify_plain(rest) {
                MessageIntent::Ordinary => MessageIntent::TopicChange,
                other => other,
            };
        }
    }
    classify_plain(&n)
}

pub const LESSON_OFFER: &str = "Should I learn this as a routine?";
pub const LESSON_SOURCE_PREFIX: &str = "You agreed to teach the routine described in this earlier message:\n";

/// Limit the fallback to short, unresolved messages with signs of a demonstration.
pub fn lesson_candidate(text: &str) -> bool {
    if text.len() > 2_000 || classify_message(text) != MessageIntent::Ordinary {
        return false;
    }
    let n = normalize(text);
    [
        "here's how",
        "here is how",
        "this is how",
        "i can show you",
        "we always",
        "i always",
        "our routine is",
        "my routine is",
        "our workflow is",
        "my workflow is",
    ]
    .iter()
    .any(|phrase| n.contains(phrase))
}

/// Which parked lesson a resume request names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LessonMatch {
    One(SessionId),
    None,
    Ambiguous(Vec<SessionId>),
}

fn word_matches(topic: &str, word: &str) -> bool {
    topic == word || word.strip_suffix('s') == Some(topic) || topic.strip_suffix('s') == Some(word)
}

/// Match the topic words against each parked lesson's text (its messages and handoff goal). With no topic
/// words, the only parked lesson matches. The best unique score wins; a tie is ambiguous and no overlap
/// matches nothing, so the runtime asks rather than guesses.
pub fn match_lesson(topic: &[String], lessons: &[(SessionId, String)]) -> LessonMatch {
    if topic.is_empty() {
        return match lessons {
            [] => LessonMatch::None,
            [(id, _)] => LessonMatch::One(id.clone()),
            many => LessonMatch::Ambiguous(many.iter().map(|(id, _)| id.clone()).collect()),
        };
    }
    let scored: Vec<(usize, &SessionId)> = lessons
        .iter()
        .map(|(id, text)| {
            let ws = words(text);
            let score = topic
                .iter()
                .filter(|t| ws.iter().any(|w| word_matches(t, w)))
                .count();
            (score, id)
        })
        .collect();
    let best = scored.iter().map(|(s, _)| *s).max().unwrap_or(0);
    if best == 0 {
        return LessonMatch::None;
    }
    let top: Vec<SessionId> = scored
        .iter()
        .filter(|(s, _)| *s == best)
        .map(|(_, id)| (*id).clone())
        .collect();
    match top.as_slice() {
        [one] => LessonMatch::One(one.clone()),
        _ => LessonMatch::Ambiguous(top),
    }
}

/// A short title for a lesson: its first user message, cut to 60 characters.
pub fn lesson_title(first_message: Option<&str>) -> String {
    let text = first_message.map(str::trim).unwrap_or("");
    if text.is_empty() {
        return "learning session".into();
    }
    let cut: String = text.chars().take(60).collect();
    if cut.len() < text.len() {
        format!("{cut}…")
    } else {
        cut
    }
}

fn list(titles: &[&str]) -> String {
    titles
        .iter()
        .map(|t| format!("\u{201c}{t}\u{201d}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The answer to a status question, from runtime state only (§7.3, §12.3, INV-14).
pub fn status_answer(status: &ChumStatus) -> String {
    let mut lines = vec![];
    if status.paused {
        lines.push("I'm paused, so I won't start any work until you resume me.".to_owned());
    }
    let of = |kind: ActivityKind, parked: bool| -> Vec<&str> {
        status
            .activities
            .iter()
            .filter(|a| a.kind == kind && a.parked == parked)
            .map(|a| a.title.as_str())
            .collect()
    };
    let approvals = of(ActivityKind::WaitingApproval, false);
    if !approvals.is_empty() {
        lines.push(format!("Waiting for your approval: {}.", list(&approvals)));
    }
    let questions = of(ActivityKind::WaitingInput, false);
    if !questions.is_empty() {
        lines.push(format!("Waiting for your answer: {}.", list(&questions)));
    }
    for a in status
        .activities
        .iter()
        .filter(|a| a.kind == ActivityKind::Blocked)
    {
        let why = a
            .blocked
            .as_ref()
            .map(|b| b.message.to_string())
            .unwrap_or_default();
        lines.push(format!("Blocked: \u{201c}{}\u{201d} ({why}).", a.title));
    }
    let learning = of(ActivityKind::Learning, false);
    if !learning.is_empty() {
        lines.push(format!("Learning with you: {}.", list(&learning)));
    }
    let working = of(ActivityKind::Working, false);
    if !working.is_empty() {
        lines.push(format!("Working on: {}.", list(&working)));
    }
    let parked = of(ActivityKind::Learning, true);
    if !parked.is_empty() {
        lines.push(format!(
            "Parked lessons: {}. Say \u{201c}let's continue the … lesson\u{201d} to pick one up.",
            list(&parked)
        ));
    }
    if lines.is_empty() || (status.paused && lines.len() == 1) {
        lines.push("I'm not working on anything right now.".into());
    }
    lines.join("\n")
}

/// The reply when a resume request names no parked lesson, or several.
pub fn lesson_choice_answer(titles: &[&str]) -> String {
    match titles {
        [] => "There is no parked lesson to continue.".into(),
        _ => format!("Which lesson should we continue? Parked: {}.", list(titles)),
    }
}

/// The reply after a lesson is parked at the user's request.
pub fn lesson_parked_answer(title: &str) -> String {
    format!(
        "I've parked the lesson \u{201c}{title}\u{201d}. Say \u{201c}let's continue the … lesson\u{201d} when you want to pick it up."
    )
}

/// D-16 scope words, with word boundaries. Conflicting signals leave the scope unclear.
pub fn correction_scope(text: &str) -> Option<CorrectionScope> {
    let normalized = normalize(text);
    let words: Vec<&str> = normalized
        .strip_prefix("correction:")
        .unwrap_or(&normalized)
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|part| !part.is_empty())
        .collect();
    let contains = |phrase: &[&str]| words.windows(phrase.len()).any(|group| group == phrase);
    let once = [
        &["only", "today"][..],
        &["only", "for", "today"],
        &["just", "this", "once"],
        &["this", "time", "only"],
        &["this", "task", "only"],
    ]
    .iter()
    .any(|phrase| contains(phrase));
    let standing = contains(&["from", "now", "on"])
        || words.first().is_some_and(|w| matches!(*w, "always" | "never"))
        || words
            .get(..2)
            .is_some_and(|w| matches!(w, ["please", "always" | "never"]));
    match (once, standing) {
        (true, false) => Some(CorrectionScope::Once),
        (false, true) => Some(CorrectionScope::Standing),
        _ => None,
    }
}

/// The prompt that delivers a session's unanswered user messages in a conversation or learning turn.
pub fn conversation_prompt(pending: &[Message]) -> String {
    pending.iter().map(message_text).collect::<Vec<_>>().join("\n\n")
}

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

/// The prompt that continues a task: the user's answers to its question (§6.1 `waiting_input`) and what
/// became of its actions (§10.6) with their connectors' results, after the continue prompt.
pub fn task_resume_prompt(
    pending: &[Message],
    actions: &[Action],
    results: &std::collections::BTreeMap<Sha256, String>,
) -> String {
    let mut prompt = TASK_CONTINUE_PROMPT.to_owned();
    if !pending.is_empty() {
        let answer: Vec<String> = pending.iter().map(message_text).collect();
        prompt += &format!("\n\nThe user answered your question:\n{}", answer.join("\n"));
    }
    if let Some(note) = crate::decided_actions_note(actions, results) {
        prompt += &format!("\n\n{note}");
    }
    prompt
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
