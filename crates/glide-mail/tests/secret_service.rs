use glide_mail::oauth::{Provider, TokenStore};

// Run only in a private D-Bus session with an isolated Secret Service.
#[test]
#[ignore = "requires isolated D-Bus and Secret Service"]
fn secret_service_round_trips_replaces_and_deletes_fake_tokens() {
    assert_eq!(std::env::var("GLIDE_MAIL_ISOLATED_SECRET_TEST").as_deref(), Ok("1"));
    assert!(TokenStore::load(Provider::Google, 42001).unwrap().is_none());
    TokenStore::save(Provider::Google, 42001, "fake-refresh-one").unwrap();
    TokenStore::save(Provider::Microsoft, 42001, "fake-other-provider").unwrap();
    let value = TokenStore::load(Provider::Google, 42001).unwrap().unwrap();
    assert_eq!(value.secret(), "fake-refresh-one");
    assert!(!format!("{value:?}").contains("fake-refresh-one"));
    TokenStore::save(Provider::Google, 42001, "fake-refresh-two").unwrap();
    assert_eq!(TokenStore::load(Provider::Google, 42001).unwrap().unwrap().secret(), "fake-refresh-two");
    TokenStore::delete(Provider::Google, 42001).unwrap();
    assert!(TokenStore::load(Provider::Google, 42001).unwrap().is_none());
    assert_eq!(TokenStore::load(Provider::Microsoft, 42001).unwrap().unwrap().secret(), "fake-other-provider");
    TokenStore::delete(Provider::Microsoft, 42001).unwrap();
}
