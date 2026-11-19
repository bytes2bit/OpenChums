mod support;
use openchums_core::*;
use openchums_protocol::*;
use openchums_store::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{collections::BTreeMap, fs};
use support::*;
fn files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        (
            "SKILL.md".into(),
            b"---\nname: quantity-report\ndescription: Daily quantity report\n---\nRun scripts/report.py.\n"
                .to_vec(),
        ),
        ("scripts/report.py".into(), b"print('ok')\n".to_vec()),
    ])
}
fn skill() -> SkillVersion {
    let meta: SkillMeta = parse(
        serde_json::json!({"description":"Daily quantity report","inputs":[{"name":"stock","description":"stock.xlsx"}],"outputs":[{"name":"report","description":"report.xlsx"}],"checks":[{"name":"totals","description":"Totals reconcile"}],"neededTools":["files.read"],"statusHistory":[{"status":"draft","at":T0}],"provenance":[]}),
    );
    parse(
        serde_json::json!({"chumId":A,"name":"quantity-report","version":1,"contentHash":skill_content_hash(&meta,&files()).unwrap(),"status":"draft","meta":meta,"createdAt":T0}),
    )
}
#[test]
fn writes_skill_once_readonly_and_verifies_files() {
    let f = Fixture::new();
    let s = skill_store(&f.db, &f.home);
    let v = skill();
    s.put(&v, &files()).unwrap();
    assert_eq!(
        list_skill_files(&f.home, &id(A), "quantity-report", 1).unwrap(),
        vec!["SKILL.md", "scripts/report.py", "skill.meta.json"]
    );
    assert_eq!(
        s.read_file(&id(A), "quantity-report", 1, "scripts/report.py")
            .unwrap(),
        b"print('ok')\n"
    );
    assert_eq!(
        s.get(&id(A), "quantity-report", 1).unwrap().unwrap().content_hash,
        v.content_hash
    );
    let d = chum_layout(&f.home, &id(A)).skills.join("quantity-report/1");
    #[cfg(windows)]
    for result in [
        fs::write(d.join("SKILL.md"), "edited"),
        fs::write(d.join("new"), "added"),
        fs::remove_file(d.join("SKILL.md")),
    ] {
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    }
    #[cfg(unix)]
    assert_eq!(fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o500);
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(d.join("SKILL.md")).unwrap().permissions().mode() & 0o777,
        0o400
    );
}
#[test]
fn rewriting_existing_skill_version_fails() {
    let f = Fixture::new();
    let s = skill_store(&f.db, &f.home);
    s.put(&skill(), &files()).unwrap();
    assert!(
        s.put(&skill(), &files())
            .unwrap_err()
            .message()
            .contains("immutable")
    );
}
#[test]
fn refuses_wrong_skill_hash_unsafe_path_and_missing_skill_md() {
    let f = Fixture::new();
    let s = skill_store(&f.db, &f.home);
    let mut v = skill();
    v.content_hash = Sha256::new("f".repeat(64)).unwrap();
    assert!(
        s.put(&v, &files())
            .unwrap_err()
            .message()
            .contains("content hash mismatch")
    );
    let mut evil = files();
    evil.insert("../escape.sh".into(), b"x".to_vec());
    assert!(s.put(&v, &evil).unwrap_err().message().contains("unsafe path"));
    assert!(
        s.put(&v, &BTreeMap::from([("scripts/report.py".into(), b"x".to_vec())]))
            .unwrap_err()
            .message()
            .contains("SKILL.md")
    );
}
#[test]
fn skill_file_tampering_detected() {
    let f = Fixture::new();
    let s = skill_store(&f.db, &f.home);
    s.put(&skill(), &files()).unwrap();
    let p = chum_layout(&f.home, &id(A))
        .skills
        .join("quantity-report/1/scripts/report.py");
    openchums_util::private_fs::set_mode(&p, 0o600).unwrap();
    fs::write(p, "evil").unwrap();
    assert!(
        s.read_file(&id(A), "quantity-report", 1, "scripts/report.py")
            .unwrap_err()
            .message()
            .contains("hash mismatch")
    );
}
#[test]
fn only_skill_status_may_change() {
    let f = Fixture::new();
    let s = skill_store(&f.db, &f.home);
    let mut v = skill();
    s.put(&v, &files()).unwrap();
    v.status = SkillStatus::Provisional;
    s.update_status(&v).unwrap();
    assert_eq!(
        s.get(&id(A), "quantity-report", 1).unwrap().unwrap().status,
        SkillStatus::Provisional
    );
    v.content_hash = Sha256::new("e".repeat(64)).unwrap();
    assert!(s.update_status(&v).unwrap_err().message().contains("only status"));
}
#[test]
fn artifacts_deduplicate_preserve_provenance_and_verify_bytes() {
    let f = Fixture::new();
    let s = artifact_store(&f.db, &f.home);
    let mut meta = ArtifactMetadata {
        media_type: MediaType::new("text/csv").unwrap(),
        provenance: parse(
            serde_json::json!({"inputs":[],"skill":{"name":"quantity-report","version":1},"tainted":false}),
        ),
        created_at: at(T0),
    };
    let bytes = b"sku,qty\nA,12\n";
    let a = s.put(&id(A), bytes, &meta).unwrap();
    // The first writer's provenance stands, taint included (ADR-0016): identical bytes from a clean
    // writer were produced from trusted context.
    meta.provenance = parse(serde_json::json!({"inputs":[],"tainted":true}));
    meta.created_at = at(T0 + 1);
    assert_eq!(s.put(&id(A), bytes, &meta).unwrap(), a);
    assert!(
        !s.get(&id(A), &a.sha256)
            .unwrap()
            .unwrap()
            .artifact
            .provenance
            .tainted
    );
    assert_eq!(a.size.get(), bytes.len() as u64);
    assert_eq!(s.get(&id(A), &a.sha256).unwrap().unwrap().bytes, bytes);
    let p = chum_layout(&f.home, &id(A)).artifacts.join(a.sha256.as_str());
    openchums_util::private_fs::set_mode(&p, 0o600).unwrap();
    fs::write(p, "sku,qty\nA,13\n").unwrap();
    assert!(
        s.get(&id(A), &a.sha256)
            .unwrap_err()
            .message()
            .contains("hash mismatch")
    );
}
#[test]
fn safe_paths_match_archive_normalization_and_rejection() {
    for (p, n) in [("a//b", "a/b"), ("a/../b", "b"), ("./a", "a"), (".", ".")] {
        assert_eq!(safe_relative_path(p).unwrap(), n)
    }
    for p in ["", "../x", "/x", "a/", "C:/x", "./C:/x", "a\\..\\x"] {
        assert!(safe_relative_path(p).is_err(), "{p}")
    }
}
#[test]
fn a_run_spec_is_part_of_a_versions_content_and_versions_without_one_hash_as_before() {
    let base = skill();
    let f = files();
    // Without `run`, the hash is the one earlier releases computed.
    let manifest: Vec<_> = f
        .iter()
        .map(|(p, b)| serde_json::json!({"path": p, "sha256": sha256_hex(b)}))
        .collect();
    let m = &base.meta;
    let earlier = hash_canonical(&serde_json::json!({"v": 1, "files": manifest, "meta": {
        "description": m.description, "inputs": m.inputs, "outputs": m.outputs, "checks": m.checks,
        "neededTools": m.needed_tools}}));
    assert_eq!(base.content_hash, earlier);
    let mut meta = base.meta.clone();
    meta.run = Some(parse(serde_json::json!({
        "command": ["python3", "{skill}/scripts/report.py", "{input:stock}", "{output:report}"],
        "checks": {"totals": {"phase": "after", "command": ["python3", "{skill}/scripts/report.py"]}}
    })));
    let with_run = skill_content_hash(&meta, &f).unwrap();
    assert_ne!(with_run, base.content_hash);
    let mut changed = meta.clone();
    changed.run.as_mut().unwrap().command[0] = Text::new("python").unwrap();
    assert_ne!(skill_content_hash(&changed, &f).unwrap(), with_run);
    let mut phase = meta.clone();
    phase
        .run
        .as_mut()
        .unwrap()
        .checks
        .get_mut("totals")
        .unwrap()
        .phase = SkillCheckPhase::Before;
    assert_ne!(skill_content_hash(&phase, &f).unwrap(), with_run);
}
#[test]
fn a_versions_file_list_carries_the_stored_hashes() {
    let fx = Fixture::new();
    let s = skill_store(&fx.db, &fx.home);
    s.put(&skill(), &files()).unwrap();
    let listed = s.files(&id(A), "quantity-report", 1).unwrap();
    let expected: Vec<_> = files().into_iter().map(|(p, b)| (p, sha256_hex(b))).collect();
    assert_eq!(listed, expected);
    assert!(s.files(&id(A), "quantity-report", 2).is_err());
}
