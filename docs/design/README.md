# Client design direction (proposal)

Status: **proposal, not decided.** Input for S-133 (visual identity, D-31) and S-134 (rich clients).
Nothing here changes the spec, the Client API or any stored shape. The screens are generated concept images with
synthetic data. They show intent and hierarchy, not exact pixels. The API gaps at the end are candidates for
S-134's planning.

The images were generated in three audited rounds (2026-11-19). The prompts for the chosen images are in
[prompts/](prompts/): each image used its own prompt followed by [prompts/style.txt](prompts/style.txt), except the
Chum builder, which used a style reference image instead.

## Who it is for

The reference user (SPEC §14) is a non-technical person who opens the app a few times a day to answer what the
Chums need, then closes it. Technical detail (models, tokens, cache, hashes, health checks) exists for the owner,
but stays out of the default view.

## Principles

1. **Lead with what needs the user.** Approvals and questions from every Chum come first, grouped by task.
2. **Show exactly what will happen.** A review shows the real content (the email as an email, the file as a
   file), the account, the destination and whether it can be undone. The approval covers that content (INV-03).
3. **Honest status.** Every status word, mood and count comes from runtime state (§12.3, INV-14). The UI never
   says "done" while a task waits.
4. **Plain language first, detail on request.** Hashes, effect classes and model routes are under
   "Technical details" or behind a Settings switch, never removed.
5. **Expectations read as expectations.** "I expect it around 10:00" for a forecast, "arrived" only for an
   observation (INV-11).

## Screens

| Screen | File | Built from |
| --- | --- | --- |
| Today (light) | [today-light.webp](today-light.webp) | `action.list` and `alert.list` across Chums, `activity.list`, `task.list`, outcome notes in history |
| Today (dark) | [today-dark.webp](today-dark.webp) | same |
| Chat after one approval | [chat.webp](chat.webp) | `conversation.history`, `events.subscribe`, `action.list` for the pinned tray |
| Review sheet | [review.webp](review.webp) | `action.get` (`ActionCard`), `action.approve` with the shown `payloadHash`, `action.deny` |
| Phone | [phone.webp](phone.webp) | same methods; the recipient address stays visible on small screens |
| Chum builder | [chum-builder.webp](chum-builder.webp) | `Chum.appearance` (client-owned JSON) |

### Today

The home screen. "Needs you" lists pending actions grouped by task (one card per task with numbered steps and one
"Review" button that walks through them) and questions from tasks in `waiting_input`. "While you were away" lists
finished work and alerts since the client last looked. "Coming up" lists expected arrivals and due dates, worded
as expectations.

### Chat

One conversation per Chum. Pending approvals sit in a tray pinned above the input, so they never scroll away. An
approval leaves a system line in the stream. The result card leads with any anomaly, then the figures, the checks
and the output files.

### Review sheet

One action at a time, "Step n of m". It shows the Chum and task, a plain sentence about the effect ("Nothing is
sent. You can delete it."), any warning, the rendered content with From/To/Subject or destination, the expiry
and "Technical details" (tool, effect class, payload hash, taint flag). Buttons: "Ask for changes" (focuses chat),
"Decline" (`action.deny`), the primary verb ("Create draft"). Closing leaves the action pending.

## Visual system

- Warm off-white background `#FBF9F6`, white cards, hairline borders `#ECE7E0`, near-black text `#1D1B20`,
  secondary text `#6F6A72`, 12px radius, almost no shadow.
- One action color, indigo `#3D3A9E`, for primary buttons and the selected navigation item only.
- Status is an icon plus words: hand raised (needs you), amber triangle (warning), spinner (working), grey check
  (done). Never a colored dot alone.
- Chum identity colors appear only on the characters, so they never collide with status colors.
- Rounded medium-bold headings, neutral body text, tabular figures.
- Dark theme: background `#17161A`, cards `#211F25`, borders `#2E2B33`, text `#F2EFEA`, primary `#6E6BEA`.
- No gradients, decorative scenery or sparkles.

## Chums

Generated from parts, drawn by the client as SVG. Identity is stable: body shape, color and prop, stored in
`appearance` (for example `{ "body": "triangle", "color": "orange", "prop": "clipboard", "seed": 7 }`). Mood is
derived, never stored: face, pose and motion marks follow the headline (all quiet, working, learning, has a
question, needs your OK, stuck, paused). Motion marks appear only on states that are active or need the user.
Avatars are the body shape with the face only. Each body needs the same anchor points (face, arms, legs, prop)
so poses animate consistently.

## Technical details view

A Settings switch, off by default, adds: the model route under each Chum message (`Luna · medium`), the payload
hash and effect class on cards, a health panel from `runtime.health`, and usage from `runtime.usage`. With it
off, the only system status is one line ("All systems fine", or "1 thing to check" linking to Settings).

## Known flaws in the images

- The chat screen puts chevrons on navigation items; navigation needs none.
- The review sheet's dimmed background is not the same Today screen, and its selected navigation item is a solid
  block rather than the light tint.
- The phone and desktop email bodies differ; one draft has one body.
- The Chum builder still lists the face as an identity part and gives Money Chum a frown; the face belongs to mood
  (see Chums above).

## Client API gaps found while designing

| Gap | Screen | Today | Candidate |
| --- | --- | --- | --- |
| No way to list triggers or upcoming occurrences | Today, "Coming up" | Triggers are not exposed | `trigger.list` or upcoming occurrences on `activity.list` |
| Questions have no structured answers | Today, answer buttons | A `waiting_input` task asks in free text | Optional `options` on the task's question |
| Preview is raw JSON | Review sheet | `ActionCard.preview` is the payload document | A manifest hint such as `previewKind: "email"` with a generic fallback, so new connectors need no client code (INV-13) |
| No short attention line on a running task | Today card warning | Anomalies exist only in the task's message text; `outcome.summary` exists only after the task ends | A bounded `attention` summary on a waiting task |
| Grouping and counts | Today | Works now: `action.list` without `chumId`, grouped by `taskId` | None |
