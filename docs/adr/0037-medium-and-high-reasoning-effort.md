# ADR-0037 — Medium by default, high for escalation

- Status: Settled (owner)
- Date: 2026-11-18
- Decision IDs: D-34, INV-18, SC-28, SC-31
- Step: S-081i (decision), S-084 (implementation)

The runtime starts with `medium` reasoning effort. When work warrants more reasoning it may request `high`. These two settings apply across Luna, Terra and Sol. Changing model roles and raising effort are separate routing choices. A catalog advertising `xhigh` or another tier does not expand this policy.

| Situation | Runtime behavior |
| --- | --- |
| Routine work | Request `medium` on the configured, entitled model. |
| Automatic escalation, `high` supported | Request `high` and record the reason on the route. |
| Automatic escalation, only `medium` of the two supported | Use `medium` on the selected model and record that `high` was unavailable. |
| Required model or effort unavailable, or requested exact effort outside policy | Block before inference with `model_unavailable` and identify the missing requirement. |

“More effort” requests the escalation policy. An explicit requirement for a particular effort requires that exact setting. A missing default `medium` blocks routine work. Discovery still reports the actual provider capabilities. Effort and speed are separate controls (D-38).

At handoff the S-024 router still has specialist defaults of `high` and raised effort of `xhigh`. S-084 must align the router, setup validation and bridge with this decision. Preserve the regression for an unavailable automatic `high` falling back to `medium`, and the SC-31 case for an unavailable required choice. Two existing tests also assert the previous specialist `xhigh` result. Replace those obsolete expectations with exact `high` assertions and enforce the ceiling even when a fixture advertises higher tiers.
