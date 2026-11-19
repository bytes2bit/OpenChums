//! Commits immutable versions authored in a lesson (§9.4, ADR-0062).
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::{Database, Repositories, skill_content_hash};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct DraftAuthor {
    pub db: Database,
    pub repos: Repositories,
    pub clock: std::sync::Arc<dyn Clock>,
}

pub(crate) fn lesson_provenance(lesson: &SessionId) -> ProvenanceRef {
    ProvenanceRef {
        kind: ProvenanceKind::Session,
        r#ref: Text::new(lesson.as_str()).expect("session id fits"),
    }
}

fn invalid(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message).expect("plain message")
}

fn package_path(path: &str) -> bool {
    safe_workspace_path(path)
        && path
            .split_once('/')
            .is_some_and(|(root, _)| matches!(root, "scripts" | "fixtures" | "templates"))
        && path.split('/').all(|part| {
            safe_output_name(part)
                && !part.ends_with('.')
                && !matches!(
                    part.to_ascii_lowercase().split('.').next().unwrap_or_default(),
                    "con"
                        | "prn"
                        | "aux"
                        | "nul"
                        | "com1"
                        | "com2"
                        | "com3"
                        | "com4"
                        | "com5"
                        | "com6"
                        | "com7"
                        | "com8"
                        | "com9"
                        | "lpt1"
                        | "lpt2"
                        | "lpt3"
                        | "lpt4"
                        | "lpt5"
                        | "lpt6"
                        | "lpt7"
                        | "lpt8"
                        | "lpt9"
                )
        })
}

impl SkillDrafts for DraftAuthor {
    fn save(&self, session: &SessionId, request: DraftSkillRequest) -> PortResult<SkillVersion> {
        let DraftSkillRequest {
            name,
            instructions,
            mut meta,
            files,
        } = request;
        let bytes = instructions.as_str().len() + files.iter().map(|(p, t)| p.len() + t.len()).sum::<usize>();
        if files.len() > 128 || bytes > 512 * 1024 {
            return Err(invalid("Keep the draft within 128 files and 512 KiB."));
        }
        let mut names = BTreeSet::new();
        let mut package = BTreeMap::new();
        for (path, text) in files {
            if !package_path(&path) || !names.insert(path.to_ascii_lowercase()) {
                return Err(invalid(
                    "Use distinct portable file paths under scripts/, fixtures/ or templates/.",
                ));
            }
            package.insert(path, text.into_bytes());
        }
        if names
            .iter()
            .any(|p| p.match_indices('/').any(|(index, _)| names.contains(&p[..index])))
        {
            return Err(invalid("A draft file and folder cannot use the same path."));
        }
        // JSON quoted strings are YAML scalars. They keep description text out of the frontmatter structure.
        if !package_path(&format!("scripts/{name}")) {
            return Err(invalid("Use a skill name that is a portable directory name."));
        }
        let description = serde_json::to_string(&meta.description).expect("text serializes");
        package.insert(
            "SKILL.md".into(),
            format!("---\nname: {name}\ndescription: {description}\n---\n\n{instructions}\n").into_bytes(),
        );

        self.db.transaction(|| {
            let root = active_lesson(self.repos.sessions.as_ref(), session)?;
            let versions = self.repos.skills.list(&root.chum_id, None)?;
            let owned: Vec<_> = versions.iter().filter(|s| lesson_owns_draft(&root, s)).collect();
            if owned.iter().any(|s| s.name != name)
                || (owned.is_empty() && versions.iter().any(|s| s.name == name))
            {
                return Err(ErrorEnvelope::new(
                    ErrorCode::FailedPrecondition,
                    "A lesson edits one skill. An existing skill needs a standing correction to start a revision.",
                ).expect("plain message"));
            }
            let next = versions.iter().filter(|s| s.name == name).map(|s| s.version.get()).max().unwrap_or(0) + 1;
            let now = self.clock.now();
            meta.provenance = vec![lesson_provenance(&root.id)];
            meta.status_history = vec![SkillStatusEntry { status: SkillStatus::Draft, at: now, note: None }];
            let version = SkillVersion {
                chum_id: root.chum_id,
                name,
                version: PositiveInt::new(next).map_err(|_| invalid("The skill has too many versions."))?,
                content_hash: skill_content_hash(&meta, &package)?,
                status: SkillStatus::Draft,
                meta,
                created_at: now,
            };
            self.repos.skills.put(&version, &package)?;
            Ok(version)
        })
    }
}
