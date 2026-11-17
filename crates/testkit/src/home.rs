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
#[cfg(unix)]
fn unlock(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if path.is_dir() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                unlock(&entry.path());
            }
        }
    }
}
#[cfg(not(unix))]
fn unlock(_: &Path) {}
impl Drop for TempHome {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take() {
            unlock(dir.path());
            drop(dir);
        }
    }
}
