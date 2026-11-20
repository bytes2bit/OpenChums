# Build a connector from the walkthrough

The template contains an ordinary `rmcp` stdio server and an OpenChums package with a manifest and
a bundled skill. The dev runner validates the package, launches the server, discovers its MCP tools
and runs the example with no daemon, account or external service.

## 1. Copy and name the project

From the checkout, copy `connectors/walkthrough` to `connectors/status-example`. Cargo already
includes that directory pattern. Change the package name in `Cargo.toml` and the manifest's
`launch.command` to `openchums-connector-status-example`. Set the manifest's `id` to
`status-example` and change `walkthrough.read` to `status-example.read` in both skill files.
Update the package display name and publisher as appropriate.

## 2. Build the read tool and bundle its skill

In `src/main.rs`, `list_tools` advertises `read` with its standard MCP input schema, and
`call_tool` returns `{"status":"ready"}` as structured content. Replace the response with your
own sample data to exercise a different status. Declare the tool as `read` in the manifest to
classify its effects. OpenChums prefixes the MCP name with the manifest ID when listing it to a Chum.

Put the instructions in `package/skills/summarize-status/SKILL.md`. The adjacent `skill.meta.json`
declares the fully qualified tool name in `neededTools`. The manifest's `skills` entry points at
the directory. The runner checks that the declared skill is bundled.

## 3. Add status change events

The template's `event-source` role declares `status.changed` and sets `pollTool` to `poll`.
That standard MCP read tool returns an event with a stable `externalId` and a cursor. On the next
request it takes that cursor and returns no new events. Reuse the external ID when redelivering an
occurrence. In a real runtime a user can configure an event trigger for that type.
See [ADR-0019](../../docs/adr/0019-connector-event-ingestion.md).

## 4. Exercise the package

Build and run from the checkout root. On Windows, append `.exe` to the executable path. If using a
custom Cargo target directory, use the executable from that directory.

```text
cargo build -p openchums-connector-status-example
cargo xtask connector-dev connectors/status-example/package target/debug/openchums-connector-status-example read '{}'
```

The report lists `read` and `poll`, the bundled `summarize-status` skill, a tool result with status
`ready`, a first poll containing `sample-1`, and an empty second poll after cursor reuse. To run
the original template, use `walkthrough` in the package path and `openchums-connector-walkthrough`
in both commands.

The final optional argument is a JSON object of synthetic configuration values keyed by the
manifest config field names. The runner launches the supplied binary with a cleared environment
and a temporary working directory. It supports local testing of trusted stdio connector code.
