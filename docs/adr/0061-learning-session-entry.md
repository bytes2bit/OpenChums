# ADR-0061: Learning session entry and consent

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: D-15, §7.3, §9.3, INV-07, INV-15, INV-18 · Step: S-110

## Context

The Client API already supports parking and resuming learning sessions (ADR-0028). D-15 distinguishes a
direct request to learn from a message that looks like teaching and needs the user's consent.

## Decision

- Explicit learning phrases start a `learning` session through `conversation.send` with route `session`.
  The runtime creates the record, moves the foreground, stores the user's message and audits the start in
  one transaction. Starting a new lesson parks the lesson currently in the foreground. The engine starts
  on first delivery with learning-specific instructions and the normal session isolation.
- During conversation delivery, an ordinary message of at most 2,000 bytes with a teaching cue such as
  “here's how” or “our workflow is” qualifies for fallback if it is the only unanswered message in the turn.
  The runtime uses one disposable base-model sample with only that message, no gateway, no workers and no
  continuation. The bridge caps the sample at 10 seconds and 64 bytes of visible text. The route and any
  reported usage are attributed to the conversation under `ambiguous_classification` and `routing`.
  Exactly `OFFER` on successful completion can trigger an offer. Other outcomes go through ordinary delivery.
  Engine capability revision 2 advertises gateway-free sessions. Revision 1 engines continue with ordinary
  delivery for inferred teaching. The bridge frame version stays at 1.
- The runtime writes “Should I learn this as a routine?” as a system message if the source remains the
  latest message in the foreground conversation. The store transaction guards that check and append.
  A model-authored Chum message cannot open an offer. Only a standalone affirmative response to the current
  offer starts the lesson. A standalone decline gets a runtime acknowledgement. A different message
  supersedes the offer. When entering from an offer, an opening context note retains the original words
  so a rebuilt session and the lesson's title refer to the same routine.

## Consequences

Offers survive a daemon restart in the conversation history. Deterministic rules handle explicit entry,
status and ordinary work requests without a routing sample. Teaching cues are intentionally limited to
recognized English phrases. Draft creation and publication follow in later M6 steps.
