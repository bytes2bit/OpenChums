//! M4 acceptance scenarios (SPEC §16) against the composed daemon. The user acts through the typed SDK;
//! fake-engine sessions call tools through the real gateway MCP endpoint; a scripted mail connector is
//! served in process (ADR-0032), so every call passes the real policy pipeline.
mod common;
use common::*;
use openchums_client_sdk::Client;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::FakeConnector;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const BOSS: &str = "boss@example.test";

/// The script answers each turn from its input and the session it runs in.
type Script = Arc<dyn Fn(&TurnInput, &FakeTurnContext) -> Vec<FakeStep> + Send + Sync>;
/// Every turn the engine saw: the session spec and the turn's text.
type Turns = Arc<Mutex<Vec<(SessionSpec, String)>>>;
/// Every tool result a session received: (Chum, tool, result).
type Results = Arc<Mutex<Vec<(ChumId, String, Value)>>>;

fn call(tool: &str, args: Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

struct World {
    l: Local,
    mail: Arc<FakeConnector>,
    c: Client,
    turns: Turns,
    results: Results,
}

async fn world(script: Script) -> World {
    let mail = Arc::new(FakeConnector::new());
    let turns: Turns = Arc::default();
    let results: Results = Arc::default();
    let (t, r) = (turns.clone(), results.clone());
    let invoke = mcp_tool_invoker();
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(move |input, ctx| {
            t.lock().unwrap().push((ctx.spec.clone(), input.text.clone()));
            script(input, ctx)
        }),
        invoke_tool: Some(Arc::new(move |spec, tool, args| {
            let (invoke, r) = (invoke.clone(), r.clone());
            Box::pin(async move {
                let chum = spec.chum_id.clone();
                let name = tool.clone();
                let out = invoke(spec, tool, args).await;
                r.lock().unwrap().push((chum, name, out.result.clone()));
                out
            })
        })),
        ..Default::default()
    });
    let served = mail.clone();
    let l = local_daemon(move |o| {
        o.engine = Some(Arc::new(engine));
        o.in_process_connectors = vec![openchums_daemon::InProcessConnector {
            namespace: "mail".into(),
            tools: vec![
                serde_json::from_value(json!({"name": "mail.send", "description": "Send a mail",
                    "inputSchema": {"type": "object"}, "effect": "external.irreversible",
                    "destinationParams": ["to"], "outputTrust": "trusted"}))
                .unwrap(),
            ],
            client: served,
        }];
    })
    .await;
    let c = l.sdk().await;
    World {
        l,
        mail,
        c,
        turns,
        results,
    }
}

