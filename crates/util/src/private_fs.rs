//! Owner-only home files and frozen package/skill trees.
use std::{fs, io, path::Path};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

pub fn create_dirs(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    create_dirs(path)?;
    set_mode(path, 0o700)
}

#[cfg(unix)]
pub fn create_file(path: &Path, mode: u32) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
}

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(windows)]
pub use windows::{create_file, read_private_string, set_mode};

#[cfg(unix)]
pub fn read_private_string(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_permissions::{
        LocalBox, SecurityDescriptor,
        constants::{
            AceType::ACCESS_ALLOWED_ACE_TYPE, SeObjectType::SE_FILE_OBJECT, SecurityInformation as Info,
        },
        utilities::current_process_sid,
        wrappers::{GetSecurityInfo, SetSecurityInfo},
    };

    const READ_CONTROL: u32 = 0x20000;
    const WRITE_DAC: u32 = 0x40000;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    fn denied() -> io::Error {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected an owner-private filesystem object",
        )
    }

    fn check_object(file: &fs::File) -> io::Result<fs::Metadata> {
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
        Ok(metadata)
    }

    fn protect(file: &mut fs::File, mode: u32) -> io::Result<()> {
        let metadata = check_object(file)?;
        let sid = current_process_sid()?;
        let owner = GetSecurityInfo(file, SE_FILE_OBJECT, Info::Owner)?;
        if owner.owner() != Some(&*sid) {
            return Err(denied());
        }
        let inherit = if metadata.is_dir() { "OICI" } else { "" };
        let rights = if mode & 0o200 != 0 {
            "FA"
        } else if mode & 0o100 != 0 {
            "FRFX"
        } else {
            "FR"
        };
        let sd: LocalBox<SecurityDescriptor> = format!("D:P(A;{inherit};{rights};;;{})", *sid).parse()?;
        let acl = sd.dacl().ok_or_else(denied)?;
        SetSecurityInfo(
            file,
            SE_FILE_OBJECT,
            Info::Dacl | Info::ProtectedDacl,
            None,
            None,
            Some(acl),
            None,
        )
    }

    pub fn create_file(path: &Path, mode: u32) -> io::Result<fs::File> {
        // Hold the new, empty file exclusively until the owner-only DACL is installed.
        const GENERIC_WRITE: u32 = 0x40000000;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .access_mode(GENERIC_WRITE | READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
            .share_mode(0)
            .open(path)?;
        protect(&mut file, mode)?;
        Ok(file)
    }

    pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        protect(&mut file, mode)
    }

    pub fn read_private_string(path: &Path) -> io::Result<String> {
        use std::io::Read;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        check_private_file(&file)?;
        let mut content = String::new();
        file.read_to_string(&mut content)?;
        Ok(content)
    }

    fn check_private_file(file: &fs::File) -> io::Result<()> {
        if !check_object(file)?.is_file() {
            return Err(denied());
        }
        let sd = GetSecurityInfo(file, SE_FILE_OBJECT, Info::Owner | Info::Dacl)?;
        let sid = current_process_sid()?;
        let acl = sd.dacl().ok_or_else(denied)?;
        if sd.owner() != Some(&*sid)
            || acl.len() != 1
            || !acl
                .get_ace(0)
                .is_some_and(|ace| ace.ace_type() == ACCESS_ALLOWED_ACE_TYPE && ace.sid() == Some(&*sid))
        {
            return Err(denied());
        }
        Ok(())
    }
}
