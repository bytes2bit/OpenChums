//! The scheduler: the source and create stages of the trigger pipeline for schedule and deadline
//! triggers (SPEC §6.2, ADR-0022). Plain code over the store ports (INV-15); no model is involved.
use openchums_core::*;
use openchums_protocol::*;
use openchums_util::{TimerHandle, Timers};
use std::sync::{Arc, Mutex, Weak};

/// Called after every tick, so the composition root can log what the scheduler did.
pub type TickObserver = Arc<dyn Fn(&TickReport) + Send + Sync>;

#[derive(Clone)]
pub struct SchedulerDeps {
    pub tx: Arc<dyn Transactor>,
    pub triggers: Arc<dyn TriggerRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub chums: Arc<dyn ChumRepository>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub timers: Arc<dyn Timers>,
    pub observer: Option<TickObserver>,
}

/// What one tick did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TickReport {
    /// Tasks created for due fires.
    pub created: Vec<TaskId>,
    /// Triggers that could not be evaluated; their cursor did not move, so the next tick retries.
    pub failed: Vec<(TriggerId, ErrorEnvelope)>,
    /// The earliest next occurrence of any scheduled trigger after this tick.
    pub next_fire: Option<EpochMs>,
}

#[derive(Default)]
struct State {
    timer: Option<TimerHandle>,
    /// Bumped by every arm, so an arm that a nested (inline) arm overtook drops its own handle.
    generation: u64,
    stopped: bool,
}

/// Turns due schedule and deadline fires into queued tasks.
///
/// Each trigger has a cursor (`evaluated_until`). A tick evaluates `(cursor, now]`, creates the due tasks
/// and advances the cursor in one transaction per trigger. Task idempotency keys come from the trigger and
/// the occurrence, so a repeated tick, a crash between the two writes or a restarted scheduler cannot create
/// a fire twice (INV-08).
pub struct Scheduler {
    d: SchedulerDeps,
    state: Mutex<State>,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

impl Scheduler {
    pub fn new(d: SchedulerDeps) -> Arc<Self> {
        Arc::new(Self {
            d,
            state: Mutex::new(State::default()),
        })
    }

    /// Evaluate every enabled schedule and deadline trigger up to now.
    pub fn tick(&self) -> PortResult<TickReport> {
        let now = self.d.clock.now();
        let mut report = TickReport::default();
        for trigger in self.d.triggers.list_enabled()? {
            if !is_scheduled(&trigger) {
                continue;
            }
            match self.evaluate(&trigger, now) {
                Ok((created, next)) => {
                    report.created.extend(created);
                    if let Some(next) = next {
                        report.next_fire = Some(report.next_fire.map_or(next, |n| n.min(next)));
                    }
                }
                Err(e) => report.failed.push((trigger.id.clone(), e)),
            }
        }
        if let Some(observer) = &self.d.observer {
            observer(&report);
        }
        Ok(report)
    }

    fn evaluate(&self, trigger: &Trigger, now: EpochMs) -> PortResult<(Vec<TaskId>, Option<EpochMs>)> {
        let chum = self
            .d
            .chums
            .get(&trigger.chum_id)?
            .ok_or_else(|| internal("A scheduled trigger belongs to a Chum that does not exist."))?;
        let mut created = vec![];
        self.d.tx.transaction(&mut || {
            created.clear();
            let cursor = self.d.triggers.get_evaluated_until(&trigger.id)?;
            let Some((from, until)) = schedule_window(cursor, now) else {
                if cursor.is_none() {
                    // First seen: start the cursor here, without backfilling earlier occurrences.
                    self.d.triggers.set_evaluated_until(&trigger.id, now)?;
                }
                return Ok(());
            };
            // After downtime only the most recent missed occurrence fires (`due_fires` default).
            for fire in due_fires(trigger, &chum.timezone, from, until, None)? {
                let id = self
                    .d
                    .ids
                    .next::<TaskId>()
                    .map_err(|_| internal("A task id could not be generated."))?;
                let inserted = self
                    .d
                    .tasks
                    .insert_if_new(&plan_fire_task(trigger, &fire, id, now))?;
                if inserted.created {
                    created.push(inserted.task.id);
                }
            }
            self.d.triggers.set_evaluated_until(&trigger.id, until)
        })?;
        Ok((created, next_wake(trigger, &chum.timezone, now)?))
    }

    /// Tick now and keep ticking: at the next due occurrence, and at least every
    /// [`SCHEDULER_RESCAN_MS`] so new and edited triggers are picked up.
    pub fn start(self: &Arc<Self>) -> PortResult<TickReport> {
        self.state.lock().expect("scheduler state").stopped = false;
        let report = self.tick()?;
        self.arm(report.next_fire);
        Ok(report)
    }

    fn arm(self: &Arc<Self>, next_fire: Option<EpochMs>) {
        let now = self.d.clock.now().get();
        let rescan = now.saturating_add(SCHEDULER_RESCAN_MS);
        let at = next_fire.map_or(rescan, |n| n.get().min(rescan)).max(now);
        let at = EpochMs::new(at).expect("bounded wake time");
        let weak: Weak<Self> = Arc::downgrade(self);
        let generation = {
            let mut state = self.state.lock().expect("scheduler state");
            if state.stopped {
                return;
            }
            if let Some(old) = state.timer.take() {
                old.cancel();
            }
            state.generation += 1;
            state.generation
        };
        // Registered without the lock held: a timer that is already due may run inline.
        let handle = self.d.timers.at(
            at,
            Box::new(move || {
                if let Some(s) = weak.upgrade() {
                    // A failed tick moved no cursor; the next wake retries it.
                    let next = s.tick().ok().and_then(|r| r.next_fire);
                    s.arm(next);
                }
            }),
        );
        let mut state = self.state.lock().expect("scheduler state");
        if state.stopped || state.generation != generation {
            handle.cancel();
        } else {
            state.timer = Some(handle);
        }
    }

    /// Stop ticking. Cursors and created tasks stay as they are.
    pub fn stop(&self) {
        let mut state = self.state.lock().expect("scheduler state");
        state.stopped = true;
        if let Some(timer) = state.timer.take() {
            timer.cancel();
        }
    }
}
