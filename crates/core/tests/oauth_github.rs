use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use futures::executor::block_on;
use myelin_core::repository::remote::{
    Error, GitHub, HttpClient, Remote, Request, Response, Result, TokenProvider,
    oauth::{
        AuthBrowser, ClientConfig, CredentialStore, GitHubCredentials, OAuthTokens, TOKEN_URL,
        authorize, exchange_code, parse_redirect, pkce_challenge, refresh_credentials, sign_in,
    },
};
use serde_json::json;

const REDIRECT: &str = "http://127.0.0.1:5000/oauth/callback";
const NOW: u64 = 1_000_000;

type Hook = Rc<RefCell<Option<Box<dyn Fn()>>>>;

#[derive(Clone, Default)]
struct Fake {
    token_replies: Rc<RefCell<VecDeque<serde_json::Value>>>,
    requests: Rc<RefCell<Vec<Request>>>,
    during_refresh: Hook,
}

impl HttpClient for Fake {
    async fn sleep(&self, _: std::time::Duration) {}

    async fn send(&self, r: Request) -> Result<Response> {
        let body = if r.url == TOKEN_URL {
            if let Some(f) = &*self.during_refresh.borrow() {
                f();
            }
            self.token_replies.borrow_mut().pop_front().unwrap()
        } else if r
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer fresh")
        {
            json!({"commit": {"sha": "a".repeat(40)}})
        } else {
            self.requests.borrow_mut().push(r);
            return Ok(Response {
                status: 401,
                headers: vec![],
                body: b"{}".to_vec(),
            });
        };
        if r.url == TOKEN_URL {
            self.requests.borrow_mut().push(r);
        }
        Ok(Response {
            status: 200,
            headers: vec![],
            body: serde_json::to_vec(&body).unwrap(),
        })
    }
}

fn form(r: &Request) -> Vec<(String, String)> {
    String::from_utf8(r.body.clone())
        .unwrap()
        .split('&')
        .map(|p| {
            p.split_once('=')
                .map(|(k, v)| (k.into(), v.into()))
                .unwrap()
        })
        .collect()
}

fn field(r: &Request, key: &str) -> String {
    form(r).into_iter().find(|(k, _)| k == key).unwrap().1
}

fn config() -> ClientConfig {
    ClientConfig {
        client_id: "id".into(),
        client_secret: "secret".into(),
    }
}

fn counter() -> impl FnMut(&mut [u8]) {
    let mut n = 0u8;
    move |b| {
        n += 1;
        b.fill(n);
    }
}

struct Browser {
    seen: RefCell<Option<String>>,
}

impl AuthBrowser for Browser {
    fn redirect_uri(&self) -> String {
        REDIRECT.into()
    }

    async fn open(&self, url: &str) -> Result<()> {
        *self.seen.borrow_mut() = Some(url.into());
        Ok(())
    }

    async fn redirect(&self) -> Result<String> {
        let url = self.seen.borrow().clone().unwrap();
        let state = url
            .split('&')
            .find_map(|p| p.strip_prefix("state="))
            .unwrap();
        Ok(format!("{REDIRECT}?code=the%20code&state={state}"))
    }
}

#[test]
fn full_code_flow_binds_the_code_to_the_verifier() {
    let http = Fake::default();
    http.token_replies.borrow_mut().push_back(json!({"access_token": " tok ", "refresh_token": "r1", "expires_in": 3600, "refresh_token_expires_in": 7200}));
    let browser = Browser {
        seen: RefCell::new(None),
    };
    let creds = block_on(sign_in(&http, &browser, &config(), &mut counter(), NOW)).unwrap();
    assert_eq!(
        creds,
        GitHubCredentials {
            access_token: "tok".into(),
            refresh_token: Some("r1".into()),
            expires_at: Some(NOW + 3_600_000),
            refresh_expires_at: Some(NOW + 7_200_000)
        }
    );

    let url = browser.seen.borrow().clone().unwrap();
    let challenge = url
        .split('&')
        .find_map(|p| p.strip_prefix("code_challenge="))
        .unwrap();
    let req = &http.requests.borrow()[0];
    assert_eq!(pkce_challenge(&field(req, "code_verifier")), challenge);
    assert_eq!(field(req, "code"), "the%20code");
    assert_eq!(field(req, "client_secret"), "secret");
}

