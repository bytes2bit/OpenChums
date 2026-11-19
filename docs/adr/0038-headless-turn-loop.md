# ADR-0038 — The bridge's headless turn loop

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-04, D-38, E1, E4, E5, INV-01, INV-05, SC-27, SC-31

The bridge runs each turn as the pinned sampling loop does. It streams one Responses request, runs the function calls the response ends with, appends their outputs and samples again until the model answers without a call. A turn sends at most 32 requests. The request is streamed and not stored with the provider (`store: false`), asks for encrypted reasoning and names the model and effort explicitly. It has no service-tier field and sends no unverified cache control.

The model's only functions are the session gateway's tools. At `start` the bridge opens one MCP client to the gateway with the session token and lists its tools. A tool's function name replaces each dot with `__`. A name outside the Responses function grammar, or two tools with the same function name, refuses the session. A call to an unknown function or with arguments that are not a JSON object reaches nothing; the model receives a short refusal as the call's output. Gateway calls time out after 120 seconds.

Within a bridge session, history holds the developer prefix, user inputs, completed reasoning, assistant messages, function calls and their outputs. Replayed items lose their provider IDs and status, which an unstored request cannot resolve. Turn ends name no provider continuation; the runtime rebuilds a session from its own records (E5).

`send` starts at most one turn per session; a second is a conflict. Its events and terminal turn end carry its request ID. `interrupt` aborts the turn, which drops the stream and any gateway call in flight, and reports the turn as interrupted; interrupting a finished turn is acknowledged. `close` aborts and forgets the session.

Each completed response reports usage once, with only the counters the provider sent. Failures carry a class and never provider prose. A usage limit carries its reset time converted from provider seconds to the runtime's milliseconds; a relative Retry-After becomes an absolute time.

## Consequences

The signed-out binary still refuses `start`; sign-in reaches the bridge at S-084. A gateway call interrupted in flight may already have taken effect, which the gateway's action records and reconciliation cover (INV-08). Engine-side approvals arrive with sandboxed workers at S-083. Whether the subscription path accepts replayed reasoning without IDs, and which usage counters it reports, are verified live at S-085.

## Revision: whole tool results (S-102a, 2026-11-19)

An MCP result may carry content blocks, a structured result, or both. The bridge used to forward only the structured result when one existed. So `chum.artifact.get`, which returns the artifact's text as content and its metadata as the structured result, gave the model the metadata without the text. The model now receives both parts. Text alone or a structured result alone passes unchanged. When both are present, the output is `{"content": <text>, "structuredContent": <value>}`, unless the text is only the structured value's own JSON. The gateway still applies its size limit, taint record and redaction before the result leaves it, and an error result still fails the call.

## Revision: text said before a tool call (S-102l, 2026-11-19)

The bridge sent a `message` event only for the turn's last sample, the one without tool calls. Text the model wrote in a sample that also called a tool streamed as `text_delta`, but no stored turn result ever held it. In the S-105b live run on `9762ae0`, the task wrote the report and the pallets anomaly, then called `files.create` in the same sample, and finished with "The report and anomaly are shown above." That last sentence was all the user's history got. The bridge now collects each sample's trimmed text across the turn and sends one `message` at the end, joining the parts with a blank line. A turn still has at most one `message`, so the event contract is unchanged.
