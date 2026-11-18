//! Immutable all-or-nothing resource leases (§6.3, INV-09).
use openchums_protocol::*;
use std::collections::BTreeSet;
/// Ordered map: replacements retain their position, matching JavaScript Map iteration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LeaseTable(Vec<(LeaseName, Lease)>);
impl LeaseTable {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, name: &LeaseName) -> Option<&Lease> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, l)| l)
    }
    pub fn contains_key(&self, name: &LeaseName) -> bool {
        self.get(name).is_some()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&LeaseName, &Lease)> {
        self.0.iter().map(|(n, l)| (n, l))
    }
    pub fn values(&self) -> impl Iterator<Item = &Lease> {
        self.0.iter().map(|(_, l)| l)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Lease> {
        self.0.iter_mut().map(|(_, l)| l)
    }
    pub fn insert(&mut self, name: LeaseName, lease: Lease) -> Option<Lease> {
        if let Some((_, l)) = self.0.iter_mut().find(|(n, _)| *n == name) {
            Some(std::mem::replace(l, lease))
        } else {
            self.0.push((name, lease));
            None
        }
    }
}
impl FromIterator<(LeaseName, Lease)> for LeaseTable {
    fn from_iter<T: IntoIterator<Item = (LeaseName, Lease)>>(iter: T) -> Self {
        let mut table = Self::new();
        for (n, l) in iter {
            table.insert(n, l);
        }
        table
    }
}
impl std::ops::Index<&LeaseName> for LeaseTable {
    type Output = Lease;
    fn index(&self, name: &LeaseName) -> &Lease {
        self.get(name).expect("lease name is present")
    }
}
pub fn empty_lease_table() -> LeaseTable {
    LeaseTable::new()
}
pub const DEFAULT_LEASE_TTL_MS: i64 = 60_000;
pub fn is_live(lease: &Lease, now: EpochMs) -> bool {
    lease.expires_at > now
}
#[derive(Clone, Debug, PartialEq)]
pub struct LeaseConflict {
    pub name: LeaseName,
    pub holder_task_id: TaskId,
}
#[derive(Clone, Debug)]
pub struct AcquireRequest {
    pub names: Vec<LeaseName>,
    pub holder: TaskId,
    pub now: EpochMs,
    pub ttl_ms: Option<DurationMs>,
    pub lease_ids: Vec<LeaseId>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum AcquireResult {
    Acquired { table: LeaseTable, leases: Vec<Lease> },
    Conflicts(Vec<LeaseConflict>),
}
pub fn acquire_leases(table: &LeaseTable, req: &AcquireRequest) -> Result<AcquireResult, ErrorEnvelope> {
    if req.lease_ids.len() != req.names.len() {
        return Err(ErrorEnvelope::new(ErrorCode::InvalidArgument, "one lease id per name").expect("error"));
    }
    let mut seen = BTreeSet::new();
    let mut conflicts = vec![];
    for name in &req.names {
        if !seen.insert(name) {
            continue;
        }
        if let Some(held) = table.get(name)
            && is_live(held, req.now)
            && held.holder_task_id != req.holder
        {
            conflicts.push(LeaseConflict {
                name: name.clone(),
                holder_task_id: held.holder_task_id.clone(),
            });
        }
    }
    if !conflicts.is_empty() {
        return Ok(AcquireResult::Conflicts(conflicts));
    }
    let expiry = EpochMs::new(req.now.get() + req.ttl_ms.map_or(DEFAULT_LEASE_TTL_MS, DurationMs::get))
        .map_err(|e| ErrorEnvelope::new(ErrorCode::InvalidArgument, e.to_string()).expect("error"))?;
    let mut next = table.clone();
    let mut leases = vec![];
    for (i, name) in req.names.iter().enumerate() {
        let held = next
            .get(name)
            .filter(|l| is_live(l, req.now) && l.holder_task_id == req.holder);
        let lease = Lease {
            name: name.clone(),
            lease_id: held.map_or_else(|| req.lease_ids[i].clone(), |l| l.lease_id.clone()),
            holder_task_id: req.holder.clone(),
            acquired_at: held.map_or(req.now, |l| l.acquired_at),
            heartbeat_at: req.now,
            expires_at: expiry,
        };
        next.insert(name.clone(), lease.clone());
        leases.push(lease);
    }
    Ok(AcquireResult::Acquired { table: next, leases })
}
pub fn heartbeat_leases(
    table: &LeaseTable,
    holder: &TaskId,
    now: EpochMs,
    ttl_ms: Option<DurationMs>,
) -> Result<LeaseTable, ErrorEnvelope> {
    let lost: Vec<_> = table
        .values()
        .filter(|l| &l.holder_task_id == holder && !is_live(l, now))
        .map(|l| l.name.to_string())
        .collect();
    if !lost.is_empty() {
        return Err(ErrorEnvelope::new(
            ErrorCode::FailedPrecondition,
            format!("lease expired before heartbeat: {}", lost.join(", ")),
        )
        .expect("error")
        .with_details(
            serde_json::json!({"lost":lost})
                .as_object()
                .expect("object")
                .clone(),
        ));
    }
    let mut next = table.clone();
    for l in next.values_mut() {
        if &l.holder_task_id == holder {
            l.heartbeat_at = now;
            l.expires_at = EpochMs::new(now.get() + ttl_ms.map_or(DEFAULT_LEASE_TTL_MS, DurationMs::get))
                .map_err(|e| ErrorEnvelope::new(ErrorCode::InvalidArgument, e.to_string()).expect("error"))?;
        }
    }
    Ok(next)
}
pub fn release_leases(table: &LeaseTable, holder: &TaskId, names: Option<&[LeaseName]>) -> LeaseTable {
    table
        .iter()
        .filter(|(n, l)| &l.holder_task_id != holder || names.is_some_and(|ns| !ns.contains(n)))
        .map(|(n, l)| (n.clone(), l.clone()))
        .collect()
}
pub fn expire_leases(table: &LeaseTable, now: EpochMs) -> (LeaseTable, Vec<Lease>) {
    (
        table
            .iter()
            .filter(|(_, l)| is_live(l, now))
            .map(|(n, l)| (n.clone(), l.clone()))
            .collect(),
        table.values().filter(|l| !is_live(l, now)).cloned().collect(),
    )
}
pub fn describe_lease(name: &LeaseName) -> String {
    let (kind, rest) = name.as_str().split_once(':').expect("validated lease");
    match kind {
        "file" => format!("the file {rest}"),
        "report" => format!("the report {rest}"),
        "device" => rest
            .strip_suffix("/desktop")
            .map_or_else(|| format!("the device {rest}"), |r| format!("the desktop on {r}")),
        "sap" => "the SAP window".into(),
        _ => name.to_string(),
    }
}
pub fn lease_held_block(conflict: &LeaseConflict, holder_title: Option<&str>) -> BlockedInfo {
    BlockedInfo {
        reason: BlockedReason::LeaseHeld,
        message: NonEmpty::new(format!(
            "Waiting for {}; {} is using it.",
            describe_lease(&conflict.name),
            holder_title.filter(|s| !s.is_empty()).unwrap_or("another task")
        ))
        .expect("message"),
        retry_at: None,
    }
}
#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
