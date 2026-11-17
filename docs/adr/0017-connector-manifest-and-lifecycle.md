# ADR-0017: Connector manifest format and install lifecycle

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §11.3, §11.6 · Step: S-054a, S-054

## Context

SPEC §11.3 lists what `connector.json` must say but not its field names, and §11.6 names the lifecycle
states but not which moves are allowed or what each one does. S-054 has to reject invalid manifests with
precise errors and enforce the lifecycle. Third-party authors write manifests in any language, so the
format needs a published schema. Configuration, credentials and grants all hang off an install, and
removing one must not leave any of them usable.

## Decision

1. **Format.** The manifest is camelCase JSON, `manifestVersion: 1`, defined by `ConnectorManifest` in
   `openchums-protocol` and published in `docs/generated/` as a supporting schema. Fields:
   - Identity: `id` (the tool namespace), `name`, `publisher`, `version` (Semantic Versioning 2.0.0),
     `runtime` (comma-separated comparators such as `>=0.1.0, <0.2.0`), optional `description`.
   - `roles`: `capability`, `event-source`, `notification`, `device`, `workflow-bundle`.
   - `launch`: `{transport: "stdio", command, args}` or `{transport: "streamable_http", url}`.
   - `tools[]`: `name` (the MCP name; the runtime lists it as `<id>.<name>`), `effect`, `outputTrust`,
     `destinationParams`, `idempotencyKey`, `reconcile`.
   - `events[]` with `type` and `dedupeKey` (`externalId` or a `payload.` path, as for triggers), and
     `pollTool` for an event source that is polled instead of emitting.
   - `auth`: `method` (`none`, `api_key`, `oauth2`) and `scopes`.
   - `config[]`: `key`, `label`, `type` (`string`, `string_list`, `integer`, `boolean`, `secret`),
     `required`, `description`, `default`.
   - `skills[]` (`name`, `path`), `templates[]`, `setup`, `failureBehavior`, `limitations`.

   Unknown fields and explicit `null`s are rejected. The manifest never carries credentials or
   environment variables (INV-05).
2. **Validation reports locations.** The connector host checks, in order: JSON syntax (line and column;
   malformed Unicode is rejected, D-37); `manifestVersion` (any other value is the only error reported,
   because later versions may change other fields); the shape (the first error, with a JSON Pointer);
   then every rule below, each with a JSON Pointer. A manifest is accepted only when all pass.
   - `id` is not `chum`, which is reserved for runtime tools.
   - Roles are non-empty and unique.
   - A workflow-bundle-only package has no `launch`, and every other package has one, with exactly the
     fields of its transport. A `stdio` command is either a program name without `/` or a `./` path to
     an executable file inside the package. A URL is `http` or `https` and has no embedded credentials.
   - Tool names are unique, and tools need a role that serves tools. A notification connector declares
     `notify.send`. `reconcile` applies only to `external.*` effects.
   - An event source declares events, and events need that role. Event types are unique. `pollTool`
     names a declared `read` tool.
   - Scopes are unique and absent when `auth.method` is `none`.
   - Config keys are unique, and a default matches its type. Secrets have no default.
   - Skill names, skill paths and template paths are unique. Each path is package-relative and
     normalized. A skill path is a directory containing `SKILL.md`, and a template is a file.
   - `runtime` admits this runtime's version. A pre-release runtime is admitted only by a comparator
     naming a pre-release of the same version, as in Cargo and npm.
3. **Packages.** A package is a directory with `connector.json` at its root. It holds only regular files
   and directories, with no symlinks. It is copied to `$OPENCHUMS_HOME/connectors/<id>/<version>/` and
   made read-only. The package hash is the SHA-256 of canonical JSON
   `{"v":1,"files":[{"path","sha256","executable"}]}`, sorted by path.
4. **Lifecycle.**

   | From | To |
   | --- | --- |
   | `installed` | `validated`, `removed` |
   | `validated` | `configured`, `removed` |
   | `configured` | `configured`, `enabled`, `removed` |
   | `enabled` | `degraded`, `disabled` |
   | `degraded` | `enabled`, `disabled` |
   | `disabled` | `configured`, `enabled`, `removed` |
   | `removed` | none |

   - Install validates the source package, copies it, and records the install as `installed`.
   - Validating rechecks the installed copy against its recorded hash and manifest, then moves to
     `validated`.
   - A running connector is disabled before it is reconfigured or removed.
   - Every transition is audited as `connector.<verb>`, with refs only.
   - Installing a connector that already has a live install is refused. Updates are S-057.
   - Reinstalling after removal reuses the removed record, because the connector name is unique.
   - The caller supplies the trust tier, which is recorded as given. S-057 enforces the tier rules.
5. **Configuration.**
   - Values are checked against the manifest's fields. Unknown keys and wrong types are refused, and
     error messages name keys, never values. Values merge into the stored configuration.
   - A required field must end up with a value, supplied now, by its default, or from before. `null`
     clears a value.
   - Non-secret values are stored in `ConnectorInstall.config`.
   - Secret values go only to the secret store, as one JSON object in `connector:<id>:config`. Removal
     can then delete them without reading the manifest. An omitted secret keeps its stored value.
   - Enabled tools must be declared in the manifest. Installing enables none (§4.4, §11.5).
6. **Removal**, in order:
   1. Delete the credentials: the `connector:<id>:auth` and `connector:<id>:config` entries.
   2. In one transaction, record `removed` and revoke every unrevoked grant in the connector's
      namespace, for every Chum. Each revocation is audited as `grant.revoke`.
   3. Delete the package files.

   A failure in step 1 leaves the connector disabled, and the removal can be retried. A failure in
   step 3 is reported, and a reinstall replaces the leftover files.

## Consequences

`ConnectorInstall` gains a required `config` object (§5). `GrantRepository` gains `revoke_namespace`.
Secret references may now contain `_`, because connector ids and config keys can.

Process start and stop on enable and disable arrive with supervision (S-055). Hash pinning, trust
tiers, updates and the escalation check arrive with S-057. Auth credentials are stored at
`connector:<id>:auth` when S-055 or M7 adds them, so removal already deletes them. Event ingestion
and polling are S-056.

Only the first shape error is reported, because deserialization stops there. Every rule error is
reported.

Revisit this if authors need several shape errors at once, or if MCP servers whose tool names are not
lowercase identifiers need a name mapping (S-055).
