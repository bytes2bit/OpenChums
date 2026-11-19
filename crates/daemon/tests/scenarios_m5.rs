//! M5 acceptance scenarios over the composed daemon, real gateway and sandboxed skill runner.
//! The bridge talks to a scripted loopback Responses endpoint and all inputs are synthetic.
#![cfg(any(target_os = "linux", windows))]

mod common;
#[path = "common/skill_bridge.rs"]
mod skill_bridge;

use common::{Local, local_daemon};
use openchums_core::*;
use openchums_daemon::InProcessConnector;
use openchums_protocol::*;
use openchums_testkit::{FakeConnector, bridge::*, load_skill_package, repository_skills_dir};
use serde_json::{Value, json};
use skill_bridge::{bridge_engine, run_skill_task};
use std::{collections::BTreeMap, fs, sync::Arc};

const SKILL: &str = "example-quantity-report";
const FIXTURE: &str = "fixtures/item-overdrawn";

struct ReportRun {
    local: Local,
    chum: ChumId,
    files: BTreeMap<String, Vec<u8>>,
    task: Task,
    input_hashes: [Sha256; 2],
    script_hash: Sha256,
    tool_result: Value,
    /// What the model received when it read the report artifact back, if the run produced one.
    report_read: Option<Value>,
    external: Arc<FakeConnector>,
}

/// A function call output as the model received it, parsed. A result with both content and a
/// structured value arrives as `{"content", "structuredContent"}`.
fn call_output(requests: &[Value], call_id: &str) -> Option<Value> {
    requests.iter().find_map(|request| {
        request["input"].as_array()?.iter().find_map(|item| {
            (item["type"] == "function_call_output" && item["call_id"] == call_id)
                .then(|| serde_json::from_str(item["output"].as_str().unwrap()).unwrap())
        })
    })
}

fn publish_connector(
    namespace: &str,
    name: &str,
    effect: &str,
    client: &Arc<FakeConnector>,
) -> InProcessConnector {
    InProcessConnector {
        namespace: namespace.into(),
        tools: vec![
            serde_json::from_value(
                json!({"name": name, "description": "Record a publication request",
                "inputSchema": {"type": "object"}, "effect": effect}),
            )
            .unwrap(),
        ],
        client: client.clone(),
    }
}

async fn daily_report(report_period: Option<&[u8]>) -> ReportRun {
    let (meta, files) = load_skill_package(&repository_skills_dir().join(SKILL));
    #[cfg(windows)]
    let (meta, files) = native_package(meta, files);
    let movements = &files[&format!("{FIXTURE}/inputs/movements")];
    let period = report_period.unwrap_or(&files[&format!("{FIXTURE}/inputs/period")]);
    let input_hashes = [sha256_hex(movements), sha256_hex(period)];
    let args = json!({"inputs": {
        "movements": {"artifact": input_hashes[0]},
        "period": {"artifact": input_hashes[1]}
    }});
    let report_hash = sha256_hex(&files[&format!("{FIXTURE}/expected/report.csv")]);
    let responses = SyntheticResponses::start(Arc::new(move |request: &Value| {
        let outputs: Vec<&Value> = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "function_call_output")
            .collect();
        match outputs.as_slice() {
            [] => Reply::Events(function_call("report", "chum__skill__run", args.clone())),
            // After a successful run the model reads the report back to present it (S-102a).
            [run] if run["output"].as_str().unwrap().contains("\"outputs\"") => Reply::Events(function_call(
                "read-report",
                "chum__artifact__get",
                json!({"sha256": report_hash}),
            )),
            _ => Reply::Events(answer("The quantity report run ended.")),
        }
    }))
    .await;
    let external = Arc::new(FakeConnector::new());
    let local = local_daemon(|o| {
        o.engine = Some(bridge_engine(&o.home, &responses));
        o.in_process_connectors = vec![
            publish_connector("files", "files.create", "external.reversible", &external),
            publish_connector("mail", "mail.send", "external.irreversible", &external),
        ];
    })
    .await;
    let c = local.sdk().await;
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
    c.close().await;
    let now = local.clock.now();
    let skill: SkillVersion = serde_json::from_value(json!({
        "chumId": chum, "name": SKILL, "version": 1, "status": "verified", "meta": meta,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "createdAt": now
    }))
    .unwrap();
    let repos = &local.daemon.repos;
    repos.skills.put(&skill, &files).unwrap();
    let script_hash = skill_script_hash(&repos.skills.files(&chum, SKILL, 1).unwrap());
    let metadata = ArtifactMetadata {
        media_type: MediaType::new("text/plain").unwrap(),
        provenance: ArtifactProvenance {
            inputs: vec![],
            skill: None,
            script_hash: None,
            task_id: None,
            tainted: true,
        },
        created_at: now,
    };
    assert_eq!(
        repos.artifacts.put(&chum, movements, &metadata).unwrap().sha256,
        input_hashes[0]
    );
    assert_eq!(
        repos.artifacts.put(&chum, period, &metadata).unwrap().sha256,
        input_hashes[1]
    );

    let task = run_skill_task(&local, &chum, SKILL).await;
    let requests = responses.requests();
    let skill_output = call_output(&requests, "report").expect("the skill result reached the task session");
    // The skill's structured result: the checks and outputs the runtime reports.
    let tool_result = match skill_output.get("structuredContent") {
        Some(structured) => structured.clone(),
        None => skill_output,
    };
    let report_read = call_output(&requests, "read-report");

    ReportRun {
        local,
        chum,
        files,
        task,
        input_hashes,
        script_hash,
        tool_result,
        report_read,
        external,
    }
}

