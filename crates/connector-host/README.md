# connector-host

Purpose: install and run connectors (SPEC §11). So far it validates connector packages and their
`connector.json` manifests, copies packages into the runtime home, and applies the install lifecycle
(§11.6, [ADR-0017](../../docs/adr/0017-connector-manifest-and-lifecycle.md)). Process supervision and MCP
clients (S-055), event ingestion (S-056) and trust checks (S-057) arrive later.

Public API:

- `validate_manifest(bytes, &PackageIndex, &runtime_version)` checks syntax, `manifestVersion`, shape and
  every rule across fields, package files and the runtime range. `parse_manifest` stops after the shape.
  Problems are `ValidationErrors`: a list of `ValidationError { pointer, message }`, with JSON Pointers into
  the manifest. Shape errors stop at the first; rule errors are all reported. `into_envelope(subject)`
  makes an `invalid_argument` envelope whose `details.errors` lists them all.
- `scan_package(dir)` reads a package into a `PackageIndex` (files with SHA-256, size and executable bit,
  and directories) plus the manifest bytes. Symlinks, special files, non-UTF-8 names, packages over
  10,000 entries or 512 MiB, and manifests over 1 MiB are refused. `PackageIndex::hash` is the package
  hash. `copy_package` stages a read-only copy and renames it into place; `remove_package_dir` deletes
  one.
- `ConnectorHost::new(ConnectorHostDeps)` provides the lifecycle operations. `install` and `validate`
  check the package; `configure` applies a `ConnectorConfiguration`; `enable`, `disable`, `degrade` and
  `recover` move between running states; `remove` takes the install out; `get` and `manifest` read it.
  Each lifecycle operation is synchronous and serialized.
- `auth_secret_ref` and `config_secret_ref` name a connector's two secret store entries.

Behaviour:

- Install validates the source and refuses a connector that already has a live install. It copies the
  package to `<packages>/<id>/<version>/` and records the install as `installed`. It then rechecks the
  copy against the recorded hash and manifest and moves to `validated`. Nothing is recorded or copied
  when the manifest is invalid. Reinstalling after removal reuses the removed record.
- Configuration merges into the stored values; `null` clears a value, and an omitted secret keeps its
  stored value. Defaults fill unset fields. Non-secret values go to `ConnectorInstall.config`. Secret
  values go to one secret store entry and are registered for redaction. Errors name keys, never values.
  Enabled tools must be declared in the manifest; install enables none.
- Removal first disables a running connector. It then deletes the `auth` and `config` secret entries,
  records `removed` and revokes every grant in the connector's namespace in one transaction, and deletes
  the package files. Each transition and each revoked grant is audited, with refs only.

Dependencies: protocol/core/util only. `serde`/`serde_json` for manifests, and `serde_path_to_error`
(already locked through `axum`) to locate the first shape error. `sha2`/`hex` hash package files; `url`
checks Streamable HTTP endpoints. `tempfile` is a test dependency.

Invariants: INV-04 installing creates no grant and enables no tool, and removal revokes grants; INV-05
manifests carry no credentials, secret configuration stays out of records and errors, and the stored
values are registered for redaction; INV-13 connectors are data to this crate, never code it links.

Validation: `cargo test -p openchums-connector-host` covers the validator and package scanning.
`crates/testkit/tests/connector_host.rs` runs the lifecycle against the real store, an encrypted secret
vault and the filesystem. `cargo xtask check` runs the full offline gate.
