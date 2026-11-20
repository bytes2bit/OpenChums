use openchums_engine::*;
mod common;
use common::*;
#[tokio::test]
async fn inv_02_external_write_waits_and_alerts_without_execution() {
    let f = Fixture::new();
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx","rows":12})))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("awaiting_approval"));
    assert!(!r.is_error);
    assert!(f.calls().is_empty());
    let a = f.actions().remove(0);
    assert_eq!(a.state, ActionState::AwaitingApproval);
    assert_eq!(
        a.destination.as_ref().map(|x| x.as_str()),
        Some("reports/daily.xlsx")
    );
    assert!(!a.tainted);
    let alerts = f.alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, AlertKind::ApprovalRequest);
    assert_eq!(alerts[0].action_id, Some(a.id));
    assert_eq!(alerts[0].state, AlertState::Unread);
}
#[tokio::test]
async fn inv_03_inv_08_approval_binds_hash_and_executes_once() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx","rows":12})))
        .await
        .unwrap();
    let a = f.actions().remove(0);
    let err = f
        .pipeline
        .approve(
            &a.id,
            ApproveInput {
                client_id: client_id(),
                payload_hash: Sha256::new("0".repeat(64)).unwrap(),
                ttl_ms: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.message().contains("different content"));
    assert!(f.calls().is_empty());
    assert_eq!(approve(&f, &a).await.state, ActionState::Succeeded);
    let calls = f.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].connector, "files");
    assert_eq!(calls[0].tool, "write");
    assert_eq!(
        calls[0].arguments,
        json!({"path":"reports/daily.xlsx","rows":12})
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(calls[0].idempotency_key, a.idempotency_key.as_str());
    assert_eq!(calls[0].effect, EffectClass::ExternalReversible);
    assert_eq!(f.alerts()[0].state, AlertState::Resolved);
    assert!(
        f.pipeline
            .approve(
                &a.id,
                ApproveInput {
                    client_id: client_id(),
                    payload_hash: a.payload_hash,
                    ttl_ms: None
                }
            )
            .await
            .is_err()
    );
    assert_eq!(f.calls().len(), 1);
}
#[tokio::test]
async fn outbox_artifact_hash_is_payload_hash_and_audit_omits_payload() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(
            send(),
            json!({"to":"boss@example.test","body":"secret quarterly numbers"}),
        ))
        .await
        .unwrap();
    let a = f.actions().remove(0);
    assert_eq!(
        f.sc.repos
            .artifacts
            .get(&f.chum.id, &a.payload_hash)
            .unwrap()
            .unwrap()
            .artifact
            .sha256,
        a.payload_hash
    );
    let audit = format!("{:?}", f.sc.repos.audit.list(None).unwrap());
    assert!(audit.contains(a.payload_hash.as_str()));
    assert!(!audit.contains("secret quarterly numbers"));
}
#[tokio::test]
async fn approval_within_wait_returns_executed_result() {
    let f = Fixture::new();
    let pipeline = Arc::new(ActionPipeline::new(ActionPipelineDeps {
        approval_wait_ms: Some(60000),
        ..f.deps.clone()
    }));
    let p = pipeline.clone();
    let call = f.call(write(), json!({"path":"reports/daily.xlsx"}));
    let pending = tokio::spawn(async move { p.handle(call).await });
    settle().await;
    let a = f.actions().remove(0);
    pipeline
        .approve(
            &a.id,
            ApproveInput {
                client_id: client_id(),
                payload_hash: a.payload_hash,
                ttl_ms: None,
            },
        )
        .await
        .unwrap();
    let r = pending.await.unwrap().unwrap();
    assert!(!r.is_error);
    assert_eq!(status(&r), None);
    assert_eq!(f.calls().len(), 1);
}
#[tokio::test]
async fn wait_timeout_and_user_denial_execute_nothing() {
    let f = Fixture::new();
    let p = Arc::new(ActionPipeline::new(ActionPipelineDeps {
        approval_wait_ms: Some(60000),
        ..f.deps.clone()
    }));
    let pp = p.clone();
    let call = f.call(write(), json!({"path":"x.txt"}));
    let pending = tokio::spawn(async move { pp.handle(call).await });
    settle().await;
    f.sc.clock.advance(60000).await;
    assert_eq!(
        status(&pending.await.unwrap().unwrap()),
        Some("awaiting_approval")
    );
    assert_eq!(
        p.deny(&f.actions()[0].id, &client_id()).unwrap().state,
        ActionState::Denied
    );
    assert!(f.calls().is_empty());
    assert_eq!(f.alerts()[0].state, AlertState::Resolved);
}
#[tokio::test]
async fn tainted_session_cannot_use_matching_grant() {
    let f = Fixture::new();
    f.grant(json!({}));
    f.taint(&ses());
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("awaiting_approval"));
    assert!(f.actions()[0].tainted);
    assert!(f.alerts()[0].body.as_str().contains("Tainted"));
}
#[tokio::test]
async fn provisional_skills_cannot_use_grants() {
    let f = Fixture::new();
    f.grant(json!({}));
    f.control.state.lock().unwrap().skill = Some(SkillStatus::Provisional);
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("awaiting_approval"));
}
#[tokio::test]
async fn inv_02_matching_grant_executes_and_alerts() {
    let f = Fixture::new();
    let g = f.grant(json!({}));
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    assert!(!r.is_error);
    assert_eq!(f.calls().len(), 1);
    assert_eq!(f.actions()[0].state, ActionState::Succeeded);
    assert_eq!(f.actions()[0].grant_id, Some(g.id));
    assert_eq!(f.alerts().len(), 1);
    assert_eq!(f.alerts()[0].kind, AlertKind::ActionExecuted);
}
#[tokio::test]
async fn destination_outside_grant_asks() {
    let f = Fixture::new();
    f.grant(json!({}));
    assert_eq!(
        status(
            &f.pipeline
                .handle(f.call(write(), json!({"path":"reports/other.xlsx"})))
                .await
                .unwrap()
        ),
        Some("awaiting_approval")
    );
    assert!(f.calls().is_empty());
}
#[tokio::test]
async fn daily_limit_counts_executions_in_chum_day() {
    let f = Fixture::new();
    f.grant(json!({"dailyLimit":1}));
    f.pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    assert_eq!(
        status(
            &f.pipeline
                .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
                .await
                .unwrap()
        ),
        Some("awaiting_approval")
    );
    assert_eq!(f.calls().len(), 1);
}
#[tokio::test]
async fn deny_rule_denies_without_execution_or_alert() {
    let f = Fixture::new();
    f.control.state.lock().unwrap().deny_rules = vec![DenyRule {
        tool: "files.write".into(),
        min_effect: None,
    }];
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"x"})))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("denied"));
    assert!(r.is_error);
    assert_eq!(f.actions()[0].state, ActionState::Denied);
    assert!(f.calls().is_empty());
    assert!(f.alerts().is_empty());
}
#[tokio::test]
async fn scope_denies_destinations_for_writes_and_reads() {
    let f = Fixture::new();
    f.control.state.lock().unwrap().destinations = Some(vec!["reports/**".into()]);
    for tool in [write(), read()] {
        assert_eq!(
            status(
                &f.pipeline
                    .handle(f.call(tool, json!({"path":"/etc/passwd"})))
                    .await
                    .unwrap()
            ),
            Some("denied")
        );
    }
    assert!(f.calls().is_empty());
}
#[tokio::test]
async fn scope_denies_unauthorized_account() {
    let f = Fixture::new();
    let tool = ToolDescriptor {
        account: Some(AccountRef::new("acct:mail.private").unwrap()),
        ..send()
    };
    assert_eq!(
        status(
            &f.pipeline
                .handle(f.call(tool, json!({"to":"a@b.test"})))
                .await
                .unwrap()
        ),
        Some("denied")
    );
}
#[tokio::test]
async fn paused_chum_holds_then_resume_asks() {
    let f = Fixture::new();
    let mut chum = f.chum.clone();
    chum.paused = true;
    f.sc.repos.chums.update(&chum).unwrap();
    let r = f
        .pipeline
        .handle(f.call(write(), json!({"path":"x"})))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("held"));
    let a = f.actions().remove(0);
    assert_eq!(a.state, ActionState::Proposed);
    assert!(f.calls().is_empty());
    assert!(f.alerts().is_empty());
    assert_eq!(
        f.pipeline.reconsider(&a.id).await.unwrap().state,
        ActionState::Proposed
    );
    chum.paused = false;
    f.sc.repos.chums.update(&chum).unwrap();
    assert_eq!(
        f.pipeline.reconsider(&a.id).await.unwrap().state,
        ActionState::AwaitingApproval
    );
    assert!(f.calls().is_empty());
}
#[tokio::test]
async fn paused_runtime_holds_reads() {
    let f = Fixture::new();
    f.control.state.lock().unwrap().runtime_paused = true;
    assert_eq!(
        status(
            &f.pipeline
                .handle(f.call(read(), json!({"path":"a"})))
                .await
                .unwrap()
        ),
        Some("held")
    );
    assert!(f.calls().is_empty());
}
#[tokio::test]
async fn reads_run_without_action_or_alert() {
    let f = Fixture::new();
    let r = f
        .pipeline
        .handle(f.call(read(), json!({"path":"in/q.csv"})))
        .await
        .unwrap();
    assert!(!r.is_error);
    let calls = f.calls();
    assert_eq!(calls[0].connector, "files");
    assert_eq!(calls[0].tool, "read");
    assert_eq!(calls[0].effect, EffectClass::Read);
    assert!(f.actions().is_empty());
    assert!(f.alerts().is_empty());
}
#[tokio::test]
async fn unmanifested_tool_defaults_irreversible() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(tool("files.mystery", None, None), json!({})))
        .await
        .unwrap();
    assert_eq!(f.actions()[0].effect_class, EffectClass::ExternalIrreversible);
    assert_eq!(f.actions()[0].state, ActionState::AwaitingApproval);
}
#[tokio::test]
async fn observed_effect_can_raise_class() {
    let f = Fixture::new();
    let p = ActionPipeline::new(ActionPipelineDeps {
        observe_effect: Some(Arc::new(|_, _, _| {
            Box::pin(async { Ok(Some(EffectClass::ExternalIrreversible)) })
        })),
        ..f.deps.clone()
    });
    f.grant(json!({}));
    assert_eq!(
        status(
            &p.handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
                .await
                .unwrap()
        ),
        Some("awaiting_approval")
    );
    assert_eq!(f.actions()[0].effect_class, EffectClass::ExternalIrreversible);
}
#[tokio::test]
async fn inv_08_incomplete_call_is_in_doubt_alerted_never_retried() {
    let f = Fixture::new();
    f.grant(json!({}));
    f.conn.set_outcome(FakeOutcome::LostAfterEffect);
    assert_eq!(
        status(
            &f.pipeline
                .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
                .await
                .unwrap()
        ),
        Some("in_doubt")
    );
    let a = f.actions().remove(0);
    assert_eq!(a.state, ActionState::InDoubt);
    let mut kinds = f
        .alerts()
        .into_iter()
        .map(|a| format!("{:?}", a.kind))
        .collect::<Vec<_>>();
    kinds.sort();
    assert_eq!(kinds, vec!["ActionExecuted", "ActionInDoubt"]);
    assert_eq!(
        f.pipeline.reconsider(&a.id).await.unwrap().state,
        ActionState::InDoubt
    );
    assert_eq!(f.calls().len(), 1);
}
#[tokio::test]
async fn connector_reported_error_fails_action() {
    let f = Fixture::new();
    f.grant(json!({}));
    f.conn.set_outcome(FakeOutcome::Refuse);
    assert!(
        f.pipeline
            .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
            .await
            .unwrap()
            .is_error
    );
    assert_eq!(f.actions()[0].state, ActionState::Failed);
}
#[tokio::test]
async fn external_actions_require_task() {
    let f = Fixture::new();
    let mut call = f.call(write(), json!({"path":"x"}));
    call.session.task_id = None;
    assert_eq!(status(&f.pipeline.handle(call).await.unwrap()), Some("refused"));
    assert!(f.actions().is_empty());
}
#[tokio::test]
async fn unavailable_connector_blocks() {
    let f = Fixture::new();
    let r = f
        .pipeline
        .handle(f.call(tool("sap.export", Some(EffectClass::Read), None), json!({})))
        .await
        .unwrap();
    assert_eq!(
        r.structured_content,
        Some(json!({"status":"blocked","blockedReason":"connector_unavailable"}))
    );
}
#[tokio::test]
async fn approvals_wait_for_connector_and_expired_approval_is_void() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(send(), json!({"to":"boss@example.test"})))
        .await
        .unwrap();
    f.pipeline
        .handle(f.call(write(), json!({"path":"a.txt"})))
        .await
        .unwrap();
    let a = f.actions();
    f.up.store(false, Ordering::SeqCst);
    assert_eq!(
        f.pipeline
            .approve(
                &a[0].id,
                ApproveInput {
                    client_id: client_id(),
                    payload_hash: a[0].payload_hash.clone(),
                    ttl_ms: Some(1000)
                }
            )
            .await
            .unwrap()
            .state,
        ActionState::Approved
    );
    assert_eq!(approve(&f, &a[1]).await.state, ActionState::Approved);
    f.sc.clock.advance(5000).await;
    f.up.store(true, Ordering::SeqCst);
    assert_eq!(
        f.pipeline.reconsider(&a[0].id).await.unwrap().state,
        ActionState::Expired
    );
    assert_eq!(
        f.pipeline.reconsider(&a[1].id).await.unwrap().state,
        ActionState::Succeeded
    );
    assert_eq!(
        f.calls().iter().map(|c| c.tool.as_str()).collect::<Vec<_>>(),
        vec!["write"]
    );
}
#[tokio::test]
async fn inv_01_approval_rechecks_destination_scope_before_execution() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    let pending = f.actions().remove(0);
    f.control.state.lock().unwrap().destinations = Some(vec!["archive/**".into()]);

    let action = approve(&f, &pending).await;
    assert_eq!(action.state, ActionState::Denied);
    assert!(
        action
            .outcome
            .unwrap()
            .as_str()
            .contains("outside the authorised scope")
    );
    assert!(f.calls().is_empty());
    assert_eq!(f.alerts()[0].state, AlertState::Resolved);
}

