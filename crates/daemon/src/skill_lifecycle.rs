//! Authenticated publication and verification of immutable skill versions (§9.2, ADR-0064).
use openchums_client_api::{SkillEvidence, SkillLifecycle};
use openchums_core::*;
use openchums_protocol::*;
use openchums_services::{Conversations, SkillRunner};
use openchums_store::{Database, Repositories};
use serde_json::json;
use std::{collections::BTreeSet, sync::Arc};

const FIXTURE_ATTESTED: &str = "skill.fixture_attested";

pub(crate) struct SkillLibrary {
    pub db: Database,
    pub repos: Repositories,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub runner: Option<Arc<SkillRunner>>,
    pub conversations: Arc<Conversations>,
}

fn error(code: ErrorCode, message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(code, message).expect("plain message")
}

fn reference(value: &str) -> Text<0, 512> {
    Text::new(value).expect("bounded reference")
}

/// The attestation follows an unchanged case across skill revisions. Names, input and expected bytes,
/// and the declared source all contribute independently of the program that will run the case.
fn fixture_fingerprint(files: &[(String, Sha256)], case: &str) -> Sha256 {
    let prefix = format!("{FIXTURES_DIR}/{case}/");
    let files = files
        .iter()
        .filter_map(|(p, h)| p.strip_prefix(&prefix).map(|path| (path, h)))
        .collect::<std::collections::BTreeMap<_, _>>();
    hash_canonical(&json!({"case":case,"files":files}))
}

fn report(cases: Vec<FixtureCaseOutcome>) -> SkillFixtureReport {
    SkillFixtureReport {
        passed: !cases.is_empty() && cases.iter().all(FixtureCaseOutcome::passed),
        cases: cases
            .into_iter()
            .map(|c| SkillFixtureResult {
                passed: c.passed(),
                case: c.case,
                source: c.source,
                expected_matched: c.expected_matched,
                checks: c.checks.into_iter().collect(),
                reason: c.reason,
            })
            .collect(),
    }
}

impl SkillLibrary {
    fn skill(&self, r: &SkillRef) -> PortResult<SkillVersion> {
        self.repos
            .skills
            .get(&r.chum_id, r.name.as_str(), r.version.get())?
            .ok_or_else(|| error(ErrorCode::NotFound, "The skill version was not found."))
    }

    fn runner(&self) -> PortResult<&SkillRunner> {
        self.runner.as_deref().ok_or_else(|| {
            error(
                ErrorCode::Unavailable,
                "Skills cannot run here: no engine runs workers.",
            )
        })
    }

    fn publishable(&self, r: &SkillRef) -> PortResult<(SessionId, SkillVersion)> {
        let id = self.repos.sessions.get_foreground(&r.chum_id)?.ok_or_else(|| {
            error(
                ErrorCode::FailedPrecondition,
                "Resume the draft's lesson before publishing.",
            )
        })?;
        let root = active_lesson(self.repos.sessions.as_ref(), &id)?;
        let versions = self.repos.skills.list(&r.chum_id, Some(r.name.as_str()))?;
        let Some(latest) = versions
            .iter()
            .filter(|s| lesson_owns_draft(&root, s))
            .max_by_key(|s| s.version)
            .filter(|s| s.version == r.version)
        else {
            return Err(error(
                ErrorCode::FailedPrecondition,
                "Publish the latest draft from its own active lesson.",
            ));
        };
        if latest.meta.checks.is_empty() {
            return Err(error(
                ErrorCode::FailedPrecondition,
                "Add at least one check before publishing.",
            ));
        }
        Ok((id, latest.clone()))
    }

    async fn publish_draft(&self, client: &ClientId, r: &SkillRef) -> PortResult<SkillVersion> {
        let (id, skill) = self.publishable(r)?;
        let results = self
            .runner()?
            .try_draft(
                &id,
                SkillPin {
                    name: r.name.clone(),
                    version: r.version,
                },
            )
            .await?
            .map_err(|reason| error(ErrorCode::FailedPrecondition, reason))?;
        if results.is_empty() || results.iter().any(|c| !c.passed()) {
            let failed = results
                .iter()
                .filter(|c| !c.passed())
                .map(|c| c.case.as_str())
                .collect::<Vec<_>>();
            return Err(error(
                ErrorCode::FailedPrecondition,
                format!(
                    "The skill stays a draft. Its fixtures must pass before publishing. Failed cases: {}.",
                    failed.join(", ")
                ),
            ));
        }
        let published = self.db.transaction(|| {
            let (current_id, current) = self.publishable(r)?;
            if current_id != id || current.content_hash != skill.content_hash {
                return Err(error(
                    ErrorCode::Conflict,
                    "The active lesson changed during the check. Check the current draft.",
                ));
            }
            let now = self.clock.now();
            let mut next = transition_skill(&current, SkillStatus::Provisional, now, None)?;
            next.meta
                .status_history
                .last_mut()
                .expect("transition adds history")
                .note =
                Some("Attended only. Verification needs real-run fixtures and user confirmation.".into());
            self.repos.skills.update_status(&next)?;
            self.audit(
                client,
                &current,
                "skill.publish",
                vec![("session".into(), reference(id.as_str()))],
                vec![current.content_hash.clone()],
            )?;
            self.conversations.finish_published_lesson(&id, &next)?;
            Ok(next)
        })?;
        self.conversations.detach_finished_lesson(&id).await;
        Ok(published)
    }

