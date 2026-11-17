//! The scheduler over the real store and a fake clock (SPEC §6.2, INV-08, INV-15, ADR-0022).
use openchums_core::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Fails `set_evaluated_until` while `fail` is above zero, after the tasks of the window were written.
struct FlakyCursor {
    inner: Arc<dyn TriggerRepository>,
    fail: AtomicUsize,
}
impl TriggerRepository for FlakyCursor {
    fn insert(&self, v: &Trigger) -> PortResult<()> {
        self.inner.insert(v)
    }
    fn update(&self, v: &Trigger) -> PortResult<()> {
        self.inner.update(v)
    }
    fn get(&self, id: &TriggerId) -> PortResult<Option<Trigger>> {
        self.inner.get(id)
    }
    fn list_by_chum(&self, id: &ChumId) -> PortResult<Vec<Trigger>> {
        self.inner.list_by_chum(id)
    }
    fn list_enabled(&self) -> PortResult<Vec<Trigger>> {
        self.inner.list_enabled()
    }
    fn get_evaluated_until(&self, id: &TriggerId) -> PortResult<Option<EpochMs>> {
        self.inner.get_evaluated_until(id)
    }
    fn set_evaluated_until(&self, id: &TriggerId, at: EpochMs) -> PortResult<()> {
        if self
            .fail
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(ErrorEnvelope::new(ErrorCode::Unavailable, "The disk is busy.").unwrap());
        }
        self.inner.set_evaluated_until(id, at)
    }
}

struct Rig {
    sc: Scenario,
    chum: Chum,
}

impl Rig {
    /// Starts at 2026-11-17T06:00:00Z, 07:00 in the Chum's Europe/Paris.
    fn new() -> Self {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        Self { sc, chum }
    }
    fn deps(&self) -> SchedulerDeps {
        SchedulerDeps {
            tx: Arc::new(self.sc.db.clone()),
            triggers: self.sc.repos.triggers.clone(),
            tasks: self.sc.repos.tasks.clone(),
            chums: self.sc.repos.chums.clone(),
            ids: self.sc.ids.clone(),
            clock: self.sc.clock.clone(),
            timers: self.sc.clock.clone(),
            observer: None,
        }
    }
    fn scheduler(&self) -> Arc<Scheduler> {
        Scheduler::new(self.deps())
    }
    fn trigger(&self, spec: Value, over: Value) -> Trigger {
        let mut v = json!({"id": self.sc.ids.next::<TriggerId>().unwrap(), "chumId": self.chum.id,
            "title": "Morning report", "spec": spec});
        v.as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        let t: Trigger = serde_json::from_value(v).unwrap();
        self.sc.repos.triggers.insert(&t).unwrap();
        t
    }
    fn daily(&self) -> Trigger {
        self.trigger(json!({"kind": "schedule", "cron": "30 7 * * *"}), json!({}))
    }
    fn tasks_of(&self, t: &Trigger) -> Vec<Task> {
        let mut tasks: Vec<Task> = self
            .sc
            .repos
            .tasks
            .list_by_state(&[TaskState::Queued], None)
            .unwrap()
            .into_iter()
            .filter(|x| x.trigger_id.as_ref() == Some(&t.id))
            .collect();
        tasks.sort_by_key(|x| ScheduledTaskInput::from_task(x).unwrap().fire_at);
        tasks
    }
    fn fire_times(&self, t: &Trigger) -> Vec<i64> {
        self.tasks_of(t)
            .iter()
            .map(|x| ScheduledTaskInput::from_task(x).unwrap().fire_at.get())
            .collect()
    }
    fn start_ms(&self) -> i64 {
        "2026-11-17T06:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
    }
}

#[tokio::test]
async fn inv_15_inv_08_fake_clock_fires_a_schedule_exactly_once() {
    let r = Rig::new();
    let t = r.daily();
    let fire = r.start_ms() + 30 * MINUTE; // 07:30 Paris
    let s = r.scheduler();
    assert!(s.start().unwrap().created.is_empty());
    r.sc.clock.advance(29 * MINUTE).await;
    assert!(r.tasks_of(&t).is_empty(), "nothing before 07:30");

    // The timer wakes the scheduler at 07:30; the task is created once.
    r.sc.clock.advance(MINUTE).await;
    assert_eq!(r.fire_times(&t), [fire]);
    let task = &r.tasks_of(&t)[0];
    assert_eq!(task.title, t.title);
    assert!(!task_has_untrusted_input(task));

    // More ticks, rescans and a restarted scheduler on the same day change nothing.
    assert!(s.tick().unwrap().created.is_empty());
    r.sc.clock.advance(3 * HOUR).await;
    s.stop();
    let again = r.scheduler();
    assert!(again.start().unwrap().created.is_empty());
    r.sc.clock.advance(HOUR).await;
    assert_eq!(r.fire_times(&t), [fire]);

    // The next day's occurrence is a new fire, created once.
    r.sc.clock.advance_to(EpochMs::new(fire + DAY).unwrap()).await;
    r.sc.clock.advance(10 * MINUTE).await;
    assert_eq!(r.fire_times(&t), [fire, fire + DAY]);
    again.stop();
}

#[tokio::test]
async fn inv_08_evaluating_a_window_again_creates_nothing_new() {
    let r = Rig::new();
    let t = r.daily();
    let s = r.scheduler();
    s.start().unwrap();
    r.sc.clock.advance(HOUR).await;
    assert_eq!(r.tasks_of(&t).len(), 1);
    // Every tick records how far it evaluated.
    assert_eq!(
        r.sc.repos.triggers.get_evaluated_until(&t.id).unwrap(),
        Some(r.sc.clock.now())
    );
    // A cursor that did not reach the store (a crash) means the window is evaluated again.
    r.sc.repos
        .triggers
        .set_evaluated_until(&t.id, EpochMs::new(r.start_ms()).unwrap())
        .unwrap();
    let report = s.tick().unwrap();
    assert!(report.created.is_empty() && report.failed.is_empty());
    assert_eq!(r.tasks_of(&t).len(), 1);
    s.stop();
}

