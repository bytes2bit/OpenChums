# ADR-0049 — Metering usage without double counting

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: §15.2, E4, D-33, D-35, SC-29, SC-30 · Step: S-092

## Context

§15.2 asks for usage by model, effort, task, routine and category, with cache reads and writes, uncached input, output, reasoning and quota wherever the provider exposes them, without double counting and without presenting API prices as subscription spending. Until S-092 the runtime subtracted cache reads from input but added cache writes on top, so a response reporting both would have been counted twice; it ignored the model the provider said it served and the quota windows the transport already parsed; and `openchums usage` listed turns per model only. Upstream Codex's own example shows the provider's semantics: 100 input tokens with 40 read from and 60 written to the cache, 10 output with 5 reasoning, 110 in all.

## Decision

- **Parts that do not overlap.** Cache reads and cache writes are parts of the provider's input count; reasoning is part of its output count. A usage record stores uncached input (input minus both cache parts), cache reads, cache writes, output and reasoning. Totals add the first four; reasoning is shown, never added. A counter a response did not report is `unavailable`, never zero, and a turn of several requests sums a counter only if every request reported it.
- **Served model.** The bridge passes on the model the provider says served the request (`OpenAI-Model`, or the model named in the stream), and the record keeps it as `servedModelId` next to the requested `modelId`.
- **Quota.** The bridge passes on the quota windows the response reported, from its headers or a `codex.rate_limits` event (the event replaces the headers' figure for the same limit): limit id and name, used percentage, window length, reset time, and whether credits are available. Windows outside 0–100 % are dropped. Account identifiers and credit balances do not cross. The record keeps the snapshot; `runtime.usage` returns the newest one with when it was reported.
- **Report.** `runtime.usage` adds groups by category, model and effort: turns, total tokens, and each counter with how many turns the provider reported it, estimated it or did not report it. `openchums usage` prints them, the newest quota as the provider reported it, and says that no price or savings figure is computed.

## Consequences

Cold and warm runs of the same routine compare by their cache-read share at an equal total, and specialist work is visible apart from base work. The bridge contract (`EngineEvent::Usage`) and the `UsageRecord` entity gain optional fields; stored records without them stay valid. Quota windows are the provider's figures: OpenChums does not turn them into consumption per turn, and no claim of quota savings follows from them without the live replay (S-097).
