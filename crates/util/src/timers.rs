//! Injected scheduling; services never need ambient timers to run offline scenarios.
use openchums_protocol::{Clock, EpochMs};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Clone)]
pub struct TimerHandle {
    cancelled: Arc<AtomicBool>,
}
impl Default for TimerHandle {
    fn default() -> Self {
        Self::new()
    }
}
impl TimerHandle {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}
pub trait Timers: Send + Sync {
    fn at(&self, at: EpochMs, callback: Box<dyn FnOnce() + Send>) -> TimerHandle;
}
pub struct SystemTimers {
    clock: Arc<dyn Clock>,
}
impl SystemTimers {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}
impl Timers for SystemTimers {
    fn at(&self, at: EpochMs, callback: Box<dyn FnOnce() + Send>) -> TimerHandle {
        let handle = TimerHandle::new();
        let token = handle.clone();
        let clock = self.clock.clone();
        if at <= clock.now() {
            callback();
            return handle;
        }
        std::thread::spawn(move || {
            loop {
                if token.is_cancelled() {
                    return;
                }
                let delay = at.get().saturating_sub(clock.now().get());
                if delay <= 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(delay.min(1000) as u64));
            }
            if !token.is_cancelled() {
                callback();
            }
        });
        handle
    }
}
