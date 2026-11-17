use openchums_protocol::{IdGen, IdKind};
use std::{collections::BTreeMap, sync::Mutex};
#[derive(Default)]
pub struct SequentialIds {
    counters: Mutex<BTreeMap<String, u64>>,
}
impl IdGen for SequentialIds {
    fn next_body(&self, kind: IdKind) -> String {
        let mut counters = self.counters.lock().unwrap();
        let count = counters.entry(format!("{kind:?}")).or_default();
        *count += 1;
        format!("{count:06}")
    }
}
