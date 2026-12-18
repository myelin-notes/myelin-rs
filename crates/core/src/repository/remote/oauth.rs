use base64::prelude::*;
use futures::lock::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use web_time::{SystemTime, UNIX_EPOCH};

use super::{
    Error, HttpClient, Method, Request, Result, TokenProvider,
    github::{AGENT, H_ACCEPT, H_AGENT, H_TYPE, JSON},
};

pub const AUTHORIZE_URL: &str = "https://github.com/login/oauth/authorize";
pub const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const SCOPE: &str = "repo offline_access";
const FORM: &str = "application/x-www-form-urlencoded";
const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
const REDIRECT_URI: &str = "redirect_uri";
const CODE: &str = "code";
const STATE: &str = "state";
const VERIFIER: &str = "code_verifier";
const CHALLENGE: &str = "code_challenge";
const CHALLENGE_METHOD: &str = "code_challenge_method";
const S256: &str = "S256";
const SCOPE_KEY: &str = "scope";
const GRANT: &str = "grant_type";
const REFRESH_GRANT: &str = "refresh_token";
const ERROR: &str = "error";
const ERROR_DESCRIPTION: &str = "error_description";
const EARLY_MS: u64 = 60_000;
const REVOKED: [&str; 3] = ["bad_refresh_token", "invalid_grant", "expired_token"];

/// GitHub wants the secret even on the PKCE flow, so the app ships both.
pub struct ClientConfig {
    pub client_id: String,
    pub client_secret: String,
}

/// Camel-cased so a vault written by the legacy app still parses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHubCredentials {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix milliseconds.
    pub expires_at: Option<u64>,
    pub refresh_expires_at: Option<u64>,
}

/// Implemented by `client` over a user-only file on desktop and the platform keystore on mobile.
pub trait CredentialStore {
    fn save(&self, credentials: &GitHubCredentials) -> Result<()>;
    fn load(&self) -> Result<Option<GitHubCredentials>>;
    fn clear(&self) -> Result<()>;
}

/// `client` implements this over the system browser and its loopback or custom-scheme listener.
#[allow(async_fn_in_trait)]
pub trait AuthBrowser {
    /// Starts listening and returns the redirect URI to register with the authorization request.
    fn redirect_uri(&self) -> String;
    async fn open(&self, url: &str) -> Result<()>;
    /// The full URL the browser was sent back to.
    async fn redirect(&self) -> Result<String>;
}

