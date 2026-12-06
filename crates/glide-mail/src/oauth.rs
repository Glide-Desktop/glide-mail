//! OAuth building blocks. No provider is connected until its client ID is configured.
use std::collections::HashMap;
use std::time::Duration;

use oauth2::basic::BasicClient;
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
};
use secret_service::{EncryptionType, blocking::SecretService};
use subtle::ConstantTimeEq;
use tiny_http::{Header, Method, Response, Server, StatusCode};
use url::Url;
use zeroize::Zeroizing;

mod token;
pub use token::{Tokens, refresh};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Google,
    Microsoft,
}

impl Provider {
    fn key(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
        }
    }

    fn authorization_endpoint(self) -> &'static str {
        match self {
            Self::Google => "https://accounts.google.com/o/oauth2/v2/auth",
            Self::Microsoft => "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        }
    }

    fn token_endpoint(self) -> &'static str {
        match self {
            Self::Google => "https://oauth2.googleapis.com/token",
            Self::Microsoft => "https://login.microsoftonline.com/common/oauth2/v2.0/token",
        }
    }

    fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Google => &[
                "openid",
                "email",
                "https://www.googleapis.com/auth/gmail.modify",
                "https://www.googleapis.com/auth/gmail.send",
            ],
            Self::Microsoft => &[
                "openid",
                "email",
                "offline_access",
                "https://graph.microsoft.com/Mail.ReadWrite",
                "https://graph.microsoft.com/Mail.Send",
            ],
        }
    }
}

/// A one-use loopback listener; do not print or persist its URL or credentials.
pub struct PendingAuthorization {
    server: Server,
    authorization_url: Url,
    redirect_url: String,
    csrf: CsrfToken,
    verifier: PkceCodeVerifier,
    provider: Provider,
    client_id: String,
}

/// The values are secret and must be sent only to the selected provider's token endpoint.
pub struct AuthorizationGrant {
    code: AuthorizationCode,
    verifier: PkceCodeVerifier,
    redirect_url: String,
    provider: Provider,
    client_id: String,
}

impl PendingAuthorization {
    pub fn new(provider: Provider, client_id: &str) -> Result<Self, String> {
        if client_id.trim().is_empty() {
            return Err("OAuth client ID is not configured".into());
        }
        let server = Server::http("127.0.0.1:0").map_err(|_| "Unable to start the OAuth callback listener")?;
        let port = server.server_addr().to_ip().ok_or("Invalid OAuth callback address")?.port();
        let redirect_url = format!("http://127.0.0.1:{port}/oauth/callback");
        let client = BasicClient::new(ClientId::new(client_id.to_owned()))
            .set_auth_uri(
                AuthUrl::new(provider.authorization_endpoint().to_owned()).map_err(|_| "Invalid provider URL")?,
            )
            .set_redirect_uri(RedirectUrl::new(redirect_url.clone()).map_err(|_| "Invalid callback URL")?);
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client.authorize_url(CsrfToken::new_random).set_pkce_challenge(challenge);
        for scope in provider.scopes() {
            request = request.add_scope(Scope::new((*scope).to_owned()));
        }
        if provider == Provider::Google {
            request = request.add_extra_param("access_type", "offline");
        }
        let (authorization_url, csrf) = request.url();
        Ok(Self { server, authorization_url, redirect_url, csrf, verifier, provider, client_id: client_id.to_owned() })
    }

    /// Launch the desktop's browser, not an embedded web view.
    pub fn open_browser(&self) -> Result<(), String> {
        glide_sdk::system::open(self.authorization_url.as_str(), "glide-mail")
            .map_err(|_| "Unable to open the system browser".into())
    }

    /// Wait at most `timeout` for a single validated callback; call from a worker thread.
    pub fn finish(self, timeout: Duration) -> Result<AuthorizationGrant, String> {
        let request = self
            .server
            .recv_timeout(timeout)
            .map_err(|_| "OAuth callback listener failed")?
            .ok_or("OAuth sign-in timed out")?;
        let result = validate_callback(request.method(), request.url(), &self.csrf);
        let (status, body) = if result.is_ok() {
            (200, "Sign-in response received. You can return to Glide Mail.")
        } else {
            (400, "Sign-in response rejected. You can close this tab.")
        };
        let mut response = Response::from_string(body).with_status_code(StatusCode(status));
        for (name, value) in [
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("Content-Security-Policy", "default-src 'none'; base-uri 'none'; frame-ancestors 'none'"),
            ("X-Content-Type-Options", "nosniff"),
        ] {
            response.add_header(Header::from_bytes(name, value).expect("static header is valid"));
        }
        let _ = request.respond(response);
        result.map(|code| AuthorizationGrant {
            code,
            verifier: self.verifier,
            redirect_url: self.redirect_url,
            provider: self.provider,
            client_id: self.client_id,
        })
    }
}

#[cfg(test)]
mod tests;

