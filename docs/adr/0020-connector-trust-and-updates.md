# ADR-0020: Connector trust tiers, hash pinning and update decisions

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-17, D-25, §10.5, §11.5, §11.6, INV-04 · Step: S-057a, S-057

## Context

SPEC §11.5 defines three trust tiers. A `builtin` connector ships in this repository. A `pinned` connector
is one whose specific package hash the user installed. An `untrusted` connector is refused unless the user
explicitly enables it, and its container isolation is open (D-25). §11.5 also says an update that changes the
package hash, requests new scopes, raises a tool's effect class or declares a tool's output trusted
requires a visible user decision. ADR-0017 records the tier as given at install and refuses to reinstall a
live connector until updates exist. ADR-0018 launches only after `launch_inputs` has rechecked the
installed copy. Neither says how "explicitly enables" is recorded, what an update decision binds to, or
what an update does to configuration.

## Decision

1. **Hash pinning.** Every launch rescans the installed package and compares it with
   `ConnectorInstall.packageHash` before anything runs. Validating and configuring do the same. A copy that
   has changed on disk, or is missing, is never started. The connector is marked `degraded` with the
   reason. A start that fails this way is not retried, because retrying cannot repair the files. The user
   reinstalls or updates.
2. **Tiers.**
   - `builtin` is assigned only by the composition root to packages it ships (S-060). A client
     install request can choose only `pinned` or `untrusted`, and the Client API enforces that (S-074).
   - `pinned` connectors and explicitly enabled `untrusted` connectors run the same way. They get a
     cleared environment and only their own configuration and credentials (ADR-0018), because container
     isolation is still open (D-25).
   - An `untrusted` connector may be installed, validated and configured, since none of that runs its code.
     Enabling it needs `allow_untrusted` from a client actor, and the audit entry records the decision.
     Without it, `enable` fails with `failed_precondition` and a plain-language reason. Once enabled, a
     restart starts it again, because the decision stays on record.
3. **Updates need a decision bound to the package.**
   - Every update changes the package hash, so every update needs a user decision. The decision is
     `UpdateDecision { packageHash }`, made by a client actor. It names the exact package the user saw, as
     an approval binds to a payload hash (INV-03).
   - Without the decision, the update is refused with `failed_precondition`. The message lists the
     changes, and `details` carries `packageHash` and the machine-readable `changes`, so a client can show
     the decision card.
   - A decision for a different package, or from a non-client actor, is refused the same way.
4. **Changes listed** (`core::connector_update_changes`).
   - These escalate:
     - new auth scopes;
     - a tool's effect class raised, or lowered (a lowered class needs less approval, so it is listed even
       though §11.5 names only raising);
     - a tool's output newly declared trusted;
     - a changed authentication method;
     - a changed launch (command, arguments, transport or URL).
   - New and removed tools are listed for information. A new tool stays off until the user enables it.
   - A tool the user had classified compares from that classification.
5. **Applying an update.**
   - The new manifest must name the same connector and a different version.
   - The connector must not be running. `ConnectorRuntime::update` stops a running connector, updates it
     and starts it again. If the update fails, it restarts the old version.
   - Applying the update copies the new package and rewrites the record in one transaction: version, hash,
     configuration, enabled tools and classifications. The audit entry `connector.update` records both
     hashes. The old package files are deleted afterwards.
   - Configuration is re-planned against the new manifest. Keys it no longer declares are dropped. New
     required values may be supplied with the update, and a configured connector whose new required values
     are missing refuses the update.
   - Enabled tools keep only tools the new manifest still declares. Classifications of tools it now
     declares are dropped, because the manifest supersedes them.
   - The trust tier is unchanged. For `pinned`, the pin moves to the decided hash.
   - An update never creates or widens a grant (INV-04). Policy still bounds existing grants by their
     effect ceilings.

## Consequences

Updates cannot slip in a scope, an effect change or a trust declaration: each one is shown, and the user
approves exactly one package. Reinstalling after removal remains a separate, fresh install.

Grants that reference a tool an update removes stay stored but cannot match, because the tool is no longer
listed. If a later version brings the tool back, the grant's effect ceiling still bounds it.

Updating a builtin connector with a new runtime release also needs a decision. Revisit this when builtin
connectors are upgraded automatically, or when D-25 decides on container isolation.
