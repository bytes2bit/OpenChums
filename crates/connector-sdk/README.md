# Connector SDK

Optional authoring helpers for `connector.json` (SPEC §11.3, §11.4, §11.7). The manifest describes
the package's roles, tools, policy, event delivery and launch configuration. Serve tools and resources
using an official MCP SDK such as `rmcp`.

## Public API

- `define_connector` sets the format version and creates a typed manifest from identity, runtime
  compatibility and roles. Fill in the remaining fields using the re-exported manifest types.
- `generate_manifest` serializes and validates the definition, returning formatted JSON for
  `connector.json`. See the [Files manifest example](../../connectors/files/examples/manifest.rs).
- `validate_manifest` accepts authored or generated JSON and returns a typed manifest or issues
  with JSON Pointers. It checks JSON and shape first, then collects cross-field issues.
- `validate_manifest_for_package` adds checks for the target runtime version and package files such
  as bundled skills, templates and a relative stdio command. The caller supplies a file lookup.
  The connector host uses its scanned package index when installing.

## Dependencies

`openchums-protocol` for manifest types and shared validation rules, and `serde_json` for generation.

See the [connector walkthrough](../../connectors/walkthrough/README.md) to build and exercise a stdio connector.

## Invariants and validation

INV-13. A connector can use the SDK during development while its server uses standard MCP. Run
`cargo test -p openchums-connector-sdk` for generation and validation, or `cargo xtask check`
to include the Files generator, Files over stdio, and the ordinary MCP compatibility test in
`crates/testkit/tests/connector_mcp.rs`.
