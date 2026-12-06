use std::io::{self, Read};
use std::time::Duration;

use oauth2::basic::{BasicClient, BasicTokenResponse};
use oauth2::{
    AuthType, ClientId, HttpRequest, HttpResponse, RedirectUrl, RefreshToken, SyncHttpClient, TokenResponse, TokenUrl,
};
use zeroize::Zeroizing;

use super::{AuthorizationGrant, Provider, RefreshSecret};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024;

/// Secret values are deliberately excluded from Debug and wiped when dropped.
pub struct Tokens {
    access: Zeroizing<String>,
    refresh: Option<RefreshSecret>,
    pub expires_in: Option<Duration>,
    pub scopes: Option<Vec<String>>,
}

impl Tokens {
    pub fn access_token(&self) -> &str {
        &self.access
    }

    /// A refresh response may omit this; retain the previously stored token in that case.
    pub fn refresh_token(&self) -> Option<&RefreshSecret> {
        self.refresh.as_ref()
    }
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Tokens")
            .field("access", &"[redacted]")
            .field("refresh", &"[redacted]")
            .field("expires_in", &self.expires_in)
            .field("scopes", &"[redacted]")
            .finish()
    }
}

fn tokens(response: BasicTokenResponse) -> Result<Tokens, String> {
    if !response.token_type().as_ref().eq_ignore_ascii_case("bearer") {
        return Err("Unsupported OAuth token type".into());
    }
    if response.access_token().secret().is_empty()
        || response.refresh_token().is_some_and(|token| token.secret().is_empty())
    {
        return Err("Provider returned an empty OAuth token".into());
    }
    Ok(Tokens {
        access: Zeroizing::new(response.access_token().secret().clone()),
        refresh: response.refresh_token().map(|token| RefreshSecret(Zeroizing::new(token.secret().clone()))),
        expires_in: response.expires_in(),
        scopes: response.scopes().map(|scopes| scopes.iter().map(|scope| scope.as_ref().to_owned()).collect()),
    })
}

struct TokenHttp(reqwest::blocking::Client);

fn read_body(reader: impl Read) -> io::Result<Vec<u8>> {
    let mut body = Zeroizing::new(Vec::new());
    reader.take(MAX_RESPONSE_BYTES + 1).read_to_end(&mut body)?;
    if body.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(io::Error::other("OAuth response is too large"));
    }
    Ok(body.to_vec())
}

impl TokenHttp {
    fn new() -> Result<Self, String> {
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| "Cannot initialize OAuth HTTPS client")?;
        Ok(Self(client))
    }
}

impl SyncHttpClient for TokenHttp {
    type Error = io::Error;

    fn call(&self, request: HttpRequest) -> Result<HttpResponse, Self::Error> {
        let request = request.try_into().map_err(|_| io::Error::other("Invalid token request"))?;
        let response = self.0.execute(request).map_err(|_| io::Error::other("OAuth HTTPS request failed"))?;
        let mut builder = oauth2::http::Response::builder().status(response.status()).version(response.version());
        for (name, value) in response.headers() {
            builder = builder.header(name, value);
        }
        builder.body(read_body(response)?).map_err(|_| io::Error::other("Invalid token response"))
    }
}

impl AuthorizationGrant {
    /// Exchange a validated one-use grant on a worker thread.
    pub fn exchange(self) -> Result<Tokens, String> {
        self.exchange_with(&TokenHttp::new()?)
    }

    fn exchange_with<C: SyncHttpClient>(self, http: &C) -> Result<Tokens, String> {
        let client = BasicClient::new(ClientId::new(self.client_id))
            .set_auth_type(AuthType::RequestBody)
            .set_token_uri(
                TokenUrl::new(self.provider.token_endpoint().to_owned()).map_err(|_| "Invalid token endpoint")?,
            )
            .set_redirect_uri(RedirectUrl::new(self.redirect_url).map_err(|_| "Invalid OAuth callback")?);
        let response = client
            .exchange_code(self.code)
            .set_pkce_verifier(self.verifier)
            .request(http)
            .map_err(|_| "OAuth token request failed")?;
        tokens(response)
    }
}

/// Refresh using a token from Secret Service. Run on a worker thread.
/// Persist any replacement refresh token before using the new access token.
pub fn refresh(provider: Provider, client_id: &str, previous: &RefreshSecret) -> Result<Tokens, String> {
    refresh_with(provider, client_id, previous, &TokenHttp::new()?)
}

fn refresh_with<C: SyncHttpClient>(
    provider: Provider, client_id: &str, previous: &RefreshSecret, http: &C,
) -> Result<Tokens, String> {
    if client_id.trim().is_empty() || previous.secret().is_empty() {
        return Err("OAuth client ID or refresh token is missing".into());
    }
    let client = BasicClient::new(ClientId::new(client_id.to_owned()))
        .set_auth_type(AuthType::RequestBody)
        .set_token_uri(TokenUrl::new(provider.token_endpoint().to_owned()).map_err(|_| "Invalid token endpoint")?);
    let token = RefreshToken::new(previous.secret().to_owned());
    let response = client.exchange_refresh_token(&token).request(http).map_err(|_| "OAuth token request failed")?;
    tokens(response)
}

#[cfg(test)]
mod tests;
