//! Housekeeping (SPEC §8.2, §15.4, ADR-0050): creates memory consolidation tasks when enough new records
//! were written, and deletes transcripts of sessions that ended more than the retention ago. Plain code over
//! the store ports; it never calls a model (INV-15). Consolidation itself runs as a maintenance task.
use openchums_core::*;
use openchums_protocol::*;
use openchums_util::{TimerHandle, Timers};
use std::sync::{Arc, Mutex, Weak};

/// Called after every tick that did something.
pub type HousekeepingObserver = Arc<dyn Fn(&HousekeepingReport) + Send + Sync>;

#[derive(Clone)]
pub struct HousekeepingDeps {
    pub tx: Arc<dyn Transactor>,
    pub chums: Arc<dyn ChumRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub messages: Arc<dyn MessageRepository>,
    pub memories: Arc<dyn MemoryRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub timers: Arc<dyn Timers>,
    /// How long a closed session's transcript is kept ([`TRANSCRIPT_RETENTION_MS`] by default).
    pub retention_ms: i64,
    /// Called after every tick that did something, so the composition root can log it and wake the
    /// coordinator for new tasks.
    pub observer: Option<HousekeepingObserver>,
}

/// What one tick did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HousekeepingReport {
    /// Maintenance tasks created.
    pub maintenance: Vec<TaskId>,
    /// Sessions whose transcripts were deleted, with how many messages each lost.
    pub transcripts: Vec<(SessionId, u64)>,
}

#[derive(Default)]
struct State {
    timer: Option<TimerHandle>,
    generation: u64,
    stopped: bool,
}

pub struct Housekeeping {
    d: HousekeepingDeps,
    state: Mutex<State>,
}

fn internal(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message")
}

impl Housekeeping {
    pub fn new(d: HousekeepingDeps) -> Arc<Self> {
        Arc::new(Self {
            d,
            state: Mutex::new(State::default()),
        })
    }

    /// Look at every Chum once.
    pub fn tick(&self) -> PortResult<HousekeepingReport> {
        let now = self.d.clock.now();
        let mut report = HousekeepingReport::default();
        for chum in self.d.chums.list()? {
            if !chum.paused
                && let Some(task) = self.consolidation(&chum, now)?
            {
                report.maintenance.push(task);
            }
            report.transcripts.extend(self.expire_transcripts(&chum, now)?);
        }
        if (!report.maintenance.is_empty() || !report.transcripts.is_empty())
            && let Some(observe) = &self.d.observer
        {
            observe(&report);
        }
        Ok(report)
    }

    /// A consolidation task when enough records were written since the last one (§8.2).
    fn consolidation(&self, chum: &Chum, now: EpochMs) -> PortResult<Option<TaskId>> {
        let tasks = self.d.tasks.list_by_state(&ALL_TASK_STATES, Some(&chum.id))?;
        // Records count from just after the last consolidation was planned, so none counts twice.
        let since = last_consolidation(&tasks)
            .and_then(|at| EpochMs::new(at.get().saturating_add(1)).ok())
            .unwrap_or(EpochMs::new(0).expect("epoch"));
        let written = self.d.memories.count_created_since(&chum.id, since)?;
        let id = self
            .d
            .ids
            .next::<TaskId>()
            .map_err(|_| internal("A task id could not be generated."))?;
        let Some(task) = plan_consolidation(chum, written, id, now) else {
            return Ok(None);
        };
        let inserted = self.d.tasks.insert_if_new(&task)?;
        Ok(inserted.created.then_some(inserted.task.id))
    }

    /// Delete the transcripts of the Chum's sessions that ended more than the retention ago (§15.4). A closed
    /// session is archived in the same transaction; its record, outputs, usage, provenance and audit stay.
    fn expire_transcripts(&self, chum: &Chum, now: EpochMs) -> PortResult<Vec<(SessionId, u64)>> {
        let mut out = vec![];
        for s in self.d.sessions.list_by_chum(&chum.id)? {
            if !transcript_expired(&s, now, self.d.retention_ms) {
                continue;
            }
            let mut deleted = 0;
            self.d.tx.transaction(&mut || {
                deleted = self.d.messages.delete_transcript(&s.id)?;
                let current = self.d.sessions.get(&s.id)?.unwrap_or_else(|| s.clone());
                if current.state == SessionState::Closed {
                    self.d
                        .sessions
                        .update(&transition_session(&current, SessionState::Archived, now)?)?;
                } else if deleted == 0 {
                    return Ok(());
                }
                self.audit(&s.id, deleted, now)
            })?;
            if deleted > 0 || s.state == SessionState::Closed {
                out.push((s.id.clone(), deleted));
            }
        }
        Ok(out)
    }

    /// A contentless audit entry for a deleted transcript.
    fn audit(&self, session: &SessionId, messages: u64, now: EpochMs) -> PortResult<()> {
        self.d.audit.append(&AuditEntry {
            id: self
                .d
                .ids
                .next()
                .map_err(|_| internal("An audit id could not be generated."))?,
            at: now,
            actor: AuditActor {
                kind: AuditActorKind::Runtime,
                id: None,
            },
            what: AuditVerb::new("retention.transcript_deleted").map_err(|_| internal("audit verb"))?,
            refs: [
                (
                    "session".to_owned(),
                    Text::new(session.as_str()).expect("session ids fit"),
                ),
                (
                    "messages".to_owned(),
                    Text::new(messages.to_string()).expect("a count fits"),
                ),
            ]
            .into_iter()
            .collect(),
            hashes: vec![],
        })
    }

    /// Tick now and then every [`HOUSEKEEPING_INTERVAL_MS`].
    pub fn start(self: &Arc<Self>) -> PortResult<HousekeepingReport> {
        self.state.lock().expect("housekeeping state").stopped = false;
        let report = self.tick()?;
        self.arm();
        Ok(report)
    }

    fn arm(self: &Arc<Self>) {
        let at = EpochMs::new(self.d.clock.now().get().saturating_add(HOUSEKEEPING_INTERVAL_MS))
            .expect("bounded wake time");
        let weak: Weak<Self> = Arc::downgrade(self);
        let generation = {
            let mut state = self.state.lock().expect("housekeeping state");
            if state.stopped {
                return;
            }
            if let Some(old) = state.timer.take() {
                old.cancel();
            }
            state.generation += 1;
            state.generation
        };
        let handle = self.d.timers.at(
            at,
            Box::new(move || {
                if let Some(h) = weak.upgrade() {
                    // A failed tick changes nothing; the next wake tries again.
                    let _ = h.tick();
                    h.arm();
                }
            }),
        );
        let mut state = self.state.lock().expect("housekeeping state");
        if state.stopped || state.generation != generation {
            handle.cancel();
        } else {
            state.timer = Some(handle);
        }
    }

    /// Stop ticking.
    pub fn stop(&self) {
        let mut state = self.state.lock().expect("housekeeping state");
        state.stopped = true;
        if let Some(timer) = state.timer.take() {
            timer.cancel();
        }
    }
}
