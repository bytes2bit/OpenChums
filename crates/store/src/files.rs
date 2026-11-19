use crate::{StoreResult, db::io_error, store_error};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn safe_relative_path(path: &str) -> StoreResult<String> {
    if path.is_empty()
        || cfg!(windows) && path.contains('\\') && path.split(['/', '\\']).any(|part| part == "..")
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
    openchums_util::private_fs::create_dirs(parent).map_err(io_error)?;
    let mut random = [0u8; 6];
    rand::rng().fill_bytes(&mut random);
    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), hex::encode(random)));
    let result = (|| {
        let mut f = openchums_util::private_fs::create_file(&tmp, mode).map_err(io_error)?;
        f.write_all(bytes).map_err(io_error)?;
        drop(f);
        if exclusive {
            // Windows denies hard-link creation on an already frozen file. MoveFileExW without
            // REPLACE_EXISTING publishes the protected file atomically and preserves its DACL.
            #[cfg(windows)]
            let published = atomicwrites::move_atomic(&tmp, path);
            #[cfg(not(windows))]
            let published = fs::hard_link(&tmp, path);
            match published {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
                Err(e) => return Err(io_error(e)),
            }
        } else {
            fs::rename(&tmp, path).map_err(io_error)?;
        }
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
        openchums_util::private_fs::set_mode(p, 0o400).map_err(io_error)?
    }
    let mut dirs = dirs.to_vec();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        openchums_util::private_fs::set_mode(&d, 0o500).map_err(io_error)?
    }
    Ok(())
}
