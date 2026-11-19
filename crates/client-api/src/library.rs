//! `skill.*` and `memory.*` (SPEC §8, §9.2, §12.2, §15.4, ADR-0030): what a Chum knows and can do, as the
//! user sees and corrects it. Verification needs the user's confirmation and the readiness gate (D-14);
//! a correction is the user's statement and supersedes the old record (INV-11).
use crate::{Caller, MethodTable, audit, not_found};
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

/// Default and largest number of memories `memory.search` returns.
pub const DEFAULT_MEMORY_RESULTS: usize = 20;
pub const MAX_MEMORY_RESULTS: usize = 100;

/// The evidence the readiness gate needs for a version: fixture results and run outcomes (§9.2).
pub trait SkillEvidence: Send + Sync {
    fn evidence(&self, skill: &SkillVersion) -> PortResult<ReadinessEvidence>;
}

pub trait SkillLifecycle: Send + Sync {
    fn check(&self, skill: SkillRef) -> BoxFuture<'_, PortResult<SkillFixtureReport>>;
    fn publish(&self, client: &ClientId, skill: SkillRef) -> BoxFuture<'_, PortResult<SkillVersion>>;
    fn attest(&self, client: &ClientId, p: &SkillFixtureAttestParams) -> PortResult<Done>;
}

/// Records the user's correction as their own message and supersedes the memory with it.
pub trait MemoryCorrection: Send + Sync {
    fn correct(&self, client: &ClientId, p: &MemoryCorrectParams) -> PortResult<MemoryRecord>;
}

#[derive(Clone)]
pub struct LibraryDeps {
    pub tx: Arc<dyn Transactor>,
    pub chums: Arc<dyn ChumRepository>,
    pub skills: Arc<dyn SkillStore>,
    pub memories: Arc<dyn MemoryRepository>,
    pub audit: Arc<dyn AuditLog>,
    pub ids: Arc<dyn IdGen>,
    pub clock: Arc<dyn Clock>,
    pub evidence: Arc<dyn SkillEvidence>,
    pub lifecycle: Option<Arc<dyn SkillLifecycle>>,
    pub corrections: Arc<dyn MemoryCorrection>,
}

impl LibraryDeps {
    fn chum(&self, id: &ChumId) -> PortResult<()> {
        self.chums
            .get(id)?
            .map(|_| ())
            .ok_or_else(|| not_found(format!("Chum {id}")))
    }

    fn skill(&self, r: &SkillRef) -> PortResult<SkillVersion> {
        self.chum(&r.chum_id)?;
        self.skills
            .get(&r.chum_id, r.name.as_str(), r.version.get())?
            .ok_or_else(|| not_found(format!("Skill {}@{}", r.name, r.version.get())))
    }

    fn readiness(&self, skill: &SkillVersion, confirmed: bool) -> PortResult<Readiness> {
        let mut e = self.evidence.evidence(skill)?;
        e.user_confirmed = confirmed;
        Ok(readiness(skill, &e))
    }

    fn detail(&self, r: &SkillRef) -> PortResult<SkillDetail> {
        let skill = self.skill(r)?;
        let bytes = self
            .skills
            .read_file(&r.chum_id, r.name.as_str(), r.version.get(), "SKILL.md")?;
        let text = String::from_utf8_lossy(&bytes);
        let confirmed = skill.status == SkillStatus::Verified
            || skill
                .meta
                .status_history
                .iter()
                .any(|s| s.status == SkillStatus::Verified);
        let r = self.readiness(&skill, confirmed)?;
        Ok(SkillDetail {
            instructions: crate::text(text),
            readiness: SkillReadiness {
                ready: r.missing.iter().all(|m| m == "the user has not confirmed"),
                missing: r.missing,
            },
            skill,
        })
    }

    fn lifecycle(&self) -> PortResult<&dyn SkillLifecycle> {
        self.lifecycle.as_deref().ok_or_else(|| {
            ErrorEnvelope::new(
                ErrorCode::Unavailable,
                "The skill lifecycle service is unavailable.",
            )
            .expect("plain message")
        })
    }

