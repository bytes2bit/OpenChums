//! Maintenance in the composed daemon (SPEC §8.2, §15.2, S-093): a consolidation task created by
//! housekeeping runs in a `maintenance` session on its own budget, and its usage is reported apart from
//! execution work.
mod common;
use common::*;
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn s_093_maintenance_runs_on_its_own_budget_and_its_usage_is_reported_separately() {
    let engine = FakeEngine::new(FakeEngineOptions {
        script: Arc::new(|_: &TurnInput, _: &FakeTurnContext| vec![FakeStep::Say("Done.".into())]),
        ..Default::default()
    });
    let l = local_daemon(move |o| o.engine = Some(Arc::new(engine))).await;
    let mut c = l.client().await;
    let chum: ChumId = serde_json::from_value(
        c.call(
            "chum.create",
            json!({"name": "Ledger", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await["id"]
            .clone(),
    )
    .unwrap();
    let idle: ChumId = serde_json::from_value(
        c.call(
            "chum.create",
            json!({"name": "Idle", "timezone": "Europe/Paris", "locale": "fr-FR"}),
        )
        .await["id"]
            .clone(),
    )
    .unwrap();
    let d = &l.daemon;
    for n in 0..CONSOLIDATION_THRESHOLD {
        let r: MemoryRecord = serde_json::from_value(json!({"id": d.ids.next::<MemoryId>().unwrap(),
            "chumId": chum, "kind": "fact", "subjectKey": format!("fact.n{n}"),
            "statement": format!("Fact number {n}."), "epistemic": "inferred",
            "provenance": [{"kind": "session", "ref": "ses_000001"}], "scope": "chum",
            "createdAt": l.clock.now()}))
        .unwrap();
        d.repos
            .memories
            .apply(&MemoryWrite::Insert {
                record: r,
                supersedes: None,
            })
            .unwrap();
    }
    // An ordinary task alongside.
    let now = l.clock.now();
    let work: Task = serde_json::from_value(json!({"id": d.ids.next::<TaskId>().unwrap(), "chumId": chum,
        "idempotencyKey": "k-work", "title": "Prepare the daily report", "state": "queued", "leases": [],
        "budget": {}, "routePolicy": {}, "createdAt": now, "updatedAt": now}))
    .unwrap();
    d.repos.tasks.insert_if_new(&work).unwrap();
    let report = d.housekeeping.tick().unwrap();
    assert_eq!(
        report.maintenance.len(),
        1,
        "only the Chum that wrote records consolidates"
    );
    let maintenance = report.maintenance[0].clone();
    for _ in 0..500 {
        let done = [&maintenance, &work.id]
            .iter()
            .all(|id| d.repos.tasks.get(id).unwrap().unwrap().state == TaskState::Succeeded);
        if done {
            break;
        }
        let _ = d.coordinator.tick();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let m = d.repos.tasks.get(&maintenance).unwrap().unwrap();
    assert_eq!(m.state, TaskState::Succeeded, "{:?}", m.blocked);
    assert_eq!(m.budget, maintenance_budget());
    let sessions = d.repos.sessions.list_by_task(&maintenance).unwrap();
    assert_eq!(sessions[0].kind, SessionKind::Maintenance);
    assert_eq!(
        d.repos.sessions.list_by_task(&work.id).unwrap()[0].kind,
        SessionKind::Task
    );
    assert!(
        d.repos
            .tasks
            .list_by_state(&ALL_TASK_STATES, Some(&idle))
            .unwrap()
            .is_empty()
    );

    // Usage: maintenance and execution are separate groups; the task's own usage is maintenance only.
    let usage = c.call("runtime.usage", json!({"chumId": chum})).await;
    let categories: Vec<&str> = usage["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["category"].as_str().unwrap())
        .collect();
    assert_eq!(categories, ["execution", "maintenance"]);
    let own = c.call("runtime.usage", json!({"taskId": maintenance})).await;
    assert_eq!(own["groups"].as_array().unwrap().len(), 1);
    assert_eq!(own["groups"][0]["category"], "maintenance");
    assert_eq!(own["groups"][0]["turns"], 1);
    l.stop().await;
}
