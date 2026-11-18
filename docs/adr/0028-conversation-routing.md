# ADR-0028: Conversation routing, parked lessons and answers to waiting tasks

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: §7.3, INV-15 · Step: S-072a, S-072

## Context
§7.3 says user messages go straight to the Chum's foreground session, status questions are answered from the
store, a topic change during learning parks the learning session and "let's continue the report lesson" resumes
it, and intent is classified by rules first, with a bounded base-model call only when rules cannot decide. §6.1
lets a task wait for input, and ADR-0024 left its resumption to the Client API. Not settled: what the rules
are, which session receives a message when none is in the foreground, how a lesson is named, how an answer
reaches a waiting task, and how a session's turns are ordered when messages arrive while one runs.

## Decision
- **Rules only, for now.** `core::classify_message` is plain code. A *status question* is a short message equal
  (after case, punctuation, apostrophes, leading fillers such as "hey" and trailing "right now") to one of a
  fixed list ("what are you working on", "status", "are you busy", …). A *pause* is "stop/pause/park/end the
  lesson [for now]" or "let's take a break". A *resume* starts with "continue", "resume", "back to" and similar
  and mentions a lesson ("lesson", "learning", "teaching", "training"); its other words are the topic. A *topic
  change* opens with an announced change of subject ("by the way", "btw", "unrelated", "quick question",
  "anyway", …); an opener followed by a status question, pause or resume is that request instead. Everything
  else is *ordinary*. The bounded base-model classification §7.3 allows is **not used yet**: a message the
  rules cannot place stays with the foreground session, so no message costs a routing call. It can be added
  with learning entry (S-110) without changing this contract.
- **Routing.** `conversation.send {chumId, text, taskId?}` stores the user message (with the client's id) and
  answers with its `route`:
  - `answered`: status questions, pauses and resume requests that name no single parked lesson get a Chum reply
    written by the runtime from the store (`status_answer`, lesson lists). No model call (INV-15).
  - `parked`: a topic change or pause while a learning session is in the foreground parks it, makes the
    Chum's conversation session the foreground and stores the message there, in one transaction.
  - `resumed`: a resume request whose topic words match exactly one parked lesson best (its messages and
    handoff goal; plural forms match) resumes that same session into the foreground, parking a learning
    session it replaces. No match or a tie is answered with the choices, never guessed.
    `conversation.resume {chumId, sessionId}` does the same for a named session.
  - `task`: with `taskId`, the task must be `waiting_input` and own a session; the answer is stored in that
    session and the task moves to `running` in one transaction, and the coordinator continues it.
  - `session`: everything else goes to the foreground session, or to the Chum's newest active conversation
    session (created if none) made the foreground.
- **Records first.** A conversation session is created as a record; its engine session starts with its first
  turn. Parking stops the engine session; resuming starts none until the next turn, which rebuilds it from the
  store (INV-07). Parks and resumes are audited with the client as actor.
- **Delivery.** A session runs one turn at a time. Its unanswered messages are the user messages after its last
  message from anyone else (`pending_user_messages`); a turn receives them together, and its reply is stored
  after them (`chum`), or a `system` note when the turn is silent, fails or is interrupted, so a message is
  delivered once. Messages that arrive during a turn are delivered by the next turn of the same loop. After a
  restart, messages a dead turn never answered are delivered with the next message, not proactively at boot.
  A task's answers follow the same rule in the coordinator (S-072a), which also stores the question of a turn
  that leaves its task `waiting_input`. Without an engine, messages are kept and the result carries
  `blocked: model_unavailable`.
- **History.** `conversation.history {chumId, afterSeq?, limit?}` returns the Chum's messages across all its
  sessions in sequence order (at most 500) and the foreground session: one conversation any client resumes.

## Consequences
- Entering learning (explicit or offered, D-15) is S-110; until then learning sessions are created by the
  runtime only. Tests create them through the session manager.
- A message sent while a turn runs and whose reply was stored just before a crash is not re-delivered after the
  restart; it stays in history. Proactive redelivery at boot can be added if it matters in practice.
- `SPEC.md` §7.3 records these defaults.
