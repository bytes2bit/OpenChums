//! `chum.task.start` over the real store (§14.1, §9.2, §10.5, ADR-0055): a conversation queues an
//! attended task pinned to the newest runnable version, audited, and the coordinator is woken; taint is
//! carried into the task; tasks do not start tasks.
use openchums_core::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Rig {
    sc: Scenario,
    chum: Chum,
    woken: Arc<AtomicUsize>,
    starter: Arc<TaskStarter>,
}

fn rig() -> Rig {
    let sc = start_scenario(ScenarioOptions::default()).unwrap();
    let chum = sc.add_chum().unwrap();
    let woken = Arc::new(AtomicUsize::new(0));
    let w = woken.clone();
    let starter = TaskStarter::new(TaskStarterDeps {
        tx: Arc::new(sc.db.clone()),
        sessions: sc.repos.sessions.clone(),
        tasks: sc.repos.tasks.clone(),
        skills: sc.repos.skills.clone(),
        audit: sc.repos.audit.clone(),
        ids: sc.ids.clone(),
        clock: sc.clock.clone(),
        turn_messages: TurnMessages::new(),
        wake: Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }),
    });
    Rig {
        sc,
        chum,
        woken,
        starter,
    }
}

impl Rig {
    fn skill(&self, version: u64, status: &str) {
        let meta: SkillMeta = serde_json::from_value(json!({"description": "Daily quantity report",
            "inputs": [], "outputs": [], "checks": [], "neededTools": [], "statusHistory": [],
            "provenance": []}))
        .unwrap();
        let files = BTreeMap::from([("SKILL.md".to_owned(), format!("v{version}\n").into_bytes())]);
        let v: SkillVersion =
            serde_json::from_value(json!({"chumId": self.chum.id, "name": "quantity-report",
            "version": version, "contentHash": skill_content_hash(&meta, &files).unwrap(), "status": status,
            "meta": meta, "createdAt": self.sc.clock.now()}))
            .unwrap();
        self.sc.repos.skills.put(&v, &files).unwrap();
    }

    fn session(&self, kind: SessionKind, task: Option<&Task>, tainted: bool) -> Session {
        let mut s = plan_session(
            self.sc.ids.next().unwrap(),
            &self.chum.id,
            kind,
            task,
            None,
            self.sc.clock.now(),
        );
        s.tainted = tainted;
        self.sc.repos.sessions.insert(&s).unwrap();
        s
    }

    fn start(&self, s: &Session) -> Result<Task, String> {
        self.starter
            .start(
                &s.id,
                TaskStartRequest {
                    skill: "quantity-report".into(),
                    title: "Today's quantity report".into(),
                    request: "Let's do today's quantity report.".into(),
                    user_words: vec![],
                },
            )
            .unwrap()
    }
}

#[test]
fn s_102_a_conversation_queues_an_attended_task_on_the_newest_runnable_version() {
    let r = rig();
    r.skill(1, "verified");
    r.skill(2, "provisional");
    r.skill(3, "draft");
    let conv = r.session(SessionKind::Conversation, None, false);
    let task = r.start(&conv).unwrap();
    let stored = r.sc.repos.tasks.get(&task.id).unwrap().unwrap();
    assert_eq!(stored.state, TaskState::Queued);
    assert_eq!(stored.skill_pin.as_ref().unwrap().version.get(), 2);
    assert!(stored.trigger_id.is_none());
    assert_eq!(task_request(&stored), Some("Let's do today's quantity report."));
    assert_eq!(r.woken.load(Ordering::SeqCst), 1);
    let audit: Vec<_> =
        r.sc.repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.what.as_str() == "task.start")
            .collect();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].refs["skill"].as_str(), "quantity-report@2");
    assert_eq!(audit[0].refs["session"].as_str(), conv.id.as_str());
}

#[test]
fn s_102_a_tainted_conversation_starts_a_tainted_task_and_tasks_start_no_tasks() {
    let r = rig();
    r.skill(1, "verified");
    let tainted = r.session(SessionKind::Conversation, None, true);
    let task = r.start(&tainted).unwrap();
    assert!(task_has_untrusted_input(&task));
    let own = r.session(SessionKind::Task, Some(&task), false);
    let refused = r.start(&own).unwrap_err();
    assert!(refused.contains("only a conversation"), "{refused}");
    // A refused start stores nothing and wakes nobody.
    assert_eq!(r.woken.load(Ordering::SeqCst), 1);
    assert_eq!(
        r.sc.repos
            .tasks
            .list_by_state(&ALL_TASK_STATES, Some(&r.chum.id))
            .unwrap()
            .len(),
        1
    );
}
