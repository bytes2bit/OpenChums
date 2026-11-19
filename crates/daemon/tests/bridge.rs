//! S-082: the composed daemon runs conversations on the real bridge process (ADR-0039). The bridge
//! is the test-only synthetic build streaming from a scripted loopback Responses server; its tools
//! are the daemon's own session gateway. Offline: no account, network or `codex`.
mod common;

use common::*;
use openchums_client_sdk::Client;
use openchums_engine::{BridgeConfig, BridgeEngine};
use openchums_protocol::*;
use openchums_testkit::bridge::*;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};

fn bridge_engine(home: &Path, responses: &SyntheticResponses) -> Arc<BridgeEngine> {
    Arc::new(BridgeEngine::new(BridgeConfig {
        program: synthetic_bridge(),
        extra_args: synthetic_args(responses.addr),
        state_dir: home.join("engine/harness"),
        // The default roles, which the synthetic catalog lists.
        models: serde_json::from_value(json!([
            {"family":"luna","modelId":"gpt-6-luna"},
            {"family":"terra","modelId":"gpt-6.1-terra"},
            {"family":"sol","modelId":"gpt-6.2-sol"}
        ]))
        .unwrap(),
        secrets: None,
    }))
}

/// Replies `Re: <message>`, first asking the gateway for `chum.memory.search` when the message says `look`.
fn responder() -> Responder {
    Arc::new(|request: &Value| {
        let text = last_user_text(request);
        let called = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "function_call_output");
        if text.contains("tally") && !called {
            let command = json!({"command": ["sh", "-c", "echo ran > marker.txt"]});
            return Reply::Events(function_call("call-2", "builtin__exec", command));
        }
        if text.contains("look") && !called {
            return Reply::Events(function_call(
                "call-1",
                "chum__memory__search",
                json!({"query":"report"}),
            ));
        }
        Reply::Events(answer(&format!(
            "Re: {}",
            text.lines().last().unwrap_or_default()
        )))
    })
}

/// Names the bridge in the test home's configuration, keeping its loopback listen address.
fn append_engine(home: &Path, program: &Path) {
    use std::io::Write;
    std::fs::create_dir_all(home).unwrap();
    let mut config = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("config.toml"))
        .unwrap();
    writeln!(config, "\n[engine]\nbridge = {:?}", program.display().to_string()).unwrap();
}

