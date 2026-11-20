# Gmail connector

S-125 uses a personal Gmail account as the fallback pending the owner's D-26 provider and
account choice. Contract tests use saved synthetic Gmail API responses. Live compatibility and
provider retention of the Message-ID have yet to be verified with the owner's account.

Build `openchums-connector-mail`, put it on the daemon's connector path and install `package/`.
Set `gmail_token` in the connector's secret configuration to a Gmail OAuth access token with
`gmail.readonly` and `gmail.compose` scopes. Enable the connector and the individual tools you
need. Replace the token through connector configuration when it expires.

- `mail.new` lists recent unread Inbox messages. `mail.read` reads a message's headers and
  available plain text. HTML-only messages return their provider snippet.
- `mail.draft.create` creates a draft for one bare email address and a plain-text body.
  When sending, pass that tool's returned `draftId` together with the same `to`.
- `mail.send` checks the draft's fingerprint and its actual recipient before posting the
  approved snapshot. The runtime records uncertain outcomes and consults the Sent mailbox.

`cargo test -p openchums-connector-mail` exercises the draft, lost-response and reconciliation
contract. See [ADR-0068](../../docs/adr/0068-gmail-reconciliation.md).
