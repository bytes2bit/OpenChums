//! Production identifiers: time-ordered and random, so IDs sort by creation and never collide in practice.
use openchums_protocol::{Clock, IdGen, IdKind};
use rand::Rng;
use std::sync::Arc;

const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// IDs bodies of 20 lowercase alphanumerics: 9 for the creation millisecond in base 36, 11 random.
pub struct RandomIds {
    clock: Arc<dyn Clock>,
}

impl RandomIds {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock }
    }
}

impl IdGen for RandomIds {
    fn next_body(&self, _: IdKind) -> String {
        let mut ms = self.clock.now().get().max(0) as u64;
        let mut stamp = [b'0'; 9];
        for slot in stamp.iter_mut().rev() {
            *slot = ALPHABET[(ms % 36) as usize];
            ms /= 36;
        }
        let mut rng = rand::rng();
        let tail: String = (0..11)
            .map(|_| ALPHABET[rng.random_range(0..36)] as char)
            .collect();
        format!("{}{tail}", String::from_utf8_lossy(&stamp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchums_protocol::{EpochMs, IdGenExt, TaskId};
    use std::collections::BTreeSet;

    struct At(i64);
    impl Clock for At {
        fn now(&self) -> EpochMs {
            EpochMs::new(self.0).unwrap()
        }
    }

    #[test]
    fn ids_are_valid_unique_and_ordered_by_time() {
        let early = RandomIds::new(Arc::new(At(1_000)));
        let late = RandomIds::new(Arc::new(At(2_000_000_000_000)));
        let a: TaskId = early.next().unwrap();
        let b: TaskId = late.next().unwrap();
        assert!(a.as_str() < b.as_str());
        let many: BTreeSet<String> = (0..1000).map(|_| early.next_body(IdKind::Task)).collect();
        assert_eq!(many.len(), 1000);
    }
}
