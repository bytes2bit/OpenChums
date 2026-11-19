use crate::{Database, HomeLayout, StoreResult, chum_layout, db::io_error, files::*, json::*, store_error};
use openchums_core::*;
use openchums_protocol::*;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};
#[derive(Serialize, Deserialize)]
struct ManifestEntry {
    path: String,
    sha256: String,
}
fn manifest(files: &BTreeMap<String, Vec<u8>>) -> StoreResult<Vec<ManifestEntry>> {
    let mut m: Vec<_> = files
        .iter()
        .map(|(p, b)| {
            Ok(ManifestEntry {
                path: safe_relative_path(p)?,
                sha256: sha256(b),
            })
        })
        .collect::<StoreResult<_>>()?;
    m.sort_by(|a, b| a.path.encode_utf16().cmp(b.path.encode_utf16()));
    Ok(m)
}
pub fn skill_content_hash(meta: &SkillMeta, files: &BTreeMap<String, Vec<u8>>) -> StoreResult<Sha256> {
    Ok(hash_canonical(
        &serde_json::json!({"v":1,"files":manifest(files)?,"meta":skill_hashed_meta(meta)}),
    ))
}
/// The metadata a version's content hash covers. How it runs is part of its content (ADR-0053); a
/// version without a run spec hashes as before.
fn skill_hashed_meta(meta: &SkillMeta) -> serde_json::Value {
    let mut m = serde_json::json!({"description":meta.description,"inputs":meta.inputs,"outputs":meta.outputs,"checks":meta.checks,"neededTools":meta.needed_tools});
    if let Some(run) = &meta.run {
        m["run"] = serde_json::to_value(run).expect("run spec JSON");
    }
    m
}
#[derive(Clone)]
pub struct SqliteSkillStore {
    db: Database,
    home: HomeLayout,
}
pub fn skill_store(db: &Database, home: &HomeLayout) -> SqliteSkillStore {
    SqliteSkillStore {
        db: db.clone(),
        home: home.clone(),
    }
}
impl SqliteSkillStore {
    fn dir(&self, id: &ChumId, name: &str, version: u64) -> PathBuf {
        chum_layout(&self.home, id)
            .skills
            .join(name)
            .join(version.to_string())
    }
}
impl SkillStore for SqliteSkillStore {
    fn put(&self, v: &SkillVersion, files: &BTreeMap<String, Vec<u8>>) -> StoreResult<()> {
        let data = encode(v)?;
        if !files.contains_key("SKILL.md") {
            return Err(store_error("A skill version needs SKILL.md."));
        }
        if skill_content_hash(&v.meta, files)? != v.content_hash {
            return Err(store_error("Skill content hash mismatch."));
        }
        let dir = self.dir(&v.chum_id, v.name.as_str(), v.version.get());
        if dir.exists() {
            return Err(store_error("Skill already exists; versions are immutable."));
        }
        let manifest = manifest(files)?;
        let staging = dir.with_extension("staging");
        if staging.exists() {
            fs::remove_dir_all(&staging).map_err(io_error)?
        }
        let mut written = vec![];
        let mut dirs = BTreeSet::from([staging.clone()]);
        for (p, b) in files {
            let target = staging.join(safe_relative_path(p)?);
            write_atomic(&target, b, true, 0o600)?;
            let mut parent = target.parent();
            while let Some(d) = parent {
                if !d.starts_with(&staging) {
                    break;
                }
                dirs.insert(d.into());
                parent = d.parent()
            }
            written.push(target)
        }
        let mut meta =
            serde_json::to_value(&v.meta).map_err(|_| store_error("Skill metadata encoding failed."))?;
        meta.as_object_mut()
            .expect("metadata object")
            .remove("statusHistory");
        let meta_bytes = format!(
            "{}\n",
            serde_json::to_string_pretty(&meta).expect("metadata JSON")
        );
        write_atomic(
            &staging.join("skill.meta.json"),
            meta_bytes.as_bytes(),
            true,
            0o600,
        )?;
        self.db.transaction(||{self.db.execute("INSERT INTO skill_versions(chum_id,name,version,content_hash,status,files,data) VALUES(?,?,?,?,?,?,?)",params![v.chum_id.as_str(),v.name.as_str(),v.version.get() as i64,v.content_hash.as_str(),enum_str(&v.status),serde_json::to_string(&manifest).expect("manifest JSON"),data])?;crate::home::mkdir_private(dir.parent().expect("version parent"))?;fs::rename(&staging,&dir).map_err(io_error)})?;
        let mut paths: Vec<_> = written
            .iter()
            .map(|p| dir.join(p.strip_prefix(&staging).expect("staged file")))
            .collect();
        paths.push(dir.join("skill.meta.json"));
        let dirs: Vec<_> = dirs
            .iter()
            .map(|p| dir.join(p.strip_prefix(&staging).expect("staged directory")))
            .collect();
        freeze(&paths, &dirs)
    }
    fn get(&self, id: &ChumId, name: &str, version: u64) -> StoreResult<Option<SkillVersion>> {
        one(
            &self.db,
            "SELECT data FROM skill_versions WHERE chum_id=? AND name=? AND version=?",
            params![id.as_str(), name, version as i64],
        )
    }
    fn list(&self, id: &ChumId, name: Option<&str>) -> StoreResult<Vec<SkillVersion>> {
        match name {
            Some(n) => many(
                &self.db,
                "SELECT data FROM skill_versions WHERE chum_id=? AND name=? ORDER BY version",
                [id.as_str(), n],
            ),
            None => many(
                &self.db,
                "SELECT data FROM skill_versions WHERE chum_id=? ORDER BY name,version",
                [id.as_str()],
            ),
        }
    }
    fn update_status(&self, v: &SkillVersion) -> StoreResult<()> {
        let data = encode(v)?;
        let n=self.db.with_conn(|c|c.execute("UPDATE skill_versions SET status=?,data=? WHERE chum_id=? AND name=? AND version=? AND content_hash=?",params![enum_str(&v.status),data,v.chum_id.as_str(),v.name.as_str(),v.version.get() as i64,v.content_hash.as_str()]))?;
        if n != 1 {
            return Err(store_error(
                "Skill not found or content differs; only status may change.",
            ));
        }
        Ok(())
    }
    fn files(&self, id: &ChumId, name: &str, version: u64) -> StoreResult<Vec<(String, Sha256)>> {
        let manifest: Option<String> = self.db.with_conn(|c| {
            c.query_row(
                "SELECT files FROM skill_versions WHERE chum_id=? AND name=? AND version=?",
                params![id.as_str(), name, version as i64],
                |r| r.get(0),
            )
            .optional()
        })?;
        let manifest: Vec<ManifestEntry> = decode(&manifest.ok_or_else(|| store_error("Skill not found."))?)?;
        manifest
            .into_iter()
            .map(|e| {
                Sha256::new(e.sha256)
                    .map(|h| (e.path, h))
                    .map_err(|_| store_error("Skill manifest is corrupt."))
            })
            .collect()
    }
    fn read_file(&self, id: &ChumId, name: &str, version: u64, path: &str) -> StoreResult<Vec<u8>> {
        let manifest: Option<String> = self.db.with_conn(|c| {
            c.query_row(
                "SELECT files FROM skill_versions WHERE chum_id=? AND name=? AND version=?",
                params![id.as_str(), name, version as i64],
                |r| r.get(0),
            )
            .optional()
        })?;
        let manifest: Vec<ManifestEntry> = decode(&manifest.ok_or_else(|| store_error("Skill not found."))?)?;
        let rel = safe_relative_path(path)?;
        let entry = manifest
            .iter()
            .find(|e| e.path == rel)
            .ok_or_else(|| store_error("Skill has no such file."))?;
        read_verified(&self.dir(id, name, version).join(rel), &entry.sha256)
    }
}
#[derive(Clone)]
pub struct SqliteArtifactStore {
    db: Database,
    home: HomeLayout,
}
pub fn artifact_store(db: &Database, home: &HomeLayout) -> SqliteArtifactStore {
    SqliteArtifactStore {
        db: db.clone(),
        home: home.clone(),
    }
}
impl ArtifactStore for SqliteArtifactStore {
    fn put(&self, id: &ChumId, bytes: &[u8], meta: &ArtifactMetadata) -> StoreResult<Artifact> {
        let hash = Sha256::new(sha256(bytes)).expect("SHA-256 hex");
        if let Some(existing) = one(
            &self.db,
            "SELECT data FROM artifacts WHERE chum_id=? AND sha256=?",
            [id.as_str(), hash.as_str()],
        )? {
            return Ok(existing);
        }
        let artifact = Artifact {
            sha256: hash.clone(),
            chum_id: id.clone(),
            media_type: meta.media_type.clone(),
            size: NonNegInt::new(bytes.len() as u64).map_err(|_| store_error("Artifact is too large."))?,
            provenance: meta.provenance.clone(),
            created_at: meta.created_at,
        };
        let data = encode(&artifact)?;
        write_atomic(
            &chum_layout(&self.home, id).artifacts.join(hash.as_str()),
            bytes,
            true,
            0o400,
        )?;
        self.db.execute("INSERT INTO artifacts(chum_id,sha256,media_type,size,created_at,data) VALUES(?,?,?,?,?,?) ON CONFLICT(chum_id,sha256) DO NOTHING",params![id.as_str(),hash.as_str(),artifact.media_type.as_str(),artifact.size.get() as i64,artifact.created_at.get(),data])?;
        Ok(artifact)
    }
    fn get(&self, id: &ChumId, hash: &Sha256) -> StoreResult<Option<ArtifactValue>> {
        let a: Option<Artifact> = one(
            &self.db,
            "SELECT data FROM artifacts WHERE chum_id=? AND sha256=?",
            [id.as_str(), hash.as_str()],
        )?;
        a.map(|artifact| {
            Ok(ArtifactValue {
                artifact,
                bytes: read_verified(
                    &chum_layout(&self.home, id).artifacts.join(hash.as_str()),
                    hash.as_str(),
                )?,
            })
        })
        .transpose()
    }
}
pub fn list_skill_files(
    home: &HomeLayout,
    id: &ChumId,
    name: &str,
    version: u64,
) -> StoreResult<Vec<String>> {
    let root = chum_layout(home, id).skills.join(name).join(version.to_string());
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) -> StoreResult<()> {
        for e in fs::read_dir(dir).map_err(io_error)? {
            let e = e.map_err(io_error)?;
            if e.file_type().map_err(io_error)?.is_dir() {
                walk(root, &e.path(), out)?
            } else {
                out.push(
                    e.path()
                        .strip_prefix(root)
                        .expect("child")
                        .iter()
                        .map(|part| part.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                )
            }
        }
        Ok(())
    }
    let mut out = vec![];
    walk(&root, &root, &mut out)?;
    out.sort();
    Ok(out)
}
