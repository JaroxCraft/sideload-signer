//! What the setup on the start page needs beyond the settings: a tested key, a certificate and devices.
//! Only for our own pages, so none of this is in the API documentation.

use axum::extract::{DefaultBodyLimit, Multipart, Query, State};
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{Error, Result};
use super::{Shared, Site, auth, settings};

const LONGEST_DEVICE_NAME: usize = 50;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/setup/key", post(connect).layer(DefaultBodyLimit::max(settings::LARGEST_FORM)))
        .route("/api/setup/certificate", post(certificate))
        .route("/api/setup/device", post(device))
}

/// Asks Apple, so it can take a moment.
async fn change(
    site: &Shared, headers: &HeaderMap, work: impl FnOnce(&Site) -> std::result::Result<(), String> + Send + 'static,
) -> Result<Json<Value>> {
    auth::while_logged_in(site, headers, |site| work(site).map_err(Error::bad_request)).await?;
    Ok(Json(json!({"ok": true})))
}

async fn connect(State(site): State<Shared>, headers: HeaderMap, form: Multipart) -> Result<Json<Value>> {
    let (changes, files) = settings::read(form).await?;
    // Anything else belongs to the settings page. A password, for one, also has to end the other sessions.
    let expected = |name: &String| matches!(name.as_str(), "ASC_KEY_FILE" | "ASC_KEY_ID" | "ASC_ISSUER_ID");
    if !changes.keys().chain(files.keys()).all(expected) {
        return Err(Error::bad_request("Only the team key and its IDs can be set here."));
    }
    change(&site, &headers, |site| site.services.connect_apple(changes, files)).await
}

/// The Key ID of the account that the page showed.
#[derive(Deserialize)]
struct Account {
    key: String,
}

async fn certificate(
    State(site): State<Shared>, headers: HeaderMap, Query(account): Query<Account>,
) -> Result<Json<Value>> {
    change(&site, &headers, move |site| site.services.create_certificate(&account.key)).await
}

#[derive(Deserialize)]
struct Device {
    name: String,
    udid: String,
}

/// 40 hexadecimal digits, or 8 and 16 with a dash on newer devices.
fn is_udid(text: &str) -> bool {
    let is_hex = |part: &str, length| part.len() == length && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_hex(text, 40) || text.split_once('-').is_some_and(|(chip, rest)| is_hex(chip, 8) && is_hex(rest, 16))
}

async fn device(
    State(site): State<Shared>, headers: HeaderMap, Query(account): Query<Account>, Json(device): Json<Device>,
) -> Result<Json<Value>> {
    let (name, udid) = (device.name.trim().to_owned(), device.udid.trim().to_owned());
    if name.is_empty() || name.chars().count() > LONGEST_DEVICE_NAME {
        return Err(Error::bad_request("Give the iPhone a name with up to 50 characters."));
    }
    // Apple takes months to forget a wrong one, so it is checked here first.
    if !is_udid(&udid) {
        return Err(Error::bad_request("That is not a UDID. It looks like 00008110-000A1B2C3D4E5F60."));
    }
    change(&site, &headers, move |site| site.services.add_device(&account.key, &name, &udid)).await
}
