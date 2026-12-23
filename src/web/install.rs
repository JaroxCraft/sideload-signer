//! Public install links. The token is the secret, because iOS fetches these without logging in.

use std::path::Path as FilePath;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use plist::{Dictionary, Value};
use qrcode::{Color, EcLevel, QrCode};
use tower_http::services::ServeFile;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::error::{Error, ErrorBody, Result};
use super::openapi::Binary;
use super::pages::public;
use super::{Shared, auth};
use crate::ipa::plists;
use crate::library::Build;

pub fn routes(site: &Shared) -> OpenApiRouter<Shared> {
    let download = OpenApiRouter::new()
        .routes(routes!(download_build))
        .route_layer(middleware::from_fn_with_state(site.clone(), auth::require_login));
    OpenApiRouter::new()
        .route("/i/{token}", get(page))
        .route("/i/{token}/manifest.plist", get(manifest))
        .route("/i/{token}/app.ipa", get(ipa))
        .route("/i/{token}/icon.png", get(icon))
        .route("/i/{token}/qr.svg", get(qr))
        .merge(download)
}

fn find(site: &Shared, token: &str) -> Result<Arc<Build>> {
    site.services.library.by_token(token).ok_or_else(|| Error::not_found("Unknown or deleted build"))
}

pub fn page_url(site: &Shared, build: &Build) -> String {
    format!("{}/i/{}", site.services.active().settings.public_url, build.token)
}

/// The special link that makes iOS offer to install the app.
pub fn install_url(site: &Shared, build: &Build) -> String {
    let manifest = format!("{}/manifest.plist", page_url(site, build));
    format!("itms-services://?action=download-manifest&url={}", crate::apple::api::encoded(&manifest))
}

/// Send a file, or the part of it the client asked for.
pub async fn send_file(path: &FilePath, kind: &'static str, request: Request) -> Result<Response> {
    if !path.is_file() {
        return Err(Error::not_found("This file is no longer stored"));
    }
    let mut service = ServeFile::new_with_mime(path, &kind.parse().expect("a valid type"));
    let response = service.try_call(request).await?;
    Ok(response.into_response())
}

async fn page(State(site): State<Shared>, Path(token): Path<String>) -> Response {
    match find(&site, &token) {
        Ok(build) => public::install(&site, &build).into_response(),
        Err(error) => (error.status, public::missing(&site, "Not here", &error.detail)).into_response(),
    }
}

/// What iOS reads to learn what to install and where to get it.
async fn manifest(State(site): State<Shared>, Path(token): Path<String>) -> Result<impl IntoResponse> {
    let build = find(&site, &token)?;
    let page = page_url(&site, &build);
    let dictionary = |entries: &[(&str, Value)]| -> Value {
        entries.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect::<Dictionary>().into()
    };
    let asset = |kind: &str, file: &str| dictionary(&[("kind", kind.into()), ("url", format!("{page}/{file}").into())]);
    let mut assets = vec![asset("software-package", "app.ipa")];
    if build.has_icon {
        assets.extend([asset("display-image", "icon.png"), asset("full-size-image", "icon.png")]);
    }
    let metadata = dictionary(&[
        ("bundle-identifier", build.bundle_id.clone().into()),
        ("bundle-version", build.version.clone().into()),
        ("kind", "software".into()),
        ("title", build.name.clone().into()),
    ]);
    let item = dictionary(&[("assets", Value::Array(assets)), ("metadata", metadata)]);
    let body = plists::to_xml(&dictionary(&[("items", Value::Array(vec![item]))]));
    log::info!("Install requested for {} {}", build.name, build.version);
    Ok(([(header::CONTENT_TYPE, "application/xml")], body))
}

async fn ipa(State(site): State<Shared>, Path(token): Path<String>, request: Request) -> Result<Response> {
    let build = find(&site, &token)?;
    send_file(&site.services.library.ipa_path(&build), "application/octet-stream", request).await
}

async fn icon(State(site): State<Shared>, Path(token): Path<String>, request: Request) -> Result<Response> {
    let build = find(&site, &token)?;
    let mut response = send_file(&site.services.library.icon_path(&build), "image/png", request).await?;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(response)
}

async fn qr(State(site): State<Shared>, Path(token): Path<String>) -> Result<impl IntoResponse> {
    let build = find(&site, &token)?;
    let code = QrCode::with_error_correction_level(page_url(&site, &build), EcLevel::M)
        .map_err(|_| Error::bad_request("The public URL is too long for a QR code"))?;
    let headers = [(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "private, max-age=300")];
    Ok((headers, qr_picture(&code)))
}

/// The code as one path with a quiet border, dark on white so every camera reads it.
fn qr_picture(code: &QrCode) -> String {
    let width = code.width();
    let mut path = String::new();
    for (row, modules) in code.to_colors().chunks(width).enumerate() {
        let mut column = 0;
        while column < width {
            let run = modules[column..].iter().take_while(|module| **module == Color::Dark).count();
            if run > 0 {
                path.push_str(&format!("M{column} {row}h{run}v1h-{run}z"));
            }
            column += run.max(1);
        }
    }
    let size = width + 4;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-2 -2 {size} {size}\" shape-rendering=\"crispEdges\">\
         <path fill=\"#fff\" d=\"M-2-2h{size}v{size}h-{size}z\"/><path fill=\"#111\" d=\"{path}\"/></svg>"
    )
}

/// Download the signed IPA
///
/// Supports ranges.
#[utoipa::path(get, path = "/api/builds/{id}/download", tag = "Signed apps", params(("id" = String, Path, description = "Id of the build")), responses((status = 200, description = "The IPA", body = Binary, content_type = "application/octet-stream"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn download_build(State(site): State<Shared>, Path(id): Path<String>, request: Request) -> Result<Response> {
    let build = site.services.library.get(&id).ok_or_else(|| Error::not_found("Unknown build"))?;
    let mut response = send_file(&site.services.library.ipa_path(&build), "application/octet-stream", request).await?;
    let name = super::uploads::safe_file_name(&format!("{}-{}-signed.ipa", build.name, build.version));
    let value = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")).expect("safe names are plain text");
    response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    Ok(response)
}
