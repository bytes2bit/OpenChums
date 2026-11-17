use openchums_protocol::{Clock, EpochMs};
use openchums_util::{TimerHandle, Timers};
use std::sync::{Arc, Mutex};
struct Pending {
    at: EpochMs,
    seq: u64,
    callback: Box<dyn FnOnce() + Send>,
    handle: TimerHandle,
}
struct State {
    current: EpochMs,
    seq: u64,
    pending: Vec<Pending>,
}
#[derive(Clone)]
pub struct FakeClock {
    state: Arc<Mutex<State>>,
}
impl Default for FakeClock {
    fn default() -> Self {
        Self::from_iso("2026-11-17T06:00:00Z").unwrap()
    }
}
impl FakeClock {
    pub fn new(start: EpochMs) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                current: start,
                seq: 0,
                pending: vec![],
            })),
        }
    }
    pub fn from_iso(start: &str) -> Result<Self, String> {
        let t = start
            .parse::<jiff::Timestamp>()
            .map_err(|_| "invalid initial clock timestamp")?;
        Ok(Self::new(
            EpochMs::new(t.as_millisecond()).map_err(|_| "invalid initial clock milliseconds")?,
        ))
    }
    pub fn pending_timers(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .pending
            .iter()
            .filter(|x| !x.handle.is_cancelled())
            .count()
    }
    pub async fn advance(&self, ms: i64) {
        let target =
            EpochMs::new(self.now().get().checked_add(ms).expect("clock overflow")).expect("clock range");
        self.advance_to(target).await;
    }
    pub async fn advance_to(&self, target: EpochMs) {
        loop {
            settle().await;
            let due = {
                let mut s = self.state.lock().unwrap();
                s.pending.retain(|x| !x.handle.is_cancelled());
                let index = s
                    .pending
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| x.at <= target)
                    .min_by_key(|(_, x)| (x.at, x.seq))
                    .map(|(i, _)| i);
                index.map(|i| {
                    let p = s.pending.remove(i);
                    s.current = s.current.max(p.at);
                    p
                })
            };
            if let Some(p) = due {
                (p.callback)();
            } else {
                break;
            }
        }
        {
            let mut s = self.state.lock().unwrap();
            s.current = s.current.max(target);
        }
        settle().await;
    }
}
impl Clock for FakeClock {
    fn now(&self) -> EpochMs {
        self.state.lock().unwrap().current
    }
}
impl Timers for FakeClock {
    fn at(&self, at: EpochMs, callback: Box<dyn FnOnce() + Send>) -> TimerHandle {
        let handle = TimerHandle::new();
        let mut s = self.state.lock().unwrap();
        let seq = s.seq;
        s.seq += 1;
        s.pending.push(Pending {
            at,
            seq,
            callback,
            handle: handle.clone(),
        });
        handle
    }
}
pub async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}
