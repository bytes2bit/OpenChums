use std::{fs, path::Path};
pub struct TempHome {
    dir: Option<tempfile::TempDir>,
}
impl TempHome {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            dir: Some(tempfile::Builder::new().prefix("openchums-test-").tempdir()?),
        })
    }
    pub fn path(&self) -> &Path {
        self.dir.as_ref().expect("temporary home alive").path()
    }
}
/// Write a fixture program that exits without serving an MCP handshake.
pub fn write_exiting_connector(path: &Path) {
    #[cfg(unix)]
    {
        fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        openchums_util::private_fs::set_mode(path, 0o700).unwrap();
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").expect("Windows system directory");
        fs::copy(Path::new(&root).join("System32/where.exe"), path).unwrap();
    }
}

fn unlock(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.is_symlink())
        && openchums_util::private_fs::set_mode(path, 0o700).is_ok()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            unlock(&entry.path());
        }
    }
}
impl Drop for TempHome {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take() {
            unlock(dir.path());
            drop(dir);
        }
    }
}
