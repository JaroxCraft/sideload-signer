//! The style sheet, scripts and font. Built from `frontend/` and packed into the program.

use std::borrow::Cow;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use ring::digest::{Context, SHA256};
use serde_json::json;

use super::Shared;
use super::error::Error;

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/static/");

macro_rules! files {
    ($($name:literal: $kind:literal),* $(,)?) => {
        &[$(($name, $kind, include_bytes!(concat!("../../static/", $name)))),*]
    };
}

/// Name, media type and contents.
static FILES: &[(&str, &str, &[u8])] = files! {
    "app.css": "text/css",
    "app.js": "text/javascript",
    "device.js": "text/javascript",
    "favicon.svg": "image/svg+xml",
    "onest.woff2": "font/woff2",
    "reference.css": "text/css",
    "reference.js": "text/javascript",
    "scalar.js.gz": "text/javascript",
    "licenses.txt": "text/plain",
};

/// Debug builds read the files from disk each time, so changes show without a rebuild.
fn read(name: &str) -> Option<(&'static str, Cow<'static, [u8]>)> {
    if cfg!(debug_assertions) && name == "development.js" {
        return Some(("text/javascript", std::fs::read(format!("{FOLDER}{name}")).ok()?.into()));
    }
    let (name, kind, packed) = FILES.iter().find(|(known, ..)| *known == name)?;
    let current = if cfg!(debug_assertions) { std::fs::read(format!("{FOLDER}{name}")).ok() } else { None };
    Some((kind, current.map_or(Cow::Borrowed(*packed), Cow::Owned)))
}

fn fingerprint(ending: &str) -> String {
    let mut hasher = Context::new(&SHA256);
    for (name, ..) in FILES.iter().filter(|(name, ..)| name.ends_with(ending)) {
        hasher.update(&read(name).expect("a known file").1);
    }
    hex::encode(&hasher.finish().as_ref()[..6])
}

/// Changes whenever any file does, so its address does too and browsers fetch it again.
pub fn version() -> String {
    fingerprint("")
}

pub fn routes(development: bool) -> Router<Shared> {
    let router = Router::new().route("/static/{name}", get(serve));
    if development { router.route("/__dev/revision", get(revision)) } else { router }
}

async fn serve(State(site): State<Shared>, Path(name): Path<String>, uri: Uri) -> Response {
    let Some((kind, content)) = read(&name) else { return Error::not_found("No such file").into_response() };
    // An address with a version names one state of the file for good; the font and favicon have none.
    let versioned = uri.query().is_some_and(|query| query.starts_with("v="));
    let caching = match (site.development, versioned) {
        (true, _) => "no-cache",
        (false, true) => "public, max-age=31536000, immutable",
        (false, false) => "public, max-age=604800",
    };
    let mut response = ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, caching)], content).into_response();
    // Large files are compressed once, when they are built. Every browser reads them.
    if name.ends_with(".gz") {
        response.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

/// What the development script compares to know when to reload.
async fn revision() -> impl IntoResponse {
    static STARTED: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::random_hex(8));
    axum::Json(json!({"css": fingerprint(".css"), "code": format!("{}-{}", *STARTED, fingerprint(".js"))}))
}
