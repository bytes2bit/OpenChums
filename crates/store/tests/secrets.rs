mod support;
use openchums_core::*;
use openchums_store::*;
use openchums_util::*;
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};
use support::*;
const SECRET: &str = "oauth-refresh-7f3c9b1e-SECRET-VALUE";
fn all_bytes(root: &Path) -> Vec<u8> {
    let mut out = vec![];
    for e in fs::read_dir(root).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(all_bytes(&p))
        } else {
            out.extend(fs::read(p).unwrap())
        }
    }
    out
}
#[test]
fn encrypted_vault_reopens_deletes_and_refuses_wrong_passphrase() {
    let t = tempfile::tempdir().unwrap();
    let s = EncryptedFileSecretStore::open(t.path(), "correct horse battery staple").unwrap();
    s.set("acct:mail:work", SECRET.as_bytes()).unwrap();
    let again = EncryptedFileSecretStore::open(t.path(), "correct horse battery staple").unwrap();
    assert_eq!(again.get("acct:mail:work").unwrap().unwrap(), SECRET.as_bytes());
    assert!(again.has("acct:mail:work").unwrap());
    again.delete("acct:mail:work").unwrap();
    assert!(
        EncryptedFileSecretStore::open(t.path(), "correct horse battery staple")
            .unwrap()
            .get("acct:mail:work")
            .unwrap()
            .is_none()
    );
    assert!(
        EncryptedFileSecretStore::open(t.path(), "wrong passphrase!!")
            .err()
            .unwrap()
            .message()
            .contains("wrong passphrase")
    );
    // Connector credential references contain connector ids and config keys, which may use `_`.
    again.set("connector:my_mail:config:api_token", b"x").unwrap();
    assert!(again.has("connector:my_mail:config:api_token").unwrap());
    for bad in ["", "Upper", "_lead", "a b", "a/b"] {
        assert!(again.set(bad, b"x").is_err(), "{bad}");
    }
    assert!(
        EncryptedFileSecretStore::open(t.path(), "short")
            .err()
            .unwrap()
            .message()
            .contains("at least 12")
    );
}
#[test]
fn keychain_values_use_stdin_never_argv() {
    let calls = Arc::new(Mutex::new(vec![]));
    let stored = Arc::new(Mutex::new(String::new()));
    let (c, s) = (calls.clone(), stored.clone());
    let runner = Arc::new(move |cmd: &str, args: &[String], input: Option<&str>| {
        c.lock()
            .unwrap()
            .push((cmd.to_string(), args.to_vec(), input.map(str::to_string)));
        if args[0] == "store" {
            *s.lock().unwrap() = input.unwrap_or("").into()
        }
        CommandOutput {
            status: 0,
            stdout: if args[0] == "lookup" {
                format!("{}\n", s.lock().unwrap())
            } else {
                String::new()
            },
        }
    });
    let k = KeychainSecretStore::new("inst1", runner, "linux");
    k.set("acct:mail:work", SECRET.as_bytes()).unwrap();
    assert_eq!(k.get("acct:mail:work").unwrap().unwrap(), SECRET.as_bytes());
    let c = calls.lock().unwrap();
    for (_, args, _) in c.iter() {
        assert!(!args.join(" ").contains(SECRET))
    }
    assert_eq!(
        c[0].1,
        vec![
            "store",
            "--label",
            "OpenChums acct:mail:work",
            "service",
            "openchums:inst1",
            "ref",
            "acct:mail:work"
        ]
    );
}
#[test]
fn inv_05_credentials_absent_from_every_home_byte_and_logs() {
    let f = Fixture::new();
    let secrets = EncryptedFileSecretStore::open(&f.home.secrets, "correct horse battery staple").unwrap();
    secrets.set("acct:mail:work", SECRET.as_bytes()).unwrap();
    connector_repository(&f.db).insert(&parse(serde_json::json!({"id":"conn_000001","connector":"mail","version":"1.0.0","packageHash":"a".repeat(64),"trustTier":"builtin","state":"configured","enabledTools":["mail.send"],"accountRefs":["acct:mail:work"],"config":{},"toolEffects":{},"installedAt":0}))).unwrap();
    f.db.execute_batch("PRAGMA wal_checkpoint(PASSIVE)").unwrap();
    let bytes = all_bytes(&f.home.root);
    assert!(!bytes.windows(SECRET.len()).any(|b| b == SECRET.as_bytes()));
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(SECRET);
    assert!(!bytes.windows(b64.len()).any(|b| b == b64.as_bytes()));
    assert!(
        !redact(&format!(
            "connector mail failed: auth header was Bearer {SECRET} for {SECRET}"
        ))
        .contains(SECRET)
    );
    assert_eq!(
        redact("token sk-abcdefghijklmnopqrstuvwx leaked"),
        "token [REDACTED] leaked"
    );
}
#[test]
fn without_a_passphrase_the_file_store_generates_a_private_key_and_reuses_it() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let (s, source) = open_file_secret_store(t.path(), None).unwrap();
    assert_eq!(source, FileKeySource::KeyFile);
    s.set("acct:mail:work", SECRET.as_bytes()).unwrap();
    let key = t.path().join(SECRET_KEY_FILE);
    #[cfg(unix)]
    assert_eq!(fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    let first = fs::read_to_string(&key).unwrap();
    let (again, _) = open_file_secret_store(t.path(), None).unwrap();
    assert_eq!(again.get("acct:mail:work").unwrap().unwrap(), SECRET.as_bytes());
    assert_eq!(
        fs::read_to_string(&key).unwrap(),
        first,
        "the key is not replaced"
    );
    // The vault is still encrypted: the secret is in no file, the key alone is not the vault.
    let bytes = all_bytes(t.path());
    assert!(!bytes.windows(SECRET.len()).any(|b| b == SECRET.as_bytes()));
    // A passphrase cannot open or replace a key-file store.
    let refused = open_file_secret_store(t.path(), Some("correct horse battery staple"));
    assert!(refused.err().unwrap().message().contains("generated key file"));
    // A key others can read, or a damaged one, is refused rather than used.
    #[cfg(windows)]
    {
        assert!(
            std::process::Command::new("icacls")
                .arg(&key)
                .args(["/grant", "*S-1-1-0:R"])
                .status()
                .unwrap()
                .success()
        );
        assert!(open_file_secret_store(t.path(), None).is_err());
    }
    #[cfg(unix)]
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    #[cfg(unix)]
    assert!(
        open_file_secret_store(t.path(), None)
            .err()
            .unwrap()
            .message()
            .contains("chmod 600")
    );
    fs::write(&key, "not-a-key").unwrap();
    openchums_util::private_fs::set_mode(&key, 0o600).unwrap();
    assert!(
        open_file_secret_store(t.path(), None)
            .err()
            .unwrap()
            .message()
            .contains("damaged")
    );
}
#[test]
fn a_passphrase_store_never_gets_a_key_file() {
    let t = tempfile::tempdir().unwrap();
    let (s, source) = open_file_secret_store(t.path(), Some("correct horse battery staple")).unwrap();
    assert_eq!(source, FileKeySource::Passphrase);
    s.set("acct:mail:work", SECRET.as_bytes()).unwrap();
    let missing = open_file_secret_store(t.path(), None);
    assert!(
        missing
            .err()
            .unwrap()
            .message()
            .contains("OPENCHUMS_SECRETS_PASSPHRASE")
    );
    assert!(!t.path().join(SECRET_KEY_FILE).exists());
}
#[test]
fn the_keychain_counts_as_available_only_when_a_probe_round_trips() {
    // A working keychain: the probe is saved, read back and deleted.
    let working = || {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let stored = Arc::new(Mutex::new(None::<String>));
        let (c, s) = (calls.clone(), stored.clone());
        let run: CommandRunner = Arc::new(move |_: &str, args: &[String], input: Option<&str>| {
            c.lock().unwrap().push(args[0].clone());
            let mut s = s.lock().unwrap();
            let stdout = match args[0].as_str() {
                "store" => {
                    *s = input.map(str::to_owned);
                    String::new()
                }
                "lookup" => s.clone().unwrap_or_default(),
                _ => {
                    *s = None;
                    String::new()
                }
            };
            CommandOutput { status: 0, stdout }
        });
        (run, calls, stored)
    };
    let (run, calls, stored) = working();
    assert!(keychain_available(&run, "linux"));
    assert_eq!(*calls.lock().unwrap(), ["store", "lookup", "clear"]);
    assert!(stored.lock().unwrap().is_none(), "the probe is deleted");
    // Installed but with no Secret Service: the tool answers, the save fails.
    let no_service: CommandRunner = Arc::new(|_: &str, args: &[String], _: Option<&str>| CommandOutput {
        status: if args[0] == "--version" { 0 } else { 1 },
        stdout: if args[0] == "--version" {
            "secret-tool 0.21".into()
        } else {
            String::new()
        },
    });
    assert!(!keychain_available(&no_service, "linux"));
    // A save that reports success but cannot be read back.
    let forgetful: CommandRunner = Arc::new(|_: &str, _: &[String], _: Option<&str>| CommandOutput {
        status: 0,
        stdout: String::new(),
    });
    assert!(!keychain_available(&forgetful, "linux"));
}
