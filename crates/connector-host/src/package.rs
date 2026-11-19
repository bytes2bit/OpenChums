//! Connector packages on disk (ADR-0017): a directory with `connector.json` at its root, holding only
//! regular files and directories. Installed copies are read-only.
use crate::errors::envelope;
use openchums_core::{PortResult, hash_canonical};
use openchums_protocol::{ErrorCode, ErrorEnvelope, MANIFEST_FILE_NAME, Sha256};
use openchums_util::private_fs::set_mode;
use serde_json::json;
use sha2::Digest;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub const MAX_PACKAGE_ENTRIES: usize = 10_000;
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackageEntry {
    Directory,
    File {
        sha256: String,
        size: u64,
        executable: bool,
    },
}

/// A snapshot of a package's entries, keyed by `/`-separated relative path.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PackageIndex {
    entries: BTreeMap<String, PackageEntry>,
}

impl PackageIndex {
    pub fn new(entries: BTreeMap<String, PackageEntry>) -> Self {
        Self { entries }
    }
    pub fn get(&self, path: &str) -> Option<&PackageEntry> {
        self.entries.get(path)
    }
    pub fn is_file(&self, path: &str) -> bool {
        matches!(self.get(path), Some(PackageEntry::File { .. }))
    }
    pub fn is_dir(&self, path: &str) -> bool {
        matches!(self.get(path), Some(PackageEntry::Directory))
    }
    pub fn entries(&self) -> &BTreeMap<String, PackageEntry> {
        &self.entries
    }
    /// SHA-256 of `{"v":1,"files":[{"path","sha256","executable"}]}`, files sorted by path.
    /// Directories do not contribute; every file's bytes and executable bit do.
    pub fn hash(&self) -> Sha256 {
        let files: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(path, e)| match e {
                PackageEntry::File {
                    sha256, executable, ..
                } => Some(json!({"path": path, "sha256": sha256, "executable": executable})),
                PackageEntry::Directory => None,
            })
            .collect();
        hash_canonical(&json!({"v": 1, "files": files}))
    }
}

/// A scanned package: its index and the manifest bytes read with it.
#[derive(Clone, Debug)]
pub struct ScannedPackage {
    pub index: PackageIndex,
    pub manifest: Vec<u8>,
}

fn invalid(reason: impl std::fmt::Display) -> ErrorEnvelope {
    envelope(
        ErrorCode::InvalidArgument,
        format!("The connector package is invalid: {reason}."),
    )
}
fn unreadable(rel: &str) -> ErrorEnvelope {
    let at = if rel.is_empty() {
        "its root".to_owned()
    } else {
        format!("`{rel}`")
    };
    envelope(
        ErrorCode::InvalidArgument,
        format!("The connector package could not be read at {at}."),
    )
}
fn install_failed() -> ErrorEnvelope {
    envelope(
        ErrorCode::Internal,
        "The connector package could not be written into the runtime home.",
    )
}

fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut f = fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    Ok((hex::encode(h.finalize()), size))
}

/// Read a package directory: every entry is hashed, symlinks and special files are refused, and the
/// manifest is read. Errors name the offending entry by its package-relative path only.
pub fn scan_package(root: &Path) -> PortResult<ScannedPackage> {
    let meta = fs::symlink_metadata(root).map_err(|_| unreadable(""))?;
    if !meta.is_dir() || is_link(&meta) {
        return Err(invalid("it is not a directory"));
    }
    let mut entries = BTreeMap::new();
    let mut total = 0u64;
    walk(root, "", &mut entries, &mut total)?;
    match entries.get(MANIFEST_FILE_NAME) {
        Some(PackageEntry::File { size, .. }) if *size > MAX_MANIFEST_BYTES => {
            return Err(invalid(format!(
                "{MANIFEST_FILE_NAME} is larger than {MAX_MANIFEST_BYTES} bytes"
            )));
        }
        Some(PackageEntry::File { .. }) => {}
        _ => return Err(invalid(format!("there is no {MANIFEST_FILE_NAME} at its root"))),
    }
    let manifest = fs::read(root.join(MANIFEST_FILE_NAME)).map_err(|_| unreadable(MANIFEST_FILE_NAME))?;
    Ok(ScannedPackage {
        index: PackageIndex::new(entries),
        manifest,
    })
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(unix)]
    metadata.is_symlink()
}

fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, PackageEntry>, total: &mut u64) -> PortResult<()> {
    let mut children = vec![];
    for entry in fs::read_dir(dir).map_err(|_| unreadable(rel))? {
        let entry = entry.map_err(|_| unreadable(rel))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            let parent = if rel.is_empty() { "its root" } else { rel };
            return Err(invalid(format!(
                "an entry in {parent} has a name that is not valid UTF-8"
            )));
        };
        children.push(name.to_owned());
    }
    children.sort();
    for name in children {
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if name.contains('\\') {
            return Err(invalid(format!("`{child}` has a backslash in its name")));
        }
        if out.len() >= MAX_PACKAGE_ENTRIES {
            return Err(invalid(format!("it has more than {MAX_PACKAGE_ENTRIES} entries")));
        }
        let path = dir.join(&name);
        let meta = fs::symlink_metadata(&path).map_err(|_| unreadable(&child))?;
        let kind = meta.file_type();
        if is_link(&meta) {
            return Err(invalid(format!("`{child}` is a symbolic link")));
        } else if kind.is_dir() {
            out.insert(child.clone(), PackageEntry::Directory);
            walk(&path, &child, out, total)?;
        } else if kind.is_file() {
            let (sha256, size) = hash_file(&path).map_err(|_| unreadable(&child))?;
            *total += size;
            if *total > MAX_PACKAGE_BYTES {
                return Err(invalid(format!("it is larger than {MAX_PACKAGE_BYTES} bytes")));
            }
            #[cfg(unix)]
            let executable = meta.permissions().mode() & 0o111 != 0;
            #[cfg(windows)]
            let executable = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            out.insert(
                child,
                PackageEntry::File {
                    sha256,
                    size,
                    executable,
                },
            );
        } else {
            return Err(invalid(format!("`{child}` is not a regular file or directory")));
        }
    }
    Ok(())
}

/// Copy a scanned package into `target`, which must not exist, and make the copy read-only. The copy is
/// staged beside the target and renamed into place, and each copied file must match the scan.
pub fn copy_package(source: &Path, index: &PackageIndex, target: &Path) -> PortResult<()> {
    let parent = target.parent().ok_or_else(install_failed)?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(install_failed)?;
    let staging = parent.join(format!(".staging-{name}"));
    remove_package_dir(&staging)?;
    fs::create_dir_all(parent).map_err(|_| install_failed())?;
    set_mode(parent, 0o700).map_err(|_| install_failed())?;
    fs::create_dir(&staging).map_err(|_| install_failed())?;
    let copied = (|| -> PortResult<()> {
        for (rel, entry) in index.entries() {
            let to = staging.join(rel);
            match entry {
                PackageEntry::Directory => fs::create_dir(&to).map_err(|_| install_failed())?,
                PackageEntry::File {
                    sha256, executable, ..
                } => {
                    fs::copy(source.join(rel), &to).map_err(|_| unreadable(rel))?;
                    let (copied, _) = hash_file(&to).map_err(|_| install_failed())?;
                    if &copied != sha256 {
                        return Err(invalid(format!("`{rel}` changed while it was being installed")));
                    }
                    set_mode(&to, if *executable { 0o500 } else { 0o400 }).map_err(|_| install_failed())?;
                }
            }
        }
        // Freeze directories deepest first, then the root, before the rename publishes the copy.
        for (rel, entry) in index.entries().iter().rev() {
            if *entry == PackageEntry::Directory {
                set_mode(&staging.join(rel), 0o500).map_err(|_| install_failed())?;
            }
        }
        set_mode(&staging, 0o500).map_err(|_| install_failed())?;
        fs::rename(&staging, target).map_err(|_| install_failed())
    })();
    if copied.is_err() {
        let _ = remove_package_dir(&staging);
    }
    copied
}

/// Delete an installed (read-only) package directory; a missing directory is not an error.
pub fn remove_package_dir(path: &Path) -> PortResult<()> {
    fn unfreeze(p: &Path) -> std::io::Result<()> {
        let metadata = fs::symlink_metadata(p)?;
        if metadata.is_dir() && !is_link(&metadata) {
            set_mode(p, 0o700)?;
            for e in fs::read_dir(p)? {
                unfreeze(&e?.path())?;
            }
        }
        Ok(())
    }
    let failed = || {
        envelope(
            ErrorCode::Internal,
            "The installed connector package could not be deleted.",
        )
    };
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(failed()),
        Ok(_) => {}
    }
    unfreeze(path).map_err(|_| failed())?;
    fs::remove_dir_all(path).map_err(|_| failed())
}

/// `<root>/<connector>/<version>`, the installed location of a package (§4.5).
pub fn installed_package_dir(root: &Path, connector: &str, version: &str) -> PathBuf {
    root.join(connector).join(version)
}
