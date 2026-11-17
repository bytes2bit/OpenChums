use crate::{StoreResult, db::io_error, store_error};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn safe_relative_path(path: &str) -> StoreResult<String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_alphabetic()
    {
        return Err(store_error("unsafe path"));
    }
    let mut segments = vec![];
    for c in Path::new(path).components() {
        match c {
            Component::Normal(n) => segments.push(n.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                if segments.pop().is_none() {
                    return Err(store_error("unsafe path"));
                }
            }
            _ => return Err(store_error("unsafe path")),
        }
    }
    let normalized = if segments.is_empty() {
        ".".into()
    } else {
        segments.join("/")
    };
    if normalized.as_bytes().get(1) == Some(&b':') && normalized.as_bytes()[0].is_ascii_alphabetic() {
        return Err(store_error("unsafe path"));
    }
    if normalized.split(['\\', '/']).any(|s| s == ".." || s.is_empty()) {
        return Err(store_error("unsafe path"));
    }
    Ok(normalized)
}
pub fn write_atomic(path: &Path, bytes: &[u8], exclusive: bool, mode: u32) -> StoreResult<bool> {
    if exclusive && path.exists() {
        return Ok(false);
    }
    let parent = path
        .parent()
        .ok_or_else(|| store_error("File has no parent directory."))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(io_error)?;
    let mut random = [0u8; 6];
    rand::rng().fill_bytes(&mut random);
    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), hex::encode(random)));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
            .map_err(io_error)?;
        f.write_all(bytes).map_err(io_error)?;
        if exclusive && path.exists() {
            return Ok(false);
        }
        fs::rename(&tmp, path).map_err(io_error)?;
        Ok(true)
    })();
    let _ = fs::remove_file(&tmp);
    result
}
pub fn read_verified(path: &Path, expected: &str) -> StoreResult<Vec<u8>> {
    let bytes = fs::read(path).map_err(io_error)?;
    if sha256(&bytes) != expected {
        return Err(store_error("File content hash mismatch."));
    }
    Ok(bytes)
}
pub fn freeze(paths: &[PathBuf], dirs: &[PathBuf]) -> StoreResult<()> {
    for p in paths {
        fs::set_permissions(p, fs::Permissions::from_mode(0o400)).map_err(io_error)?
    }
    let mut dirs = dirs.to_vec();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        fs::set_permissions(d, fs::Permissions::from_mode(0o500)).map_err(io_error)?
    }
    Ok(())
}
