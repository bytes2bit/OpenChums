//! Memory in the live loop (SPEC §8, S-091, INV-11): a session proposes a record through the real gateway,
//! the runtime validates, labels and supersedes it, and a later, unrelated session starts with the active
//! record retrieved into its context packet.
mod common;
use common::*;
use openchums_client_sdk::Client;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// Every turn the engine saw: (session, kind, turn text).
type Seen = Arc<Mutex<Vec<(SessionId, SessionKind, String)>>>;
/// The store's messages, available to the engine once the daemon runs.
type Messages = Arc<Mutex<Option<Arc<dyn MessageRepository>>>>;

const FIRST: &str = "Remember: the daily report inputs arrive in ~/Inbox/Reports.";
const CORRECTION: &str = "Correction: the daily report inputs now arrive in ~/Inbox/Daily.";

fn propose(statement: &str, label: &str, message: Option<&str>) -> FakeStep {
    let mut args = json!({"kind": "fact", "subjectKey": "report.daily.input_folder",
        "statement": statement, "epistemic": label});
    if let Some(id) = message {
        args["provenance"] = json!([{"kind": "message", "ref": id}]);
    }
    FakeStep::Call {
        tool: "chum.memory.propose".into(),
        args: args.as_object().unwrap().clone(),
    }
}

/// The id of the stored user message with this text.
fn message_id(messages: &Messages, chum: &ChumId, text: &str) -> String {
    let repo = messages.lock().unwrap().clone().expect("the daemon runs");
    repo.list_by_chum(chum, None, None)
        .unwrap()
        .into_iter()
        .rev()
        .find(|m| m.role == MessageRole::User && message_text(m) == text)
        .expect("the user's message is stored")
        .id
        .to_string()
}

struct World {
    l: Local,
    c: Client,
    chum: ChumId,
    seen: Seen,
    results: Arc<Mutex<Vec<Value>>>,
}

async fn world() -> World {
    let seen: Seen = Arc::default();
    let results: Arc<Mutex<Vec<Value>>> = Arc::default();
    let messages: Messages = Arc::default();
    let (s, m) = (seen.clone(), messages.clone());
    let invoke = mcp_tool_invoker();
    let r = results.clone();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
            s.lock()
                .unwrap()
                .push((ctx.spec.session_id.clone(), ctx.spec.kind, input.text.clone()));
            let chum = &ctx.spec.chum_id;
            if input.text.ends_with(FIRST) {
                let id = message_id(&m, chum, FIRST);
                vec![
                    propose(
                        "Daily report inputs arrive in ~/Inbox/Reports.",
                        "user_stated",
                        Some(&id),
                    ),
                    FakeStep::Say("Noted.".into()),
                ]
            } else if input.text.ends_with(CORRECTION) {
                let id = message_id(&m, chum, CORRECTION);
                vec![
                    propose(
                        "Daily report inputs arrive in ~/Inbox/Daily.",
                        "user_stated",
                        Some(&id),
                    ),
                    FakeStep::Say("Updated.".into()),
                ]
            } else {
                vec![FakeStep::Say("Done.".into())]
            }
        }),
        invoke_tool: Some(Arc::new(move |spec, tool, args| {
            let (invoke, r) = (invoke.clone(), r.clone());
            Box::pin(async move {
                let out = invoke(spec, tool, args).await;
                r.lock().unwrap().push(out.result.clone());
                out
            })
        })),
        ..Default::default()
    });
    let l = local_daemon(move |o| o.engine = Some(Arc::new(engine))).await;
    *messages.lock().unwrap() = Some(l.daemon.repos.messages.clone());
    let c = l.sdk().await;
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("fr-FR").unwrap(),
            appearance: None,
        })
        .await
        .unwrap()
        .id;
    c.subscribe(&chum, 0).await.unwrap();
    World {
        l,
        c,
        chum,
        seen,
        results,
    }
}

