//! Cache keys and continuations offline (SPEC §7.6, S-096, ADR-0051, SC-29, SC-30): the session manager over
//! the real store and the fake engine. Keys are stable for an unchanged prefix, scoped and opaque, sent only
//! when the engine reports the control supported, and every cold start is recorded; nothing depends on a
//! provider cache hit for correctness.
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

struct Host;
impl SessionHost for Host {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": format!("http://127.0.0.1:9/mcp/{}", session.id),
                "token": "test-token-not-real-0001"}))
            .unwrap(),
            workspace_dir: NonEmpty::new(format!("/tmp/ws/{}", session.id)).unwrap(),
            tools: vec![],
        })
    }
    fn close(&self, _: &SessionId) {}
}

/// What the engine was asked: (session, model, cache key sent).
type Asked = Arc<Mutex<Vec<(SessionId, String, Option<String>)>>>;

struct Rig {
    sc: Scenario,
    chum: Chum,
    engine: FakeEngine,
    asked: Asked,
}

fn caps(prompt_cache_key: &str) -> EngineCapabilities {
    let mut c = serde_json::to_value(fake_capabilities()).unwrap();
    c["cache"]["promptCacheKey"] = json!(prompt_cache_key);
    c["usageMetrics"]["cachedInputTokens"] = json!(true);
    serde_json::from_value(c).unwrap()
}

impl Rig {
    /// `support` is what the engine reports for `prompt_cache_key`; `cached` whether it reports cache reads.
    fn new(support: &str, cached: bool) -> Self {
        Self::with_eviction(support, cached, false)
    }
    /// With `evict`, the provider reports no cache reads on the second turn, as after an eviction.
    fn with_eviction(support: &str, cached: bool, evict: bool) -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let asked: Asked = Arc::default();
        let a = asked.clone();
        let engine = FakeEngine::new(FakeEngineOptions {
            script: Arc::new(move |input: &TurnInput, ctx: &FakeTurnContext| {
                a.lock().unwrap().push((
                    ctx.spec.session_id.clone(),
                    input
                        .model
                        .as_ref()
                        .map_or(ctx.spec.model.model_id.to_string(), |m| m.model_id.to_string()),
                    input.cache_key.as_ref().map(|k| k.to_string()),
                ));
                let say = FakeStep::Say(format!("answer to: {}", input.text.lines().last().unwrap_or("")));
                if evict && input.text.ends_with("Two.") {
                    let usage: RawUsage =
                        serde_json::from_value(json!({"inputTokens": 900, "cachedInputTokens": 0,
                            "outputTokens": 5}))
                        .unwrap();
                    vec![say, FakeStep::Usage(usage)]
                } else {
                    vec![say]
                }
            }),
            capabilities: Some(caps(support)),
            reports: FakeReports {
                cached_input_tokens: cached,
                reasoning_tokens: false,
            },
            ..Default::default()
        });
        Self {
            sc,
            chum,
            engine,
            asked,
        }
    }
    fn manager(&self, max_turns: u64) -> Arc<SessionManager> {
        SessionManager::new(SessionManagerDeps {
            tx: Arc::new(self.sc.db.clone()),
            sessions: self.sc.repos.sessions.clone(),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            responsibilities: self.sc.repos.responsibilities.clone(),
            messages: self.sc.repos.messages.clone(),
            skills: self.sc.repos.skills.clone(),
            memories: self.sc.repos.memories.clone(),
            engine: Arc::new(self.engine.clone()),
            host: Arc::new(Host),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            routing: RoutingConfig::default(),
            routes: self.sc.repos.routing.clone(),
            limits: ContinuationLimits {
                max_turns,
                max_tokens: 1_000_000,
            },
            budgets: DEFAULT_CONTEXT_BUDGETS,
            installation_id: "inst-test".into(),
            workers: None,
        })
    }
    fn task(&self, chum: &Chum, input: serde_json::Value) -> Task {
        let now = self.sc.clock.now();
        let id = self.sc.ids.next::<TaskId>().unwrap();
        let t: Task = serde_json::from_value(json!({"id": id, "chumId": chum.id,
            "idempotencyKey": format!("k-{id}"), "title": "Prepare the daily report", "state": "running",
            "leases": [], "budget": {}, "routePolicy": {}, "input": input, "createdAt": now, "updatedAt": now}))
        .unwrap();
        self.sc.repos.tasks.insert_if_new(&t).unwrap();
        t
    }
    fn session(&self, chum: &Chum, kind: SessionKind, task: Option<&Task>) -> NewSession {
        NewSession {
            chum_id: chum.id.clone(),
            kind,
            task_id: task.map(|t| t.id.clone()),
        }
    }
    fn verified_skill(&self, name: &str) {
        let files = std::collections::BTreeMap::from([("SKILL.md".to_owned(), b"# Skill\n".to_vec())]);
        let meta: SkillMeta = serde_json::from_value(json!({"description": "A skill", "inputs": [],
            "outputs": [], "checks": [], "neededTools": [], "statusHistory": [], "provenance": []}))
        .unwrap();
        let skill: SkillVersion = serde_json::from_value(json!({"chumId": self.chum.id, "name": name,
            "version": 1, "contentHash": skill_content_hash(&meta, &files).unwrap(), "status": "verified",
            "meta": meta, "createdAt": self.sc.clock.now()}))
        .unwrap();
        self.sc.repos.skills.put(&skill, &files).unwrap();
    }
    fn continuation(&self, session: &SessionId, family: ModelFamily) -> ContinuationState {
        self.sc
            .repos
            .routing
            .continuations(session)
            .unwrap()
            .into_iter()
            .find(|c| c.family == family)
            .unwrap()
    }
}

