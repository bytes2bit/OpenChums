# ADR-0045 — Catalog client version and the Luna model ID

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-04, D-33, D-34, SC-28 · Step: S-085c

## Context

The first live S-085 run listed none of the configured models. Two differences from a working Codex client explain at least part of that:

- **Client version.** The extracted catalog client sent its own crate version, `0.0.0`, as `client_version`. Upstream sends its build version the same way (`client_version_to_whole` in `models-manager`). Its source tree also says `0.0.0`, so only release builds send a real version. The owner's Codex catalog cache (`~/.codex/models_cache.json`, fetched 2026-11-18) was written by a client sending `0.170.0`. The installed CLI reported `0.169.0` as the latest release on 2026-11-17 at 17:36 UTC. The pin `d32c2ba` is dated 2026-11-17 at 01:11 UTC, so it predates the `0.170.0` release. A catalog may withhold newer models from an old or unknown client version.
- **Luna ID.** That cache lists `gpt-6-luna`, `gpt-6.1-terra` and `gpt-6.2-sol`, each with `medium` and `high`. It has no `gpt-luna-6`. The spec names the owner's choice `gpt-luna-6`, and §7.5 says those names are not proof of the backend IDs and must be validated.

## Decision

- The catalog client sends `codex_api::CLIENT_VERSION`, set to `0.170.0`: the release line that follows the pin. It changes when the pin changes.
- The configured base defaults to `gpt-6-luna`. The spec keeps the owner's name and records the catalog ID beside it. Terra and Sol IDs are unchanged. Existing homes keep whatever `config.toml` says, and `doctor` now lists the catalog's IDs when a role is missing (ADR-0044).
- Nothing else changes. In particular, the bridge still sends no `originator` or Codex `User-Agent` header. Upstream sends `originator: codex_cli_rs`. Presenting OpenChums as the Codex CLI is the owner's call, and it is not made here.

## Consequences

Neither change is verified until the next live run, which now records the discovery outcome. If the catalog still lists nothing or rejects the request, the next suspects are the missing client identity headers. That needs an owner decision. Revisit the version whenever the pin moves.
