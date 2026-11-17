# ADR-0023: Session lifecycle, rotation and the handoff note

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: §7.1, §7.2, §10.5, INV-07, INV-09 · Step: S-062a, S-062

## Context

§7.2 says that when a session reaches its limit, the runtime asks it for a structured handoff note, stores
the note, closes the session and starts a fresh one. It does not say:

- how the note is requested from the engine;
- what happens when no usable note comes back;
- where the note is stored;
- which session states may follow which;
- what a session's limit is;
- what happens to task ownership, the foreground pointer and taint;
- how a failure part-way through is handled.

The engine protocol has no handoff message. Full context assembly is S-090 (M4).

## Decision

1. **States.**
   - The allowed moves are `active → parked`, `parked → active`, `active → closed`, `parked → closed` and
     `closed → archived`. Nothing leaves `archived`.
   - Closing stamps `closedAt`.
   - Closing a session releases the task it owns (INV-09) and clears the foreground pointer if it pointed
     there.
   - Parking keeps the record and stops the engine session. Resuming starts a fresh engine session from
     the store.
2. **The store is the truth (INV-07).**
   - An `active` session whose engine session is missing in this process is rebuilt on demand from its
     record, its task and its predecessor's handoff note. This covers a restart, a failed start and a turn
     that broke the engine.
   - Creating a session starts its engine session first and stores the record and the task owner in one
     transaction afterwards. A failed start therefore stores nothing.
3. **Limits.**
   - A session rotates after a turn once its turn count reaches the continuation limit, or once the
     engine reports input tokens at or above the token limit.
   - The defaults are the existing `DEFAULT_CONTINUATION_LIMITS`: 40 turns and 60,000 tokens.
4. **Handoff note.**
   - The runtime asks for the note with an ordinary turn (`HANDOFF_REQUEST`). It reads the first JSON
     object in the reply, with `goal`, `state`, `decisions` and `openQuestions`, and bounds every field.
   - If the turn fails or gives no usable note, the runtime writes a note itself from the task record.
     Rotation never depends on the model's cooperation.
   - The note is stored on the closed session (`handoff`). The successor names that session in
     `previousSessionId`.
5. **Rotation order.**
   1. Get the note.
   2. Start the successor's engine session from a new context packet carrying the note.
   3. In one transaction: close the old session with its note; store the successor; move task ownership
      (`hand_off_owner`) and the foreground pointer.
   4. Stop the old engine session.

   If anything fails before the transaction commits, the old session is untouched and keeps running.
6. **Taint.**
   - A session for a task whose input is marked untrusted starts tainted.
   - A successor inherits its predecessor's taint. The predecessor is re-read inside the switching
     transaction, so taint added while the note was being written is not lost.
7. **Start-up context until S-090.**
   - The stable prefix holds the versioned session instructions and the Chum's identity and
     responsibilities.
   - The changing suffix holds the task brief and the handoff note, and is sent ahead of the session's
     first turn.
   - Policy summary, skills, memories and dialogue join with S-090.
   - Sessions start on the configured base model at medium effort. Routing per turn comes with S-084.
8. **Environment.** A `SessionHost` port gives each session its own workspace
   (`chums/<chum>/workspace/<session>`) and gateway endpoint, and revokes the token when the engine session
   stops. The daemon composes the session manager only when an engine is configured. The production binary
   has none until M3.
9. **Code placement (S-062a).** The turn runner moves from `engine` into `core`, so `services` can run turns
   over the `EngineSession` port without depending on another subsystem crate.

## Consequences

A rotation costs one extra turn for the note. The successor's first request is cold for its changing suffix
(§7.6).

A conversation's recent dialogue is not carried over until S-090. Until then, only the handoff note
connects a rotated conversation.