async fn turn(m: &SessionManager, id: &SessionId, text: &str) -> (SessionTurn, TurnCache) {
    let t = m.send(id, text, TurnHandlers::default()).await.unwrap();
    let cache = t.cache.clone().expect("every turn records its continuation");
    (t, cache)
}

#[tokio::test]
async fn sc_29_same_model_turns_keep_a_stable_scoped_key_and_a_prefix_change_starts_a_new_one() {
    let r = Rig::new("supported", true);
    let m = r.manager(40);
    let task = r.task(&r.chum, json!({}));
    let s = m
        .create(r.session(&r.chum, SessionKind::Task, Some(&task)))
        .await
        .unwrap();

    // The first turn starts the continuation cold; the next ones append under the same key.
    let (_, first) = turn(&m, &s.id, "Start.").await;
    assert_eq!(first.boundary, Some(CacheBoundary::NewContinuation));
    assert!(first.sent);
    let (_, second) = turn(&m, &s.id, "Continue.").await;
    assert_eq!((second.boundary, &second.key), (None, &first.key));
    // Changed task inputs change only the suffix: same key, still appending.
    let mut changed = r.sc.repos.tasks.get(&task.id).unwrap().unwrap();
    changed.title = Title::new("Prepare the daily report for the warehouse").unwrap();
    r.sc.repos.tasks.update(&changed).unwrap();
    let (_, third) = turn(&m, &s.id, "And now?").await;
    assert_eq!((third.boundary, &third.key), (None, &first.key));
    // The engine received exactly the recorded key on each turn.
    let sent: Vec<Option<String>> = r
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, k)| k.clone())
        .collect();
    assert_eq!(sent, vec![Some(first.key.to_string()); 3]);
    let stored = r.continuation(&s.id, ModelFamily::Luna);
    assert_eq!((stored.turns.get(), stored.generation.get()), (3, 0));
    assert_eq!(stored.cache_key, first.key);

    // A prefix-version change (a new skill, picked up when the engine session is rebuilt) is a recorded
    // boundary with a new key and generation.
    r.verified_skill("bank-reconcile");
    m.detach(&s.id).await;
    let (_, changed_prefix) = turn(&m, &s.id, "After the new skill.").await;
    assert_eq!(changed_prefix.boundary, Some(CacheBoundary::PrefixChange));
    assert_ne!(changed_prefix.key, first.key);
    assert_eq!(r.continuation(&s.id, ModelFamily::Luna).generation.get(), 1);
    // A rebuild with the prefix unchanged keeps the key but is measured cold.
    let restarted = r.manager(40);
    let (_, rebuilt) = turn(&restarted, &s.id, "After a restart.").await;
    assert_eq!(rebuilt.boundary, Some(CacheBoundary::Rebuild));
    assert_eq!(rebuilt.key, changed_prefix.key);
    let (_, after) = turn(&restarted, &s.id, "Then again.").await;
    assert_eq!((after.boundary, &after.key), (None, &changed_prefix.key));

    // Scope: another task's session and another Chum with the same prefix never share a key, and the key
    // carries nothing readable (§7.6 rule 4).
    let other = r.task(&r.chum, json!({}));
    let s2 = m
        .create(r.session(&r.chum, SessionKind::Task, Some(&other)))
        .await
        .unwrap();
    let (_, other_task) = turn(&m, &s2.id, "Start.").await;
    let second_chum = r.sc.add_chum().unwrap();
    let theirs = r.task(&second_chum, json!({}));
    let s3 = m
        .create(r.session(&second_chum, SessionKind::Task, Some(&theirs)))
        .await
        .unwrap();
    let (_, other_chum) = turn(&m, &s3.id, "Start.").await;
    let keys = [&after.key, &other_task.key, &other_chum.key];
    assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2]);
    for k in keys {
        let k = k.to_string();
        assert!(k.starts_with("oc_") && k.len() == 43);
        for leak in [
            r.chum.id.as_str(),
            second_chum.id.as_str(),
            s.id.as_str(),
            "inst-test",
            "gpt-6-luna",
        ] {
            assert!(!k.contains(leak), "{k} contains {leak}");
        }
    }
}

