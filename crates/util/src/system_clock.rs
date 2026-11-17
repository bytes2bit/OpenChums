use openchums_protocol::{Clock, EpochMs};
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> EpochMs {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_millis();
        EpochMs::new(i64::try_from(ms).expect("epoch milliseconds fit i64"))
            .expect("epoch milliseconds safe integer")
    }
}
