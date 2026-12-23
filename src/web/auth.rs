//! A single password and a signed session cookie.
//!
//! The service has one owner, so there are no user accounts. The session key is derived from the
//! password: changing it logs out every browser. A cookie is `<expiry>.<signature>`, so nothing about
//! sessions is stored.
//!
//! Before a password is set, a one-time code in `private/setup-code` works as the password until the
//! owner chooses a real one.

use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::{hmac, pbkdf2};
use serde::Deserialize;

use super::error::Error;
use super::{Shared, blocking, views};
use crate::config::{MINIMUM_PASSWORD_LENGTH, Settings, Values, write_private};
use crate::same_secret;

const COOKIE: &str = "session";
/// Many rounds make guessing a stolen hash slow.
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const SLOW_DOWN_GUESSING: Duration = Duration::from_millis(1500);
const LARGEST_LOGIN_FORM: usize = 8 * 1024;

fn scramble(secret: &[u8], salt: &[u8]) -> [u8; 32] {
    let mut output = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, salt, secret, &mut output);
    output
}

/// `<random salt>:<scrambled password>`, both in hexadecimal. Takes a moment on purpose.
pub fn hash_password(password: &str) -> String {
    let salt = crate::random_bytes(16);
    format!("{}:{}", hex::encode(&salt), hex::encode(scramble(password.as_bytes(), &salt)))
}

pub struct Auth {
    /// From the environment, or the setup code.
    password: String,
    /// Set in the settings page.
    hash: String,
    pub setup: bool,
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
            password = URL_SAFE_NO_PAD.encode(crate::random_bytes(18));
            write_private(&setup_file, format!("{password}\n").as_bytes())?;
            crate::random_bytes(32)
        } else {
            let _ = std::fs::remove_file(&setup_file);
            // The salt keeps sessions valid across restarts, but not between instances sharing a password.
            let salt_file = settings.private_dir().join("session-salt");
            let salt = match std::fs::read(&salt_file) {
                Ok(salt) => salt,
                Err(_) => {
                    let salt = crate::random_bytes(32);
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
            key: hmac::Key::new(hmac::HMAC_SHA256, &key),
            secure: settings.cookie_secure,
            auto_secure: !settings.is_locked("COOKIE_SECURE"),
            max_age: settings.session_days as u64 * 86400,
        })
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

/// Pages send visitors to the login; API calls get an error. Runs before any body is read.
pub async fn require_login(State(site): State<Shared>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let is_api = path.starts_with("/api/") || path.starts_with("/partials/");
    if !site.auth().is_logged_in(request.headers()) {
        if is_api {
            return Error::new(StatusCode::UNAUTHORIZED, "Not logged in").into_response();
        }
        let target = crate::apple::api::encoded(&destination(path));
        return Redirect::to(&format!("/login?next={target}")).into_response();
    }
    // Other sites cannot add this header to a request, so it proves the call came from our own pages.
    let safe = matches!(*request.method(), Method::GET | Method::OPTIONS);
    if !safe && request.headers().get("x-requested-with").is_none_or(|value| value != "sideload-signer") {
        return Error::new(StatusCode::FORBIDDEN, "Missing X-Requested-With header").into_response();
    }
    next.run(request).await
}

/// Where to go after logging in: only ever one of our own pages.
fn destination(path: &str) -> String {
    let is_id =
        |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    let known = matches!(path, "/jobs" | "/settings" | "/status")
        || ["/jobs/", "/builds/"].iter().any(|prefix| path.strip_prefix(prefix).is_some_and(is_id));
    if known { path.to_owned() } else { "/".to_owned() }
}

pub fn routes() -> Router<Shared> {
    Router::new().route("/login", get(login_page).post(login)).route("/logout", post(logout))
}

#[derive(Deserialize)]
struct LoginQuery {
    #[serde(default)]
    next: String,
    #[serde(default)]
    failed: u8,
}

async fn login_page(State(site): State<Shared>, Query(query): Query<LoginQuery>) -> impl IntoResponse {
    views::login(&site, site.auth().setup, &destination(&query.next), query.failed)
}

#[derive(Deserialize, Default)]
struct LoginForm {
    #[serde(default)]
    password: String,
    #[serde(default)]
    new_password: String,
    #[serde(default)]
    next: String,
}

/// On the very first login the password is the setup code, and `new_password` becomes the real one.
async fn login(State(site): State<Shared>, request: Request) -> Response {
    let peer = super::peer(&request);
    let client = super::client(&site, request.headers(), peer);
    let is_form = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/x-www-form-urlencoded"));
    if !is_form {
        return Error::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Expected a login form.").into_response();
    }
    let Ok(body) = to_bytes(request.into_body(), LARGEST_LOGIN_FORM).await else {
        return Error::too_large("The login form is too large.").into_response();
    };
    let form: LoginForm = serde_urlencoded::from_bytes(&body).unwrap_or_default();
    let target = destination(&form.next);

    let auth = site.auth();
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
    let mut target = target;
    if auth.setup {
        let reused = same_secret(form.new_password.as_bytes(), auth.password.as_bytes());
        if form.new_password.chars().count() < MINIMUM_PASSWORD_LENGTH || reused {
            return Redirect::to("/login?failed=2").into_response();
        }
        let password = form.new_password;
        let hash = blocking(move || hash_password(&password)).await;
        let changes = Values::from([("password_hash".to_owned(), hash)]);
        if let Err(error) = save_settings(&site, changes, Default::default()).await {
            return error.into_response();
        }
        target = "/settings".into();
    }
    if target == "/" && !site.services.ready() {
        target = "/settings".into(); // nothing can be signed yet, so show what is left to set up
    }
    let cookie = site.auth().cookie(client.https);
    ([(header::SET_COOKIE, cookie)], Redirect::to(&target)).into_response()
}

async fn logout() -> impl IntoResponse {
    let cookie = format!("{COOKIE}=; HttpOnly; Max-Age=0; Path=/; SameSite=lax");
    ([(header::SET_COOKIE, cookie)], Redirect::to("/login"))
}

/// Save new settings and start using them. A new password logs every other browser out.
pub async fn save_settings(
    site: &Shared, changes: Values, uploads: std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    let site = site.clone();
    blocking(move || {
        site.services.configure(changes, uploads).map_err(Error::bad_request)?;
        let auth = Auth::new(&site.services.active().settings)?;
        *site.auth.write().unwrap() = std::sync::Arc::new(auth);
        Ok(())
    })
    .await
}
