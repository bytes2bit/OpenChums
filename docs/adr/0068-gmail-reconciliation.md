# ADR-0068: Gmail fallback and send reconciliation

- Status: Accepted as S-125 fallback. D-26 remains open.
- Date: 2026-11-20
- Decision IDs: SPEC §10.6, §11.4, INV-03, INV-05, INV-08, D-26 · Step: S-125

## Decision

Use the Gmail API and assume a personal Gmail account for the recorded-response fallback.
Configure a Gmail OAuth access token with the read-only and compose scopes as a connector secret.
The connector can read mail, create a single-recipient plain-text draft and send it by returned
ID. The ID binds the current draft MIME to the approval. Send refuses a change to that content
or recipient and submits the approved MIME snapshot with the existing draft ID.
[Gmail draft API guide](https://developers.google.com/workspace/gmail/api/guides/drafts)

Convert the runtime action key into a deterministic RFC Message-ID (the idempotency header).
The connector searches Sent with Gmail's `rfc822msgid:` operator and then confirms the exact
Message-ID and SENT label on the one returned message. An empty or inconclusive response leaves
the action in doubt because search indexing can lag or the provider can change the header.
[Gmail messages API](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list)

The host calls a manifest-declared write's corresponding standard MCP `reconcile.<tool>` tool
with its original `idempotencyKey`. The reconciliation tool is reserved for the runtime.
An external write with `openchums/outcomeUnknown: true` in standard result `_meta` is handled
like a transport loss. The connector reports uncertain outcomes this way if Gmail may have
performed the write. The host sends only the original key when asking for reconciliation.

## Consequences

No uncertain write is retried blindly. D-26 still requires the owner's provider and account
choice. Provider behavior is tested offline against saved synthetic responses. Live confirmation
of provider search consistency and Message-ID retention is separate.
