# ADR-0021: Files connector and staging files into a Chum's storage

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-12, §7.4, §10.1, §10.5, INV-01, INV-13 · Step: S-059a, S-059

## Context

S-059 builds the Files connector. It reads from user-granted folders (`read`), stages files into the
workspace, and writes out (`external.*`). An overwrite must be classified `external.irreversible`, and a
new-file write `external.reversible` (§10.1).

The manifest classifies whole tools, not individual calls, so one `write` tool cannot be both. A
connector is an ordinary MCP server outside the runtime. It does not know which Chum is calling, and
giving it write access to Chum workspaces would let one Chum's call reach another Chum's files (INV-16).
§7.4 already says large artifacts are referenced, never inlined, and tool outputs carry a retrieval handle.

## Decision

1. **Two write tools whose classes hold by construction.**
   - `files.create` is `external.reversible`. It writes a new file, and the connector creates it
     exclusively (`O_EXCL`). It never replaces an existing file, so the reversible class cannot be used to
     overwrite. Undoing it is deleting the new file.
   - `files.overwrite` is `external.irreversible`. It replaces an existing regular file atomically, by
     writing a temporary file and renaming it. It refuses a missing file, which must go through `create`.
   - Both name `path` as their destination parameter, so an overwrite grant needs that exact path
     (§10.3). Both declare trusted output, because they return only status.
2. **Read tools.**
   - `files.list` lists a directory, and `files.read` returns a UTF-8 text file of at most 1 MiB.
   - `files.stage` returns any file of at most 16 MiB as a standard MCP embedded resource: `uri`
     `file://…`, `mimeType`, base64 `blob`.
   - All three are `read`, and their output is untrusted, because the files may be authored by others
     (§10.5).
3. **Granted folders.**
   - The connector's required configuration `folders` lists the user-granted folders.
   - Every path must be absolute. After symlinks are resolved, it must lie inside one of the folders.
   - A new file's parent must exist. Names `.` and `..` are refused, and so is a symlink at the target.
4. **Staging is a runtime feature, not a Files feature.**
   - When any connector result reaches a session, the gateway stores each embedded resource `blob` as an
     artifact of the session's Chum. It replaces the block with a text reference to the artifact hash and
     lists the artifacts in `structuredContent.staged`.
   - The artifact is tainted when the output is untrusted or the session already is (ADR-0016). Its
     provenance carries the session's task.
   - A blob that cannot be stored withholds the whole result, as a failed taint mark does.
   - The session reads the staged file with `chum.artifact.get`, which carries the taint over.
   - This staging puts files in the Chum's private storage. It needs no connector-specific runtime code
     (INV-13), and no connector writes into a workspace.
5. **Writing content out.** The write tools take `content` (UTF-8) or `contentBase64`, at most 16 MiB.
   The payload hash covers that content, so an approval binds to the exact bytes (INV-03). Writing out an
   artifact by reference, without the model carrying its bytes, is left for M5 (skills and scripts).
6. **Packaging.**
   - The crate is `connectors/files`, binary `openchums-connector-files`. It depends only on the official
     SDK and the standard library.
   - Its package directory `connectors/files/package/` holds `connector.json`, which launches the binary
     by bare name. The daemon installs it as `builtin` and passes its own executable directory in `PATH`
     (S-060).

## Consequences

The user can grant broad reversible creation (for example, new reports in one folder) while every
overwrite needs approval or an exact-path grant. Staged files never enter the context packet by
themselves.

Writing content through tool arguments costs context for large files. Base64 content is about a third
larger. Reference-based write-out is planned for M5.

`files.overwrite` cannot be reconciled after an unknown outcome, so it is not declared `reconcile`. An
`in_doubt` overwrite is resolved by the user (INV-08).