#[tokio::test]
async fn sc_30_the_base_continuation_survives_specialist_work_and_rotation_is_a_recorded_boundary() {
    let r = Rig::new("supported", true);
    let m = r.manager(3);
    let base = m
        .create(r.session(&r.chum, SessionKind::Conversation, None))
        .await
        .unwrap();
    let (_, b1) = turn(&m, &base.id, "Routine one.").await;
    // A task needing a specialist runs in its own session on its own model and key (no cross-model reuse).
    let hard = r.task(&r.chum, json!({"need": "hard_code"}));
    let spec = m
        .create(r.session(&r.chum, SessionKind::Task, Some(&hard)))
        .await
        .unwrap();
    let (_, t1) = turn(&m, &spec.id, "Fix the parser.").await;
    assert_eq!(t1.boundary, Some(CacheBoundary::NewContinuation));
    assert_ne!(t1.key, b1.key);
    assert_eq!(
        r.continuation(&spec.id, ModelFamily::Terra).model_id.as_str(),
        "gpt-6.1-terra"
    );
    // Back on the base: the base continuation appends under its key, untouched by the specialist.
    let (_, b2) = turn(&m, &base.id, "Routine two.").await;
    assert_eq!((b2.boundary, &b2.key), (None, &b1.key));
    let models: Vec<String> = r
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|(_, m, _)| m.clone())
        .collect();
    assert_eq!(models, ["gpt-6-luna", "gpt-6.1-terra", "gpt-6-luna"]);

    // The third base turn reaches the continuation limit: the successor's first turn is a rotation
    // boundary. Its prefix is unchanged, so it keeps the key, with its counts started again.
    let rotated = m
        .send(&base.id, "Routine three.", TurnHandlers::default())
        .await
        .unwrap()
        .rotated_to
        .expect("rotated at the turn limit");
    let (_, after) = turn(&m, &rotated, "Routine four.").await;
    assert_eq!(after.boundary, Some(CacheBoundary::Rotation));
    assert_eq!(after.key, b1.key);
    let successor = r.continuation(&rotated, ModelFamily::Luna);
    assert_eq!(successor.turns.get(), 1);
    assert_eq!(r.continuation(&base.id, ModelFamily::Luna).turns.get(), 3);
}

#[tokio::test]
async fn an_unverified_control_is_recorded_but_never_sent_and_cache_state_never_changes_the_work() {
    // Unverified (the bridge today) and unsupported controls: keys are recorded for accounting only.
    for support in ["unverified", "unsupported"] {
        let r = Rig::new(support, true);
        let m = r.manager(40);
        let s = m
            .create(r.session(&r.chum, SessionKind::Conversation, None))
            .await
            .unwrap();
        let (_, c) = turn(&m, &s.id, "Hello.").await;
        assert!(!c.sent, "{support}");
        assert_eq!(r.asked.lock().unwrap()[0].2, None, "{support}");
        assert_eq!(r.continuation(&s.id, ModelFamily::Luna).cache_key, c.key);
    }
    // Warm, evicted (no cache reads reported on an append) and unmeasured caches: the same answers and the
    // same boundaries; only the reported counters differ.
    let mut runs = vec![];
    for (cached, evict) in [(true, false), (false, false), (true, true)] {
        let r = Rig::with_eviction("supported", cached, evict);
        let m = r.manager(40);
        let s = m
            .create(r.session(&r.chum, SessionKind::Conversation, None))
            .await
            .unwrap();
        let mut seen = vec![];
        for text in ["One.", "Two.", "Three."] {
            let (t, c) = turn(&m, &s.id, text).await;
            let cache_reads = t.result.usage[0].usage.cached_input_tokens.map(|n| n.get());
            seen.push((t.result.text.clone(), c.boundary, cache_reads));
        }
        runs.push(seen);
    }
    let strip = |run: &Vec<(String, Option<CacheBoundary>, Option<u64>)>| {
        run.iter().map(|(t, b, _)| (t.clone(), *b)).collect::<Vec<_>>()
    };
    assert_eq!(strip(&runs[0]), strip(&runs[1]));
    assert_eq!(strip(&runs[0]), strip(&runs[2]));
    assert_eq!(runs[0][0].2, Some(0), "a cold start reads nothing from the cache");
    assert!(runs[0][1].2.unwrap() > 0, "a warm append reports cache reads");
    assert_eq!(runs[1][1].2, None, "an unmeasured cache is unavailable, not zero");
    // An evicted cache shows as a warm append (no boundary) that read nothing: a miss to investigate,
    // never a reason to fail or repeat the turn.
    assert_eq!((runs[2][1].1, runs[2][1].2), (None, Some(0)));
}
