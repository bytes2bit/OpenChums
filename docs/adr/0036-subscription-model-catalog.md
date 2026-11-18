# ADR-0036 — Subscription model discovery

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-04, D-33, INV-05, INV-18, E6

The trusted harness fetches the pinned Codex models endpoint using HTTPS, the selected ChatGPT account ID and its login token. Use the platform TLS trust store. Exclude environment proxies, redirects, alternate catalog URLs and the upstream bundled catalog. Mark both credential headers sensitive. The catalog has a 30-second deadline and an 8 MiB limit on bytes received, including responses without Content-Length.

Read transport slugs, the optional default effort and the reported effort choices. Ignore product prompts, API eligibility flags and speed-tier suggestions. The router validates the configured mappings in S-084. An empty catalog supplies zero models. A failed request supplies no catalog. Keep authentication, entitlement and quota failures distinct and preserve reported quota windows and numeric Retry-After seconds. A live account is required to establish which of the configured choices can actually run.