    fn audit(
        &self,
        client: &ClientId,
        skill: &SkillVersion,
        verb: &str,
        mut refs: Vec<(String, Text<0, 512>)>,
        hashes: Vec<Sha256>,
    ) -> PortResult<()> {
        refs.extend([
            ("chum".into(), reference(skill.chum_id.as_str())),
            ("skill".into(), reference(skill.name.as_str())),
            ("version".into(), reference(&skill.version.get().to_string())),
        ]);
        self.repos.audit.append(&AuditEntry {
            id: self
                .ids
                .next()
                .map_err(|_| error(ErrorCode::Internal, "An audit ID could not be generated."))?,
            at: self.clock.now(),
            actor: AuditActor {
                kind: AuditActorKind::Client,
                id: Some(Text::new(client.as_str()).expect("client id fits")),
            },
            what: AuditVerb::new(verb).expect("audit verb"),
            refs: refs.into_iter().collect(),
            hashes,
        })
    }

    fn attest_case(&self, client: &ClientId, p: &SkillFixtureAttestParams) -> PortResult<Done> {
        self.db.transaction(|| {
            let r = &p.skill;
            let skill = self.skill(r)?;
            if skill.status == SkillStatus::Retired {
                return Err(error(
                    ErrorCode::FailedPrecondition,
                    "A retired skill cannot be verified.",
                ));
            }
            let files = self
                .repos
                .skills
                .files(&r.chum_id, r.name.as_str(), r.version.get())?;
            if !fixture_cases(&skill, &files)?
                .iter()
                .any(|c| c.name == p.case.as_str())
            {
                return Err(error(ErrorCode::NotFound, "The fixture case was not found."));
            }
            let case = p.case.as_str();
            let path = format!("{FIXTURES_DIR}/{case}/{FIXTURE_CASE_FILE}");
            let bytes = self
                .repos
                .skills
                .read_file(&r.chum_id, r.name.as_str(), r.version.get(), &path)?;
            if parse_fixture_case_info(case, &bytes)?.source != p.source {
                return Err(error(
                    ErrorCode::InvalidArgument,
                    "The declared source must match the fixture's source run.",
                ));
            }
            self.audit(
                client,
                &skill,
                FIXTURE_ATTESTED,
                vec![("case".into(), reference(case))],
                vec![fixture_fingerprint(&files, case)],
            )?;
            Ok(Done::yes())
        })
    }
}

impl SkillLifecycle for SkillLibrary {
    fn check(&self, r: SkillRef) -> BoxFuture<'_, PortResult<SkillFixtureReport>> {
        Box::pin(async move {
            self.skill(&r)?;
            let result = self
                .runner()?
                .check_fixtures(&r.chum_id, r.name.as_str(), r.version.get())
                .await?
                .map_err(|reason| error(ErrorCode::FailedPrecondition, reason))?;
            Ok(report(result.cases))
        })
    }

    fn publish(&self, client: &ClientId, skill: SkillRef) -> BoxFuture<'_, PortResult<SkillVersion>> {
        let client = client.clone();
        Box::pin(async move { self.publish_draft(&client, &skill).await })
    }

    fn attest(&self, client: &ClientId, p: &SkillFixtureAttestParams) -> PortResult<Done> {
        self.attest_case(client, p)
    }
}

impl SkillEvidence for SkillLibrary {
    fn evidence(&self, skill: &SkillVersion) -> PortResult<ReadinessEvidence> {
        let chum = &skill.chum_id;
        let name = skill.name.as_str();
        let version = skill.version.get();
        let list = |verb: &str| {
            self.repos.audit.list(Some(&AuditFilter {
                what: Some(verb.into()),
                since: None,
            }))
        };
        let label = format!("{name}@{version}");
        let matches_version = |e: &AuditEntry| {
            e.refs.get("chum").is_some_and(|v| v.as_str() == chum.as_str())
                && e.refs.get("skill").is_some_and(|v| v.as_str() == label)
                && e.refs
                    .get("contentHash")
                    .is_some_and(|v| v.as_str() == skill.content_hash.as_str())
        };
        let fixture_runs = list(FIXTURE_AUDIT_VERB)?;
        let fixture_failed = fixture_runs
            .iter()
            .any(|e| matches_version(e) && e.refs.get("expected").is_some_and(|v| v.as_str() != "match"));
        let task_failed = self
            .repos
            .tasks
            .list_by_state(&[TaskState::Failed], Some(chum))?
            .iter()
            .any(|t| {
                t.skill_pin
                    .as_ref()
                    .is_some_and(|p| p.name == skill.name && p.version == skill.version)
            });
        let run_failed = list("skill.run_failed")?.iter().any(matches_version);
        let attestations: BTreeSet<Sha256> = list(FIXTURE_ATTESTED)?
            .into_iter()
            .filter(|e| {
                e.actor.kind == AuditActorKind::Client
                    && e.refs.get("chum").is_some_and(|v| v.as_str() == chum.as_str())
                    && e.refs.get("skill").is_some_and(|v| v.as_str() == name)
            })
            .flat_map(|e| e.hashes)
            .collect();
        let files = self.repos.skills.files(chum, name, version)?;
        let fixture_results = recorded_fixture_results(&fixture_runs, skill)
            .into_iter()
            .filter(|f| attestations.contains(&fixture_fingerprint(&files, &f.case_id)))
            .collect();
        Ok(ReadinessEvidence {
            fixture_results,
            run_outcomes: if fixture_failed || task_failed || run_failed {
                vec!["failed".into()]
            } else {
                vec![]
            },
            user_confirmed: false,
        })
    }
}
