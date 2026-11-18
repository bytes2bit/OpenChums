# ADR-0051 — Cache keys, continuation records and boundaries

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-35, §7.6, §15.2, INV-17, SC-29, SC-30 · Step: S-096

## Context

§7.6 asks for stable opaque cache identifiers scoped by installation, Chum, continuation, model and prefix version; for cache controls only where verified on the subscription path; and for recorded invalidation boundaries. Core had the planning rules since S-025, but no session used them: no key existed, no `ContinuationState` was stored, and every live turn so far reported 0 cached tokens. The live prompts were about 284 tokens, below the size at which OpenAI's prompt caching applies (1,024 tokens), so those zeros say nothing about reuse. Upstream Codex at the pin sends a session-derived `prompt_cache_key` on every request to the same endpoint by default (`PromptCacheKey::SessionDerived`, `codex-rs/core/src/thread_manager.rs`). That is source evidence, not a measurement on the owner's account.

## Decision

- **Keys.** Each session plans every turn with the core cache plan. A new continuation's key is `oc_` and 40 hex digits of a hash over the installation's random identifier, the Chum, the session that started the continuation, the model family and ID, the prefix hash and a generation. It holds nothing readable. A prefix, model or effort change makes a new key; the same model and prefix keep it.
- **Records.** After each turn the session's `ContinuationState` for that model (key, prefix, effort, turns, tokens, generation) is saved with the turn count. Each usage record carries the continuation key and, when the turn started cold, the boundary: `new_continuation`, `prefix_change`, `model_change`, `effort_change`, `rotation` or `rebuild`.
- **Fresh engine sessions.** The first turn of a rebuilt engine session (`rebuild`) or of a rotation's successor (`rotation`, which inherits its predecessor's continuation) never counts as appending. When model and prefix are unchanged it keeps the key, so the provider may still reuse the versioned prefix, but the turn is measured cold and the continuation's counts start again.
- **Sending.** The key goes to the provider (`prompt_cache_key` on every request of the turn) only when the engine reports that control `supported`. The bridge reports it `unverified` until the live replay (S-097) measures it, so today keys are recorded for accounting and never sent. Breakpoints, retention and appended effort updates are not implemented: the subscription Responses path has no verified form of them, so an effort change is a recorded boundary.
- **No dependence.** Nothing waits for, repeats or skips work because of a cache hit or miss; no warm-up request is ever made. An append that reads nothing from the cache stays a warm turn with 0 cache reads: a miss to explain, not an error.
- **Reports.** `runtime.usage` groups count cold turns, so cold and warm results compare (§15.2).

## Consequences

Same-model related turns now share a stable key and append-only history (the bridge already kept one history per model), specialist work runs on its own key, and every cold start is visible in the usage records. Whether sending the key changes cached-token counts on the subscription is unverified; S-097 replays the same prompts with and without it and either marks the control `supported` (with its evidence) or leaves it off. The installation identifier already named the keychain service; it now also scopes cache keys.

## S-097 subscription replay

On 2026-11-18 the signed-in Linux replay at `caa4a99` completed all 14 turns with the expected answers. The bridge supplied `prompt_cache_key` on eleven requests. We enable the scoped key on the authenticated subscription transport. It also exposes input, output, cache-read, cache-write and reasoning counters and quota windows. Individual responses can still omit any metric. Explicit breakpoints, retention and appended effort updates remain unverified. [Turn data](../evidence/s-097-linux.json)

- The unkeyed baseline A1 took 1,487 ms with zero cached tokens. Its append A2 read 3,968 in 1,719 ms. The keyed baseline B1 took 1,446 ms with zero cached tokens. Its append B2 read zero in 1,190 ms. B3 changed the suffix and read 3,968 in 1,106 ms. B1 through B3 used the same session ID, model, effort, key, handbook and tool definitions. The bridge appends the new dialogue after that prefix. The provider supplied no routing or eviction diagnostics to explain B2.
- A3, E1 and H1 started fresh histories and read zero. The transport sends the session ID in the `session-id` header, so those requests also changed a provider-visible identifier. E1 and H1 retained the base key. These observations leave the cause of the misses and the effect of keying alone undetermined.
- The high-effort turn C1 and the first Terra and Sol turns each read zero. On return to the Luna history D3 read 3,968. Changing the handbook (F1) or tool surface (G1) also yielded zero. Both cases used fresh sessions and changed keys, which limits causal attribution. The replay used a fresh engine session for rotation. The offline SC-30 exercises the runtime rotation itself.
- The provider reported 59,184 input tokens across the replay, including 11,904 cached. The served model identifier was absent throughout. Requested model and effort are recorded per turn. Every turn returned the same whole-percent quota readings. This run establishes reuse on this subscription. Any effect on quota or latency remains unmeasured.