fn validate_callback(method: &Method, target: &str, expected: &CsrfToken) -> Result<AuthorizationCode, String> {
    if method != &Method::Get || target.len() > 8192 || !target.starts_with("/oauth/callback?") {
        return Err("Invalid OAuth callback".into());
    }
    let url = Url::parse(&format!("http://127.0.0.1{target}")).map_err(|_| "Invalid OAuth callback")?;
    if url.path() != "/oauth/callback" || url.fragment().is_some() {
        return Err("Invalid OAuth callback".into());
    }
    let (mut state, mut code, mut provider_error) = (None, None, None);
    for (key, value) in url.query_pairs() {
        let slot = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "error" => &mut provider_error,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err("Duplicate OAuth callback parameter".into());
        }
    }
    let state = state.ok_or("Missing OAuth state")?;
    if !bool::from(state.as_bytes().ct_eq(expected.secret().as_bytes())) {
        return Err("OAuth state did not match".into());
    }
    if provider_error.is_some() {
        return Err("Provider declined OAuth sign-in".into());
    }
    let code = code.filter(|value| !value.is_empty()).ok_or("Missing OAuth authorization code")?;
    Ok(AuthorizationCode::new(code))
}

fn attributes(provider: Provider, account_id: i64) -> Result<HashMap<&'static str, String>, String> {
    if account_id <= 0 {
        return Err("Invalid account ID".into());
    }
    Ok(HashMap::from([
        ("application", "org.glide.Mail".into()),
        ("provider", provider.key().into()),
        ("account", account_id.to_string()),
        ("purpose", "oauth-refresh-token".into()),
    ]))
}

fn borrowed<'a>(attributes: &'a HashMap<&'static str, String>) -> HashMap<&'static str, &'a str> {
    attributes.iter().map(|(key, value)| (*key, value.as_str())).collect()
}

/// Blocking Secret Service operations; invoke on a worker, never from the UI thread.
pub struct TokenStore;

pub struct RefreshSecret(Zeroizing<String>);

impl RefreshSecret {
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RefreshSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RefreshSecret([redacted])")
    }
}

impl TokenStore {
    pub fn save(provider: Provider, account_id: i64, token: &str) -> Result<(), String> {
        if token.is_empty() {
            return Err("Empty refresh token".into());
        }
        let attributes = attributes(provider, account_id)?;
        let service = SecretService::connect(EncryptionType::Dh).map_err(|_| "System secret service is unavailable")?;
        let collection = service.get_default_collection().map_err(|_| "Default secret collection is unavailable")?;
        if collection.is_locked().map_err(|_| "Cannot check secret collection")? {
            collection.unlock().map_err(|_| "Cannot unlock secret collection")?;
        }
        collection
            .create_item("Glide Mail refresh token", borrowed(&attributes), token.as_bytes(), true, "text/plain")
            .map_err(|_| "Cannot save refresh token")?;
        Ok(())
    }

    pub fn load(provider: Provider, account_id: i64) -> Result<Option<RefreshSecret>, String> {
        let attributes = attributes(provider, account_id)?;
        let service = SecretService::connect(EncryptionType::Dh).map_err(|_| "System secret service is unavailable")?;
        let collection = service.get_default_collection().map_err(|_| "Default secret collection is unavailable")?;
        if collection.is_locked().map_err(|_| "Cannot check secret collection")? {
            collection.unlock().map_err(|_| "Cannot unlock secret collection")?;
        }
        let items = collection.search_items(borrowed(&attributes)).map_err(|_| "Cannot search for refresh token")?;
        if items.len() > 1 {
            return Err("Multiple refresh tokens found for account".into());
        }
        let Some(item) = items.first() else { return Ok(None) };
        if item.is_locked().map_err(|_| "Cannot check refresh token")? {
            item.unlock().map_err(|_| "Cannot unlock refresh token")?;
        }
        let bytes = Zeroizing::new(item.get_secret().map_err(|_| "Cannot read refresh token")?);
        let value = std::str::from_utf8(&bytes).map_err(|_| "Invalid refresh token encoding")?;
        if value.is_empty() {
            return Err("Empty refresh token".into());
        }
        Ok(Some(RefreshSecret(Zeroizing::new(value.to_owned()))))
    }

    pub fn delete(provider: Provider, account_id: i64) -> Result<(), String> {
        let attributes = attributes(provider, account_id)?;
        let service = SecretService::connect(EncryptionType::Dh).map_err(|_| "System secret service is unavailable")?;
        let collection = service.get_default_collection().map_err(|_| "Default secret collection is unavailable")?;
        if collection.is_locked().map_err(|_| "Cannot check secret collection")? {
            collection.unlock().map_err(|_| "Cannot unlock secret collection")?;
        }
        let items = collection.search_items(borrowed(&attributes)).map_err(|_| "Cannot search for refresh token")?;
        if items.len() > 1 {
            return Err("Multiple refresh tokens found for account".into());
        }
        if let Some(item) = items.first() {
            if item.is_locked().map_err(|_| "Cannot check refresh token")? {
                item.unlock().map_err(|_| "Cannot unlock refresh token")?;
            }
            item.delete().map_err(|_| "Cannot delete refresh token")?;
        }
        Ok(())
    }
}
