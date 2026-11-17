# ADR-0016: Session taint tracking

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §10.5 · Step: S-053a, S-053

## Context

SPEC §10.5 says a session becomes tainted when content from an untrusted origin enters its context, and it
states what taint does: grants apply only if they set `allow_tainted`, the approval card shows the flag, and
memory proposed from the session is labelled `external_claim` at most. Those effects already exist in `core`
(S-017 to S-019). The spec does not say which tool outputs are untrusted, when taint is recorded, whether
it can be cleared, or how it crosses sessions. Artifacts are the main channel between sessions, and §10.5
relies on task isolation ("the session that reads the inbox is not the session that sends the report").
An artifact written by the inbox session and read by the report session would bypass that isolation.

## Decision

1. **Untrusted by default.** A connector tool's output is untrusted unless its descriptor declares
   `outputTrust: "trusted"`. That declaration is for tools that return only connector-authored status
   (ids, "sent"), never third-party content. Undeclared tools, including every tool from an unmanifested
   server, are untrusted. Runtime `chum.*` tools are trusted because the runtime writes their output.
   `chum.artifact.get` taints the session itself when it returns a tainted artifact's content.
2. **Recorded before delivery.** The gateway durably marks the session tainted before untrusted content
   reaches it. This happens where a tool result is handed to the session, including a result that arrives
   after an approval while the call is still waiting. Connector error text counts as content. If the mark
   cannot be recorded, the content is withheld and the call fails. A result that is never delivered, because
   no call is waiting for it, taints nothing.
3. **Sticky.** Taint lasts for the session's life. The store's `mark_tainted` is atomic, and `update` never
   clears the flag, so a writer holding an older copy of the session cannot undo a concurrent mark. The first
   mark of each session is audited as `session.taint`, with refs only.
4. **Artifacts carry taint.** `ArtifactProvenance.tainted` is required. It is set when a tainted session
   stores an artifact, including outbox payloads. Reading a tainted artifact's content taints the reader.
   Content-addressed deduplication keeps the first writer's provenance: identical bytes first stored by an
   untainted writer were produced from trusted context.
5. **Applied by later steps.** These rules apply when the steps that create the paths land:
   - A session created to handle untrusted input, such as an event payload carrying an inbound mail, starts
     tainted (S-056, S-061, S-062).
   - A successor session after rotation inherits its predecessor's taint, because a tainted session wrote
     the handoff note (S-062).
   - An untrusted payload stored as an artifact on ingestion is tainted (S-056).
   - A script's output artifact is tainted if any of its inputs is (M5).
6. **Memory reads do not taint.** Memory carries its epistemic label into context (INV-11). A tainted
   session's observations and user statements are capped at `external_claim` (§8.2), so retrieval relies on
   the labels.
7. **Declaring trust is classification, not authority.** Output trust comes from the manifest of a builtin
   or pinned connector, like effect classes do, and it creates no grant (INV-04). An update that declares a
   tool's output trusted needs a visible user decision (S-057), as raising an effect class does.

## Consequences

When the rules err, they over-taint. That costs the user an approval prompt, never an unapproved effect.
A session that reads mail or web pages cannot use grants unless a grant sets `allow_tainted`. Connectors
should declare `trusted` output on status-only tools, or their write results will taint the sessions that
use them.

Shapes change: `ArtifactProvenance` gains the required `tainted` field. `ToolDescriptor` gains an optional
`outputTrust`, which belongs to a tool's identity in a capability surface, so changing it needs a new
capability version. It is never listed to the model. SPEC §5, §10.5, §11.3 and §11.5 are updated in the
same commit.

Revisit this if over-tainting makes grants useless in practice, for example with a finer per-result trust
signal from connectors.
