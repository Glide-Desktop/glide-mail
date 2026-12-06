use super::*;
use std::collections::HashMap;

fn response(status: u16, json: &str) -> Result<HttpResponse, io::Error> {
    Ok(oauth2::http::Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(json.as_bytes().to_vec())
        .unwrap())
}

fn form(request: &HttpRequest) -> HashMap<String, String> {
    url::form_urlencoded::parse(request.body()).into_owned().collect()
}

fn grant(provider: Provider) -> AuthorizationGrant {
    AuthorizationGrant {
        code: oauth2::AuthorizationCode::new("fake-code".into()),
        verifier: oauth2::PkceCodeVerifier::new("fake-verifier".into()),
        redirect_url: "http://127.0.0.1:12345/oauth/callback".into(),
        provider,
        client_id: "fake-client".into(),
    }
}

#[test]
fn code_exchange_posts_pkce_to_each_fixed_provider_endpoint() {
    for provider in [Provider::Google, Provider::Microsoft] {
        let client = |request: HttpRequest| {
            assert_eq!(request.method().as_str(), "POST");
            assert_eq!(request.uri().to_string(), provider.token_endpoint());
            let fields = form(&request);
            assert_eq!(fields["grant_type"], "authorization_code");
            assert_eq!(fields["client_id"], "fake-client");
            assert_eq!(fields["code"], "fake-code");
            assert_eq!(fields["code_verifier"], "fake-verifier");
            assert_eq!(fields["redirect_uri"], "http://127.0.0.1:12345/oauth/callback");
            assert!(!fields.contains_key("client_secret"));
            response(
                200,
                r#"{"access_token":"fake-access","refresh_token":"fake-refresh","token_type":"Bearer","expires_in":3600,"scope":"mail.read mail.send"}"#,
            )
        };
        let tokens = grant(provider).exchange_with(&client).unwrap();
        assert_eq!(tokens.access_token(), "fake-access");
        assert_eq!(tokens.refresh_token().unwrap().secret(), "fake-refresh");
        assert_eq!(tokens.expires_in, Some(Duration::from_secs(3600)));
        assert_eq!(tokens.scopes, Some(vec!["mail.read".into(), "mail.send".into()]));
        let debug = format!("{tokens:?}");
        assert!(!debug.contains("fake-access"));
        assert!(!debug.contains("fake-refresh"));
    }
}

#[test]
fn refresh_supports_rotation_and_unchanged_refresh_tokens() {
    let previous = RefreshSecret(Zeroizing::new("fake-old".into()));
    for provider in [Provider::Google, Provider::Microsoft] {
        for rotated in [false, true] {
            let client = |request: HttpRequest| {
                assert_eq!(request.uri().to_string(), provider.token_endpoint());
                let fields = form(&request);
                assert_eq!(fields["grant_type"], "refresh_token");
                assert_eq!(fields["client_id"], "fake-client");
                assert_eq!(fields["refresh_token"], "fake-old");
                assert!(!fields.contains_key("client_secret"));
                response(
                    200,
                    if rotated {
                        r#"{"access_token":"fake-access","refresh_token":"fake-new","token_type":"bearer"}"#
                    } else {
                        r#"{"access_token":"fake-access","token_type":"bearer"}"#
                    },
                )
            };
            let tokens = refresh_with(provider, "fake-client", &previous, &client).unwrap();
            assert_eq!(tokens.refresh_token().map(RefreshSecret::secret), rotated.then_some("fake-new"));
            assert_eq!(previous.secret(), "fake-old");
        }
    }
}

#[test]
fn rejects_errors_malformed_tokens_and_redirects_without_leaking_body() {
    for (status, json) in [
        (400, r#"{"error":"invalid_grant","error_description":"fake-secret-in-error"}"#),
        (302, r#"{"access_token":"fake-secret-in-error","token_type":"bearer"}"#),
        (200, "not-json"),
        (200, r#"{"access_token":"","token_type":"bearer"}"#),
        (200, r#"{"access_token":"fake-secret-in-error","token_type":"mac"}"#),
        (200, r#"{"access_token":"ok","refresh_token":"","token_type":"bearer"}"#),
    ] {
        let client = |_: HttpRequest| response(status, json);
        let error = grant(Provider::Google).exchange_with(&client).unwrap_err();
        assert!(!error.contains("fake-secret-in-error"));
    }
}

#[test]
fn token_response_body_has_strict_size_limit() {
    let allowed = vec![0; MAX_RESPONSE_BYTES as usize];
    assert_eq!(read_body(allowed.as_slice()).unwrap().len(), MAX_RESPONSE_BYTES as usize);
    let oversized = vec![0; MAX_RESPONSE_BYTES as usize + 1];
    assert!(read_body(oversized.as_slice()).is_err());
}

#[test]
fn production_http_client_rejects_plain_http() {
    let request = oauth2::http::Request::builder().uri("http://127.0.0.1:1/token").body(Vec::new()).unwrap();
    assert!(TokenHttp::new().unwrap().call(request).is_err());
}

#[test]
fn missing_client_id_fails_before_network() {
    let previous = RefreshSecret(Zeroizing::new("fake-old".into()));
    let client = |_: HttpRequest| -> Result<HttpResponse, io::Error> { panic!("network must not be called") };
    assert!(refresh_with(Provider::Google, " ", &previous, &client).is_err());
}
