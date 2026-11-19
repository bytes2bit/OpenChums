//! Attended skill tasks keep the user's own words (S-102b, §14.1, ADR-0055): the task a conversation
//! turn starts carries the exact messages that turn answered, whatever the Chum's summary left out, and
//! a message that arrives while the turn runs stays with the conversation.
mod common;
use common::*;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::{load_skill_package, repository_skills_dir};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const SKILL: &str = "example-quantity-report";
const ASKED: &str = "Let's do the daily quantity report for 2026-11-17. The movements CSV is at \
/srv/inbox/movements-2026-11-17.csv. Save the report to /srv/reports/quantity-2026-11-17.csv and \
email it to boss@example.test.";
const LATER: &str = "Also, the 2026-11-18 file is at /srv/inbox/movements-2026-11-18.csv.";

/// Every turn the engine saw: (kind, turn text).
type Seen = Arc<Mutex<Vec<(SessionKind, String)>>>;

fn call(tool: &str, args: serde_json::Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1000 {
        if let Some(v) = f() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn s_102b_a_task_carries_the_users_exact_words_and_not_a_message_sent_during_the_turn() {
    let seen: Seen = Arc::default();
    let s = seen.clone();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s.lock().unwrap().push((ctx.spec.kind, input.text.clone()));
            match ctx.spec.kind {
                // The first turn is slow, so the user's next message arrives while it runs. Its summary
                // leaves out the path, the day and the recipient.
                SessionKind::Conversation if input.text.contains(ASKED) => vec![
                    FakeStep::Wait(400),
                    call(
                        "chum.task.start",
                        json!({"skill": SKILL, "title": "Daily quantity report",
                            "request": "Prepare the daily quantity report and send it."}),
                    ),
                    FakeStep::Say("I've started the report as a task.".into()),
                ],
                SessionKind::Conversation => vec![FakeStep::Say("Noted.".into())],
                _ => vec![
                    call(
                        "chum.task.update",
                        json!({"status": "succeeded", "summary": "Read the brief."}),
                    ),
                    FakeStep::Say("Done.".into()),
                ],
            }
        }),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    });
    let l = local_daemon(move |o| o.engine = Some(Arc::new(engine))).await;
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("en-GB").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    let (meta, files) = load_skill_package(&repository_skills_dir().join(SKILL));
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": SKILL, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": l.clock.now()}))
    .unwrap();
    l.daemon.repos.skills.put(&skill, &files).unwrap();

    let send = |text: &'static str| {
        let c = &c;
        let chum = chum.clone();
        async move {
            c.call::<ConversationSend>(ConversationSendParams {
                chum_id: chum,
                text: Text::new(text).unwrap(),
                task_id: None,
            })
            .await
            .unwrap()
        }
    };
    send(ASKED).await;
    // The first turn has begun before the second message is stored.
    until("the first turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .any(|(k, t)| *k == SessionKind::Conversation && t.contains(ASKED))
            .then_some(())
    })
    .await;
    send(LATER).await;

    let repos = l.daemon.repos.clone();
    let task = until("the task to finish", || {
        repos
            .tasks
            .list_by_state(&[TaskState::Succeeded], Some(&chum))
            .unwrap()
            .into_iter()
            .next()
    })
    .await;
    // The task carries the first message verbatim, attributed to it, and nothing from the later one.
    let messages = repos.messages.list_by_chum(&chum, None, None).unwrap();
    let asked = messages
        .iter()
        .find(|m| m.role == MessageRole::User && message_text(m) == ASKED)
        .unwrap();
    assert_eq!(
        task_user_words(&task),
        [TaskUserWords {
            message_id: asked.id.to_string(),
            text: ASKED.into()
        }]
    );
    assert_eq!(
        task_request(&task),
        Some("Prepare the daily quantity report and send it.")
    );
    // The task session's brief has the exact path, day and recipient, and not the later message.
    let brief = until("the task's first turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .find(|(k, _)| *k == SessionKind::Task)
            .map(|(_, t)| t.clone())
    })
    .await;
    for exact in [
        "/srv/inbox/movements-2026-11-17.csv",
        "2026-11-17",
        "/srv/reports/quantity-2026-11-17.csv",
        "boss@example.test",
        asked.id.as_str(),
    ] {
        assert!(brief.contains(exact), "{exact} missing from:\n{brief}");
    }
    assert!(!brief.contains(LATER), "{brief}");
    // The later message reached the conversation in a turn of its own.
    until("the later message's turn", || {
        seen.lock()
            .unwrap()
            .iter()
            .any(|(k, t)| *k == SessionKind::Conversation && t.contains(LATER) && !t.contains(ASKED))
            .then_some(())
    })
    .await;
    c.close().await;
    l.stop().await;
}
