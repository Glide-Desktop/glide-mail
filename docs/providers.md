# Provider integration

The current store contains only locally imported messages. Google and Microsoft
accounts are **not** connected, and the interface must not imply otherwise.

The local store now has persistent account IDs. Before adding sync, introduce
provider-specific mailbox/message IDs. Keep server mailboxes separate per account; unified
mailboxes are views over them, not physical folders. Remote state changes must
be confirmed by the provider and retried without deleting local data on failure.
Identical content from different remote accounts is not necessarily the same
message; use a NULL digest for remote messages and identify them by provider IDs,
not content. The current digest deduplication applies only to local file imports.

Use the system browser for OAuth 2.0 authorization code with PKCE and state
validation. Store refresh tokens in the system secret service, never in SQLite,
logs, or the UI. Google and Microsoft need separately
registered applications and provider-approved mail scopes. Do not ship somebody
else's credentials or claim a test registration is a production integration.

`oauth::PendingAuthorization` prepares a provider-specific browser URL, binds
an ephemeral IPv4 loopback callback, generates fresh PKCE and state values, and
validates one callback. `oauth::TokenStore` uses the default Secret Service
collection with encrypted D-Bus sessions. These are building blocks only:
authorization-code exchange and refresh use fixed provider HTTPS endpoints,
PKCE and public client IDs, with redirects disabled. If a refresh response
rotates the refresh token, the caller must persist the replacement in Secret
Service before using the new access token. A response without a replacement
leaves the existing refresh token intact. If storage fails, retain the returned
replacement in memory for retry and report failure; the old token may already
have been revoked. Provider account verification,
account creation, UI wiring and provider registrations are not implemented.
The callback carries an authorization code in the browser URL as required by
the loopback OAuth flow; never log that URL or show it in the application.

Background sync belongs in a separate user service with explicit lifecycle,
network error handling and system notifications; closing the window must not
silently terminate sync. HTML mail rendering must be isolated, with scripts and
remote resources disabled by default. Plain text remains the fallback.