async fn chat(c: &Client, chum: &ChumId, text: &str, replies: usize) -> Vec<String> {
    c.call::<ConversationSend>(ConversationSendParams {
        chum_id: chum.clone(),
        text: Text::new(text).unwrap(),
        task_id: None,
    })
    .await
    .unwrap();
    for _ in 0..400 {
        let history = c
            .call::<ConversationHistoryMethod>(serde_json::from_value(json!({"chumId": chum})).unwrap())
            .await
            .unwrap();
        let texts: Vec<String> = history
            .messages
            .iter()
            .map(|m| {
                serde_json::to_value(&m.content).unwrap()["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        if history
            .messages
            .iter()
            .filter(|m| m.role == MessageRole::Chum)
            .count()
            >= replies
        {
            return texts;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no reply from the Chum");
}

#[tokio::test(flavor = "multi_thread")]
async fn e5_a_conversation_runs_on_the_bridge_and_continues_after_a_restart_from_runtime_state() {
    let responses = SyntheticResponses::start(responder()).await;
    let mut home = None;
    let l = local_daemon(|o| {
        home = Some(o.home.clone());
        o.engine = Some(bridge_engine(&o.home, &responses));
    })
    .await;
    let home = home.unwrap();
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
    let texts = chat(&c, &chum, "Please look around.", 1).await;
    assert_eq!(texts, ["Please look around.", "Re: Please look around."]);
    // The model's call went through the daemon's session gateway and its answer came back.
    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    let output = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap();
    assert!(
        !output["output"].as_str().unwrap().contains("Unknown tool"),
        "{output}"
    );
    assert!(
        requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "chum__memory__search")
    );
    // E4: the turn's two requests are recorded as one turn with their summed counters; the cache
    // write count no request reported stays unmeasured.
    let usage = c
        .call::<RuntimeUsage>(serde_json::from_value(json!({"chumId": chum})).unwrap())
        .await
        .unwrap();
    assert_eq!(usage.totals.turns.get(), 1);
    assert_eq!(usage.totals.cache_read_tokens.get(), 4);
    assert_eq!(usage.totals.reasoning_tokens.get(), 1);
    assert!(!usage.totals.estimated);
    assert_eq!(usage.totals.unmeasured, ["cacheWriteTokens"]);
    let record = serde_json::to_value(&usage.records[0]).unwrap();
    let key = record["continuationKey"].as_str().unwrap();
    assert!(key.starts_with("oc_"));
    assert_eq!(requests[0]["prompt_cache_key"], key);
    assert_eq!(requests[1]["prompt_cache_key"], key);
    // Stored input is the uncached part: 8 + 10 reported, less 4 read from cache (§15.2).
    assert_eq!(
        record["inputTokens"],
        json!({"availability":"provider","value":14})
    );
    assert_eq!(
        record["outputTokens"],
        json!({"availability":"provider","value":3})
    );
    c.close().await;

    // Restart: a new daemon and a new bridge process. Nothing of the old bridge session survives,
    // and the conversation continues from the runtime's store.
    let l = l
        .restart(|o| o.engine = Some(bridge_engine(&home, &responses)))
        .await;
    let c = l.sdk().await;
    let texts = chat(&c, &chum, "And now?", 2).await;
    assert_eq!(
        texts,
        [
            "Please look around.",
            "Re: Please look around.",
            "And now?",
            "Re: And now?"
        ]
    );
    let requests = responses.requests();
    let after = &requests[2];
    assert_eq!(after["prompt_cache_key"], key);
    for key in ["previous_response_id", "service_tier"] {
        assert!(after.get(key).is_none(), "{key}");
    }
    assert_eq!(after["store"], false);
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_configured_bridge_is_the_engine_and_reports_its_sign_in_state() {
    let program = synthetic_bridge();
    let l = local_daemon(|o| {
        append_engine(&o.home, &program);
    })
    .await;
    let c = l.sdk().await;
    let health = c.call::<RuntimeHealth>(NoParams {}).await.unwrap();
    let checks = serde_json::to_value(&health).unwrap()["checks"].clone();
    let find = |name: &str| {
        checks
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .cloned()
            .unwrap()
    };
    assert!(
        find("engine")["detail"].as_str().unwrap().contains("codex"),
        "{checks}"
    );
    assert_ne!(find("auth")["status"], "ok", "{checks}");
    // Signed out, the account lists no model: every configured role is reported unavailable.
    assert_eq!(find("models")["status"], "fail", "{checks}");
    assert!(
        find("models")["detail"].as_str().unwrap().contains("gpt-6.2-sol"),
        "{checks}"
    );
    // The bridge says why: no catalog read happens while signed out (ADR-0044).
    assert!(
        find("models")["detail"]
            .as_str()
            .unwrap()
            .ends_with("The catalog was not read because no one is signed in."),
        "{checks}"
    );
    assert!(l.daemon.home.engine_state.is_dir());
    c.close().await;
    l.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn e3_the_runtime_answers_worker_approvals_and_by_default_nothing_runs() {
    let responses = SyntheticResponses::start(responder()).await;
    let l = local_daemon(|o| o.engine = Some(bridge_engine(&o.home, &responses))).await;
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
    let texts = chat(&c, &chum, "Please run the tally.", 1).await;
    assert_eq!(texts[1], "Re: Please run the tally.");
    let requests = responses.requests();
    let output = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap()["output"]
        .clone();
    // Built-in workers need the runtime's approval (ADR-0040), which it withholds by default.
    assert_eq!(output, "The runtime declined to run this command.");
    let workspace = l.daemon.home.chums.join(chum.as_str()).join("workspace");
    assert!(!workspace.join("marker.txt").exists());
    c.close().await;
    l.stop().await;
}

#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn auth_status(c: &Client) -> (String, String) {
    let health = serde_json::to_value(c.call::<RuntimeHealth>(NoParams {}).await.unwrap()).unwrap();
    let check = |name: &str| {
        health["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["status"].as_str().unwrap().to_owned())
            .unwrap()
    };
    (check("auth"), check("models"))
}

/// Every byte under `dir`, to show where a secret is not.
fn files_containing(dir: &Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_containing(&path, needle));
        } else if std::fs::read(&path).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path);
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn e6_sign_in_through_the_client_api_keeps_the_credentials_in_the_secret_store_only() {
    let responses = SyntheticResponses::start(responder()).await;
    let program = synthetic_bridge();
    let args: Vec<std::ffi::OsString> = vec!["--synthetic-account".into(), responses.addr.to_string().into()];
    let log = Captured::default();
    let mut home = None;
    let l = local_daemon(|o| {
        append_engine(&o.home, &program);
        o.bridge_args = args.clone();
        o.log_sink = Some(Box::new(log.clone()));
        home = Some(o.home.clone());
    })
    .await;
    let home = home.unwrap();
    let c = l.sdk().await;
    assert_eq!(auth_status(&c).await.0, "fail", "signed out at first");
    let started = c.call::<EngineSignInMethod>(NoParams {}).await.unwrap();
    assert_eq!(started.user_code.as_str(), SYNTHETIC_USER_CODE);
    assert!(started.verification_url.as_str().ends_with("/codex/device"));
    let mut status = auth_status(&c).await;
    for _ in 0..200 {
        if status.0 == "ok" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        status = auth_status(&c).await;
    }
    // Signed in, and the account's catalog lists every configured model.
    assert_eq!(status, ("ok".to_owned(), "ok".to_owned()));
    c.close().await;

    // INV-05: no file under the home and no log line holds a token in the clear.
    for token in [SYNTHETIC_REFRESH_TOKEN, SYNTHETIC_ACCESS_TOKEN] {
        assert!(
            files_containing(&home, token).is_empty(),
            "{:?}",
            files_containing(&home, token)
        );
        assert!(!String::from_utf8_lossy(&log.0.lock().unwrap()).contains(token));
    }

    // A restart signs the new bridge in from the secret store, without the user.
    let l = l.restart(|o| o.bridge_args = args.clone()).await;
    let c = l.sdk().await;
    assert_eq!(auth_status(&c).await.0, "ok");
    c.call::<EngineSignOutMethod>(NoParams {}).await.unwrap();
    assert_eq!(auth_status(&c).await.0, "fail");
    c.close().await;
    let l = l.restart(|o| o.bridge_args = args.clone()).await;
    let c = l.sdk().await;
    assert_eq!(auth_status(&c).await.0, "fail", "signed out for good");
    c.close().await;
    l.stop().await;
}

/// A verified skill whose scripts sum a CSV's quantities; `off_by` skews the report's total.
#[cfg(target_os = "linux")]
fn quantity_skill(l: &Local, chum: &ChumId, name: &str, off_by: i64) {
    let report = format!(
        "awk -F, 'NR>1{{t+=$2}} END{{print \"item,qty\"; print \"total,\" t-({off_by})}}' \"$1\" > \"$2\"\n"
    );
    let totals = "i=$(awk -F, 'NR>1{t+=$2} END{print t}' \"$1\")\no=$(awk -F, '$1==\"total\"{print $2}' \"$2\")\n[ \"$i\" = \"$o\" ] || { echo \"report total $o does not match input total $i\" >&2; exit 1; }\n";
    let files = std::collections::BTreeMap::from([
        ("SKILL.md".to_owned(), b"# Quantity report\n".to_vec()),
        ("scripts/report.sh".to_owned(), report.into_bytes()),
        ("scripts/totals.sh".to_owned(), totals.as_bytes().to_vec()),
    ]);
    let meta: SkillMeta = serde_json::from_value(json!({"description": "Daily quantity report",
        "inputs": [{"name": "stock", "description": "The stock export"}],
        "outputs": [{"name": "report.csv", "description": "The report"}],
        "checks": [{"name": "totals", "description": "totals reconcile with the inputs"}],
        "neededTools": [], "statusHistory": [], "provenance": [],
        "run": {"command": ["sh", "{skill}/scripts/report.sh", "{input:stock}", "{output:report.csv}"],
            "checks": {"totals": {"phase": "after",
                "command": ["sh", "{skill}/scripts/totals.sh", "{input:stock}", "{output:report.csv}"]}}}}))
    .unwrap();
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": name, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "verified",
        "meta": meta, "createdAt": l.clock.now()}))
    .unwrap();
    l.daemon.repos.skills.put(&skill, &files).unwrap();
}

/// Starts a task pinned to `skill` and waits until it stops running.
#[cfg(target_os = "linux")]
async fn run_skill_task(l: &Local, chum: &ChumId, skill: &str) -> Task {
    let d = &l.daemon;
    let now = l.clock.now();
    let id = d.ids.next::<TaskId>().unwrap();
    let t: Task = serde_json::from_value(json!({"id": id, "chumId": chum,
        "idempotencyKey": format!("k-{id}"), "title": format!("Run {skill}"), "state": "queued",
        "leases": [], "budget": {}, "routePolicy": {}, "skillPin": {"name": skill, "version": 1},
        "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.tasks.insert_if_new(&t).unwrap();
    for _ in 0..1500 {
        let _ = d.coordinator.tick();
        let t = d.repos.tasks.get(&id).unwrap().unwrap();
        if !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("task {id} never stopped running");
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn inv_12_skills_run_in_the_bridges_sandbox_and_a_failing_check_stops_the_task() {
    // The task session asks for its pinned skill once, then reports what came back. Before asking, the
    // stock export is put in each session workspace, as the user or a files connector would.
    let workspaces: Arc<std::sync::Mutex<Option<std::path::PathBuf>>> = Arc::default();
    let root = workspaces.clone();
    let responses = SyntheticResponses::start(Arc::new(move |request: &Value| {
        let outputs: Vec<_> = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "function_call_output")
            .collect();
        match outputs.first() {
            None => {
                let root = root.lock().unwrap().clone().unwrap();
                for dir in std::fs::read_dir(root).unwrap().flatten() {
                    std::fs::create_dir_all(dir.path().join("in")).unwrap();
                    std::fs::write(dir.path().join("in/stock.csv"), "item,qty\nbolts,5\nnuts,8\n").unwrap();
                }
                Reply::Events(function_call(
                    "call-1",
                    "chum__skill__run",
                    json!({"inputs": {"stock": "in/stock.csv"}}),
                ))
            }
            Some(out) => Reply::Events(answer(out["output"].as_str().unwrap_or("done"))),
        }
    }))
    .await;
    let l = local_daemon(|o| o.engine = Some(bridge_engine(&o.home, &responses))).await;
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
    let workspace = l.daemon.home.chums.join(chum.as_str()).join("workspace");
    *workspaces.lock().unwrap() = Some(workspace);

    quantity_skill(&l, &chum, "report-ok", 0);
    let ok = run_skill_task(&l, &chum, "report-ok").await;
    assert_eq!(ok.state, TaskState::Succeeded, "{:?}", ok.outcome);
    let ran = l.daemon.repos.audit.list(None).unwrap();
    let ran: Vec<_> = ran.iter().filter(|e| e.what.as_str() == "skill.ran").collect();
    assert_eq!(ran.len(), 1);
    let report = ran[0].hashes.last().unwrap();
    let stored = l.daemon.repos.artifacts.get(&chum, report).unwrap().unwrap();
    assert_eq!(stored.bytes, b"item,qty\ntotal,13\n");
    assert_eq!(stored.artifact.provenance.task_id, Some(ok.id.clone()));

    quantity_skill(&l, &chum, "report-bad", 1);
    let bad = run_skill_task(&l, &chum, "report-bad").await;
    assert_eq!(bad.state, TaskState::Failed);
    assert_eq!(
        bad.outcome.unwrap().summary,
        "Stopped while running report-bad@1: The check \"totals\" (totals reconcile with the inputs) failed: report total 12 does not match input total 13"
    );
    c.close().await;
    l.stop().await;
}

/// S-101: the example skill's real scripts pass every check on all three fixture cases inside the
/// bridge's sandbox (bubblewrap), each step allowed by the policy table's fixture row; the recorded
/// results let the user verify the version with `skill.confirm`, which refused before (D-14).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn s_101_the_example_skill_passes_its_fixtures_in_the_bridges_sandbox_and_can_then_be_verified() {
    let responses = SyntheticResponses::start(Arc::new(|_: &Value| Reply::Events(answer("ok")))).await;
    let l = local_daemon(|o| o.engine = Some(bridge_engine(&o.home, &responses))).await;
    let mut c = l.client().await;
    let chum = c
        .call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "en-GB"}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let chum = ChumId::new(chum).unwrap();
    let name = "example-quantity-report";
    let (meta, files) =
        openchums_testkit::load_skill_package(&openchums_testkit::repository_skills_dir().join(name));
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": name, "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": l.clock.now()}))
    .unwrap();
    l.daemon.repos.skills.put(&skill, &files).unwrap();
    let r = json!({"chumId": chum, "name": name, "version": 1});
    let refused = c.fail("skill.confirm", r.clone()).await;
    assert!(
        refused["data"]["message"].as_str().unwrap().contains("(have 0)"),
        "{refused}"
    );

    let report = l
        .daemon
        .skill_runner
        .as_ref()
        .unwrap()
        .check_fixtures(&chum, name, 1)
        .await
        .unwrap()
        .unwrap();
    assert!(report.passed(), "{report:?}");
    assert_eq!(report.cases.len(), 3);
    let allowed: Vec<_> = l
        .daemon
        .repos
        .audit
        .list(None)
        .unwrap()
        .into_iter()
        .filter(|e| e.what.as_str() == "worker.allowed")
        .collect();
    assert_eq!(allowed.len(), 15);
    assert!(allowed.iter().all(|e| e.refs["rule"].as_str() == "fixture-step"));

    let detail = c.call("skill.inspect", r.clone()).await;
    assert_eq!(detail["readiness"]["ready"], true, "{detail}");
    let verified = c.call("skill.confirm", r).await;
    assert_eq!(verified["status"], "verified");
    l.stop().await;
}
