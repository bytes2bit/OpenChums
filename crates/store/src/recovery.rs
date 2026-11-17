use crate::{Database, StoreResult, action_repository, lease_repository};
use openchums_core::{ActionRepository, LeaseRepository};
use openchums_protocol::*;
use std::sync::Arc;
#[derive(Clone, Debug)]
pub struct RecoveryReport {
    pub in_doubt: Vec<Action>,
    pub released_leases: Vec<Lease>,
}
struct NoIds;
impl IdGen for NoIds {
    fn next_body(&self, _: IdKind) -> String {
        panic!("recovery acquires no lease")
    }
}
pub fn recover_on_open(db: &Database, clock: &dyn Clock) -> StoreResult<RecoveryReport> {
    let now = clock.now();
    db.transaction(||{let actions=action_repository(db);let mut in_doubt=vec![];for mut a in actions.list_by_state(&[ActionState::Executing],None)?{a.state=ActionState::InDoubt;a.updated_at=now;a.outcome=Some(Text::new("The runtime stopped while this action was executing; its outcome is unknown until reconciled.").expect("recovery outcome"));actions.update(&a,ActionState::Executing)?;in_doubt.push(a)}let released_leases=lease_repository(db,Arc::new(NoIds)).expire(now)?;Ok(RecoveryReport{in_doubt,released_leases})})
}
