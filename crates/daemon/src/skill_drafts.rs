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
            meta.provenance = owned.iter().max_by_key(|s| s.version).map_or_else(
                || vec![lesson_provenance(&root.id)],
                |s| s.meta.provenance.clone(),
            );
            self.persist(root.chum_id, name, &versions, meta, &package)
        })
    }

    fn read(&self, session: &SessionId, path: Option<&str>) -> PortResult<serde_json::Value> {
        let root = active_lesson(self.repos.sessions.as_ref(), session)?;
        let versions = self.repos.skills.list(&root.chum_id, None)?;
        let skill = versions
            .iter()
            .filter(|s| lesson_owns_draft(&root, s))
            .max_by_key(|s| s.version)
            .ok_or_else(|| invalid("This lesson does not have a draft yet."))?;
        let refs = (&root.chum_id, skill.name.as_str(), skill.version.get());
        match path {
            Some(path) => {
                if path != "SKILL.md" && !package_path(path) {
                    return Err(invalid("Choose a path from this draft's file list."));
                }
                let bytes = self.repos.skills.read_file(refs.0, refs.1, refs.2, path)?;
                if bytes.len() > 512 * 1024 {
                    return Err(invalid("This draft file is too large to read in a lesson."));
                }
                let text = String::from_utf8(bytes).map_err(|_| invalid("This draft file is binary."))?;
                Ok(serde_json::json!({"path":path, "text":text}))
            }
            None => {
                let files: Vec<_> = self
                    .repos
                    .skills
                    .files(refs.0, refs.1, refs.2)?
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect();
                Ok(serde_json::json!({"skill":skill,"files":files}))
            }
        }
    }
}

impl SkillRevisions for DraftAuthor {
    fn revise(&self, session: &SessionId, pin: &SkillPin, correction: &Message) -> PortResult<SkillVersion> {
        self.db.transaction(|| {
            let root = active_lesson(self.repos.sessions.as_ref(), session)?;
            let versions = self.repos.skills.list(&root.chum_id, Some(pin.name.as_str()))?;
            let old = versions
                .iter()
                .find(|s| {
                    s.version == pin.version
                        && matches!(s.status, SkillStatus::Provisional | SkillStatus::Verified)
                })
                .ok_or_else(|| invalid("Select an existing provisional or verified skill to revise."))?;
            let mut package: BTreeMap<String, Vec<u8>> = self
                .repos
                .skills
                .files(&root.chum_id, pin.name.as_str(), pin.version.get())?
                .into_iter()
                .map(|(path, _)| {
                    let bytes = self.repos.skills.read_file(
                        &root.chum_id,
                        pin.name.as_str(),
                        pin.version.get(),
                        &path,
                    )?;
                    Ok((path, bytes))
                })
                .collect::<PortResult<_>>()?;
            let instructions = package
                .get_mut("SKILL.md")
                .ok_or_else(|| invalid("The skill has no instructions."))?;
            let content = format!(
                "\n\n## Standing correction from the user\n\n{}\n",
                message_text(correction)
            );
            instructions.extend(content.as_bytes());
            let mut meta = old.meta.clone();
            let mut provenance = vec![
                lesson_provenance(&root.id),
                ProvenanceRef {
                    kind: ProvenanceKind::Message,
                    r#ref: Text::new(correction.id.as_str()).expect("message id fits"),
                },
            ];
            provenance.extend(meta.provenance);
            meta.provenance = provenance;
            self.persist(root.chum_id, pin.name.clone(), &versions, meta, &package)
        })
    }
}

impl DraftAuthor {
    fn persist(
        &self,
        chum_id: ChumId,
        name: SkillName,
        versions: &[SkillVersion],
        mut meta: SkillMeta,
        package: &BTreeMap<String, Vec<u8>>,
    ) -> PortResult<SkillVersion> {
        let content_hash = skill_content_hash(&meta, package)?;
        if let Some(latest) = versions
            .iter()
            .filter(|s| s.name == name)
            .max_by_key(|s| s.version)
            && latest.status == SkillStatus::Draft
            && latest.content_hash == content_hash
            && latest.meta.provenance.first() == meta.provenance.first()
        {
            return Ok(latest.clone());
        }
        let next = versions
            .iter()
            .filter(|s| s.name == name)
            .map(|s| s.version.get())
            .max()
            .unwrap_or(0)
            + 1;
        let now = self.clock.now();
        meta.status_history = vec![SkillStatusEntry {
            status: SkillStatus::Draft,
            at: now,
            note: None,
        }];
        let version = SkillVersion {
            chum_id,
            name,
            version: PositiveInt::new(next).map_err(|_| invalid("The skill has too many versions."))?,
            content_hash,
            status: SkillStatus::Draft,
            meta,
            created_at: now,
        };
        self.repos.skills.put(&version, package)?;
        Ok(version)
    }
}
