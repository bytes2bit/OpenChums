//! The action pipeline against testkit's fake connector (SPEC §16, S-058): recorded calls, refusals,
//! calls lost before or after their effect, and slow calls.
use openchums_core::*;
use openchums_gateway::*;
use openchums_protocol::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

struct Control(Arc<dyn ChumRepository>);
impl PipelineControl for Control {
    fn runtime_paused(&self) -> bool {
        false
    }
    fn chum(&self, id: &ChumId) -> PortResult<Option<Chum>> {
        self.0.get(id)
    }
    fn skill_status(&self, _: Option<&TaskId>) -> Option<SkillStatus> {
        Some(SkillStatus::Verified)
    }
    /// These pipelines run no skills; the gate is covered by the daemon's tests.
    fn awaits_skill_run(&self, _: &TaskId) -> PortResult<bool> {
        Ok(false)
    }
    fn deny_rules(&self, _: &ChumId) -> Vec<DenyRule> {
        vec![]
    }
    fn scope(&self, _: &ChumId, _: &str) -> AuthorizedScope {
        AuthorizedScope {
            accounts: None,
            destinations: None,
        }
    }
}

struct Rig {
    sc: Scenario,
    session: GatewaySession,
    fake: Arc<FakeConnector>,
    pipeline: Arc<ActionPipeline>,
}

fn parse<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let task: Task = parse(
            json!({"id": "task_000001", "chumId": chum.id, "idempotencyKey": "k1",
            "title": "Report", "state": "running", "ownerSessionId": "ses_000001", "leases": [],
            "budget": {}, "routePolicy": {}, "createdAt": sc.clock.now(), "updatedAt": sc.clock.now()}),
        );
        sc.repos.tasks.insert_if_new(&task).unwrap();
        sc.repos
            .sessions
            .insert(&parse(
                json!({"id": "ses_000001", "chumId": chum.id, "kind": "task",
                "taskId": task.id, "state": "active", "tainted": false, "continuations": [], "turns": 0,
                "createdAt": sc.clock.now()}),
            ))
            .unwrap();
        let grant: Grant = parse(
            json!({"id": "grant_000001", "chumId": chum.id, "tool": "files.write",
            "constraints": {}, "effectCeiling": "external.reversible",
            "expiresAt": sc.clock.now().get() + 86_400_000, "dailyLimit": 10, "allowTainted": false,
            "createdByClientId": "client_000001", "createdAt": sc.clock.now()}),
        );
        sc.repos.grants.insert(&grant).unwrap();
        let fake = Arc::new(FakeConnector::new());
        let executor = fake.clone();
        let pipeline = Arc::new(ActionPipeline::new(ActionPipelineDeps {
            clock: sc.clock.clone(),
            ids: sc.ids.clone(),
            tx: Arc::new(sc.db.clone()),
            actions: sc.repos.actions.clone(),
            grants: sc.repos.grants.clone(),
            alerts: sc.repos.alerts.clone(),
            audit: sc.repos.audit.clone(),
            artifacts: sc.repos.artifacts.clone(),
            control: Arc::new(Control(sc.repos.chums.clone())),
            taint: TaintTracker {
                clock: sc.clock.clone(),
                ids: sc.ids.clone(),
                tx: Arc::new(sc.db.clone()),
                sessions: sc.repos.sessions.clone(),
                audit: sc.repos.audit.clone(),
            },
            executor: Arc::new(move |_, _| Some(executor.clone() as Arc<dyn ConnectorClient>)),
            observe_effect: None,
            notifier: None,
            approval_ttl_ms: None,
            approval_wait_ms: None,
            timers: Some(sc.clock.clone()),
        }));
        let session = GatewaySession {
            session_id: SessionId::new("ses_000001").unwrap(),
            chum_id: chum.id,
            kind: openchums_protocol::SessionKind::Task,
            task_id: Some(task.id),
        };
        Self {
            sc,
            session,
            fake,
            pipeline,
        }
    }

    fn call(&self, name: &str, effect: EffectClass) -> GatewayCall {
        GatewayCall {
            session: self.session.clone(),
            tool: ToolDescriptor {
                name: ToolName::new(name).unwrap(),
                description: name.into(),
                input_schema: json!({"type": "object"}),
                effect: Some(effect),
                destination_params: Some(vec!["path".into()]),
                account: None,
                output_trust: Some(OutputTrust::Trusted),
            },
            arguments: json!({"path": "reports/daily.xlsx"}),
            capability_version: 1,
        }
    }

    fn write(&self) -> GatewayCall {
        self.call("files.write", EffectClass::ExternalReversible)
    }

    fn action(&self) -> Action {
        let all = self
            .sc
            .repos
            .actions
            .list_by_state(
                &[
                    ActionState::Executing,
                    ActionState::Succeeded,
                    ActionState::Failed,
                    ActionState::InDoubt,
                ],
                None,
            )
            .unwrap();
        assert_eq!(all.len(), 1);
        all.into_iter().next().unwrap()
    }
}