#[test]
fn a_redirect_with_the_wrong_state_or_an_error_is_rejected() {
    let (_, session) = authorize(&config(), REDIRECT, &mut counter());
    let bad = format!("{REDIRECT}?code=c&state=other");
    assert!(
        matches!(parse_redirect(&bad, &session.state), Err(Error::Invalid(m)) if m.contains("state"))
    );
    let denied = format!(
        "{REDIRECT}?error=access_denied&error_description=No+way&state={}",
        session.state
    );
    assert!(
        matches!(parse_redirect(&denied, &session.state), Err(Error::Invalid(m)) if m.contains("access_denied") && m.contains("No way"))
    );
    assert!(
        parse_redirect(
            &format!("{REDIRECT}?state={}", session.state),
            &session.state
        )
        .is_err()
    );
}

#[test]
fn a_failed_exchange_surfaces_the_provider_error() {
    let http = Fake::default();
    http.token_replies
        .borrow_mut()
        .push_back(json!({"error": "bad_verification_code", "error_description": "expired"}));
    let (_, session) = authorize(&config(), REDIRECT, &mut counter());
    let e = block_on(exchange_code(&http, &config(), &session, "c", NOW)).unwrap_err();
    assert!(e.to_string().contains("bad_verification_code"));
}

#[test]
fn pkce_challenge_matches_the_rfc_7636_vector() {
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

fn stale() -> GitHubCredentials {
    GitHubCredentials {
        access_token: "stale".into(),
        refresh_token: Some("r1".into()),
        expires_at: Some(1),
        refresh_expires_at: Some(NOW + 1000),
    }
}

#[test]
fn refresh_rotates_the_pair_and_a_revoked_token_is_an_auth_error() {
    let http = Fake::default();
    http.token_replies.borrow_mut().extend([
        json!({"access_token": "fresh", "refresh_token": "r2", "expires_in": 60}),
        json!({"error": "bad_refresh_token"}),
        json!({"access_token": "fresh"}),
    ]);
    let next = block_on(refresh_credentials(&http, &config(), &stale(), NOW)).unwrap();
    assert_eq!(
        (next.access_token.as_str(), next.refresh_token.as_deref()),
        ("fresh", Some("r2"))
    );
    assert_eq!(field(&http.requests.borrow()[0], "refresh_token"), "r1");
    assert!(matches!(
        block_on(refresh_credentials(&http, &config(), &stale(), NOW)),
        Err(Error::Auth)
    ));
    assert!(matches!(
        block_on(refresh_credentials(&http, &config(), &stale(), NOW)),
        Err(Error::Invalid(_))
    ));

    let lapsed = GitHubCredentials {
        refresh_expires_at: Some(NOW),
        ..stale()
    };
    assert!(matches!(
        block_on(refresh_credentials(&http, &config(), &lapsed, NOW)),
        Err(Error::Auth)
    ));
    let none = GitHubCredentials {
        refresh_token: None,
        ..stale()
    };
    assert!(matches!(
        block_on(refresh_credentials(&http, &config(), &none, NOW)),
        Err(Error::Auth)
    ));
}

#[derive(Clone, Default)]
struct Store(Rc<RefCell<Option<GitHubCredentials>>>);

impl CredentialStore for Store {
    fn save(&self, c: &GitHubCredentials) -> Result<()> {
        *self.0.borrow_mut() = Some(c.clone());
        Ok(())
    }

    fn load(&self) -> Result<Option<GitHubCredentials>> {
        Ok(self.0.borrow().clone())
    }

    fn clear(&self) -> Result<()> {
        *self.0.borrow_mut() = None;
        Ok(())
    }
}

fn vault(c: GitHubCredentials) -> Store {
    Store(Rc::new(RefCell::new(Some(c))))
}

fn live() -> GitHubCredentials {
    GitHubCredentials {
        expires_at: Some(NOW + 3_600_000),
        ..stale()
    }
}

fn refreshed() -> serde_json::Value {
    json!({"access_token": "fresh", "refresh_token": "r2", "expires_in": 3600})
}

#[test]
fn a_401_refreshes_through_the_store_and_the_retry_uses_the_new_token() {
    let http = Fake::default();
    http.token_replies
        .borrow_mut()
        .push_back(json!({"access_token": "fresh", "refresh_token": "r2", "expires_in": 60}));
    let store = vault(live());
    let tokens = OAuthTokens::new(http.clone(), store.clone(), config(), || NOW, live());
    let gh = GitHub::new(http, tokens, "o", "r", "main").unwrap();
    assert_eq!(block_on(gh.head()).unwrap(), "a".repeat(40));
    let saved = store.0.borrow().clone().unwrap();
    assert_eq!(
        (
            saved.access_token.as_str(),
            saved.refresh_token.as_deref(),
            saved.expires_at
        ),
        ("fresh", Some("r2"), Some(NOW + 60_000))
    );
}

#[test]
fn a_token_near_expiry_is_refreshed_before_use() {
    let http = Fake::default();
    http.token_replies.borrow_mut().push_back(refreshed());
    let soon = GitHubCredentials {
        expires_at: Some(NOW + 30_000),
        ..stale()
    };
    let tokens = OAuthTokens::new(http.clone(), vault(soon.clone()), config(), || NOW, soon);
    assert_eq!(block_on(tokens.token()).unwrap(), "fresh");
    assert_eq!(http.requests.borrow().len(), 1);
}

#[test]
fn concurrent_callers_share_one_refresh() {
    let http = Fake::default();
    http.token_replies.borrow_mut().push_back(refreshed());
    let tokens = OAuthTokens::new(http.clone(), vault(stale()), config(), || NOW, stale());
    let (a, b) = block_on(async { futures::join!(tokens.token(), tokens.token()) });
    assert_eq!(
        (a.unwrap().as_str(), b.unwrap().as_str()),
        ("fresh", "fresh")
    );
    assert_eq!(http.requests.borrow().len(), 1);
}

#[test]
fn credentials_stored_during_a_refresh_win_over_ours() {
    let http = Fake::default();
    http.token_replies.borrow_mut().push_back(refreshed());
    let store = vault(stale());
    let other = GitHubCredentials {
        access_token: "other".into(),
        refresh_token: Some("r9".into()),
        expires_at: Some(NOW + 3_600_000),
        refresh_expires_at: None,
    };
    let (s, o) = (store.clone(), other.clone());
    *http.during_refresh.borrow_mut() =
        Some(Box::new(move || *s.0.borrow_mut() = Some(o.clone())));
    let tokens = OAuthTokens::new(http, store.clone(), config(), || NOW, stale());
    assert_eq!(block_on(tokens.token()).unwrap(), "other");
    assert_eq!(*store.0.borrow(), Some(other));
}

#[test]
fn a_revoked_refresh_token_clears_the_store() {
    let http = Fake::default();
    http.token_replies
        .borrow_mut()
        .push_back(json!({"error": "bad_refresh_token"}));
    let store = vault(stale());
    let tokens = OAuthTokens::new(http, store.clone(), config(), || NOW, stale());
    assert!(matches!(block_on(tokens.token()), Err(Error::Auth)));
    assert!(store.0.borrow().is_none());
}

#[test]
fn a_401_that_survives_a_refresh_clears_the_store() {
    let http = Fake::default();
    http.token_replies.borrow_mut().push_back(
        json!({"access_token": "still-bad", "refresh_token": "r2", "expires_in": 3600}),
    );
    let store = vault(live());
    let tokens = OAuthTokens::new(http.clone(), store.clone(), config(), || NOW, live());
    let gh = GitHub::new(http, tokens, "o", "r", "main").unwrap();
    assert!(matches!(block_on(gh.head()), Err(Error::Auth)));
    assert!(store.0.borrow().is_none());
}
