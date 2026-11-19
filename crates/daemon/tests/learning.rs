//! Learning through the Client API and the session's real MCP gateway (SPEC §9.4).
mod common;

use common::*;
use openchums_client_sdk::Client;
use openchums_core::sha256_hex;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

fn call(tool: &str, args: Value) -> FakeStep {
    FakeStep::Call {
        tool: tool.into(),
        args: args.as_object().unwrap().clone(),
    }
}

async fn create(c: &Client, name: &str) -> ChumId {
    c.call::<ChumCreate>(ChumCreateParams {
        name: Text::new(name).unwrap(),
        timezone: TimeZone::new("UTC").unwrap(),
        locale: Locale::new("en-US").unwrap(),
        appearance: None,
    })
    .await
    .unwrap()
    .id
}

async fn send(c: &Client, chum: &ChumId, text: &str) -> ConversationSent {
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new(text).unwrap(),
        task_id: None,
    })
    .await
    .unwrap()
}

fn draft() -> Value {
    json!({
        "name": "quantity-report",
        "description": "Report the supplied quantity.",
        "instructions": "Use the quantity file as the report.",
        "inputs": [{"name":"quantity","description":"quantity in items"}],
        "outputs": [{"name":"report","description":"quantity report"}],
        "checks": [{"name":"nonempty","description":"report is present"}],
        "neededTools": [],
        "run": {
            "command": ["report-fixture", "{input:quantity}", "{output:report}"],
            "checks": {"nonempty":{"phase":"after","command":["check-fixture", "{output:report}"]}}
        },
        "files": {
            "scripts/report.txt":"Copy the input to the output.",
            "fixtures/first/fixture.json":"{\"source\":\"worked-example\"}",
            "fixtures/first/inputs/quantity":"12\n",
            "fixtures/first/expected/report":"12\n"
        }
    })
}

fn worker(spec: &SessionSpec, command: &[String]) -> WorkerResult {
    let workspace = std::path::Path::new(spec.workspace_dir.as_str());
    match command {
        [name, input, output] if name == "report-fixture" => {
            std::fs::copy(workspace.join(input), workspace.join(output)).unwrap();
        }
        [name, output] if name == "check-fixture" => {
            assert!(!std::fs::read(workspace.join(output)).unwrap().is_empty());
        }
        other => panic!("unexpected worker command {other:?}"),
    }
    WorkerResult {
        exit_code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn s_111_only_the_owning_learning_session_can_run_its_visible_draft() {
    let (send_result, mut results) = tokio::sync::mpsc::unbounded_channel();
    let invoke = mcp_tool_invoker();
    let mut capabilities = fake_capabilities();
    capabilities.sandbox.workers_enforced = true;
    let engine = FakeEngine::new(FakeEngineOptions {
        capabilities: Some(capabilities),
        script: Arc::new(|input, _| {
            let pin = json!({"name":"quantity-report","version":1});
            let mut steps = vec![];
            if input.text.contains("quantity report") {
                let mut unsafe_draft = draft();
                unsafe_draft["files"]["scripts/../escape"] = json!("escape");
                steps.push(call("chum.skill.draft", unsafe_draft));
                steps.push(call("chum.skill.draft", draft()));
            }
            steps.push(call("chum.skill.preview", pin));
            steps.push(FakeStep::Say("I checked the example.".into()));
            steps
        }),
        invoke_tool: Some(Arc::new(move |spec, name, args| {
            let invoke = invoke.clone();
            let result = send_result.clone();
            Box::pin(async move {
                let r = invoke(spec.clone(), name, args).await;
                result.send((spec, r.clone())).unwrap();
                r
            })
        })),
        worker: Some(Arc::new(worker)),
        ..Default::default()
    });
    let local = local_daemon(|o| o.engine = Some(Arc::new(engine))).await;
    let c = local.sdk().await;
    let chum = create(&c, "Ledger").await;
    let lesson = send(&c, &chum, "Let me teach you the quantity report.").await;
    let (_, invalid) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    let (_, saved) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    let (owner, tried) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!invalid.ok, "{invalid:?}");
    assert!(saved.ok, "{saved:?}");
    assert!(tried.ok, "{tried:?}");
    assert_eq!(owner.session_id, lesson.session_id);

    let pin = SkillRef {
        chum_id: chum.clone(),
        name: SkillName::new("quantity-report").unwrap(),
        version: PositiveInt::new(1).unwrap(),
    };
    let detail = c.call::<SkillInspect>(pin.clone()).await.unwrap();
    assert_eq!(detail.skill.status, SkillStatus::Draft);
    assert!(detail.instructions.as_str().contains("Use the quantity file"));
    let list = c
        .call::<SkillListMethod>(SkillListParams {
            chum_id: chum.clone(),
            name: None,
        })
        .await
        .unwrap();
    assert_eq!(list.skills, vec![detail.skill]);
    assert!(
        local
            .daemon
            .repos
            .artifacts
            .get(&chum, &sha256_hex(b"12\n"))
            .unwrap()
            .is_none()
    );

    let other = send(&c, &chum, "Let me teach you something else.").await;
    assert_eq!(other.parked_session_id, Some(lesson.session_id));
    let (spec, rejected) = tokio::time::timeout(Duration::from_secs(10), results.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(spec.session_id, other.session_id);
    assert!(!rejected.ok, "{rejected:?}");
    assert!(
        local
            .daemon
            .skill_runner
            .as_ref()
            .unwrap()
            .check_fixtures(&chum, pin.name.as_str(), pin.version.get())
            .await
            .unwrap()
            .is_err()
    );
    c.close().await;
    local.stop().await;
}
