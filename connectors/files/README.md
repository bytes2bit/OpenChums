# connectors/files

Purpose: the builtin Files connector (SPEC §10.1,
[ADR-0021](../../docs/adr/0021-files-connector-and-staging.md)). It is an ordinary MCP server on the official
Rust SDK (`rmcp`), with no OpenChums runtime code (INV-13). It reads, lists and stages files from the
folders the user granted, and writes new or replacement files there.

Public API:

- Binary `openchums-connector-files` serves MCP over stdio. Its configuration arrives in the launch
  environment: `FOLDERS`, a JSON list of absolute folder paths (the manifest's required `folders` field).
- Package `package/connector.json` is the manifest the runtime installs, with the launch command
  `openchums-connector-files` resolved through `PATH`. Generate its metadata with
  `cargo run -p openchums-connector-files --example manifest`. The example emits pretty-printed
  JSON and its test compares the parsed metadata with the shipped manifest, whose bytes determine
  the package hash.

  Its tools:

  | Tool | Effect | Output | Does |
  | --- | --- | --- | --- |
  | `files.list` | `read` | untrusted | Directory entries, sorted, at most 1,000 |
  | `files.read` | `read` | untrusted | A UTF-8 text file of at most 1 MiB |
  | `files.stage` | `read` | untrusted | A file of at most 16 MiB as an embedded resource blob; the gateway stores it as a Chum artifact |
  | `files.create` | `external.reversible` | trusted (status) | A new file, created exclusively; never replaces one (repeating the same content reports `unchanged`) |
  | `files.overwrite` | `external.irreversible` | trusted (status) | Replaces an existing regular file atomically, keeping its permissions |

  Writes take exactly one of `content` (UTF-8) or `contentBase64`, at most 16 MiB. Every tool names `path`
  as its destination parameter.
- Library `openchums_connector_files::{Files, serve_stdio, write_content, media_type}` for tests and reuse.

Behaviour: paths must be absolute with no `.` or `..` parts and, after symlinks are resolved, lie inside a
granted folder. A new file's folder must exist. `create` writes a temporary file beside the target, then
hard-links it into place, which fails if anything exists there. `overwrite` refuses a missing file, a
symlink or a directory, then renames a temporary file over the target. Errors are tool error results that
never echo file content.

Dependencies: `rmcp` (official SDK), `tokio`, `serde_json`, `base64`. Authoring uses the optional
`openchums-connector-sdk` through a development dependency. Tests also use `openchums-protocol`
and `tempfile`.

Invariants/scenarios: INV-13 (an ordinary MCP server; no runtime file knows it), §10.1 (overwrite is
irreversible, a new-file write reversible), INV-05 (no credentials; only granted folders), §10.5 (read output
is untrusted).

Validation: `cargo test -p openchums-connector-files` runs the filesystem behaviour, manifest
generation and classification, and the binary over real MCP stdio. `crates/testkit/tests/files_connector.rs` validates the
package with the connector host's validator and checks the gateway's classification of its tools.
