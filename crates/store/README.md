# Store

## Purpose

Synchronous durable SQLite and file persistence. The daemon owns truth; this crate never invokes a model.
SQLite uses the bundled `rusqlite` build, WAL, synchronous NORMAL, foreign keys and a 5000 ms busy timeout
(ADR-0013). Migrations are numbered SQL files applied in order and never edited once released.

## Public API

`src/lib.rs` exports `Database`, home layouts/initializers, the migration runner, concrete implementations of
every synchronous repository port in `openchums-core`, skill/artifact file stores, secret stores and
`recover_on_open`. Factory functions accept `&Database`; returned repositories share its connection.
`repositories(&db, &home, ids)` builds the whole `Repositories` bundle (every port as `Arc<dyn …>`), as the
daemon's composition root and testkit scenarios use it.
`lease_repository` additionally takes an `Arc<dyn IdGen>`. `MessageRepository::append` overwrites the validated
placeholder sequence with the atomic per-Chum sequence. `GrantRepository::revoke_namespace` revokes every
unrevoked grant in a tool namespace, for every Chum, in one transaction; it compares a literal prefix, so `_`
in a connector id is not a wildcard. Secret references are lowercase letters, digits and `._:-_`, starting
with a letter or digit.

`Database::transaction` accepts a fallible closure and returns its value. Nested calls join the outer
transaction, including when an inner error is caught. An outer error or panic rolls back; panics resume only
after the connection is restored. Connections serialize operations across threads. The owning thread reaches
its connection through a scoped thread-local handle during a transaction, avoiding recursive mutex locks;
there is no unsafe code. Transaction closures must remain synchronous and short. Async callers use a dedicated
store thread or `spawn_blocking`.

`EncryptedFileSecretStore::open` uses AES-256-GCM and scrypt (N=32768, r=8, p=1) with a 16-byte random salt,
12-byte fresh nonce per save and a passphrase of at least 12 UTF-16 code units. The version-1 JSON vault contains
only version, base64 salt, nonce and authenticated ciphertext (the GCM tag is appended to ciphertext). Entire secret maps,
including names, are encrypted. `KeychainSecretStore` injects a `CommandRunner`; `system` selects the installed
OS tool. Values are base64 encoded and supplied through stdin, never command arguments. Errors redact registered
secrets; file errors contain no filenames or payloads. `open_file_secret_store` opens the vault with a passphrase,
or without one through a generated 256-bit key in `secrets/key` (0600; refused if others can read it), and never
mixes the two (ADR-0046). `keychain_available` saves, reads back and deletes a probe entry.

## Dependencies

Only protocol, core and util workspace crates. `rusqlite` provides SQLite; serde/serde_json preserve strict
entity JSON; sha2/hex and core canonical hashing address immutable content; regex sanitizes FTS input;
aes-gcm/scrypt/base64/rand implement the vault and stdin keychain transport. Tempfile is test-only. Root pins
and release-age verification are maintained by repository tooling.

## Invariants and scenarios

INV-03 payload identity, INV-05 secret isolation/redaction, INV-07 durable sequence numbers, INV-08 database
idempotency and interrupted actions becoming `in_doubt`, INV-09 exclusive leases. The store does no effects or
retries during recovery. Audit append-only and prefix immutability are enforced by SQLite triggers. One active
memory per Chum/subject is enforced by a partial unique index; FTS5 search is sanitized and deterministically
ranked. Skill files are write-once/read-only, and skill/artifact reads verify hashes.

## Validation

`cargo test -p openchums-store` runs offline after dependencies are fetched, with temporary homes and injected
keychain runners. Recovery tests spawn this package's test executable and deliver real SIGKILL during an open
SQLite transaction; they verify rollback, committed action/lease recovery and idempotence. No credential,
keychain service or model is used. The repository gate is `cargo xtask check`.
