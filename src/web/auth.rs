//! A single password and a signed session cookie.
//!
//! The service has one owner, so there are no user accounts. The session key is derived from the
//! password: changing it logs out every browser. A cookie is `<expiry>.<signature>`, so nothing about
//! sessions is stored.
//!
//! Before a password is set, a one-time code in `private/setup-code` works as the password until the
//! owner chooses a real one. While nothing is stored yet, the login page fills it in by itself, so the
//! first visitor chooses the password. Once there are credentials or apps, only someone who can read
//! the file on the server may do that.

use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::{hmac, pbkdf2};
use serde::Deserialize;

use super::error::Error;
use super::pages::public;
use super::{Shared, Site, blocking};
use crate::config::{MINIMUM_PASSWORD_LENGTH, Settings, Values, write_private};
use crate::same_secret;

const COOKIE: &str = "session";
/// Many rounds make guessing a stolen hash slow.
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const SLOW_DOWN_GUESSING: Duration = Duration::from_millis(1500);
const LARGEST_LOGIN_FORM: usize = 8 * 1024;
/// A stolen API token must not be able to change the credentials or make more tokens.
const BROWSER_ONLY: [&str; 3] = ["/api/settings", "/api/token", "/api/setup/"];

fn scramble(secret: &[u8], salt: &[u8]) -> [u8; 32] {
    let mut output = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, salt, secret, &mut output);
    output
}

/// `<random salt>:<scrambled password>`, both in hexadecimal. Takes a moment on purpose.
pub fn hash_password(password: &str) -> String {
    let salt = crate::random_bytes::<16>();
    format!("{}:{}", hex::encode(salt), hex::encode(scramble(password.as_bytes(), &salt)))
}

pub struct Auth {
    /// From the environment, or the setup code.
    password: String,
    /// Set in the settings page.
    hash: String,
    pub setup: bool,
    /// Whether the login page may fill in the setup code.
    open: bool,
    key: hmac::Key,
    secure: bool,
    /// Unless configured, cookies are also marked secure whenever the page came over HTTPS.
    auto_secure: bool,
    max_age: u64,
}

impl Auth {
    pub fn new(settings: &Settings) -> io::Result<Auth> {
        let mut password = settings.app_password.clone();
        let hash = if password.is_empty() { settings.password_hash.clone() } else { String::new() };
        let setup = password.is_empty() && hash.is_empty();
        let setup_file = settings.private_dir().join("setup-code");
        let key = if setup {
            password = URL_SAFE_NO_PAD.encode(crate::random_bytes::<18>());
            write_private(&setup_file, format!("{password}\n").as_bytes())?;
            log::info!("No password is set yet. Open this service in a browser to set it up.");
            crate::random_bytes::<32>().to_vec()
        } else {
            let _ = std::fs::remove_file(&setup_file);
            // The salt keeps sessions valid across restarts, but not between instances sharing a password.
            let salt_file = settings.private_dir().join("session-salt");
            let salt = match std::fs::read(&salt_file) {
                Ok(salt) => salt,
                Err(_) => {
                    let salt = crate::random_bytes::<32>().to_vec();
                    write_private(&salt_file, &salt)?;
                    salt
                }
            };
            let secret = if password.is_empty() { &hash } else { &password };
            scramble(secret.as_bytes(), &salt).to_vec()
        };
        Ok(Auth {
            password,
            hash,
            setup,
            open: setup && settings.is_fresh(),
            key: hmac::Key::new(hmac::HMAC_SHA256, &key),
            secure: settings.cookie_secure,
            auto_secure: !settings.is_locked("COOKIE_SECURE"),
            max_age: settings.session_days as u64 * 86400,
        })
    }

    /// The setup code, if the login page may fill it in. It also proves that the form came from our own
    /// page: other sites can send one, but cannot read this.
    fn open_code(&self) -> Option<&str> {
        self.open.then_some(&*self.password)
    }