    fn set_status(&self, caller: &Caller, r: &SkillRef, to: SkillStatus) -> PortResult<SkillVersion> {
        let mut updated = None;
        self.tx.transaction(&mut || {
            let skill = self.skill(r)?;
            let evidence = if to == SkillStatus::Verified {
                let mut e = self.evidence.evidence(&skill)?;
                e.user_confirmed = true;
                Some(e)
            } else {
                None
            };
            let next = transition_skill(&skill, to, self.clock.now(), evidence.as_ref())?;
            let version = r.version.get().to_string();
            self.skills.update_status(&next)?;
            audit(
                self.audit.as_ref(),
                self.ids.as_ref(),
                self.clock.as_ref(),
                caller,
                if to == SkillStatus::Verified {
                    "skill.confirm"
                } else {
                    "skill.retire"
                },
                &[
                    ("chum", r.chum_id.as_str()),
                    ("skill", r.name.as_str()),
                    ("version", &version),
                ],
            )?;
            updated = Some(next);
            Ok(())
        })?;
        Ok(updated.expect("status updated in the transaction"))
    }

    fn delete_memory(&self, caller: &Caller, id: &MemoryId) -> PortResult<Done> {
        self.tx.transaction(&mut || {
            let m = self
                .memories
                .get(id)?
                .ok_or_else(|| not_found(format!("Memory {id}")))?;
            self.memories.delete(id)?;
            audit(
                self.audit.as_ref(),
                self.ids.as_ref(),
                self.clock.as_ref(),
                caller,
                "memory.delete",
                &[("memory", id.as_str()), ("chum", m.chum_id.as_str())],
            )
        })?;
        Ok(Done::yes())
    }
}

/// Register `skill.*` and `memory.*`.
pub fn library_methods(d: LibraryDeps) -> MethodTable {
    let mut t = MethodTable::new();
    let d = Arc::new(d);

    let x = d.clone();
    t.add::<SkillListMethod, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            x.chum(&p.chum_id)?;
            let mut skills = x.skills.list(&p.chum_id, p.name.as_ref().map(|n| n.as_str()))?;
            skills
                .sort_by(|a, b| (a.name.as_str(), a.version.get()).cmp(&(b.name.as_str(), b.version.get())));
            Ok(SkillList { skills })
        }
    });
    let x = d.clone();
    t.add::<SkillInspect, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.detail(&p) }
    });
    let x = d.clone();
    t.add::<SkillCheck, _, _>(move |_, p| {
        let x = x.clone();
        async move { x.lifecycle()?.check(p).await }
    });
    let x = d.clone();
    t.add::<SkillPublish, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.lifecycle()?.publish(&caller.client_id, p).await }
    });
    let x = d.clone();
    t.add::<SkillFixtureAttest, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.lifecycle()?.attest(&caller.client_id, &p) }
    });
    let x = d.clone();
    t.add::<SkillConfirm, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.set_status(&caller, &p, SkillStatus::Verified) }
    });
    let x = d.clone();
    t.add::<SkillRetire, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.set_status(&caller, &p, SkillStatus::Retired) }
    });

    let x = d.clone();
    t.add::<MemorySearch, _, _>(move |_, p| {
        let x = x.clone();
        async move {
            x.chum(&p.chum_id)?;
            let limit = p.limit.map_or(DEFAULT_MEMORY_RESULTS, |l| {
                (l.get() as usize).min(MAX_MEMORY_RESULTS)
            });
            Ok(MemoryList {
                memories: x.memories.search(&p.chum_id, p.query.as_str(), limit)?,
            })
        }
    });
    let x = d.clone();
    t.add::<MemoryCorrect, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.corrections.correct(&caller.client_id, &p) }
    });
    let x = d;
    t.add::<MemoryDelete, _, _>(move |caller, p| {
        let x = x.clone();
        async move { x.delete_memory(&caller, &p.memory_id) }
    });
    t
}
