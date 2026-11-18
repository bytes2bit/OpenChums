# ADR-0046 — A secret store that needs no passphrase

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-09, INV-05, §4.5 · Step: S-085f

## Context

§4.5 said secrets go to the OS keychain where one exists, "otherwise to an encrypted file whose key is supplied at start". In practice that meant the owner had to choose a passphrase, export it before every start and keep it, or lose the stored sign-in. A daemon that restarts on its own cannot ask anyone for it. The owner's Linux machine also showed that `auto` decided the keychain worked because `secret-tool` was installed, although no Secret Service was running. The first save would then have failed.

## Decision

- **Keychain probe.** `auto` uses the keychain only if a probe entry can be saved, read back and deleted. A tool that is installed but has no service behind it does not count.
- **Generated key.** Without a passphrase, the encrypted file store generates a random 256-bit key on first use and writes it to `secrets/key` with owner-only permissions (0600). Later starts read it, so no input is needed. A key file other users can read, or one that is damaged, is refused rather than used.
- **Passphrase stays optional.** When `OPENCHUMS_SECRETS_PASSPHRASE` is set, the passphrase is the key, as before. A vault created with a passphrase never gets a key file, and a vault with a key file refuses a passphrase, so neither is silently replaced.
- **`doctor` says which.** A `secrets` check reports the keychain, a passphrase-protected file or a generated-key file. For the last, it suggests the keychain when one is available.

## Consequences

A fresh home starts with no setup on any machine. With a generated key, the vault is as private as the owner's account: anyone who can read the home can read the key and the vault. A copied home (§13 backup) carries its key, so a backup is as sensitive as the credentials it holds. A passphrase still protects against a copied home. A keychain prompt (for example a locked keyring) can delay `auto` by up to the 10-second command limit before it falls back to the file. Revisit if a supported platform offers a better machine-bound key store, such as TPM-sealed keys.
