use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;

#[test]
fn provider_url_has_random_state_and_s256_pkce() {
    let first = PendingAuthorization::new(Provider::Google, "test-client").unwrap();
    let second = PendingAuthorization::new(Provider::Google, "test-client").unwrap();
    let params: HashMap<_, _> = first.authorization_url.query_pairs().into_owned().collect();
    assert_eq!(first.authorization_url.host_str(), Some("accounts.google.com"));
    assert_eq!(params["client_id"], "test-client");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["code_challenge"], PkceCodeChallenge::from_code_verifier_sha256(&first.verifier).as_str());
    assert_eq!(params["state"], *first.csrf.secret());
    assert_ne!(first.csrf.secret(), second.csrf.secret());
    assert_ne!(first.verifier.secret(), second.verifier.secret());
    assert_eq!(params["redirect_uri"], first.redirect_url);
    assert!(first.redirect_url.starts_with("http://127.0.0.1:"));
}

#[test]
fn callback_listener_times_out_without_any_request() {
    let pending = PendingAuthorization::new(Provider::Google, "test-client").unwrap();
    assert_eq!(pending.finish(Duration::from_millis(10)).err().unwrap(), "OAuth sign-in timed out");
}

#[test]
fn callback_rejects_wrong_or_ambiguous_state() {
    let state = CsrfToken::new("expected".into());
    assert!(validate_callback(&Method::Get, "/oauth/callback?state=wrong&code=x", &state).is_err());
    assert!(validate_callback(&Method::Get, "/oauth/callback?state=expected&state=expected&code=x", &state).is_err());
    assert!(validate_callback(&Method::Get, "/oauth/callback?state=expected&code=x&error=denied", &state).is_err());
    assert!(validate_callback(&Method::Post, "/oauth/callback?state=expected&code=x", &state).is_err());
    assert!(validate_callback(&Method::Get, "/other?state=expected&code=x", &state).is_err());
    assert_eq!(
        validate_callback(&Method::Get, "/oauth/callback?state=expected&code=example", &state).unwrap().secret(),
        "example"
    );
}

#[test]
fn loopback_callback_returns_grant_and_never_echoes_secrets() {
    let pending = PendingAuthorization::new(Provider::Microsoft, "test-client").unwrap();
    let port = pending.server.server_addr().to_ip().unwrap().port();
    let state = pending.csrf.secret().clone();
    let client = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET /oauth/callback?state={state}&code=test-code HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    });
    let grant = pending.finish(Duration::from_secs(3)).unwrap();
    assert_eq!(grant.code.secret(), "test-code");
    assert_eq!(grant.provider, Provider::Microsoft);
    assert_eq!(grant.client_id, "test-client");
    let response = client.join().unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(!response.contains("test-code"));
    assert!(response.to_lowercase().contains("cache-control: no-store"));
}

#[test]
fn token_key_is_scoped_and_invalid_ids_never_touch_keyring() {
    assert!(attributes(Provider::Google, 0).is_err());
    assert!(TokenStore::save(Provider::Google, 1, "").is_err());
    assert_ne!(attributes(Provider::Google, 1).unwrap(), attributes(Provider::Microsoft, 1).unwrap());
    assert_ne!(attributes(Provider::Google, 1).unwrap(), attributes(Provider::Google, 2).unwrap());
}