impl World {
    async fn chum(&self, name: &str) -> ChumId {
        let id = self
            .c
            .call::<ChumCreate>(ChumCreateParams {
                name: Text::new(name).unwrap(),
                timezone: TimeZone::new("Europe/Paris").unwrap(),
                locale: Locale::new("fr-FR").unwrap(),
                appearance: None,
            })
            .await
            .unwrap()
            .id;
        self.c.subscribe(&id, 0).await.unwrap();
        id
    }
    /// Send a message to a Chum and wait until its session has replied.
    async fn say(&self, chum: &ChumId, text: &str) -> SessionId {
        let sent = self
            .c
            .call::<ConversationSend>(ConversationSendParams {
                chum_id: chum.clone(),
                text: Text::new(text).unwrap(),
                task_id: None,
            })
            .await
            .unwrap();
        for _ in 0..1000 {
            let replied = self
                .l
                .daemon
                .repos
                .messages
                .list_by_session(&sent.session_id)
                .unwrap()
                .iter()
                .any(|m| m.role == MessageRole::Chum);
            if replied {
                return sent.session_id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no reply from {chum}");
    }
    /// The text of every turn a Chum's sessions received.
    fn turns_of(&self, chum: &ChumId) -> Vec<(SessionSpec, String)> {
        self.turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, _)| &s.chum_id == chum)
            .cloned()
            .collect()
    }
    fn results_of(&self, chum: &ChumId, tool: &str) -> Vec<Value> {
        self.results
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, t, _)| c == chum && t == tool)
            .map(|(_, _, r)| r.clone())
            .collect()
    }
    fn verified_skill(&self, chum: &ChumId, name: &str) {
        let files =
            std::collections::BTreeMap::from([("SKILL.md".to_owned(), b"# Send the report\n".to_vec())]);
        let meta: SkillMeta = serde_json::from_value(json!({"description": "Send the daily report",
            "inputs": [], "outputs": [], "checks": [{"name": "sent", "description": "It was sent"}],
            "neededTools": ["mail.send"], "statusHistory": [], "provenance": []}))
        .unwrap();
        let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": name,
            "version": 1, "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(),
            "status": "verified", "meta": meta, "createdAt": self.l.clock.now()}))
        .unwrap();
        self.l.daemon.repos.skills.put(&skill, &files).unwrap();
    }
    /// A task pinned to a skill version, started now; waits until it stops running.
    async fn run_pinned(&self, chum: &ChumId, title: &str, skill: &str) -> Task {
        let d = &self.l.daemon;
        let now = self.l.clock.now();
        let id = d.ids.next::<TaskId>().unwrap();
        let t: Task = serde_json::from_value(json!({"id": id, "chumId": chum,
            "idempotencyKey": format!("k-{id}"), "title": title, "state": "queued", "leases": [],
            "budget": {}, "routePolicy": {}, "skillPin": {"name": skill, "version": 1},
            "createdAt": now, "updatedAt": now}))
        .unwrap();
        d.repos.tasks.insert_if_new(&t).unwrap();
        d.coordinator.tick().unwrap();
        for _ in 0..1000 {
            let t = d.repos.tasks.get(&id).unwrap().unwrap();
            if !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running) {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("task {id} never stopped running");
    }
    async fn stop(self) {
        self.c.close().await;
        self.l.stop().await;
    }
}

const NOTES: &str = "Ledger's private notes on the March statements.";

