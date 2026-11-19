# ADR-0057: M5 acceptance with synthetic fixtures

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: D-21, D-22, §9.4, §14, §16 · Step: S-105

## Context

The plan originally tied M5 acceptance to the owner's real report algorithm and example files.
The synthetic example already exercises the attended CLI flow, deterministic checks, output
provenance, and refusal to publish when the input period is wrong.

## Decision

S-105 records M5 acceptance using the attended CLI test and SC-14/SC-15 with synthetic fixtures.
Keep the example skill as the reusable test case. Record native verification separately for each
platform.

If a user later wants to deploy the real procedure, they teach it to their Chum or import an
existing script as a skill. The skill uses connectors authorized by the user where the workflow
needs external access. D-22 applies to any use of company data, including teaching examples.
The readiness rules in §9.2 apply to the deployed skill.
