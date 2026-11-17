use crate::{StoreResult, db::io_error};
use openchums_protocol::ChumId;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
#[derive(Clone, Debug)]
pub struct HomeLayout {
    pub root: PathBuf,
    pub config: PathBuf,
    pub database: PathBuf,
    pub engine_state: PathBuf,
    pub connectors: PathBuf,
    pub secrets: PathBuf,
    pub chums: PathBuf,
}
#[derive(Clone, Debug)]
pub struct ChumLayout {
    pub root: PathBuf,
    pub profile: PathBuf,
    pub skills: PathBuf,
    pub workspace: PathBuf,
    pub artifacts: PathBuf,
    pub archive: PathBuf,
}
pub fn home_layout(root: impl AsRef<Path>) -> HomeLayout {
    let r = root.as_ref();
    HomeLayout {
        root: r.into(),
        config: r.join("config.toml"),
        database: r.join("openchums.db"),
        engine_state: r.join("engine/harness"),
        connectors: r.join("connectors"),
        secrets: r.join("secrets"),
        chums: r.join("chums"),
    }
}
pub fn chum_layout(home: &HomeLayout, id: &ChumId) -> ChumLayout {
    let r = home.chums.join(id.as_str());
    ChumLayout {
        profile: r.join("profile.md"),
        skills: r.join("skills"),
        workspace: r.join("workspace"),
        artifacts: r.join("artifacts"),
        archive: r.join("archive/sessions"),
        root: r,
    }
}
pub const DEFAULT_CONFIG_TOML: &str = "# OpenChums runtime configuration.\n# Secrets never go here; they live in the secret store.\n\n[runtime]\n# Loopback only by default (D-07). Remote access goes through your own TLS proxy or private network.\nlisten = \"127.0.0.1:4317\"\nlog_level = \"info\"\n\n[models]\n# Base model role (D-34). Specialists escalate from it; Astra is never used.\nbase = \"gpt-luna-6\"\nspecialist_code = \"gpt-6.1-terra\"\nspecialist_analysis = \"gpt-6.1-sol\"\n";
pub(crate) fn mkdir_private(path: &Path) -> StoreResult<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(io_error)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(io_error)
}
pub fn init_home(root: impl AsRef<Path>) -> StoreResult<HomeLayout> {
    let h = home_layout(root);
    for d in [&h.root, &h.engine_state, &h.connectors, &h.secrets, &h.chums] {
        mkdir_private(d)?
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&h.config)
    {
        Ok(mut f) => f.write_all(DEFAULT_CONFIG_TOML.as_bytes()).map_err(io_error)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(io_error(e)),
    }
    Ok(h)
}
pub fn init_chum_dirs(home: &HomeLayout, id: &ChumId) -> StoreResult<ChumLayout> {
    let c = chum_layout(home, id);
    for d in [&c.root, &c.skills, &c.workspace, &c.artifacts, &c.archive] {
        mkdir_private(d)?
    }
    Ok(c)
}