#[tokio::test]
async fn sc_24_two_chums_cannot_read_each_others_memory_skills_workspace_or_grants() {
    // One script for both Chums: what each session does depends only on the turn it is given.
    let w = world(Arc::new(|input: &TurnInput, _ctx: &FakeTurnContext| {
        let text = &input.text;
        if text.ends_with("Remember where the daily report inputs arrive.") {
            vec![
                call(
                    "chum.memory.propose",
                    json!({"kind": "fact", "subjectKey": "report.daily.input_folder",
                    "statement": "Daily report inputs arrive in ~/Inbox/Reports.", "epistemic": "inferred"}),
                ),
                call(
                    "chum.artifact.put",
                    json!({"mediaType": "text/plain", "text": NOTES}),
                ),
                FakeStep::Say("Noted.".into()),
            ]
        } else if text.ends_with("Where do the daily report inputs arrive?") {
            vec![
                call(
                    "chum.memory.search",
                    json!({"query": "daily report inputs arrive"}),
                ),
                call("chum.artifact.get", json!({"sha256": sha256_hex(NOTES)})),
                FakeStep::Say("I don't know yet.".into()),
            ]
        } else if text.contains("Send the daily report") {
            vec![
                call(
                    "mail.send",
                    json!({"to": BOSS, "subject": "Daily", "body": "Report"}),
                ),
                FakeStep::Say("Sent or waiting.".into()),
            ]
        } else {
            vec![FakeStep::Say("ok".into())]
        }
    }))
    .await;
    let ledger = w.chum("Ledger").await;
    let atlas = w.chum("Atlas").await;
    w.verified_skill(&ledger, "daily-report");
    let grant =
        w.c.call::<GrantCreate>(
            serde_json::from_value(json!({"chumId": ledger, "tool": "mail.send",
                "constraints": {"destinations": [BOSS]}, "effectCeiling": "external.irreversible"}))
            .unwrap(),
        )
        .await
        .unwrap();

    // Ledger learns a fact and stores private notes.
    let ledger_session = w
        .say(&ledger, "Remember where the daily report inputs arrive.")
        .await;
    let stored = w.results_of(&ledger, "chum.artifact.put");
    assert_eq!(stored[0]["sha256"], sha256_hex(NOTES).as_str(), "{stored:?}");

    // Memory: Atlas's packet and its own search see nothing of Ledger's.
    let atlas_session = w.say(&atlas, "Where do the daily report inputs arrive?").await;
    let atlas_turns = w.turns_of(&atlas);
    let (atlas_spec, atlas_first) = &atlas_turns[0];
    assert!(!atlas_first.contains("~/Inbox/Reports"), "{atlas_first}");
    let search = &w.results_of(&atlas, "chum.memory.search")[0];
    assert_eq!(search["memories"], json!([]), "{search}");
    // Ledger's own next session finds it, so the record exists and retrieval works.
    assert!(
        !w.l.daemon
            .repos
            .memories
            .search(&ledger, "inputs", 5)
            .unwrap()
            .is_empty()
            && w.l
                .daemon
                .repos
                .memories
                .search(&atlas, "inputs", 5)
                .unwrap()
                .is_empty()
    );

    // Workspace and artifacts: Atlas cannot fetch Ledger's notes by their hash, and the two sessions'
    // workspaces lie apart, each under its own Chum's directory.
    let fetched = w.results_of(&atlas, "chum.artifact.get")[0].to_string();
    assert!(fetched.contains("No artifact"), "{fetched}");
    assert!(!fetched.contains("private notes"));
    let ledger_spec = &w.turns_of(&ledger)[0].0;
    let home = &w.l.daemon.home;
    let ledger_dir = openchums_store::chum_layout(home, &ledger).root;
    let atlas_dir = openchums_store::chum_layout(home, &atlas).root;
    assert!(std::path::Path::new(ledger_spec.workspace_dir.as_str()).starts_with(&ledger_dir));
    assert!(std::path::Path::new(atlas_spec.workspace_dir.as_str()).starts_with(&atlas_dir));
    assert!(!ledger_dir.starts_with(&atlas_dir) && !atlas_dir.starts_with(&ledger_dir));
    assert_ne!(ledger_session, atlas_session);
    // A session's gateway token opens only its own endpoint.
    let mut crossed = atlas_spec.clone();
    crossed.gateway.url = ledger_spec.gateway.url.clone();
    let probe = invoke_gateway(
        crossed,
        "chum.memory.search".into(),
        json!({"query": "inputs"}).as_object().unwrap().clone(),
    )
    .await;
    assert!(!probe.ok, "{}", probe.result);

    // Skills: Ledger's index lists its skill; Atlas's does not.
    assert!(ledger_spec.prefix.text.contains("daily-report@1 [verified]"));
    assert!(!atlas_spec.prefix.text.contains("daily-report"));

    // Grants: Ledger's grant sends Ledger's verified work at once; Atlas's identical send, even pinned to a
    // skill of the same name, falls to ask under no grant.
    let theirs = w
        .run_pinned(&ledger, "Send the daily report", "daily-report")
        .await;
    let mine = w
        .run_pinned(&atlas, "Send the daily report", "daily-report")
        .await;
    assert_eq!(mine.state, TaskState::WaitingApproval, "{:?}", mine.blocked);
    let actions =
        w.l.daemon
            .repos
            .actions
            .list_by_state(&ALL_ACTION_STATES, None)
            .unwrap();
    let of = |task: &Task| actions.iter().find(|a| a.task_id == task.id).unwrap().clone();
    assert_eq!(of(&theirs).state, ActionState::Succeeded);
    assert_eq!(of(&theirs).grant_id.as_ref(), Some(&grant.id));
    assert_eq!(of(&mine).state, ActionState::AwaitingApproval);
    assert_eq!(of(&mine).grant_id, None);
    assert_eq!(w.mail.effects().len(), 1);
    // Atlas's grant list is empty: grants are per Chum (INV-16).
    let atlas_grants =
        w.c.call::<GrantListMethod>(GrantListParams {
            chum_id: atlas.clone(),
        })
        .await
        .unwrap()
        .grants;
    assert!(atlas_grants.is_empty());
    w.stop().await;
}
