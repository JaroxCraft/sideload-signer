//! The style sheet, scripts and font. Built from `frontend/` and packed into the program.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rust_embed::RustEmbed;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::Shared;
use super::error::Error;

/// Debug builds read the files from disk each time, so changes show without a rebuild.
#[derive(RustEmbed)]
#[folder = "static/"]
struct Files;

fn fingerprint(wanted: impl Fn(&str) -> bool) -> String {
    let mut names: Vec<_> = Files::iter().filter(|name| wanted(name)).collect();
    names.sort();
    let mut hasher = Sha256::new();
    for name in names {
        if let Some(file) = Files::get(&name) {
            hasher.update(name.as_bytes());
            hasher.update([0]);
            hasher.update(file.metadata.sha256_hash());
        }
    }
    hex::encode(&hasher.finalize()[..6])
}

/// Changes whenever any file does, so its address does too and browsers fetch it again.
pub fn version() -> String {
    fingerprint(|_| true)
}

pub fn routes(development: bool) -> Router<Shared> {
    let router = Router::new().route("/static/{name}", get(serve));
    if development { router.route("/__dev/revision", get(revision)) } else { router }
}

async fn serve(State(site): State<Shared>, Path(name): Path<String>, uri: Uri) -> Response {
    let Some(file) = Files::get(&name) else { return Error::not_found("No such file").into_response() };
    let kind = mime_guess::from_path(&name).first_or_octet_stream();
    // An address with a version names one state of the file for good; the font and favicon have none.
    let versioned = uri.query().is_some_and(|query| query.starts_with("v="));
    let caching = match (site.development, versioned) {
        (true, _) => "no-cache",
        (false, true) => "public, max-age=31536000, immutable",
        (false, false) => "public, max-age=604800",
    };
    ([(header::CONTENT_TYPE, kind.as_ref()), (header::CACHE_CONTROL, caching)], file.data).into_response()
}

/// What the development script compares to know when to reload.
async fn revision() -> impl IntoResponse {
    static STARTED: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::random_hex(8));
    axum::Json(json!({
        "css": fingerprint(|name| name.ends_with(".css")),
        "code": format!("{}-{}", *STARTED, fingerprint(|name| name.ends_with(".js"))),
    }))
}
