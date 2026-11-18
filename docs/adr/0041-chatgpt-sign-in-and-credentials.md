# ADR-0041 — ChatGPT sign-in and where its credentials live

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-33, E6, INV-05, INV-18, SC-31

The runtime's secret store keeps the ChatGPT tokens (ID, access, refresh) and the account ID. The bridge, the trusted transport, holds them in memory while it runs. They cross only the bridge's private pipe, as `EngineCredentials`, whose secret fields never appear in Debug output and are never empty. No file in the harness folder, environment variable or model input carries them.

The bridge protocol gains five commands and three replies. `configure` names the configured model roles; capabilities then list those roles the account's catalog contains, with the efforts the catalog reports, and never a model whose ID names Astra. `authenticate` gives the bridge stored credentials; it refuses credentials whose ID token names a different account. `sign_in` answers at once with `sign_in_started` (verification URL and user code) and later with `signed_in` (the credentials, for the runtime to store) or an error. `sign_out` forgets the credentials and revokes the refresh token, best effort within ten seconds.

The bridge refreshes the access token when it expires within five minutes, and once after a 401 from the model or catalog endpoint, then sends the request again. Nothing was processed when the provider answered 401, so this is not a retried effect. Refreshes are serialised because refresh tokens rotate. A refreshed set goes to the runtime as `credentials_refreshed` on the request that caused it, before that request's terminal reply. A refused refresh forgets the tokens and reports `expired` until the user signs in again; a refresh never moves to another account.

Sign-in is the pinned device-code flow: the user opens the verification URL in any browser and enters the code. The flow needs no local callback server or browser on the runtime's host, so it works the same for a laptop and a rented server.

## Consequences

The daemon stores credentials it receives and authenticates each new bridge process from its secret store. Which accounts have device sign-in enabled, and whether the issuer accepts this client's refresh and revoke requests, is verified live at S-085.

## Revision (S-085e, 2026-11-18)

A fresh sign-in is valid for days, so a live run would not otherwise refresh. The bridge accepts `--stdio --refresh-first`, which refreshes the runtime's credentials once before their first use, whatever their expiry. The rotated credentials reach the runtime as `credentials_refreshed` and the secret store as usual. It costs one refresh and grants nothing. The runtime does not pass it; the live check does.