#[tokio::test]
async fn a_granted_write_reaches_the_connector_once_with_its_idempotency_key() {
    let r = Rig::new();
    let result = r.pipeline.handle(r.write()).await.unwrap();
    assert!(!result.is_error);
    let a = r.action();
    assert_eq!(a.state, ActionState::Succeeded);
    let calls = r.fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].tool, "write");
    assert_eq!(calls[0].idempotency_key, a.idempotency_key.as_str());
    assert_eq!(r.fake.effects().len(), 1);
}

#[tokio::test]
async fn a_refusal_fails_the_action_without_an_effect() {
    let r = Rig::new();
    r.fake.set_outcome(FakeOutcome::Refuse);
    assert!(r.pipeline.handle(r.write()).await.unwrap().is_error);
    assert_eq!(r.action().state, ActionState::Failed);
    assert!(r.fake.effects().is_empty());
}

#[tokio::test]
async fn inv_08_a_lost_call_is_in_doubt_whether_or_not_its_effect_happened() {
    for outcome in [FakeOutcome::Lost, FakeOutcome::LostAfterEffect] {
        let r = Rig::new();
        r.fake.set_outcome(outcome);
        r.pipeline.handle(r.write()).await.unwrap();
        let a = r.action();
        // The runtime cannot tell the two apart, so it never retries (INV-08).
        assert_eq!(a.state, ActionState::InDoubt, "{outcome:?}");
        assert_eq!(
            r.pipeline.reconsider(&a.id).await.unwrap().state,
            ActionState::InDoubt
        );
        assert_eq!(r.fake.calls().len(), 1);
        // Only the connector knows; truthful reconciliation tells them apart.
        let probe = r.fake.calls().remove(0);
        let expected = if outcome == FakeOutcome::Lost {
            ReconcileOutcome::NotFound
        } else {
            ReconcileOutcome::Succeeded
        };
        assert_eq!(r.fake.reconcile(probe.clone()).await.unwrap(), expected);
        r.fake.set_reconcile(FakeReconcile::Unknown);
        assert_eq!(r.fake.reconcile(probe).await.unwrap(), ReconcileOutcome::Unknown);
        assert_eq!(r.fake.reconciled().len(), 2);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_call_is_executing_until_the_connector_answers() {
    let r = Arc::new(Rig::new());
    r.fake.pause();
    let rr = r.clone();
    let pending = tokio::spawn(async move { rr.pipeline.handle(rr.write()).await });
    for _ in 0..200 {
        if !r.fake.calls().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(r.fake.calls().len(), 1);
    // The outbox shows the call in flight while the connector holds it.
    assert_eq!(r.action().state, ActionState::Executing);
    assert!(!pending.is_finished());
    r.fake.resume();
    assert!(!pending.await.unwrap().unwrap().is_error);
    assert_eq!(r.action().state, ActionState::Succeeded);
}

#[tokio::test]
async fn scripted_outcomes_apply_in_order_then_the_default_returns() {
    let r = Rig::new();
    r.fake.script([FakeOutcome::Refuse]);
    r.fake.set_delay(Some(Duration::from_millis(20)));
    let read = r.call("files.read", EffectClass::Read);
    assert!(r.pipeline.handle(read.clone()).await.unwrap().is_error);
    assert!(!r.pipeline.handle(read).await.unwrap().is_error);
    assert_eq!(r.fake.calls().len(), 2);
    assert_eq!(r.fake.effects().len(), 1);
}

fn blob_result(blob: &str, mime: &str) -> ToolCallResult {
    ToolCallResult {
        content: vec![
            json!({"type": "text", "text": "here is the file"}),
            json!({"type": "resource", "resource": {"uri": "file:///in/q4.csv", "mimeType": mime, "blob": blob}}),
            json!({"type": "resource", "resource": {"uri": "file:///in/notes.txt", "text": "inline text stays"}}),
        ],
        is_error: false,
        structured_content: Some(json!({"files": 1})),
    }
}

#[tokio::test]
async fn a_staged_file_becomes_a_tainted_artifact_of_the_chum() {
    let r = Rig::new();
    // "a,b\n1,2\n" in base64.
    r.fake.set_result(Some(blob_result("YSxiCjEsMgo=", "text/csv")));
    let mut stage = r.call("files.stage", EffectClass::Read);
    stage.tool.output_trust = None;
    let out = r.pipeline.handle(stage).await.unwrap();
    let staged = &out.structured_content.as_ref().unwrap()["staged"][0];
    assert_eq!(out.structured_content.as_ref().unwrap()["files"], 1);
    assert_eq!(staged["uri"], "file:///in/q4.csv");
    assert_eq!(staged["mediaType"], "text/csv");
    assert_eq!(staged["size"], 8);
    let hash = Sha256::new(staged["artifact"].as_str().unwrap()).unwrap();
    // The bytes went to the Chum's artifact store, not into the session's context.
    assert!(
        !serde_json::to_string(&out.content)
            .unwrap()
            .contains("YSxiCjEsMgo=")
    );
    assert!(out.content[1]["text"].as_str().unwrap().contains(hash.as_str()));
    assert_eq!(out.content[2]["resource"]["text"], "inline text stays");
    let stored =
        r.sc.repos
            .artifacts
            .get(&r.session.chum_id, &hash)
            .unwrap()
            .unwrap();
    assert_eq!(stored.bytes, b"a,b\n1,2\n");
    assert!(stored.artifact.provenance.tainted);
    assert_eq!(stored.artifact.provenance.task_id, r.session.task_id);
    assert!(
        r.sc.repos
            .sessions
            .get(&r.session.session_id)
            .unwrap()
            .unwrap()
            .tainted
    );
}

#[tokio::test]
async fn trusted_output_stages_untainted_files_unless_the_session_is_tainted() {
    let r = Rig::new();
    r.fake.set_result(Some(blob_result("b25l", "text/plain")));
    let call = r.call("files.stage", EffectClass::Read);
    let out = r.pipeline.handle(call.clone()).await.unwrap();
    let hash = |o: &ToolCallResult| {
        Sha256::new(
            o.structured_content.as_ref().unwrap()["staged"][0]["artifact"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let first =
        r.sc.repos
            .artifacts
            .get(&r.session.chum_id, &hash(&out))
            .unwrap()
            .unwrap();
    assert!(!first.artifact.provenance.tainted);
    r.sc.repos.sessions.mark_tainted(&r.session.session_id).unwrap();
    r.fake.set_result(Some(blob_result("dHdv", "text/plain")));
    let out = r.pipeline.handle(call).await.unwrap();
    let second =
        r.sc.repos
            .artifacts
            .get(&r.session.chum_id, &hash(&out))
            .unwrap()
            .unwrap();
    assert!(
        second.artifact.provenance.tainted,
        "a tainted session's files are tainted"
    );
}

#[tokio::test]
async fn a_file_that_cannot_be_staged_is_withheld() {
    let r = Rig::new();
    r.fake.set_result(Some(blob_result("not base64!", "text/plain")));
    let out = r
        .pipeline
        .handle(r.call("files.stage", EffectClass::Read))
        .await
        .unwrap();
    assert!(out.is_error);
    assert_eq!(out.structured_content.unwrap()["status"], "withheld");
    assert!(
        !serde_json::to_string(&out.content)
            .unwrap()
            .contains("not base64")
    );
}