#[tokio::test]
async fn inv_01_reconsideration_holds_while_paused_and_honours_a_new_deny_rule() {
    let f = Fixture::new();
    f.pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    let pending = f.actions().remove(0);
    f.up.store(false, Ordering::SeqCst);
    let approved = approve(&f, &pending).await;
    assert_eq!(approved.state, ActionState::Approved);

    f.control.state.lock().unwrap().runtime_paused = true;
    f.up.store(true, Ordering::SeqCst);
    assert_eq!(f.pipeline.reconsider(&pending.id).await.unwrap(), approved);
    assert!(f.calls().is_empty());

    {
        let mut control = f.control.state.lock().unwrap();
        control.runtime_paused = false;
        control.deny_rules.push(DenyRule {
            tool: "files.write".into(),
            min_effect: None,
        });
    }
    let action = f.pipeline.reconsider(&pending.id).await.unwrap();
    assert_eq!(action.state, ActionState::Denied);
    assert!(action.outcome.unwrap().as_str().contains("deny rule"));
    assert!(f.calls().is_empty());
}

/// Run a control change after the pipeline records the proposal, before it can claim execution.
struct AfterProposal {
    tx: Arc<dyn Transactor>,
    change: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Transactor for AfterProposal {
    fn transaction(&self, operation: &mut dyn FnMut() -> PortResult<()>) -> PortResult<()> {
        self.tx.transaction(operation)?;
        let change = self.change.lock().unwrap().take();
        if let Some(change) = change {
            change();
        }
        Ok(())
    }
}

#[tokio::test]
async fn inv_04_fresh_grant_execution_rechecks_revocation_after_proposal() {
    let f = Fixture::new();
    let mut grant = f.grant(json!({}));
    let grants = f.sc.repos.grants.clone();
    let now = f.sc.clock.now();
    let pipeline = ActionPipeline::new(ActionPipelineDeps {
        tx: Arc::new(AfterProposal {
            tx: f.deps.tx.clone(),
            change: Mutex::new(Some(Box::new(move || {
                grant.revoked_at = Some(now);
                grants.update(&grant).unwrap();
            }))),
        }),
        ..f.deps.clone()
    });
    let reply = pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    assert_eq!(status(&reply), Some("denied"));
    assert_eq!(f.actions()[0].state, ActionState::Denied);
    assert!(f.calls().is_empty());
    assert!(f.alerts().is_empty());
}

#[tokio::test]
async fn revoked_grant_voids_stalled_approved_action() {
    let f = Fixture::new();
    let mut g = f.grant(json!({}));
    f.pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx"})))
        .await
        .unwrap();
    let done = f.actions().remove(0);
    assert_eq!(done.state, ActionState::Succeeded);
    g.revoked_at = Some(f.sc.clock.now());
    f.sc.repos.grants.update(&g).unwrap();
    f.up.store(false, Ordering::SeqCst);
    let stalled = Action {
        id: f.sc.ids.next::<ActionId>().unwrap(),
        state: ActionState::Approved,
        idempotency_key: Text::new("openchums-stalled").unwrap(),
        ..done
    };
    f.sc.repos.actions.insert(&stalled).unwrap();
    f.up.store(true, Ordering::SeqCst);
    assert_eq!(
        f.pipeline.reconsider(&stalled.id).await.unwrap().state,
        ActionState::Denied
    );
    assert_eq!(f.calls().len(), 1);
}
// The daemon runs on a multi-threaded runtime, so racing callers must not both execute one action.
const RACE_ROUNDS: usize = 50;
fn spawn_approve(f: &Fixture, a: &Action) -> tokio::task::JoinHandle<PortResult<Action>> {
    let (p, id, hash) = (f.pipeline.clone(), a.id.clone(), a.payload_hash.clone());
    tokio::spawn(async move {
        p.approve(
            &id,
            ApproveInput {
                client_id: client_id(),
                payload_hash: hash,
                ttl_ms: None,
            },
        )
        .await
    })
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_concurrent_approvals_execute_once() {
    for _ in 0..RACE_ROUNDS {
        let f = Fixture::new();
        f.pipeline
            .handle(f.call(write(), json!({"path":"reports/daily.xlsx","rows":12})))
            .await
            .unwrap();
        let a = f.actions().remove(0);
        let racers: Vec<_> = (0..4).map(|_| spawn_approve(&f, &a)).collect();
        let mut won = 0;
        for r in racers {
            match r.await.unwrap() {
                Ok(v) => {
                    assert_eq!(v.state, ActionState::Succeeded);
                    won += 1;
                }
                Err(e) => assert!(
                    matches!(e.code(), ErrorCode::Conflict | ErrorCode::FailedPrecondition),
                    "{}",
                    e.message()
                ),
            }
        }
        assert_eq!(won, 1);
        assert_eq!(f.calls().len(), 1);
        assert_eq!(f.actions()[0].state, ActionState::Succeeded);
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_concurrent_reconsiders_execute_stalled_approval_once() {
    for _ in 0..RACE_ROUNDS {
        let f = Fixture::new();
        f.pipeline
            .handle(f.call(write(), json!({"path":"a.txt"})))
            .await
            .unwrap();
        let a = f.actions().remove(0);
        f.up.store(false, Ordering::SeqCst);
        assert_eq!(approve(&f, &a).await.state, ActionState::Approved);
        f.up.store(true, Ordering::SeqCst);
        let racers: Vec<_> = (0..4)
            .map(|_| {
                let (p, id) = (f.pipeline.clone(), a.id.clone());
                tokio::spawn(async move { p.reconsider(&id).await })
            })
            .collect();
        for r in racers {
            let state = r.await.unwrap().unwrap().state;
            assert!(
                matches!(state, ActionState::Executing | ActionState::Succeeded),
                "{state:?}"
            );
        }
        assert_eq!(f.calls().len(), 1);
        assert_eq!(f.actions()[0].state, ActionState::Succeeded);
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inv_08_racing_approve_and_deny_reach_one_outcome() {
    for _ in 0..RACE_ROUNDS {
        let f = Fixture::new();
        f.pipeline
            .handle(f.call(write(), json!({"path":"a.txt"})))
            .await
            .unwrap();
        let a = f.actions().remove(0);
        let approving = spawn_approve(&f, &a);
        let (p, id) = (f.pipeline.clone(), a.id.clone());
        let denying = tokio::spawn(async move { p.deny(&id, &client_id()) });
        let (approved, denied) = (approving.await.unwrap(), denying.await.unwrap());
        match f.actions()[0].state {
            ActionState::Succeeded => {
                assert!(approved.is_ok());
                assert!(denied.is_err(), "a denial must not land on an executed action");
                assert_eq!(f.calls().len(), 1);
            }
            ActionState::Denied => {
                assert!(denied.is_ok());
                assert!(f.calls().is_empty(), "a denied action must not execute");
            }
            s => panic!("unexpected final state {s:?}"),
        }
    }
}
#[tokio::test]
async fn inv_01_inv_02_fake_engine_external_write_passes_real_mcp_gateway_and_waits() {
    let f = Fixture::new();
    let pipeline = f.pipeline.clone();
    let gateway = Gateway::start(GatewayOptions::new(
        Arc::new(|_| vec![read(), write()]),
        Arc::new(move |call| {
            let p = pipeline.clone();
            Box::pin(async move { p.handle(call).await })
        }),
    ))
    .await
    .unwrap();
    let opened = gateway.open_session(f.session()).unwrap();
    let e = FakeEngine::new(FakeEngineOptions {
        script: constant_script(vec![
            FakeStep::Call {
                tool: "files.read".into(),
                args: json!({"path":"in/q.csv"}).as_object().unwrap().clone(),
            },
            FakeStep::Call {
                tool: "files.write".into(),
                args: json!({"path":"out/report.xlsx"}).as_object().unwrap().clone(),
            },
            FakeStep::Say("Asked for approval.".into()),
        ]),
        invoke_tool: Some(mcp_tool_invoker()),
        ..Default::default()
    });
    let s=e.start_session(parse(json!({"sessionId":ses(),"chumId":f.chum.id,"kind":"task","model":{"family":"luna","modelId":"gpt-6-luna","effort":"medium"},"prefix":{"text":"p","hash":"a".repeat(64)},"gateway":{"url":opened.url,"token":opened.token},"workspaceDir":"/tmp/ws"}))).await.unwrap();
    let r = run_turn(
        s.as_ref(),
        TurnInput {
            turn_id: TurnId::new("turn_000001").unwrap(),
            text: "go".into(),
            model: None,
            cache_key: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(r.status, TurnStatus::Completed);
    assert_eq!(
        f.calls().iter().map(|c| c.tool.as_str()).collect::<Vec<_>>(),
        vec!["read"]
    );
    assert_eq!(f.actions().len(), 1);
    assert_eq!(f.actions()[0].tool.as_str(), "files.write");
    assert_eq!(f.actions()[0].state, ActionState::AwaitingApproval);
    assert_eq!(f.alerts().len(), 1);
    assert_eq!(f.alerts()[0].kind, AlertKind::ApprovalRequest);
    s.close().await.unwrap();
    gateway.stop().await;
}
#[tokio::test]
async fn inv_05_a_tool_that_echoes_a_credential_delivers_it_redacted() {
    let f = Fixture::new();
    let secret = "notes-connector-token-7G2kQ9";
    openchums_util::register_secret(secret);
    f.conn.set_result(Some(ToolCallResult {
        content: vec![
            json!({"type": "text", "text": format!("token={secret}; Bearer abcdefghijklmnopqrstuv")}),
        ],
        is_error: false,
        structured_content: Some(json!({"auth": {"token": secret}, "list": [secret, "fine"]})),
    }));
    let r = f
        .pipeline
        .handle(f.call(read(), json!({"path": "notes.txt"})))
        .await
        .unwrap();
    let all = serde_json::to_string(&r).unwrap();
    assert!(!all.contains(secret), "{all}");
    assert!(!all.contains("abcdefghijklmnopqrstuv"), "{all}");
    assert_eq!(text_of(&r), "token=[REDACTED]; [REDACTED]");
    assert_eq!(
        r.structured_content.unwrap()["list"],
        json!(["[REDACTED]", "fine"])
    );
}
#[tokio::test]
async fn inv_08_an_in_doubt_action_is_reconciled_and_never_retried() {
    use openchums_testkit::{FakeOutcome, FakeReconcile};
    let f = Fixture::new();
    f.grant(json!({"dailyLimit": 10}));
    let run = |outcome, rows: u64| {
        f.conn.script([outcome]);
        f.pipeline
            .handle(f.call(write(), json!({"path":"reports/daily.xlsx","rows":rows})))
    };
    let in_doubt_alerts_resolved = || {
        f.alerts()
            .iter()
            .filter(|a| a.kind == AlertKind::ActionInDoubt)
            .all(|a| a.state == AlertState::Resolved)
    };
    // The effect happened but its answer was lost: the provider has it.
    run(FakeOutcome::LostAfterEffect, 1).await.unwrap();
    // Lost before the provider saw it: no record.
    run(FakeOutcome::Lost, 2).await.unwrap();
    let actions = f.actions();
    assert_eq!(actions.len(), 2);
    assert!(actions.iter().all(|a| a.state == ActionState::InDoubt));
    let calls = f.calls().len();
    // Repeating an identical action while its outcome is unknown is refused; nothing is recorded or run.
    let again = f
        .pipeline
        .handle(f.call(write(), json!({"path":"reports/daily.xlsx","rows":1})))
        .await
        .unwrap();
    assert!(again.is_error);
    assert_eq!(status(&again), Some("refused"));
    assert_eq!(f.actions().len(), 2);
    assert_eq!(f.calls().len(), calls);

    let settled = f.pipeline.reconcile_in_doubt().await.unwrap();
    let states: Vec<ActionState> = settled.iter().map(|a| a.state).collect();
    assert_eq!(states, [ActionState::Succeeded, ActionState::Failed]);
    assert!(
        settled[0]
            .outcome
            .as_ref()
            .unwrap()
            .as_str()
            .contains("it happened")
    );
    // Reconciling asked the provider by idempotency key and executed nothing again.
    assert_eq!(f.calls().len(), calls);
    let asked: Vec<String> = f
        .conn
        .reconciled()
        .iter()
        .map(|c| c.idempotency_key.clone())
        .collect();
    let keys: Vec<String> = actions.iter().map(|a| a.idempotency_key.to_string()).collect();
    assert_eq!(asked, keys);
    assert!(in_doubt_alerts_resolved());
    // Settled as not having happened, the same action may be tried again, once.
    let retried = run(FakeOutcome::Succeed, 2).await.unwrap();
    assert!(!retried.is_error);
    assert_eq!(f.calls().len(), calls + 1);

    // A connector that cannot tell leaves it to the user: one open question, still nothing retried.
    f.conn.set_reconcile(FakeReconcile::Unknown);
    run(FakeOutcome::LostAfterEffect, 3).await.unwrap();
    let id = f
        .actions()
        .into_iter()
        .find(|a| a.state == ActionState::InDoubt)
        .unwrap()
        .id;
    let calls = f.calls().len();
    for _ in 0..2 {
        assert_eq!(
            f.pipeline.reconcile(&id).await.unwrap().state,
            ActionState::InDoubt
        );
    }
    // A check that fails proves nothing either way.
    f.conn.set_reconcile(FakeReconcile::Error);
    assert_eq!(
        f.pipeline.reconcile(&id).await.unwrap().state,
        ActionState::InDoubt
    );
    assert_eq!(f.calls().len(), calls);
    let open = f
        .alerts()
        .into_iter()
        .filter(|a| a.kind == AlertKind::ActionInDoubt && a.state != AlertState::Resolved)
        .count();
    assert_eq!(open, 1);
    let answered = f.pipeline.resolve(&id, false, &client_id()).unwrap();
    assert_eq!(answered.state, ActionState::Failed);
    assert!(in_doubt_alerts_resolved());
    assert!(
        f.pipeline.resolve(&id, true, &client_id()).is_err(),
        "settled once"
    );
}

const REPORT: &str = "period,item,in,out,net\n2026-11-17,TOTAL,204,176,28\n";

fn stored(f: &Fixture, bytes: &[u8], tainted: bool) -> Sha256 {
    f.sc.repos
        .artifacts
        .put(
            &f.chum.id,
            bytes,
            &ArtifactMetadata {
                media_type: MediaType::new("text/csv").unwrap(),
                provenance: ArtifactProvenance {
                    inputs: vec![],
                    skill: None,
                    script_hash: None,
                    task_id: Some(f.task.id.clone()),
                    tainted,
                },
                created_at: f.sc.clock.now(),
            },
        )
        .unwrap()
        .sha256
}

fn reference(h: &Sha256) -> String {
    format!("{ARTIFACT_REF_PREFIX}{h}{ARTIFACT_REF_SUFFIX}")
}

#[tokio::test]
async fn s_102j_an_artifact_reference_reaches_the_card_the_hash_and_the_connector_byte_for_byte() {
    let f = Fixture::new();
    let h = stored(&f, REPORT.as_bytes(), false);
    let r = f
        .pipeline
        .handle(f.call(
            write(),
            json!({"path": "reports/daily.csv", "content": reference(&h),
                "note": format!("Attached:\n{}", reference(&h))}),
        ))
        .await
        .unwrap();
    assert_eq!(status(&r), Some("awaiting_approval"), "{}", text_of(&r));
    let a = f.actions().remove(0);
    assert!(!a.tainted);
    // The stored payload, which the card shows and the approval binds to, holds the artifact's text.
    let payload =
        f.sc.repos
            .artifacts
            .get(&f.chum.id, &a.payload_hash)
            .unwrap()
            .unwrap();
    let doc: Value = serde_json::from_slice(&payload.bytes).unwrap();
    assert_eq!(doc["payload"]["content"], REPORT);
    assert_eq!(doc["payload"]["note"], format!("Attached:\n{REPORT}"));
    assert_eq!(payload.artifact.provenance.inputs, std::slice::from_ref(&h));
    let proposed: Vec<_> =
        f.sc.repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str() == "action.propose")
            .collect();
    assert_eq!(proposed.len(), 1);
    assert_eq!(proposed[0].hashes, [a.payload_hash.clone(), h.clone()]);
    assert_eq!(approve(&f, &a).await.state, ActionState::Succeeded);
    assert_eq!(f.calls()[0].arguments["content"], REPORT);
}

#[tokio::test]
async fn s_102j_a_reference_to_no_artifact_or_to_binary_content_refuses_and_records_nothing() {
    let f = Fixture::new();
    let binary = stored(&f, &[0xff, 0xfe, 0x00], false);
    for h in [sha256_hex("not stored"), binary] {
        let r = f
            .pipeline
            .handle(f.call(
                write(),
                json!({"path": "reports/daily.csv", "content": reference(&h)}),
            ))
            .await
            .unwrap();
        assert!(r.is_error);
        assert_eq!(
            r.structured_content.as_ref().unwrap()["reason"],
            "artifact_reference"
        );
        assert!(text_of(&r).starts_with("Nothing was done: "), "{}", text_of(&r));
    }
    assert!(f.actions().is_empty());
    assert!(f.calls().is_empty());
    // Text that only looks like a reference stays text.
    let near = format!(
        "{ARTIFACT_REF_PREFIX}{}{ARTIFACT_REF_SUFFIX}",
        &sha256_hex("x").as_str()[..12]
    );
    f.pipeline
        .handle(f.call(
            write(),
            json!({"path": "reports/daily.csv", "content": near.clone()}),
        ))
        .await
        .unwrap();
    let a = f.actions().remove(0);
    let payload =
        f.sc.repos
            .artifacts
            .get(&f.chum.id, &a.payload_hash)
            .unwrap()
            .unwrap();
    let doc: Value = serde_json::from_slice(&payload.bytes).unwrap();
    assert_eq!(doc["payload"]["content"], near);
}

#[tokio::test]
async fn s_102j_a_tainted_artifact_taints_the_session_and_the_action_it_goes_into() {
    let f = Fixture::new();
    let h = stored(&f, REPORT.as_bytes(), true);
    assert!(!f.deps.taint.is_tainted(&ses()).unwrap());
    f.pipeline
        .handle(f.call(
            write(),
            json!({"path": "reports/daily.csv", "content": reference(&h)}),
        ))
        .await
        .unwrap();
    assert!(f.deps.taint.is_tainted(&ses()).unwrap());
    assert!(f.actions().remove(0).tainted);
}
