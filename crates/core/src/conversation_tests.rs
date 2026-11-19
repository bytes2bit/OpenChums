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
    let p = task_resume_prompt(
        &[msg(1, "user", "the second"), msg(2, "user", "and hurry")],
        &[],
        &Default::default(),
    );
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

fn resume(topic: &[&str]) -> MessageIntent {
    MessageIntent::ResumeLesson {
        topic: topic.iter().map(|t| t.to_string()).collect(),
    }
}

#[test]
fn messages_are_classified_by_rules() {
    use MessageIntent::*;
    for (text, want) in [
        ("What are you working on?", StatusQuery),
        ("hey, what are you up to right now?", StatusQuery),
        ("Whats your status", StatusQuery),
        ("status", StatusQuery),
        (
            "What are you working on in the report? Use the March sheet.",
            Ordinary,
        ),
        ("By the way, what are you working on?", StatusQuery),
        ("Let's continue the report lesson", resume(&["report"])),
        (
            "lets get back to the quantity report lesson please!",
            resume(&["quantity", "report"]),
        ),
        ("Continue the lesson", resume(&[])),
        (
            "Anyway, let\u{2019}s resume learning the SAP export",
            resume(&["sap", "export"]),
        ),
        ("Continue with the report", Ordinary),
        ("Let's stop the lesson for now", PauseLesson),
        ("pause the lesson", PauseLesson),
        ("Let's take a break.", PauseLesson),
        ("Stop the lesson and send it", Ordinary),
        ("By the way, is it going to rain on Saturday?", TopicChange),
        ("Quick question: who signs the invoice?", TopicChange),
        ("btw", TopicChange),
        ("Unrelated \u{2014} book a table", TopicChange),
        ("Anywayward is not a word", Ordinary),
        ("The quantities in column C are wrong", Ordinary),
        ("Please learn this: column C holds quantities.", StartLesson),
        ("By the way, let me teach you the end-of-day report.", StartLesson),
        ("The file says 'learn this routine'.", Ordinary),
        ("Yes, please!", LessonOfferReply { accept: true }),
        ("No thanks.", LessonOfferReply { accept: false }),
        ("Yes?", Ordinary),
        ("Yes, please run the report for Friday.", Ordinary),
    ] {
        assert_eq!(classify_message(text), want, "{text}");
    }
}

fn ses(n: u32) -> SessionId {
    SessionId::new(format!("ses_{n:06}")).unwrap()
}

#[test]
fn a_resume_request_matches_the_lesson_it_names_or_asks() {
    let lessons = vec![
        (
            ses(1),
            "Let me teach you the quantity report. Column C holds quantities.".to_owned(),
        ),
        (ses(2), "Learn the SAP export for invoices".to_owned()),
    ];
    let t = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(match_lesson(&t(&["reports"]), &lessons), LessonMatch::One(ses(1)));
    assert_eq!(
        match_lesson(&t(&["sap", "invoice"]), &lessons),
        LessonMatch::One(ses(2))
    );
    assert_eq!(match_lesson(&t(&["cooking"]), &lessons), LessonMatch::None);
    assert_eq!(
        match_lesson(&t(&["report", "export"]), &lessons),
        LessonMatch::Ambiguous(vec![ses(1), ses(2)])
    );
    assert_eq!(
        match_lesson(&[], &lessons),
        LessonMatch::Ambiguous(vec![ses(1), ses(2)])
    );
    assert_eq!(match_lesson(&[], &lessons[..1]), LessonMatch::One(ses(1)));
    assert_eq!(match_lesson(&[], &[]), LessonMatch::None);
}

#[test]
fn the_status_answer_comes_from_runtime_state() {
    use crate::{Activity, ActivityKind};
    let a = |kind, title: &str, parked| Activity {
        kind,
        title: title.into(),
        task_id: None,
        session_id: None,
        blocked: None,
        parked,
    };
    let idle = ChumStatus {
        paused: false,
        activities: vec![],
        headline: ActivityKind::Available,
    };
    assert_eq!(status_answer(&idle), "I'm not working on anything right now.");
    let busy = ChumStatus {
        paused: false,
        activities: vec![
            a(ActivityKind::WaitingApproval, "Send the report", false),
            a(ActivityKind::Working, "Morning briefing", false),
            a(ActivityKind::Learning, "the quantity report", true),
        ],
        headline: ActivityKind::WaitingApproval,
    };
    let text = status_answer(&busy);
    assert!(
        text.contains("Waiting for your approval: \u{201c}Send the report\u{201d}."),
        "{text}"
    );
    assert!(
        text.contains("Working on: \u{201c}Morning briefing\u{201d}."),
        "{text}"
    );
    assert!(
        text.contains("Parked lessons: \u{201c}the quantity report\u{201d}"),
        "{text}"
    );
    assert!(!text.contains("not working"), "{text}");
    assert_eq!(lesson_title(Some("  Let me teach you  ")), "Let me teach you");
    assert_eq!(lesson_title(None), "learning session");
    assert_eq!(lesson_title(Some(&"x".repeat(70))).chars().count(), 61);
}

#[test]
fn d_16_scope_words_leave_ambiguous_and_conflicting_corrections_open() {
    for text in [
        "Only today, do X.",
        "Do X just this once.",
        "Only for today, do X.",
    ] {
        assert_eq!(correction_scope(text), Some(CorrectionScope::Once));
    }
    for text in [
        "From now on, use X.",
        "Always do X.",
        "Never use X.",
        "Correction: Always do X.",
    ] {
        assert_eq!(correction_scope(text), Some(CorrectionScope::Standing));
    }
    for text in ["Use X.", "Always use X only today.", "I opened it once."] {
        assert_eq!(correction_scope(text), None);
    }
}
