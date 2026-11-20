# ntfy notification connector

Send a short alert reference to an authenticated [ntfy](https://docs.ntfy.sh/publish/) topic.
The standard MCP stdio tool `notify.send` takes an alert ID and kind. OpenChums keeps the alert,
approval payload and decision in its own store. The channel sends only a generic title and the
alert ID.

## Configure

Build `openchums-connector-ntfy` and put it on the daemon's connector path. Install
`package/` as a connector and configure `ntfy_url` with the ntfy server's HTTPS root,
`ntfy_topic` with a private topic and `ntfy_token` as its access token. Use the connector
configuration secret field for the token. Enable `ntfy.notify.send` and the connector.

Set `notification = "ntfy"` in the `[connectors]` section of the daemon's `config.toml`.
Use a paired client to review and answer approval requests.

## Validate

`cargo test -p openchums-connector-ntfy` checks the HTTP contract and failure behavior against
a loopback server. The daemon tests verify that a failed delivery leaves the alert available
to clients. See [ADR-0066](../../docs/adr/0066-ntfy-notifications.md).
