mod common;
use common::*;
#[test]
fn runtime_surface_is_sorted_and_only_read_or_internal() {
    let tools = runtime_tools();
    assert_eq!(
        tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        vec![
            "chum.artifact.get",
            "chum.artifact.put",
            "chum.ask_user",
            "chum.memory.propose",
            "chum.memory.search",
            "chum.skill.draft",
            "chum.skill.preview",
            "chum.skill.read_draft",
            "chum.skill.run",
            "chum.task.start",
            "chum.task.update"
        ]
    );
    assert!(
        tools
            .iter()
            .all(|t| matches!(t.effect, Some(EffectClass::Read | EffectClass::Internal)))
    );
}
#[test]
fn inv_04_tools_and_arguments_cannot_carry_authority() {
    let forbidden = [
        "approv",
        "grant",
        "polic",
        "scope",
        "permission",
        "allow",
        "authoriz",
        "authoris",
    ];
    for t in runtime_tools() {
        assert!(
            !forbidden
                .iter()
                .any(|s| t.name.as_str().to_ascii_lowercase().contains(s))
        );
        assert_eq!(t.input_schema["additionalProperties"], false);
        for name in t.input_schema["properties"].as_object().unwrap().keys() {
            if name != "scope" {
                assert!(!forbidden.iter().any(|s| name.to_ascii_lowercase().contains(s)));
            }
        }
    }
}
#[tokio::test]
async fn inv_05_stored_secret_never_appears_in_runtime_tool_results() {
    assert!(!runtime_tools().iter().any(|t| {
        ["secret", "credential", "token", "password", "key"]
            .iter()
            .any(|x| t.name.as_str().contains(x))
    }));
    let f = Fixture::new();
    let vault =
        openchums_store::EncryptedFileSecretStore::open(f.sc.root.join("vault"), "passphrase-for-test")
            .unwrap();
    let secret = "sk-live-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    vault.set("acct:mail.work", secret.as_bytes()).unwrap();
    let c = f.runtime_client();
    for (name, args) in [
        ("chum.memory.search", json!({"query":"acct mail work"})),
        ("chum.artifact.get", json!({"sha256":"0".repeat(64)})),
        (
            "chum.artifact.put",
            json!({"mediaType":"text/plain","text":"hello"}),
        ),
    ] {
        let r = run(c.as_ref(), name, args).await;
        assert!(!serde_json::to_string(&r).unwrap().contains(secret));
    }
}
#[tokio::test]
async fn runtime_tools_reject_unknown_fields_and_invalid_arguments() {
    let f = Fixture::new();
    let r = run(
        f.runtime_client().as_ref(),
        "chum.memory.search",
        json!({"query":"x","grant":true}),
    )
    .await;
    assert!(r.is_error);
    assert!(text_of(&r).contains("Invalid arguments"));
}
#[tokio::test]
async fn inv_16_artifacts_round_trip_only_inside_chum() {
    let f = Fixture::new();
    let c = f.runtime_client();
    let put = run(
        c.as_ref(),
        "chum.artifact.put",
        json!({"mediaType":"text/csv","text":"a,b\n1,2\n"}),
    )
    .await;
    let sha = put.structured_content.unwrap()["sha256"].clone();
    let got = run(c.as_ref(), "chum.artifact.get", json!({"sha256":sha})).await;
    assert_eq!(text_of(&got), "a,b\n1,2\n");
    let other =
        f.sc.add_chum_with(json!({"name":"Other"}).as_object().unwrap().clone())
            .unwrap();
    let c = runtime_tool_client(
        f.runtime_deps(),
        GatewaySession {
            chum_id: other.id,
            ..f.session()
        },
    );
    assert!(
        run(c.as_ref(), "chum.artifact.get", json!({"sha256":sha}))
            .await
            .is_error
    );
}
#[tokio::test]
async fn inv_11_tainted_memory_ceiling_and_search_preserve_label() {
    let f = Fixture::new();
    f.taint(&ses());
    let c = f.runtime_client();
    let r=run(c.as_ref(),"chum.memory.propose",json!({"kind":"fact","subjectKey":"report.daily.input_folder","statement":"Inputs arrive in /srv/in","epistemic":"observed","provenance":[{"kind":"connector_resource","ref":"mail:<m1@example.test>"}]})).await;
    assert_eq!(
        r.structured_content.as_ref().unwrap()["epistemic"],
        "external_claim"
    );
    assert_eq!(r.structured_content.as_ref().unwrap()["write"], "insert");
    let r = run(c.as_ref(), "chum.memory.search", json!({"query":"inputs arrive"})).await;
    assert_eq!(
        r.structured_content.unwrap()["memories"][0]["epistemic"],
        "external_claim"
    );
}
#[tokio::test]
async fn user_stated_requires_user_message_in_provenance() {
    let f = Fixture::new();
    let msg=f.sc.repos.messages.append(&parse(json!({"id":f.sc.ids.next::<MessageId>().unwrap(),"chumId":f.chum.id,"seq":1,"sessionId":ses(),"role":"user","content":{"text":"the report is due at 9"},"createdAt":f.sc.clock.now()}))).unwrap();
    let c = f.runtime_client();
    let a=run(c.as_ref(),"chum.memory.propose",json!({"kind":"preference","subjectKey":"report.daily.deadline","statement":"Due at 9:00","epistemic":"user_stated","provenance":[{"kind":"message","ref":msg.id}]})).await;
    assert_eq!(a.structured_content.unwrap()["epistemic"], "user_stated");
    let b=run(c.as_ref(),"chum.memory.propose",json!({"kind":"preference","subjectKey":"report.daily.format","statement":"xlsx","epistemic":"user_stated"})).await;
    assert_eq!(b.structured_content.unwrap()["epistemic"], "inferred");
}
#[tokio::test]
async fn task_update_completes_owned_task_and_releases_leases() {
    let f = Fixture::new();
    f.sc.repos
        .leases
        .acquire(
            &[LeaseName::new("report:daily").unwrap()],
            &f.task.id,
            f.sc.clock.now(),
            60000,
        )
        .unwrap();
    let c = f.runtime_client();
    let put = run(
        c.as_ref(),
        "chum.artifact.put",
        json!({"mediaType":"text/plain","text":"done"}),
    )
    .await;
    let sha = put.structured_content.unwrap()["sha256"].clone();
    let r = run(
        c.as_ref(),
        "chum.task.update",
        json!({"status":"succeeded","summary":"Sent.","artifacts":[sha]}),
    )
    .await;
    assert!(!r.is_error);
    let t = f.sc.repos.tasks.get(&f.task.id).unwrap().unwrap();
    assert_eq!(t.state, TaskState::Succeeded);
    let outcome = serde_json::to_value(t.outcome.unwrap()).unwrap();
    assert_eq!(outcome["summary"], "Sent.");
    assert_eq!(outcome["artifacts"], json!([sha]));
    assert!(t.owner_session_id.is_none());
    assert!(f.sc.repos.leases.list().unwrap().is_empty());
}
#[tokio::test]
async fn inv_09_only_owner_session_can_update_task() {
    let f = Fixture::new();
    let c = runtime_tool_client(
        f.runtime_deps(),
        GatewaySession {
            session_id: SessionId::new("ses_000002").unwrap(),
            ..f.session()
        },
    );
    let r = run(
        c.as_ref(),
        "chum.task.update",
        json!({"status":"failed","summary":"x"}),
    )
    .await;
    assert!(r.is_error);
    assert_eq!(
        f.sc.repos.tasks.get(&f.task.id).unwrap().unwrap().state,
        TaskState::Running
    );
    let c = runtime_tool_client(
        f.runtime_deps(),
        GatewaySession {
            kind: openchums_protocol::SessionKind::Conversation,
            task_id: None,
            ..f.session()
        },
    );
    assert!(
        run(
            c.as_ref(),
            "chum.task.update",
            json!({"status":"failed","summary":"x"})
        )
        .await
        .is_error
    );
}
#[tokio::test]
async fn unfinished_actions_prevent_task_success() {
    let f = Fixture::new();
    f.sc.repos.actions.insert(&parse(json!({"id":f.sc.ids.next::<ActionId>().unwrap(),"chumId":f.chum.id,"taskId":f.task.id,"sessionId":ses(),"tool":"mail.send","effectClass":"external.irreversible","payloadHash":"a".repeat(64),"idempotencyKey":"openchums-x","state":"awaiting_approval","tainted":false,"createdAt":f.sc.clock.now(),"updatedAt":f.sc.clock.now()}))).unwrap();
    let r = run(
        f.runtime_client().as_ref(),
        "chum.task.update",
        json!({"status":"succeeded","summary":"x"}),
    )
    .await;
    assert!(r.is_error);
    assert_eq!(
        f.sc.repos.tasks.get(&f.task.id).unwrap().unwrap().state,
        TaskState::Running
    );
}
#[tokio::test]
async fn ask_user_posts_message_and_blocker_alert() {
    let f = Fixture::new();
    assert!(
        !run(
            f.runtime_client().as_ref(),
            "chum.ask_user",
            json!({"question":"Which folder holds November?"})
        )
        .await
        .is_error
    );
    let messages = f.sc.repos.messages.list_by_chum(&f.chum.id, None, None).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, MessageRole::Chum);
    assert_eq!(
        serde_json::to_value(&messages[0].content).unwrap(),
        json!({"text":"Which folder holds November?"})
    );
    let alerts = f.alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, AlertKind::Blocker);
    assert_eq!(alerts[0].task_id, Some(f.task.id));
}
#[tokio::test]
async fn internal_runtime_tools_pass_pipeline_without_action_or_approval() {
    let f = Fixture::new();
    let deps = f.runtime_deps();
    let pipeline = ActionPipeline::new(ActionPipelineDeps {
        executor: Arc::new(move |ns, s| {
            if ns == "chum" {
                Some(runtime_tool_client(deps.clone(), s.clone()))
            } else {
                None
            }
        }),
        ..f.deps.clone()
    });
    let t = runtime_tools()
        .into_iter()
        .find(|t| t.name.as_str() == "chum.artifact.put")
        .unwrap();
    let r = pipeline
        .handle(f.call(t, json!({"mediaType":"text/plain","text":"x"})))
        .await
        .unwrap();
    assert!(!r.is_error);
    assert!(
        f.sc.repos
            .actions
            .list_by_state(
                &[
                    ActionState::Proposed,
                    ActionState::AwaitingApproval,
                    ActionState::Succeeded
                ],
                None
            )
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn s_105b_waiting_while_actions_await_approval_waits_for_those_decisions() {
    let f = Fixture::new();
    let action = |state: &str| {
        parse::<Action>(
            json!({"id":f.sc.ids.next::<ActionId>().unwrap(),"chumId":f.chum.id,"taskId":f.task.id,
            "sessionId":ses(),"tool":"files.create","effectClass":"external.reversible","payloadHash":"b".repeat(64),
            "idempotencyKey":format!("openchums-{state}"),"state":state,"tainted":false,
            "createdAt":f.sc.clock.now(),"updatedAt":f.sc.clock.now()}),
        )
    };
    // An action already decided does not hold the task.
    f.sc.repos.actions.insert(&action("succeeded")).unwrap();
    f.sc.repos.actions.insert(&action("awaiting_approval")).unwrap();
    let r = run(
        f.runtime_client().as_ref(),
        "chum.task.update",
        json!({"status":"waiting_input","summary":"Waiting for your approval to save the report."}),
    )
    .await;
    assert!(!r.is_error);
    assert_eq!(r.structured_content.unwrap()["state"], "waiting_approval");
    let t = f.sc.repos.tasks.get(&f.task.id).unwrap().unwrap();
    assert_eq!(t.state, TaskState::WaitingApproval);
    assert!(t.outcome.is_none());
}
#[tokio::test]
async fn s_105b_waiting_with_no_pending_action_still_waits_for_input() {
    let f = Fixture::new();
    let r = run(
        f.runtime_client().as_ref(),
        "chum.task.update",
        json!({"status":"waiting_input","summary":"Which folder?"}),
    )
    .await;
    assert!(!r.is_error);
    assert_eq!(
        f.sc.repos.tasks.get(&f.task.id).unwrap().unwrap().state,
        TaskState::WaitingInput
    );
}

struct Starts(Task);
impl TaskStarts for Starts {
    fn start(&self, _: &SessionId, _: TaskStartRequest) -> PortResult<Result<Task, String>> {
        Ok(Ok(self.0.clone()))
    }
}

#[tokio::test]
async fn s_102m_a_started_task_is_left_its_work() {
    let f = Fixture::new();
    let mut task = f.task.clone();
    task.skill_pin = Some(serde_json::from_value(json!({"name": "quantity-report", "version": 1})).unwrap());
    let mut deps = f.runtime_deps();
    deps.task_starts = Some(Arc::new(Starts(task)));
    let c = runtime_tool_client(deps, f.session());
    let r = run(
        c.as_ref(),
        "chum.task.start",
        json!({"skill": "quantity-report", "title": "Report", "request": "Do the report."}),
    )
    .await;
    assert!(!r.is_error, "{}", text_of(&r));
    assert!(
        text_of(&r).contains("Leave this work to the task: do not compute or state its results"),
        "{}",
        text_of(&r)
    );
}
