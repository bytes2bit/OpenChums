//! M4 acceptance scenarios (SPEC §16) against the composed daemon. The user acts through the typed SDK;
//! fake-engine sessions call tools through the real gateway MCP endpoint; a scripted mail connector is
//! served in process (ADR-0032), so every call passes the real policy pipeline.
mod common;
use common::*;
use openchums_client_sdk::Client;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::{FakeConnector, HistorySpec, generate_history};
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
    /// Wake the coordinator until the task stops running.
    async fn until_done(&self, task: &Task) -> Task {
        let d = &self.l.daemon;
        for _ in 0..1000 {
            let _ = d.coordinator.tick();
            let t = d.repos.tasks.get(&task.id).unwrap().unwrap();
            if !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running) {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("task {} never stopped running", task.id);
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
    crossed.gateway.as_mut().unwrap().url = ledger_spec.gateway.as_ref().unwrap().url.clone();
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
    let missing_pin = w
        .run_pinned(&atlas, "Send the daily report", "daily-report")
        .await;
    assert_eq!(missing_pin.state, TaskState::Blocked);
    assert_eq!(
        missing_pin.blocked.unwrap().reason,
        BlockedReason::SkillVerificationRequired
    );

    // Grants: Ledger's grant sends Ledger's verified work at once; Atlas's identical send, even pinned to a
    // skill of the same name, falls to ask under no grant.
    let theirs = w
        .run_pinned(&ledger, "Send the daily report", "daily-report")
        .await;
    w.verified_skill(&atlas, "daily-report");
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

/// What a routine run cost: the start-up packet's size as the engine received it, and the input tokens the
/// engine reported for the run's turn.
fn routine_run(w: &World, chum: &ChumId, task: &Task) -> (usize, u64, String) {
    let sessions = w.l.daemon.repos.sessions.list_by_task(&task.id).unwrap();
    assert_eq!(sessions.len(), 1);
    let (spec, first) = w
        .turns_of(chum)
        .into_iter()
        .find(|(s, _)| s.session_id == sessions[0].id)
        .expect("the routine ran");
    let usage =
        w.l.daemon
            .repos
            .usage
            .list(&UsageRepositoryFilter {
                task_id: Some(task.id.clone()),
                ..Default::default()
            })
            .unwrap();
    let input = usage
        .iter()
        .map(|u| match (&u.input_tokens, &u.cache_read_tokens) {
            (Metric::Provider { value }, Metric::Provider { value: c }) => value.get() + c.get(),
            (Metric::Provider { value }, _) => value.get(),
            _ => panic!("the fake engine reports input tokens"),
        })
        .sum();
    let packet = APPROX_TOKEN_ESTIMATOR.estimate(&spec.prefix.text) + APPROX_TOKEN_ESTIMATOR.estimate(&first);
    (packet, input, first)
}

fn within_ten_percent(before: u64, after: u64) -> bool {
    after.abs_diff(before) * 10 <= before
}

#[tokio::test]
async fn sc_12_unrelated_history_growth_leaves_the_routine_packet_and_token_use_within_ten_percent() {
    let w = world(Arc::new(|_: &TurnInput, _: &FakeTurnContext| {
        vec![FakeStep::Say("Done.".into())]
    }))
    .await;
    let chum = w.chum("Ledger").await;
    let d = &w.l.daemon;
    // A little related memory, so the routine's retrieval has something to find each time.
    let raw = openchums_store::repositories(&d.db, &d.home, d.ids.clone());
    for (key, statement) in [
        (
            "report.daily.input_folder",
            "Daily report inputs arrive in ~/Inbox/Reports.",
        ),
        (
            "report.daily.recipient",
            "The daily report goes to the warehouse manager.",
        ),
    ] {
        let r: MemoryRecord = serde_json::from_value(json!({"id": d.ids.next::<MemoryId>().unwrap(),
            "chumId": chum, "kind": "fact", "subjectKey": key, "statement": statement,
            "epistemic": "user_stated", "provenance": [{"kind": "message", "ref": "msg_000001"}],
            "scope": "chum", "createdAt": w.l.clock.now()}))
        .unwrap();
        raw.memories
            .apply(&MemoryWrite::Insert {
                record: r,
                supersedes: None,
            })
            .unwrap();
    }
    let run = |n: u32| {
        let now = w.l.clock.now();
        let id = d.ids.next::<TaskId>().unwrap();
        let t: Task = serde_json::from_value(json!({"id": id, "chumId": chum,
            "idempotencyKey": format!("routine-{n}"), "title": "Prepare the daily report", "state": "queued",
            "leases": [], "budget": {}, "routePolicy": {}, "createdAt": now, "updatedAt": now}))
        .unwrap();
        d.repos.tasks.insert_if_new(&t).unwrap();
        t
    };
    let first = run(1);
    w.until_done(&first).await;
    let (packet_before, input_before, text_before) = routine_run(&w, &chum, &first);

    // Unrelated history grows by 10,000 memories and 1,000 archived sessions (SC-12).
    let generated = generate_history(
        &raw,
        &d.db,
        d.ids.as_ref(),
        &chum,
        w.l.clock.now(),
        24 * 60 * 60 * 1000,
        HistorySpec {
            memories: 10_000,
            archived_sessions: 1_000,
            messages_per_session: 4,
            seed: 12,
        },
    )
    .unwrap();
    assert_eq!((generated.memories, generated.sessions.len()), (10_000, 1_000));

    let second = run(2);
    w.until_done(&second).await;
    let (packet_after, input_after, text_after) = routine_run(&w, &chum, &second);
    assert!(
        within_ten_percent(packet_before as u64, packet_after as u64),
        "packet {packet_before} -> {packet_after}\n{text_after}"
    );
    assert!(
        within_ten_percent(input_before, input_after),
        "input tokens {input_before} -> {input_after}"
    );
    // The same related records are retrieved, and none of the generated history.
    for kept in ["~/Inbox/Reports", "warehouse manager"] {
        assert!(
            text_before.contains(kept) && text_after.contains(kept),
            "{text_after}"
        );
    }
    for word in ["lighthouse", "glacier", "falcon", "history.item"] {
        assert!(
            !text_after.contains(word),
            "{word} leaked into the packet:\n{text_after}"
        );
    }
    w.stop().await;
}

const COUNT_FILE: &str = "date,reports\n2026-11-17,11\n";

#[tokio::test]
async fn sc_13_a_forecast_and_an_observation_about_the_same_thing_are_reported_with_their_labels() {
    let w = world(Arc::new(|input: &TurnInput, _: &FakeTurnContext| {
        if input.text.ends_with("Track today's report count.") {
            vec![
                call(
                    "chum.memory.propose",
                    json!({"kind": "fact", "subjectKey": "report.daily.count.expected",
                    "statement": "Twelve daily reports are expected today.", "epistemic": "forecast"}),
                ),
                call(
                    "chum.artifact.put",
                    json!({"mediaType": "text/csv", "text": COUNT_FILE}),
                ),
                call(
                    "chum.memory.propose",
                    json!({"kind": "fact", "subjectKey": "report.daily.count.arrived",
                    "statement": "Eleven daily reports have arrived.", "epistemic": "observed",
                    "provenance": [{"kind": "artifact", "ref": sha256_hex(COUNT_FILE).as_str()}]}),
                ),
                FakeStep::Say("Tracking.".into()),
            ]
        } else if input.text.contains("Summarise the daily reports count") {
            vec![
                call("chum.memory.search", json!({"query": "daily reports count"})),
                FakeStep::Say("Summarised.".into()),
            ]
        } else {
            vec![FakeStep::Say("ok".into())]
        }
    }))
    .await;
    let chum = w.chum("Ledger").await;
    w.say(&chum, "Track today's report count.").await;

    // Both records exist side by side, each with its own label (INV-11).
    let found =
        w.c.call::<MemorySearch>(MemorySearchParams {
            chum_id: chum.clone(),
            query: Text::new("daily reports").unwrap(),
            limit: None,
        })
        .await
        .unwrap()
        .memories;
    let label = |key: &str| {
        found
            .iter()
            .find(|m| m.subject_key.as_str() == key)
            .unwrap_or_else(|| panic!("{key} missing: {found:?}"))
            .epistemic
    };
    assert_eq!(label("report.daily.count.expected"), EpistemicLabel::Forecast);
    assert_eq!(label("report.daily.count.arrived"), EpistemicLabel::Observed);

    // A later task starts with both, labelled, and the session's own search phrases each by its label.
    let now = w.l.clock.now();
    let id = w.l.daemon.ids.next::<TaskId>().unwrap();
    let task: Task = serde_json::from_value(json!({"id": id, "chumId": chum, "idempotencyKey": "k-summary",
        "title": "Summarise the daily reports count", "state": "queued", "leases": [], "budget": {},
        "routePolicy": {}, "createdAt": now, "updatedAt": now}))
    .unwrap();
    w.l.daemon.repos.tasks.insert_if_new(&task).unwrap();
    w.until_done(&task).await;
    let session = w.l.daemon.repos.sessions.list_by_task(&id).unwrap()[0].id.clone();
    let (_, first) = w
        .turns_of(&chum)
        .into_iter()
        .find(|(s, _)| s.session_id == session)
        .unwrap();
    assert!(
        first.contains("[forecast] Twelve daily reports are expected today."),
        "{first}"
    );
    assert!(
        first.contains("[observed] Eleven daily reports have arrived."),
        "{first}"
    );
    let searched = w.results_of(&chum, "chum.memory.search")[0].to_string();
    assert!(searched.contains("\"epistemic\":\"forecast\""), "{searched}");
    assert!(searched.contains("\"epistemic\":\"observed\""), "{searched}");
    // As the session reads them: the forecast is an expectation, the observation a plain fact.
    assert_eq!(
        phrase_with_label(
            EpistemicLabel::Forecast,
            "Twelve daily reports are expected today.",
            None
        ),
        "Expected (not yet observed): Twelve daily reports are expected today."
    );
    w.stop().await;
}