pub struct Session {
    pub verifier: String,
    pub state: String,
    pub redirect_uri: String,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn pkce_challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

fn token(random: &mut impl FnMut(&mut [u8])) -> String {
    let mut bytes = [0u8; 32];
    random(&mut bytes);
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn encode(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| {
                b.get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok())
            })
            .flatten();
        match (b[i], hex) {
            (_, Some(v)) => (out.push(v), i += 3),
            (b'+', _) => (out.push(b' '), i += 1),
            (c, _) => (out.push(c), i += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(entries: &[(&str, &str)]) -> String {
    entries
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The URL to open and the session that must come back with the redirect.
pub fn authorize(
    config: &ClientConfig,
    redirect_uri: &str,
    random: &mut impl FnMut(&mut [u8]),
) -> (String, Session) {
    let session = Session {
        verifier: token(random),
        state: token(random),
        redirect_uri: redirect_uri.into(),
    };
    let query = form(&[
        (CLIENT_ID, &config.client_id),
        (REDIRECT_URI, redirect_uri),
        (SCOPE_KEY, SCOPE),
        (STATE, &session.state),
        (CHALLENGE, &pkce_challenge(&session.verifier)),
        (CHALLENGE_METHOD, S256),
    ]);
    (format!("{AUTHORIZE_URL}?{query}"), session)
}

/// The authorization code, once the redirect proves it answers this session's request.
pub fn parse_redirect(url: &str, expected_state: &str) -> Result<String> {
    let query = url
        .split_once('?')
        .map_or("", |(_, q)| q.split('#').next().unwrap_or(""));
    let get = |key: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| decode(v))
    };
    if let Some(e) = get(ERROR) {
        return Err(failed(&e, get(ERROR_DESCRIPTION).as_deref()));
    }
    // A foreign state means the redirect isn't answering our request, so its code isn't ours to redeem.
    if get(STATE).as_deref() != Some(expected_state) {
        return Err(Error::Invalid(
            "GitHub authorization state did not match. Start sign-in again.".into(),
        ));
    }
    get(CODE)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| Error::Invalid("GitHub authorization returned no code.".into()))
}

fn failed(error: &str, description: Option<&str>) -> Error {
    let detail = description
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("GitHub authorization failed.");
    Error::Invalid(format!("GitHub authorization failed: {error} ({detail})"))
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    refresh_token_expires_in: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn post(http: &impl HttpClient, entries: &[(&str, &str)]) -> Result<TokenResponse> {
    let headers = [(H_ACCEPT, JSON), (H_TYPE, FORM), (H_AGENT, AGENT)]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
    let r = http
        .send(Request {
            method: Method::Post,
            url: TOKEN_URL.into(),
            headers,
            body: form(entries).into_bytes(),
        })
        .await?;
    match serde_json::from_slice::<TokenResponse>(&r.body) {
        Ok(t) if (200..300).contains(&r.status) || t.error.is_some() => Ok(t),
        _ => Err(Error::Http {
            status: r.status,
            message: "GitHub token request failed".into(),
        }),
    }
}

fn credentials(t: TokenResponse, now: u64) -> Result<GitHubCredentials> {
    if let Some(e) = t.error {
        if REVOKED.contains(&e.as_str()) {
            return Err(Error::Auth);
        }
        return Err(failed(&e, t.error_description.as_deref()));
    }
    let access_token = t
        .access_token
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty());
    let access_token = access_token
        .ok_or_else(|| Error::Invalid("GitHub returned an empty access token.".into()))?;
    let at = |secs: Option<u64>| secs.map(|s| now + s * 1000);
    Ok(GitHubCredentials {
        access_token,
        refresh_token: t.refresh_token,
        expires_at: at(t.expires_in),
        refresh_expires_at: at(t.refresh_token_expires_in),
    })
}

pub async fn exchange_code(
    http: &impl HttpClient,
    config: &ClientConfig,
    session: &Session,
    code: &str,
    now: u64,
) -> Result<GitHubCredentials> {
    let entries = [
        (CLIENT_ID, config.client_id.as_str()),
        (CLIENT_SECRET, &config.client_secret),
        (CODE, code),
        (VERIFIER, &session.verifier),
        (REDIRECT_URI, &session.redirect_uri),
    ];
    credentials(post(http, &entries).await?, now)
}

/// `Error::Auth` when there is no usable refresh token, so the caller prompts for a new sign-in.
pub async fn refresh_credentials(
    http: &impl HttpClient,
    config: &ClientConfig,
    current: &GitHubCredentials,
    now: u64,
) -> Result<GitHubCredentials> {
    let refresh = current
        .refresh_token
        .as_deref()
        .filter(|_| current.refresh_expires_at.is_none_or(|t| t > now))
        .ok_or(Error::Auth)?;
    let entries = [
        (CLIENT_ID, config.client_id.as_str()),
        (CLIENT_SECRET, &config.client_secret),
        (GRANT, REFRESH_GRANT),
        (REFRESH_GRANT, refresh),
    ];
    let next = credentials(post(http, &entries).await?, now)?;
    if next.refresh_token.is_none() {
        return Err(Error::Invalid(
            "GitHub token refresh returned an incomplete token pair.".into(),
        ));
    }
    Ok(next)
}

pub async fn sign_in(
    http: &impl HttpClient,
    browser: &impl AuthBrowser,
    config: &ClientConfig,
    random: &mut impl FnMut(&mut [u8]),
    now: u64,
) -> Result<GitHubCredentials> {
    let (url, session) = authorize(config, &browser.redirect_uri(), random);
    browser.open(&url).await?;
    let code = parse_redirect(&browser.redirect().await?, &session.state)?;
    exchange_code(http, config, &session, &code, now).await
}

pub struct OAuthTokens<H, S> {
    http: H,
    store: S,
    config: ClientConfig,
    now: fn() -> u64,
    current: Mutex<GitHubCredentials>,
}

impl<H, S> OAuthTokens<H, S> {
    pub fn new(
        http: H,
        store: S,
        config: ClientConfig,
        now: fn() -> u64,
        credentials: GitHubCredentials,
    ) -> Self {
        Self {
            http,
            store,
            config,
            now,
            current: Mutex::new(credentials),
        }
    }
}

fn expiring(c: &GitHubCredentials, now: u64) -> bool {
    c.expires_at.is_some_and(|t| t <= now + EARLY_MS)
}

impl<H: HttpClient, S: CredentialStore> OAuthTokens<H, S> {
    // Runs under the lock so concurrent callers wait here and then find the fresh token.
    async fn renew(
        &self,
        current: &mut GitHubCredentials,
        rejected: Option<&str>,
    ) -> Result<String> {
        let now = (self.now)();
        // Another window may have signed in or refreshed since we last looked.
        if let Some(stored) = self.store.load()?.filter(|s| s != current) {
            *current = stored;
            if !expiring(current, now) && Some(current.access_token.as_str()) != rejected {
                return Ok(current.access_token.clone());
            }
        }
        let next = match refresh_credentials(&self.http, &self.config, current, now).await {
            Err(Error::Auth) => {
                let _ = self.store.clear();
                return Err(Error::Auth);
            }
            next => next?,
        };
        // Refresh tokens rotate, so if the vault moved meanwhile ours is the stale pair.
        if let Some(stored) = self.store.load()?.filter(|s| s != current) {
            *current = stored;
        } else {
            self.store.save(&next)?;
            *current = next;
        }
        Ok(current.access_token.clone())
    }
}

impl<H: HttpClient, S: CredentialStore> TokenProvider for OAuthTokens<H, S> {
    async fn token(&self) -> Result<String> {
        let mut current = self.current.lock().await;
        if expiring(&current, (self.now)()) {
            return self.renew(&mut current, None).await;
        }
        Ok(current.access_token.clone())
    }

    async fn refresh(&self, rejected: &str) -> Result<String> {
        let mut current = self.current.lock().await;
        if current.access_token != rejected {
            return Ok(current.access_token.clone());
        }
        self.renew(&mut current, Some(rejected)).await
    }

    fn revoked(&self) {
        let _ = self.store.clear();
    }
}
