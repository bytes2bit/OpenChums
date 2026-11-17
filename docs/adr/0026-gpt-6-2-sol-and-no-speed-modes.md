# ADR-0026: GPT-6.2 Sol as the analysis specialist; no fast or priority modes

- Status: Settled (owner)
- Date: 2026-11-17
- Decision IDs: D-34 (amended), D-38 · Step: S-024

## Context
On 2026-11-17 OpenAI released GPT-6.2 Astra and GPT-6.2 Sol (`gpt-6.2-astra`, `gpt-6.2-sol`) in ChatGPT
Work and Codex for Plus, Pro, Enterprise and Edu. Terra and Luna were not changed. The evidence available at
launch:

- Independent (Artificial Analysis): GPT-6.2 Sol scores 57 on the Intelligence Index, 2 above GPT-6.1 Sol and
  level with GPT-6 Astra, at about 15% of GPT-6 Astra's cost per task. Its Coding Agent Index is 3 points
  *below* GPT-6.1 Sol, driven by a 14-point fall on SWE-Atlas-QnA (key facts omitted more often). Its
  hallucination rate (AA-Omniscience, max effort) is 55%.
- OpenAI's own figures: Terminal-Bench-Science about 68% (GPT-6.1 Sol about 57%), GDPval v2 +5.3 over
  GPT-6.1 Sol, fewer output tokens per task. API price unchanged from GPT-6.1 Sol ($2 / $10 per million).
- OpenAI reports a regression for GPT-6.2 Astra in omitting known obstacles (22% versus 11%), tied to shorter
  answers and mitigated by a Codex prompt not applied to direct requests. Sol may share it.
- OpenAI also offers an Ultrafast mode (up to 4.5× faster) that consumes more of the subscription allowance.

OpenChums runs unattended around the clock on a subscription (D-33, D-35). Usage matters more than latency.

The owner considered making GPT-6.2 Sol a standing orchestrator and decided against it: the coordinator,
scheduler and leases are the orchestrator in plain code (INV-09, INV-15), and every turn passing through a
specialist would raise routine usage.

## Decision
1. The analysis specialist (planning, analysis, review) is **GPT-6.2 Sol**, default transport ID
   `gpt-6.2-sol`. The base stays `gpt-luna-6`; the code specialist stays GPT-6.1 Terra. Astra, including
   GPT-6.2 Astra, stays excluded. Sol is used only when the router escalates (§7.5), never as a standing
   orchestrator.
2. **D-38: no speed modes.** OpenChums never requests fast, priority or similar speed modes (for example
   Ultrafast) for any model. Engine requests use the standard tier. A harness default that would enable such a
   mode is disabled at extraction.

## Consequences
- The defaults change in `RoutingConfig::default()`, the daemon's `ModelsSection` and the `config.toml` the
  store writes. `specialist_analysis = "gpt-6.1-sol"` remains a valid configuration value.
- The ID is a default until S-084/S-085 resolve and validate it against the account; an unavailable ID blocks
  with `model_unavailable` and is never substituted.
- Code stays on Terra, which matters given Sol's coding regression. Sol's plans and reviews are checked by task
  checks like any other output; its tendency to omit facts is a reason to keep those checks, not to trust it more.
- D-38 is enforced from S-083/S-084: the bridge sends no speed-mode setting, and the E-suite asserts it. Until
  then no engine is wired, so nothing can request one.
- Revisit when independent agentic and tool-use results for GPT-6.2 Sol exist, or when S-085 live runs and
  SC-28/SC-30 measurements show it uses more subscription allowance than GPT-6.1 Sol for the same work.
