# ADR-0064: Skill publication and real-run evidence

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: D-14, SPEC §9.2, §9.4 · Step: S-113

## Context

The fixture runner knows that a case reproduced its expected outputs. A case's
source label can originate in a lesson or imported files, so the label alone
does not establish that it came from real work.

## Decision

The user publishes the latest draft in its active lesson with `skill.publish`.
The runtime reruns all fixtures in the lesson's workspace. At least one check
and a passing fixture set are required. The status transition, closed lesson and
history notice commit together. Startup and fixture staging each serialize within
a session so publication and model delivery can share a lesson safely.

Maintainers can run published cases with `skill.check`. To count as real evidence,
a checked case needs an authenticated `skill.fixture.attest` call naming the
source in its fixture manifest. The attestation covers its input, expected and
manifest bytes, scoped to the Chum and skill name. It follows an unchanged case to
a new revision, where the checks must run again. The gate counts distinct sources
among cases with all checks passed and exact output matches. Past failed runs of
the immutable version still block verification. `skill.confirm` separately records
the user's confirmation and makes the transition in the decision transaction.

## Consequences

Drafts backed by synthetic examples can become provisional for attended use.
To verify a deployed version, the user must identify the real runs behind the
qualifying cases. The runtime can verify the executed checks and the bytes
covered by this assertion. The user's attestation supplies the facts about
runs that occurred outside OpenChums.
