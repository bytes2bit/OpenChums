//! Files connector behaviour on a real filesystem (ADR-0021).
use openchums_connector_files::*;
use serde_json::{Map, Value, json};
#[cfg(unix)]
use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir, symlink_file};
use std::{fs, path::PathBuf};

struct Dirs {
    _temp: tempfile::TempDir,
    granted: PathBuf,
    outside: PathBuf,
}

fn dirs() -> (Dirs, Files) {
    let temp = tempfile::tempdir().unwrap();
    let granted = temp.path().join("granted");
    let outside = temp.path().join("outside");
    fs::create_dir_all(granted.join("reports")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(granted.join("reports/q4.csv"), "a,b\n1,2\n").unwrap();
    fs::write(outside.join("secret.txt"), "private").unwrap();
    let files = Files::new(vec![granted.clone()]);
    (
        Dirs {
            _temp: temp,
            granted,
            outside,
        },
        files,
    )
}

fn p(path: &std::path::Path) -> String {
    path.display().to_string()
}

#[test]
fn create_writes_a_new_file_and_never_replaces_an_existing_one() {
    let (d, f) = dirs();
    let new = d.granted.join("reports/new.txt");
    assert_eq!(f.create(&p(&new), b"hello").unwrap()["status"], "created");
    assert_eq!(fs::read(&new).unwrap(), b"hello");
    // The same content again is reported unchanged; different content is refused, file untouched.
    assert_eq!(f.create(&p(&new), b"hello").unwrap()["status"], "unchanged");
    let e = f.create(&p(&new), b"other").unwrap_err();
    assert!(e.0.contains("already exists"), "{}", e.0);
    assert_eq!(fs::read(&new).unwrap(), b"hello");
    let existing = d.granted.join("reports/q4.csv");
    assert!(f.create(&p(&existing), b"x").is_err());
    assert_eq!(fs::read_to_string(&existing).unwrap(), "a,b\n1,2\n");
    // No temporary files are left behind.
    let names: Vec<_> = fs::read_dir(d.granted.join("reports"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.starts_with(".openchums-")), "{names:?}");
}

#[test]
fn overwrite_replaces_only_an_existing_regular_file() {
    let (d, f) = dirs();
    let existing = d.granted.join("reports/q4.csv");
    assert_eq!(
        f.overwrite(&p(&existing), b"c,d\n").unwrap()["status"],
        "overwritten"
    );
    assert_eq!(fs::read(&existing).unwrap(), b"c,d\n");
    let missing = d.granted.join("reports/missing.csv");
    let e = f.overwrite(&p(&missing), b"x").unwrap_err();
    assert!(e.0.contains("files.create"), "{}", e.0);
    assert!(!missing.exists());
    assert!(f.overwrite(&p(&d.granted.join("reports")), b"x").is_err());
}

#[test]
fn paths_must_stay_inside_the_granted_folders() {
    let (d, f) = dirs();
    let secret = d.outside.join("secret.txt");
    for call in [
        f.read(&p(&secret)).map(|_| Value::Null),
        f.list(&p(&d.outside)),
        f.create(&p(&d.outside.join("x.txt")), b"x"),
        f.overwrite(&p(&secret), b"x"),
    ] {
        assert!(call.unwrap_err().0.contains("outside the folders you granted"));
    }
    assert_eq!(fs::read_to_string(&secret).unwrap(), "private");
    assert!(!d.outside.join("x.txt").exists());
    // Relative paths and `..` parts are refused before anything is resolved.
    assert!(f.read("reports/q4.csv").unwrap_err().0.contains("absolute"));
    let escape = format!("{}/../outside/secret.txt", d.granted.display());
    assert!(f.read(&escape).unwrap_err().0.contains("`..`"));
    // A symlink inside a granted folder cannot lead out of it.
    symlink_dir(&d.outside, d.granted.join("link")).unwrap();
    assert!(f.read(&p(&d.granted.join("link/secret.txt"))).is_err());
    assert!(f.create(&p(&d.granted.join("link/new.txt")), b"x").is_err());
    assert!(!d.outside.join("new.txt").exists());
    // Overwrite replaces regular files only, never through a symlink, even one that stays inside.
    symlink_file(d.granted.join("reports/q4.csv"), d.granted.join("inner.csv")).unwrap();
    assert!(
        f.overwrite(&p(&d.granted.join("inner.csv")), b"x")
            .unwrap_err()
            .0
            .contains("not a regular file")
    );
    assert_eq!(
        fs::read_to_string(d.granted.join("reports/q4.csv")).unwrap(),
        "a,b\n1,2\n"
    );
    symlink_file(&secret, d.granted.join("alias.txt")).unwrap();
    assert!(f.overwrite(&p(&d.granted.join("alias.txt")), b"x").is_err());
    assert_eq!(fs::read_to_string(&secret).unwrap(), "private");
}

#[test]
fn reading_listing_and_staging() {
    let (d, f) = dirs();
    let csv = d.granted.join("reports/q4.csv");
    assert_eq!(f.read(&p(&csv)).unwrap(), "a,b\n1,2\n");
    let listed = f.list(&p(&d.granted.join("reports"))).unwrap();
    assert_eq!(
        listed["entries"][0],
        json!({"name": "q4.csv", "kind": "file", "size": 8})
    );
    let (_, mime, bytes) = f.stage(&p(&csv)).unwrap();
    assert_eq!((mime, bytes.as_slice()), ("text/csv", b"a,b\n1,2\n".as_slice()));
    fs::write(d.granted.join("bin.dat"), [0xff, 0xfe]).unwrap();
    assert!(
        f.read(&p(&d.granted.join("bin.dat")))
            .unwrap_err()
            .0
            .contains("stage it")
    );
    assert_eq!(
        f.stage(&p(&d.granted.join("bin.dat"))).unwrap().1,
        "application/octet-stream"
    );
}

#[test]
fn write_content_takes_exactly_one_form() {
    let args = |v: Value| -> Map<String, Value> { v.as_object().unwrap().clone() };
    assert_eq!(write_content(&args(json!({"content": "hi"}))).unwrap(), b"hi");
    assert_eq!(
        write_content(&args(json!({"contentBase64": "aGk="}))).unwrap(),
        b"hi"
    );
    for bad in [
        json!({}),
        json!({"content": "a", "contentBase64": "YQ=="}),
        json!({"content": 1}),
        json!({"contentBase64": "!"}),
    ] {
        assert!(write_content(&args(bad)).is_err());
    }
}
