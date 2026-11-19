//! Secrets are encrypted on disk; keychain values travel over stdin and are registered for redaction.
use crate::{StoreResult, db::io_error, store_error, write_atomic};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use openchums_core::SecretStore;
use openchums_util::register_secret;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
fn check_ref(key: &str) -> StoreResult<()> {
    if key.is_empty()
        || key.len() > 201
        || !key.as_bytes()[0].is_ascii_lowercase() && !key.as_bytes()[0].is_ascii_digit()
        || !key
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._:-_".contains(&c))
    {
        return Err(store_error("Invalid secret reference."));
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VaultFile {
    v: u32,
    salt: String,
    iv: String,
    ct: String,
}
struct Vault {
    salt: Vec<u8>,
    key: [u8; 32],
    entries: BTreeMap<String, String>,
}
pub struct EncryptedFileSecretStore {
    path: PathBuf,
    vault: Mutex<Vault>,
}
impl EncryptedFileSecretStore {
    pub fn open(dir: impl AsRef<Path>, passphrase: &str) -> StoreResult<Self> {
        if passphrase.encode_utf16().count() < 12 {
            return Err(store_error(
                "The secret-store passphrase must be at least 12 characters.",
            ));
        }
        let path = dir.as_ref().join("vault.json");
        let existing = if path.exists() {
            Some(
                serde_json::from_slice::<VaultFile>(&fs::read(&path).map_err(io_error)?).map_err(|_| {
                    store_error("Cannot open the secret vault: wrong passphrase or corrupted file.")
                })?,
            )
        } else {
            None
        };
        let salt = if let Some(v) = &existing {
            if v.v != 1 {
                return Err(store_error("Unsupported secret vault version."));
            }
            B64.decode(&v.salt)
                .map_err(|_| store_error("Invalid vault salt."))?
        } else {
            let mut salt = vec![0; 16];
            rand::rng().fill_bytes(&mut salt);
            salt
        };
        if salt.len() != 16 {
            return Err(store_error("Invalid vault salt."));
        }
        let mut key = [0; 32];
        let params =
            scrypt::Params::new(15, 8, 1).map_err(|_| store_error("Secret key derivation failed."))?;
        scrypt::scrypt(passphrase.as_bytes(), &salt, &params, &mut key)
            .map_err(|_| store_error("Secret key derivation failed."))?;
        let cipher = Aes256Gcm::new_from_slice(&key).expect("AES256 key");
        let entries: BTreeMap<String, String> = if let Some(v) = existing {
            let iv = B64
                .decode(v.iv)
                .map_err(|_| store_error("Invalid vault nonce."))?;
            if iv.len() != 12 {
                return Err(store_error("Invalid vault nonce."));
            }
            let bytes = B64
                .decode(v.ct)
                .map_err(|_| store_error("Invalid vault ciphertext."))?;
            let nonce = Nonce::try_from(iv.as_slice()).map_err(|_| store_error("Invalid vault nonce."))?;
            let plain = cipher.decrypt(&nonce, bytes.as_ref()).map_err(|_| {
                store_error("Cannot open the secret vault: wrong passphrase or corrupted file.")
            })?;
            serde_json::from_slice(&plain).map_err(|_| {
                store_error("Cannot open the secret vault: wrong passphrase or corrupted file.")
            })?
        } else {
            BTreeMap::new()
        };
        for v in entries.values() {
            register_secret(
                B64.decode(v)
                    .map_err(|_| store_error("Invalid encrypted secret entry."))?,
            )
        }
        Ok(Self {
            path,
            vault: Mutex::new(Vault { salt, key, entries }),
        })
    }
    fn save(&self, v: &Vault) -> StoreResult<()> {
        let mut iv = [0; 12];
        rand::rng().fill_bytes(&mut iv);
        let cipher = Aes256Gcm::new_from_slice(&v.key).expect("AES256 key");
        let plain = serde_json::to_vec(&v.entries).map_err(|_| store_error("Vault encoding failed."))?;
        let nonce = Nonce::from(iv);
        let ct = cipher
            .encrypt(&nonce, plain.as_ref())
            .map_err(|_| store_error("Vault encryption failed."))?;
        let file = VaultFile {
            v: 1,
            salt: B64.encode(&v.salt),
            iv: B64.encode(iv),
            ct: B64.encode(ct),
        };
        write_atomic(
            &self.path,
            &serde_json::to_vec(&file).expect("vault encoding"),
            false,
            0o600,
        )?;
        Ok(())
    }
}
impl SecretStore for EncryptedFileSecretStore {
    fn set(&self, key: &str, value: &[u8]) -> StoreResult<()> {
        check_ref(key)?;
        register_secret(value);
        let mut v = self.vault.lock().expect("vault lock");
        v.entries.insert(key.into(), B64.encode(value));
        self.save(&v)
    }
    fn get(&self, key: &str) -> StoreResult<Option<Vec<u8>>> {
        check_ref(key)?;
        self.vault
            .lock()
            .expect("vault lock")
            .entries
            .get(key)
            .map(|v| {
                B64.decode(v)
                    .map_err(|_| store_error("Invalid encrypted secret entry."))
            })
            .transpose()
    }
    fn delete(&self, key: &str) -> StoreResult<()> {
        check_ref(key)?;
        let mut v = self.vault.lock().expect("vault lock");
        if v.entries.remove(key).is_some() {
            self.save(&v)?
        }
        Ok(())
    }
    fn has(&self, key: &str) -> StoreResult<bool> {
        Ok(self.vault.lock().expect("vault lock").entries.contains_key(key))
    }
}
/// The generated key beside the vault when no passphrase is used (ADR-0046).
pub const SECRET_KEY_FILE: &str = "key";
/// Where an encrypted file store's key came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKeySource {
    /// The owner's passphrase, supplied at start.
    Passphrase,
    /// A random key OpenChums generated, in a file only the owner can read.
    KeyFile,
}
/// Opens the encrypted file store in `dir`. With a passphrase it is the key, as before. Without
/// one, the key is a random 256-bit value in `dir/key`, created with the vault and readable only
/// by the owner, so a start needs no input (ADR-0046). A vault created with a passphrase never
/// gets a key file, and a vault with a key file refuses a passphrase, so neither can be confused.
pub fn open_file_secret_store(
    dir: impl AsRef<Path>,
    passphrase: Option<&str>,
) -> StoreResult<(EncryptedFileSecretStore, FileKeySource)> {
    let dir = dir.as_ref();
    let key_path = dir.join(SECRET_KEY_FILE);
    if let Some(passphrase) = passphrase {
        if key_path.exists() {
            return Err(store_error(
                "This secret store uses its generated key file, not a passphrase. Unset OPENCHUMS_SECRETS_PASSPHRASE.",
            ));
        }
        return Ok((
            EncryptedFileSecretStore::open(dir, passphrase)?,
            FileKeySource::Passphrase,
        ));
    }
    let key = if key_path.exists() {
        read_key_file(&key_path)?
    } else if dir.join("vault.json").exists() {
        return Err(store_error(
            "This secret store was created with a passphrase. Set OPENCHUMS_SECRETS_PASSPHRASE to open it.",
        ));
    } else {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let key = hex::encode(bytes);
        if !write_atomic(&key_path, key.as_bytes(), true, 0o600)? {
            return Err(store_error(
                "The secret store's key file appeared while it was being created.",
            ));
        }
        key
    };
    Ok((EncryptedFileSecretStore::open(dir, &key)?, FileKeySource::KeyFile))
}
fn read_key_file(path: &Path) -> StoreResult<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).map_err(io_error)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(store_error(
                "The secret store's key file can be read by other users. Restrict it with `chmod 600`.",
            ));
        }
    }
    let key = openchums_util::private_fs::read_private_string(path).map_err(io_error)?;
    let key = key.trim();
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(store_error("The secret store's key file is damaged."));
    }
    register_secret(key);
    Ok(key.to_owned())
}
#[derive(Clone, Debug)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
}
pub type CommandRunner = Arc<dyn Fn(&str, &[String], Option<&str>) -> CommandOutput + Send + Sync>;
/// Runs keychain commands without shell expansion. Stderr is discarded to avoid secret-bearing diagnostics.
pub fn run_command(cmd: &str, args: &[String], input: Option<&str>) -> CommandOutput {
    let fail = || CommandOutput {
        status: 1,
        stdout: String::new(),
    };
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return fail();
    };
    let mut stdin = child.stdin.take();
    let data = input.map(str::to_owned);
    let writer = std::thread::spawn(move || {
        if let (Some(mut pipe), Some(data)) = (stdin.take(), data) {
            let _ = pipe.write_all(data.as_bytes());
        }
    });
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_string(&mut s);
        }
        s
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code().unwrap_or(1),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break 1;
            }
        }
    };
    let _ = writer.join();
    CommandOutput {
        status,
        stdout: reader.join().unwrap_or_default(),
    }
}
#[derive(Clone)]
pub struct KeychainSecretStore {
    service: String,
    run: CommandRunner,
    mac: bool,
}
impl KeychainSecretStore {
    pub fn new(installation: &str, run: CommandRunner, platform: &str) -> Self {
        Self {
            service: format!("openchums:{installation}"),
            run,
            mac: platform == "darwin",
        }
    }
    pub fn system(installation: &str) -> Self {
        Self::new(
            installation,
            Arc::new(run_command),
            if cfg!(target_os = "macos") {
                "darwin"
            } else {
                "linux"
            },
        )
    }
    fn command(&self, op: &str, key: &str, value: Option<&str>) -> CommandOutput {
        let (cmd, args, input) = if self.mac {
            match op {
                "set" => (
                    "security",
                    vec!["add-generic-password", "-U", "-s", &self.service, "-a", key, "-w"],
                    value.map(|v| format!("{v}\n{v}\n")),
                ),
                "get" => (
                    "security",
                    vec!["find-generic-password", "-s", &self.service, "-a", key, "-w"],
                    None,
                ),
                _ => (
                    "security",
                    vec!["delete-generic-password", "-s", &self.service, "-a", key],
                    None,
                ),
            }
        } else {
            match op {
                "set" => {
                    let label = format!("OpenChums {key}");
                    return (self.run)(
                        "secret-tool",
                        &[
                            "store".into(),
                            "--label".into(),
                            label,
                            "service".into(),
                            self.service.clone(),
                            "ref".into(),
                            key.into(),
                        ],
                        value,
                    );
                }
                "get" => (
                    "secret-tool",
                    vec!["lookup", "service", &self.service, "ref", key],
                    None,
                ),
                _ => (
                    "secret-tool",
                    vec!["clear", "service", &self.service, "ref", key],
                    None,
                ),
            }
        };
        (self.run)(
            cmd,
            &args.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            input.as_deref(),
        )
    }
}
impl SecretStore for KeychainSecretStore {
    fn set(&self, key: &str, value: &[u8]) -> StoreResult<()> {
        check_ref(key)?;
        register_secret(value);
        if self.command("set", key, Some(&B64.encode(value))).status != 0 {
            return Err(store_error("The OS keychain refused to store the secret."));
        }
        Ok(())
    }
    fn get(&self, key: &str) -> StoreResult<Option<Vec<u8>>> {
        check_ref(key)?;
        let r = self.command("get", key, None);
        if r.status != 0 || r.stdout.trim().is_empty() {
            return Ok(None);
        }
        let bytes = B64
            .decode(r.stdout.trim())
            .map_err(|_| store_error("OS keychain returned invalid data."))?;
        register_secret(&bytes);
        Ok(Some(bytes))
    }
    fn delete(&self, key: &str) -> StoreResult<()> {
        check_ref(key)?;
        self.command("delete", key, None);
        Ok(())
    }
    fn has(&self, key: &str) -> StoreResult<bool> {
        Ok(self.get(key)?.is_some())
    }
}
/// Whether the OS keychain works: a probe entry must be saved, read back and deleted. The tool
/// being installed is not enough; on Linux the Secret Service may be absent or disabled.
pub fn keychain_available(run: &CommandRunner, platform: &str) -> bool {
    const PROBE: &str = "openchums-keychain-probe";
    let probe = KeychainSecretStore::new("probe", run.clone(), platform);
    let saved = probe.command("set", "probe", Some(PROBE)).status == 0;
    let read = saved && probe.command("get", "probe", None).stdout.trim() == PROBE;
    if saved {
        probe.command("delete", "probe", None);
    }
    read
}
