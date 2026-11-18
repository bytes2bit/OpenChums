use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use openchums_testkit::*;
use openchums_util::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
#[tokio::test]
async fn clock_fires_only_when_advanced_and_orders_and_cancels_timers() {
    let c = FakeClock::default();
    let start = c.now().get();
    let fired = Arc::new(Mutex::new(vec![]));
    for (delay, label) in [(2000, "b"), (1000, "a")] {
        let f = fired.clone();
        c.at(
            EpochMs::new(start + delay).unwrap(),
            Box::new(move || f.lock().unwrap().push(label)),
        );
    }
    let f = fired.clone();
    let cancel = c.at(
        EpochMs::new(start + 1500).unwrap(),
        Box::new(move || f.lock().unwrap().push("cancelled")),
    );
    cancel.cancel();
    c.advance(999).await;
    assert!(fired.lock().unwrap().is_empty());
    c.advance(1).await;
    assert_eq!(*fired.lock().unwrap(), vec!["a"]);
    c.advance(5000).await;
    assert_eq!(*fired.lock().unwrap(), vec!["a", "b"]);
    assert_eq!(c.now().get(), start + 6000);
    assert_eq!(c.pending_timers(), 0);
}
fn tick(clock: FakeClock, fired: Arc<Mutex<Vec<i64>>>) {
    let now = clock.now().get();
    fired.lock().unwrap().push(now);
    if fired.lock().unwrap().len() < 3 {
        let c = clock.clone();
        clock.at(EpochMs::new(now + 10).unwrap(), Box::new(move || tick(c, fired)));
    }
}
#[tokio::test]
async fn recursively_scheduled_timers_fire_during_same_advance() {
    let c = FakeClock::new(EpochMs::new(0).unwrap());
    let fired = Arc::new(Mutex::new(vec![]));
    let f = fired.clone();
    let cc = c.clone();
    c.at(EpochMs::new(10).unwrap(), Box::new(move || tick(cc, f)));
    c.advance(100).await;
    assert_eq!(*fired.lock().unwrap(), vec![10, 20, 30]);
}
#[test]
fn ids_are_deterministic_per_kind() {
    let ids = SequentialIds::default();
    assert_eq!(ids.next::<TaskId>().unwrap().as_str(), "task_000001");
    assert_eq!(ids.next::<TaskId>().unwrap().as_str(), "task_000002");
    assert_eq!(ids.next::<ChumId>().unwrap().as_str(), "chum_000001");
}
#[tokio::test]
async fn scenario_boots_migrated_store_and_engine_in_under_second() {
    let start = std::time::Instant::now();
    let s = start_scenario(ScenarioOptions {
        engine: FakeEngineOptions {
            script: constant_script(vec![FakeStep::Say("Twelve reports have arrived.".into())]),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let chum = s.add_chum().unwrap();
    let task:Task=serde_json::from_value(json!({"id":s.ids.next::<TaskId>().unwrap(),"chumId":chum.id,"idempotencyKey":"manual:1","title":"t","state":"queued","leases":[],"budget":{},"routePolicy":{},"createdAt":s.clock.now(),"updatedAt":s.clock.now()})).unwrap();
    assert!(s.repos.tasks.insert_if_new(&task).unwrap().created);
    let spec:SessionSpec=serde_json::from_value(json!({"sessionId":s.ids.next::<SessionId>().unwrap(),"chumId":chum.id,"kind":"task","model":{"family":"luna","modelId":"gpt-6-luna","effort":"medium"},"prefix":{"text":"p","hash":"a".repeat(64)},"gateway":{"url":"http://127.0.0.1:1/mcp","token":"t".repeat(32)},"workspaceDir":s.home.root})).unwrap();
    let session = s.engine.start_session(spec).await.unwrap();
    let r = run_turn(
        session.as_ref(),
        TurnInput {
            turn_id: s.ids.next::<TurnId>().unwrap(),
            text: "go".into(),
            model: None,
            cache_key: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(r.text, "Twelve reports have arrived.");
    session.close().await.unwrap();
    s.close();
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}