#[tokio::test]
async fn a_tick_writes_tasks_and_cursor_together_or_not_at_all() {
    let r = Rig::new();
    let t = r.daily();
    let flaky = Arc::new(FlakyCursor {
        inner: r.sc.repos.triggers.clone(),
        fail: AtomicUsize::new(0),
    });
    let s = Scheduler::new(SchedulerDeps {
        triggers: flaky.clone(),
        ..r.deps()
    });
    s.tick().unwrap();
    r.sc.clock.advance(HOUR).await;
    flaky.fail.store(1, Ordering::SeqCst);
    let report = s.tick().unwrap();
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, t.id);
    assert!(
        r.tasks_of(&t).is_empty(),
        "the task was rolled back with the cursor"
    );
    assert_eq!(
        r.sc.repos.triggers.get_evaluated_until(&t.id).unwrap(),
        Some(EpochMs::new(r.start_ms()).unwrap())
    );
    // The next tick retries the same window.
    assert_eq!(s.tick().unwrap().created.len(), 1);
    assert_eq!(r.tasks_of(&t).len(), 1);
}

#[tokio::test]
async fn after_downtime_only_the_latest_missed_occurrence_fires() {
    let r = Rig::new();
    let t = r.daily();
    let s = r.scheduler();
    s.start().unwrap();
    s.stop();
    // The daemon is down for three days.
    r.sc.clock.advance(3 * DAY + HOUR).await;
    assert!(r.tasks_of(&t).is_empty());
    let after = r.scheduler();
    assert_eq!(after.start().unwrap().created.len(), 1);
    assert_eq!(r.fire_times(&t), [r.start_ms() + 3 * DAY + 30 * MINUTE]);
    after.stop();
}

#[tokio::test]
async fn a_trigger_is_not_backfilled_before_the_scheduler_first_sees_it() {
    let r = Rig::new();
    let s = r.scheduler();
    s.start().unwrap();
    r.sc.clock.advance(HOUR).await; // 08:00 Paris: today's 07:30 has passed.
    // Added while running: the next rescan sees it and starts its cursor there.
    let t = r.daily();
    r.sc.clock.advance(2 * MINUTE).await;
    assert!(r.tasks_of(&t).is_empty());
    assert!(r.sc.repos.triggers.get_evaluated_until(&t.id).unwrap().is_some());
    r.sc.clock.advance(DAY).await;
    assert_eq!(r.fire_times(&t), [r.start_ms() + DAY + 30 * MINUTE]);
    s.stop();
}

#[tokio::test]
async fn a_deadline_fires_once_at_its_lead_time() {
    let r = Rig::new();
    let due = r.start_ms() + DAY;
    let t = r.trigger(
        json!({"kind": "deadline", "at": due, "leadMs": 2 * HOUR}),
        json!({"title": "VAT filing"}),
    );
    let s = r.scheduler();
    s.start().unwrap();
    r.sc.clock.advance(DAY - 2 * HOUR - MINUTE).await;
    assert!(r.tasks_of(&t).is_empty());
    r.sc.clock.advance(MINUTE).await;
    assert_eq!(r.fire_times(&t), [due - 2 * HOUR]);
    r.sc.clock.advance(3 * DAY).await;
    assert_eq!(r.tasks_of(&t).len(), 1);
    s.stop();
}

#[tokio::test]
async fn disabled_and_event_triggers_are_left_alone() {
    let r = Rig::new();
    let off = r.trigger(
        json!({"kind": "schedule", "cron": "30 7 * * *"}),
        json!({"enabled": false}),
    );
    let event = r.trigger(
        json!({"kind": "event", "source": "mail", "eventType": "message.received"}),
        json!({"title": "Inbox"}),
    );
    let s = r.scheduler();
    s.start().unwrap();
    r.sc.clock.advance(2 * DAY).await;
    assert!(r.tasks_of(&off).is_empty() && r.tasks_of(&event).is_empty());
    assert_eq!(r.sc.repos.triggers.get_evaluated_until(&off.id).unwrap(), None);
    assert_eq!(r.sc.repos.triggers.get_evaluated_until(&event.id).unwrap(), None);
    s.stop();
}

#[tokio::test]
async fn the_scheduler_wakes_at_the_next_fire_or_rescan_and_stop_cancels_it() {
    let r = Rig::new();
    r.daily();
    let reports = Arc::new(AtomicUsize::new(0));
    let seen = reports.clone();
    let s = Scheduler::new(SchedulerDeps {
        observer: Some(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        })),
        ..r.deps()
    });
    let first = s.start().unwrap();
    assert_eq!(first.next_fire.unwrap().get(), r.start_ms() + 30 * MINUTE);
    assert_eq!(r.sc.clock.pending_timers(), 1);
    // Idle for 30 minutes: one tick per rescan interval, no more.
    r.sc.clock.advance(30 * MINUTE).await;
    assert_eq!(reports.load(Ordering::SeqCst), 1 + 30);
    assert_eq!(r.sc.clock.pending_timers(), 1);
    s.stop();
    assert_eq!(r.sc.clock.pending_timers(), 0);
    r.sc.clock.advance(DAY).await;
    assert_eq!(reports.load(Ordering::SeqCst), 31);
}