    fn check_password(&self, candidate: &str) -> bool {
        if self.hash.is_empty() {
            return !self.password.is_empty() && same_secret(candidate.as_bytes(), self.password.as_bytes());
        }
        let Some((salt, expected)) = self.hash.split_once(':') else { return false };
        let (Ok(salt), Ok(expected)) = (hex::decode(salt), hex::decode(expected)) else { return false };
        pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, &salt, candidate.as_bytes(), &expected).is_ok()
    }

    pub fn cookie(&self, https: bool) -> HeaderValue {
        let expires = (now() + self.max_age).to_string();
        let signature = hex::encode(hmac::sign(&self.key, expires.as_bytes()));
        let secure = if self.secure || (self.auto_secure && https) { "; Secure" } else { "" };
        let cookie =
            format!("{COOKIE}={expires}.{signature}; HttpOnly; Max-Age={}; Path=/; SameSite=lax{secure}", self.max_age);
        HeaderValue::from_str(&cookie).expect("cookies are plain text")
    }

    fn is_logged_in(&self, headers: &HeaderMap) -> bool {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok());
        let session = cookies
            .flat_map(|value| value.split(';'))
            .find_map(|cookie| cookie.trim().strip_prefix(COOKIE)?.strip_prefix('='));
        let Some((expires, signature)) = session.and_then(|session| session.split_once('.')) else { return false };
        let Ok(signature) = hex::decode(signature) else { return false };
        expires.parse::<u64>().is_ok_and(|moment| moment > now())
            && hmac::verify(&self.key, expires.as_bytes(), &signature).is_ok()
    }
}

fn now() -> u64 {
    jiff::Timestamp::now().as_second().max(0) as u64
}

/// Every token starts with this, so it is recognised when it turns up somewhere.
const TOKEN_PREFIX: &str = "sls_";

/// A new API token and what is stored of it. Tokens are long and random, so one round of hashing is enough.
pub fn new_token() -> (String, String) {
    let token = TOKEN_PREFIX.to_owned() + &URL_SAFE_NO_PAD.encode(crate::random_bytes::<32>());
    let hash = token_hash(&token);
    (token, hash)
}

fn token_hash(token: &str) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, token.as_bytes()))
}

/// Pages send visitors to the login; API calls get an error. Runs before any body is read.
pub async fn require_login(State(site): State<Shared>, request: Request, next: Next) -> Response {
    let refused = |status, detail: &str| Error::new(status, detail).into_response();
    let (path, headers) = (request.uri().path(), request.headers());
    if let Some(credentials) = headers.get(header::AUTHORIZATION).filter(|_| path.starts_with("/api/")) {
        let token = credentials.to_str().unwrap_or_default().strip_prefix("Bearer ").unwrap_or_default();
        let stored = &site.services.active().settings.api_token;
        if stored.is_empty() || !same_secret(token_hash(token).as_bytes(), stored.as_bytes()) {
            let client = super::client(&site, headers, super::peer(request.extensions()));
            log::warn!("Unknown API token from {}", client.address);
            return refused(StatusCode::UNAUTHORIZED, "Unknown API token");
        }
        if BROWSER_ONLY.iter().any(|start| path.starts_with(start)) {
            return refused(StatusCode::FORBIDDEN, "This needs a login in the browser, not a token");
        }
        return next.run(request).await;
    }
    if !site.auth().is_logged_in(headers) {
        if path.starts_with("/api/") || path.starts_with("/partials/") {
            return refused(StatusCode::UNAUTHORIZED, "Not logged in");
        }
        let target = crate::apple::api::encoded(&destination(path));
        return Redirect::to(&format!("/login?next={target}")).into_response();
    }
    // Other sites cannot add this header to a request, so it proves the call came from our own pages.
    let safe = matches!(*request.method(), Method::GET | Method::OPTIONS);
    if !safe && headers.get("x-requested-with").is_none_or(|value| value != "sideload-signer") {
        return refused(StatusCode::FORBIDDEN, "Missing X-Requested-With header");
    }
    next.run(request).await
}