impl World {
    /// Send a message and wait for the Chum's reply on the stream.
    async fn say(&self, text: &str) -> SessionId {
        let sent = self
            .c
            .call::<ConversationSend>(ConversationSendParams {
                chum_id: self.chum.clone(),
                text: Text::new(text).unwrap(),
                task_id: None,
            })
            .await
            .unwrap();
        loop {
            let e = self
                .c
                .event_of("message.created", Duration::from_secs(10))
                .await
                .expect("a reply");
            if e.data["message"]["role"] == "chum" {
                return sent.session_id;
            }
        }
    }
    async fn search(&self, query: &str) -> Vec<MemoryRecord> {
        self.c
            .call::<MemorySearch>(MemorySearchParams {
                chum_id: self.chum.clone(),
                query: Text::new(query).unwrap(),
                limit: None,
            })
            .await
            .unwrap()
            .memories
    }
    /// A task the coordinator starts now; returns its first turn's text once it ran.
    async fn run_task(&self, title: &str) -> (SessionId, String) {
        let d = &self.l.daemon;
        let now = self.l.clock.now();
        let id = d.ids.next::<TaskId>().unwrap();
        let t: Task = serde_json::from_value(json!({"id": id, "chumId": self.chum,
            "idempotencyKey": format!("k-{id}"), "title": title, "state": "queued", "leases": [],
            "budget": {}, "routePolicy": {}, "createdAt": now, "updatedAt": now}))
        .unwrap();
        d.repos.tasks.insert_if_new(&t).unwrap();
        d.coordinator.tick().unwrap();
        for _ in 0..1000 {
            if let Some(found) = self
                .seen
                .lock()
                .unwrap()
                .iter()
                .find(|(_, kind, text)| *kind == SessionKind::Task && text.contains(title))
            {
                return (found.0.clone(), found.2.clone());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the task never ran");
    }
}

#[tokio::test]
async fn a_fact_stated_in_one_session_is_retrieved_in_a_later_unrelated_one() {
    let w = world().await;
    // The user states a fact in conversation; the session proposes it through the gateway.
    let conversation = w.say(FIRST).await;
    let stored = w.search("inputs").await;
    assert_eq!(stored.len(), 1, "{:?}", w.results.lock().unwrap());
    assert_eq!(stored[0].epistemic, EpistemicLabel::UserStated);
    assert_eq!(
        stored[0].statement.as_str(),
        "Daily report inputs arrive in ~/Inbox/Reports."
    );
    let first = stored[0].id.clone();

    // The correction supersedes the record; the old one stays as history, inactive.
    assert_eq!(w.say(CORRECTION).await, conversation);
    let active = w.search("inputs").await;
    assert_eq!(active.len(), 1);
    assert_eq!(
        active[0].statement.as_str(),
        "Daily report inputs arrive in ~/Inbox/Daily."
    );
    let history =
        w.l.daemon
            .repos
            .memories
            .history(&w.chum, "report.daily.input_folder")
            .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(
        history.iter().find(|m| m.id == first).unwrap().superseded_by,
        Some(active[0].id.clone())
    );

    // A later task in its own session, unrelated to the conversation, starts with the active record and
    // its label, never the superseded one, and without the conversation's dialogue (ADR-0047).
    let (task_session, turn) = w.run_task("Prepare the daily report").await;
    assert_ne!(task_session, conversation);
    assert!(
        turn.contains("[user_stated] Daily report inputs arrive in ~/Inbox/Daily."),
        "{turn}"
    );
    assert!(!turn.contains("~/Inbox/Reports"), "{turn}");
    assert!(!turn.contains(FIRST) && !turn.contains("User: "), "{turn}");
    // Retrieval counts as use, which ranks the record for later searches (§8.2).
    let used = w.l.daemon.repos.memories.get(&active[0].id).unwrap().unwrap();
    assert!(used.last_used_at.is_some());
    w.l.stop().await;
}

#[tokio::test]
async fn retrieval_skips_records_unrelated_to_the_session() {
    let w = world().await;
    w.say(FIRST).await;
    let (_, turn) = w.run_task("Water the office plants").await;
    assert!(!turn.contains("~/Inbox/Reports"), "{turn}");
    assert!(!turn.contains("[user_stated]"), "{turn}");
    let record = &w.search("inputs").await[0];
    assert_eq!(
        w.l.daemon
            .repos
            .memories
            .get(&record.id)
            .unwrap()
            .unwrap()
            .last_used_at,
        None
    );
    w.l.stop().await;
}
