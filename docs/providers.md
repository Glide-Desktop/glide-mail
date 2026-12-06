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
logs, URLs retained in history, or the UI. Google and Microsoft need separately
registered applications and provider-approved mail scopes. Do not ship somebody
else's credentials or claim a test registration is a production integration.

Background sync belongs in a separate user service with explicit lifecycle,
network error handling and system notifications; closing the window must not
silently terminate sync. HTML mail rendering must be isolated, with scripts and
remote resources disabled by default. Plain text remains the fallback.