/// Where to go after logging in: only ever one of our own pages.
fn destination(path: &str) -> String {
    let is_id =
        |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    let known = matches!(path, "/jobs" | "/settings" | "/settings/apps" | "/settings/access" | "/status" | "/api")
        || ["/jobs/", "/builds/"].iter().any(|prefix| path.strip_prefix(prefix).is_some_and(is_id));
    if known { path.to_owned() } else { "/".to_owned() }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/login", get(login_page).post(login).layer(DefaultBodyLimit::max(LARGEST_LOGIN_FORM)))
        .route("/logout", post(logout))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LoginQuery {
    next: String,
    failed: u8,
}

async fn login_page(State(site): State<Shared>, Query(query): Query<LoginQuery>) -> impl IntoResponse {
    let auth = site.auth();
    public::login(&site, auth.setup, auth.open_code(), &destination(&query.next), query.failed)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LoginForm {
    password: String,
    new_password: String,
    next: String,
}

/// On the very first login the password is the setup code, and `new_password` becomes the real one.
async fn login(
    State(site): State<Shared>, headers: HeaderMap, extensions: Extensions, Form(form): Form<LoginForm>,
) -> Response {
    let client = super::client(&site, &headers, super::peer(&extensions));
    let mut target = destination(&form.next);

    let mut auth = site.auth();
    let correct = {
        let Ok(_turn) = site.login_checks.acquire().await else { return Redirect::to("/login").into_response() };
        let (auth, password) = (auth.clone(), form.password);
        let correct = blocking(move || auth.check_password(&password)).await;
        if !correct {
            log::warn!("Failed login from {}", client.address);
            tokio::time::sleep(SLOW_DOWN_GUESSING).await; // while holding the turn, so guesses queue up
        }
        correct
    };
    if !correct {
        return Redirect::to(&format!("/login?failed=1&next={}", crate::apple::api::encoded(&target))).into_response();
    }
    if auth.setup {
        let reused = same_secret(form.new_password.as_bytes(), auth.password.as_bytes());
        if form.new_password.chars().count() < MINIMUM_PASSWORD_LENGTH || reused {
            return Redirect::to("/login?failed=2").into_response();
        }
        let password = form.new_password;
        let hash = blocking(move || hash_password(&password)).await;
        auth = match save_first_password(&site, auth, hash).await {
            Ok(Some(new)) => new,
            Ok(None) => return Redirect::to("/login").into_response(), // someone else was faster
            Err(error) => return error.into_response(),
        };
        target = "/".into(); // shows what is left to set up
    }
    // Of the login that was checked: the password may have been changed since.
    let cookie = auth.cookie(client.https);
    ([(header::SET_COOKIE, cookie)], Redirect::to(&target)).into_response()
}

async fn logout() -> impl IntoResponse {
    let cookie = format!("{COOKIE}=; HttpOnly; Max-Age=0; Path=/; SameSite=lax");
    ([(header::SET_COOKIE, cookie)], Redirect::to("/login"))
}

/// Save new settings and start using them. A new password logs every other browser out.
/// `headers` are those of the request. Returns the login that is valid from now on.
pub async fn save_settings(
    site: &Shared, headers: &HeaderMap, changes: Values, uploads: std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<Arc<Auth>, Error> {
    while_logged_in(site, headers, move |site| save(site, changes, uploads)).await
}

/// Change something that only the owner may, while nobody can change the password. A request can take long
/// to arrive. A new password in the meantime ended its session, which must not get back in through a new
/// cookie, password, token or key.
pub async fn while_logged_in<T: Send + 'static>(
    site: &Shared, headers: &HeaderMap, change: impl FnOnce(&Site) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (site, headers) = (site.clone(), headers.clone());
    blocking(move || {
        let _turn = site.saving.lock().unwrap();
        if !site.auth().is_logged_in(&headers) {
            return Err(Error::new(StatusCode::UNAUTHORIZED, "Not logged in"));
        }
        change(&site)
    })
    .await
}

/// Returns None if a password was set since `auth` was read, which then stays.
async fn save_first_password(site: &Shared, auth: Arc<Auth>, hash: String) -> Result<Option<Arc<Auth>>, Error> {
    let site = site.clone();
    blocking(move || {
        let _turn = site.saving.lock().unwrap();
        if !Arc::ptr_eq(&auth, &site.auth()) {
            return Ok(None);
        }
        save(&site, Values::from([("password_hash".to_owned(), hash)]), Default::default()).map(Some)
    })
    .await
}

fn save(
    site: &Site, changes: Values, uploads: std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<Arc<Auth>, Error> {
    site.services.configure(changes, uploads).map_err(Error::bad_request)?;
    let auth = Arc::new(Auth::new(&site.services.active().settings)?);
    *site.auth.write().unwrap() = auth.clone();
    Ok(auth)
}