#[cfg(windows)]
fn native_package(
    mut meta: SkillMeta,
    mut files: BTreeMap<String, Vec<u8>>,
) -> (SkillMeta, BTreeMap<String, Vec<u8>>) {
    use skill_bridge::{WINDOWS_WORKER_PATH, windows_worker, windows_worker_command};

    files.retain(|name, _| !name.starts_with("scripts/"));
    files.insert(WINDOWS_WORKER_PATH.into(), windows_worker());
    let run = meta.run.as_mut().unwrap();
    run.command = windows_worker_command(&[
        "report",
        "{input:movements}",
        "{input:period}",
        "{output:report.csv}",
        "{output:anomalies.txt}",
    ]);
    run.checks.get_mut("columns").unwrap().command =
        windows_worker_command(&["columns", "{input:movements}"]);
    run.checks.get_mut("values").unwrap().command = windows_worker_command(&["values", "{input:movements}"]);
    run.checks.get_mut("period").unwrap().command =
        windows_worker_command(&["period", "{input:movements}", "{input:period}"]);
    run.checks.get_mut("totals").unwrap().command = windows_worker_command(&[
        "totals",
        "{input:movements}",
        "{input:period}",
        "{output:report.csv}",
    ]);
    (meta, files)
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_14_fixture_report_matches_expected_with_passing_checks_and_provenance() {
    let run = daily_report(None).await;
    assert_eq!(run.task.state, TaskState::Succeeded, "{:?}", run.task.outcome);
    assert_eq!(
        run.tool_result["checks"],
        json!(["columns", "values", "period", "totals"])
    );
    let repos = &run.local.daemon.repos;
    let outputs = run.tool_result["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    let mut output_hashes = Vec::new();
    for (output, name) in outputs.iter().zip(["report.csv", "anomalies.txt"]) {
        assert_eq!(output["name"], name);
        let expect = &run.files[&format!("{FIXTURE}/expected/{name}")];
        let hash = sha256_hex(expect);
        assert_eq!(output["sha256"], hash.as_str());
        let stored = repos.artifacts.get(&run.chum, &hash).unwrap().unwrap();
        assert_eq!(stored.bytes, *expect, "{name}");
        assert_eq!(stored.artifact.sha256, hash);
        let p = stored.artifact.provenance;
        assert_eq!(p.inputs, run.input_hashes);
        assert_eq!(p.skill, run.task.skill_pin);
        assert_eq!(p.script_hash.as_ref(), Some(&run.script_hash));
        assert_eq!(p.task_id.as_ref(), Some(&run.task.id));
        assert!(p.tainted);
        output_hashes.push(hash);
    }
    // S-102a: the next Responses request carried both the report's text and its metadata.
    let report = &run.files[&format!("{FIXTURE}/expected/report.csv")];
    assert_eq!(
        run.report_read,
        Some(json!({
            "content": std::str::from_utf8(report).unwrap(),
            "structuredContent": {"sha256": output_hashes[0], "mediaType": "text/csv", "size": report.len()},
        }))
    );
    let audit = repos.audit.list(None).unwrap();
    let completed: Vec<_> = audit
        .iter()
        .filter(|event| event.what.as_str() == "skill.ran")
        .collect();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].refs["skill"].as_str(), "example-quantity-report@1");
    assert_eq!(completed[0].refs["task"].as_str(), run.task.id.as_str());
    assert_eq!(
        completed[0].hashes,
        [
            run.input_hashes.to_vec(),
            vec![run.script_hash.clone()],
            output_hashes
        ]
        .concat()
    );
    run.local.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sc_15_wrong_period_stops_the_task_with_a_reason_and_publishes_nothing() {
    let run = daily_report(Some(b"2026-11-18\n")).await;
    assert_eq!(run.task.state, TaskState::Failed);
    let outcome = run.task.outcome.unwrap();
    assert_eq!(
        outcome.summary,
        "Stopped while running example-quantity-report@1: The check \"period\" (every movement is dated the report's day) failed: line 2 is dated 2026-11-17, but the report is for 2026-11-18"
    );
    assert_eq!(
        run.tool_result,
        json!({"taskStopped": true, "reason": outcome.summary})
    );
    assert!(outcome.artifacts.is_empty());
    assert_eq!(run.report_read, None);

    let repos = &run.local.daemon.repos;
    let audit = repos.audit.list(None).unwrap();
    let failed: Vec<_> = audit
        .iter()
        .filter(|event| event.what.as_str() == "skill.run_failed")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].refs["task"].as_str(), run.task.id.as_str());
    assert!(audit.iter().all(|event| event.what.as_str() != "skill.ran"));
    assert_eq!(
        audit
            .iter()
            .filter(|event| event.what.as_str() == "worker.allowed")
            .count(),
        3
    );

    let layout = openchums_store::chum_layout(&run.local.daemon.home, &run.chum);
    let files: std::collections::BTreeSet<_> = fs::read_dir(layout.artifacts)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files, run.input_hashes.iter().map(ToString::to_string).collect());
    assert!(
        repos
            .actions
            .list_by_state(&ALL_ACTION_STATES, Some(&run.chum))
            .unwrap()
            .is_empty()
    );
    assert!(run.external.calls().is_empty());
    run.local.stop().await;
}
