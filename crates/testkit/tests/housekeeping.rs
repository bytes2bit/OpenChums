//! Housekeeping over the real store and a fake clock (SPEC §8.2, §15.4, ADR-0050): consolidation tasks are
//! created only when enough memory was written, and transcripts of sessions that ended more than the
//! retention ago are deleted on schedule, while records, provenance, usage and audit stay.
use openchums_core::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

const DAY: i64 = 24 * 60 * 60 * 1000;

struct Rig {
    sc: Scenario,
    chum: Chum,
    reports: Arc<Mutex<Vec<HousekeepingReport>>>,
}

impl Rig {
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        Self {
            sc,
            chum,
            reports: Arc::default(),
        }
    }
    fn housekeeping(&self) -> Arc<Housekeeping> {
        let reports = self.reports.clone();
        Housekeeping::new(HousekeepingDeps {
            tx: Arc::new(self.sc.db.clone()),
            chums: self.sc.repos.chums.clone(),
            tasks: self.sc.repos.tasks.clone(),
            sessions: self.sc.repos.sessions.clone(),
            messages: self.sc.repos.messages.clone(),
            memories: self.sc.repos.memories.clone(),
            audit: self.sc.repos.audit.clone(),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            timers: self.sc.clock.clone(),
            retention_ms: TRANSCRIPT_RETENTION_MS,
            observer: Some(Arc::new(move |r: &HousekeepingReport| {
                reports.lock().unwrap().push(r.clone())
            })),
        })
    }
    /// A conversation session with a user message and a reply, closed now.
    fn closed_session(&self) -> (Session, Vec<Message>) {
        let now = self.sc.clock.now();
        let id = self.sc.ids.next::<SessionId>().unwrap();
        let mut s = plan_session(id, &self.chum.id, SessionKind::Conversation, None, None, now);
        self.sc.repos.sessions.insert(&s).unwrap();
        let mut messages = vec![];
        for (role, text) in [
            ("user", "Where do the inputs arrive?"),
            ("chum", "In ~/Inbox/Reports."),
        ] {
            let m: Message = serde_json::from_value(json!({"id": self.sc.ids.next::<MessageId>().unwrap(),
                "chumId": self.chum.id, "seq": 1, "sessionId": s.id, "role": role,
                "content": {"text": text}, "createdAt": now}))
            .unwrap();
            let m = self.sc.repos.messages.append(&m).unwrap();
            let mut data = JsonObject::new();
            data.insert("message".into(), serde_json::to_value(&m).unwrap());
            self.sc
                .repos
                .stream
                .publish(&self.chum.id, "message.created", &data, now)
                .unwrap();
            messages.push(m);
        }
        s = transition_session(&s, SessionState::Closed, now).unwrap();
        self.sc.repos.sessions.update(&s).unwrap();
        (s, messages)
    }
    fn remember(&self, n: u32, provenance: &str) {
        let r: MemoryRecord = serde_json::from_value(json!({"id": self.sc.ids.next::<MemoryId>().unwrap(),
            "chumId": self.chum.id, "kind": "fact", "subjectKey": format!("fact.n{n}"),
            "statement": format!("Fact number {n}."), "epistemic": "inferred",
            "provenance": [{"kind": "message", "ref": provenance}], "scope": "chum",
            "createdAt": self.sc.clock.now()}))
        .unwrap();
        self.sc
            .repos
            .memories
            .apply(&MemoryWrite::Insert {
                record: r,
                supersedes: None,
            })
            .unwrap();
    }
    fn session(&self, id: &SessionId) -> Session {
        self.sc.repos.sessions.get(id).unwrap().unwrap()
    }
    fn stream_sessions(&self) -> Vec<String> {
        self.sc
            .repos
            .stream
            .since(&self.chum.id, 0, None)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "message.created")
            .map(|e| e.data["message"]["sessionId"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[tokio::test]
async fn s_093_old_transcripts_are_deleted_on_schedule_and_everything_else_stays() {
    let r = Rig::new();
    let h = r.housekeeping();
    let (old, old_messages) = r.closed_session();
    r.remember(1, old_messages[0].id.as_str());
    h.start().unwrap();
    // Thirty days on, a second conversation ends; nothing has expired yet.
    r.sc.clock.advance(30 * DAY).await;
    let (recent, _) = r.closed_session();
    assert_eq!(r.sc.repos.messages.list_by_session(&old.id).unwrap().len(), 2);
    assert!(r.reports.lock().unwrap().is_empty());

    // Ninety days after the first one ended, the hourly housekeeping deletes its transcript.
    r.sc.clock.advance(60 * DAY + 2 * HOUSEKEEPING_INTERVAL_MS).await;
    assert!(r.sc.repos.messages.list_by_session(&old.id).unwrap().is_empty());
    assert_eq!(r.session(&old.id).state, SessionState::Archived);
    assert_eq!(
        r.stream_sessions(),
        [recent.id.to_string(), recent.id.to_string()]
    );
    assert_eq!(
        *r.reports.lock().unwrap(),
        [HousekeepingReport {
            maintenance: vec![],
            transcripts: vec![(old.id.clone(), 2)],
        }]
    );
    // The record, the memory and its provenance, and a contentless audit entry stay.
    assert_eq!(r.session(&old.id).closed_at, old.closed_at);
    let memory = r.sc.repos.memories.search(&r.chum.id, "fact", 5).unwrap();
    assert_eq!(
        memory[0].provenance[0].r#ref.as_str(),
        old_messages[0].id.as_str()
    );
    let audit =
        r.sc.repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("retention.transcript_deleted".into()),
                since: None,
            }))
            .unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].refs["session"].as_str(), old.id.as_str());
    assert_eq!(audit[0].refs["messages"].as_str(), "2");
    assert!(!serde_json::to_string(&audit[0]).unwrap().contains("Inbox"));
    // The recent session keeps its transcript until its own ninety days have passed.
    assert_eq!(r.sc.repos.messages.list_by_session(&recent.id).unwrap().len(), 2);
    assert_eq!(r.session(&recent.id).state, SessionState::Closed);

    // Later ticks change nothing more for the deleted one, and the second expires in its turn.
    r.sc.clock.advance(30 * DAY).await;
    let audit =
        r.sc.repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("retention.transcript_deleted".into()),
                since: None,
            }))
            .unwrap();
    let audited: Vec<&str> = audit.iter().map(|a| a.refs["session"].as_str()).collect();
    assert_eq!(audited, [old.id.as_str(), recent.id.as_str()]);
    assert!(
        r.sc.repos
            .messages
            .list_by_session(&recent.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(r.reports.lock().unwrap().len(), 2);
    h.stop();
}

#[tokio::test]
async fn retention_never_touches_active_or_parked_sessions() {
    let r = Rig::new();
    let (closed, _) = r.closed_session();
    for state in [SessionState::Active, SessionState::Parked] {
        let mut s = r.session(&closed.id);
        s.state = state;
        r.sc.repos.sessions.update(&s).unwrap();
        r.sc.clock.advance(100 * DAY).await;
        let report = r.housekeeping().tick().unwrap();
        assert!(report.transcripts.is_empty(), "{state:?}");
        assert_eq!(r.sc.repos.messages.list_by_session(&closed.id).unwrap().len(), 2);
    }
}

#[tokio::test]
async fn inv_15_consolidation_is_created_only_when_enough_was_written_and_once_a_day() {
    let r = Rig::new();
    let h = r.housekeeping();
    // An idle Chum: no records, no maintenance, no inference.
    assert_eq!(h.tick().unwrap(), HousekeepingReport::default());
    for n in 0..CONSOLIDATION_THRESHOLD as u32 - 1 {
        r.remember(n, "msg_000001");
    }
    assert!(h.tick().unwrap().maintenance.is_empty());
    r.remember(99, "msg_000001");
    let first = h.tick().unwrap().maintenance;
    assert_eq!(first.len(), 1);
    let task = r.sc.repos.tasks.get(&first[0]).unwrap().unwrap();
    assert!(is_maintenance_task(&task));
    assert_eq!(task.budget, maintenance_budget());
    assert_eq!(task.state, TaskState::Queued);
    // The records written before it count once: the next consolidation needs new ones.
    r.sc.clock.advance(DAY).await;
    assert!(h.tick().unwrap().maintenance.is_empty());
    for n in 100..100 + CONSOLIDATION_THRESHOLD as u32 {
        r.remember(n, "msg_000001");
    }
    assert_eq!(h.tick().unwrap().maintenance.len(), 1);
    // A paused Chum gets none.
    let mut paused = r.chum.clone();
    paused.paused = true;
    r.sc.repos.chums.update(&paused).unwrap();
    r.sc.clock.advance(DAY).await;
    for n in 200..200 + CONSOLIDATION_THRESHOLD as u32 {
        r.remember(n, "msg_000001");
    }
    assert!(h.tick().unwrap().maintenance.is_empty());
}
