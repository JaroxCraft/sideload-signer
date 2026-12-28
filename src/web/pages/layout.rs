//! The frame around every page: a sidebar with what is always needed, and the page next to it.
//! On a phone the sidebar becomes a bar at the top and tabs at the bottom.

use std::sync::Arc;

use maud::{DOCTYPE, Html, html};

use super::format::bytes;
use super::parts::{icon, job_icon, text};
use super::settings::{DOCS, PROJECT};
use crate::jobs::JobState;
use crate::web::Site;

/// Which entry of the navigation is marked.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    Apps,
    Activity,
    Settings,
}

pub fn head(site: &Site, title: &str) -> Html {
    let version = &site.asset_version;
    html! {
        meta charset="utf-8";
        meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
        meta name="color-scheme" content="dark light";
        meta name="theme-color" content="#0e0e0f" media="(prefers-color-scheme: dark)";
        meta name="theme-color" content="#f6f6f7" media="(prefers-color-scheme: light)";
        title { (title) }
        link rel="icon" href="/static/favicon.svg" type="image/svg+xml";
        link rel="preload" href="/static/onest.woff2" as="font" type="font/woff2" crossorigin;
        link rel="stylesheet" href={ "/static/app.css?v=" (version) };
        script src={ "/static/device.js?v=" (version) } {}
        script src={ "/static/app.js?v=" (version) } defer {}
        @if site.development { script src="/static/development.js" defer {} }
    }
}

pub fn shell(site: &Arc<Site>, title: &str, place: Place, content: Html) -> Html {
    let entry = |wanted: Place, address: &str, icon: Html, name: &str| {
        html! { a href=(address) aria-current=[(place == wanted).then_some("page")] { (icon) span { (name) } } }
    };
    html! {
        (DOCTYPE)
        html lang="en" {
            head { (head(site, &format!("{title} · Sideload Signer"))) }
            body class="shell" {
                aside class="side" {
                    a class="brand" href="/" { (brand_mark()) "Sideload Signer" }
                    (sign_button(site))
                    nav class="tabs" aria-label="Main" {
                        (entry(Place::Apps, "/", icon!("layout-grid"), "Apps"))
                        (entry(Place::Activity, "/jobs", icon!("history"), "Activity"))
                        // The only entry without this frame. In a tab of its own, so a running upload goes on.
                        // `opener` lets that tab close itself (see `reference.ts`).
                        a href="/api" target="_blank" rel="opener" { (icon!("braces")) span class="leaves" { "API" (icon!("arrow-up-right")) } }
                        (entry(Place::Settings, "/settings", icon!("settings"), "Settings"))
                    }
                    div id="running" class="running" data-refresh="/partials/running" { (running(site)) }
                    (transfer())
                    footer {
                        div id="health" class="health" { (health(site)) }
                        div class="links" {
                            a class="leaves" href={ (DOCS) "/" } target="_blank" rel="noopener" { "Docs" (icon!("arrow-up-right")) }
                            a class="leaves" href=(PROJECT) target="_blank" rel="noopener" { "GitHub" (icon!("arrow-up-right")) }
                            span class="version" { "v" (crate::VERSION) }
                        }
                    }
                }
                main class="page" {
                    @if site.inspection_only() {
                        p class="notice" { "Development mode without credentials: apps can be read but not signed. " a href=(setup_address(site)) { "Set up signing" } }
                    }
                    (content)
                }
                div class="drop-screen" aria-hidden="true" { div { (icon!("upload")) strong { "Drop the IPA to sign it" } } }
            }
        }
    }
}

pub fn brand_mark() -> Html {
    Html::from_already_escaped(include_str!("../../../static/favicon.svg").to_owned())
}

/// Whether an IPA can be added at all.
pub fn usable(site: &Site) -> bool {
    site.services.ready() || site.inspection_only()
}

/// The start page leads through the setup as long as there are no apps.
fn setup_address(site: &Site) -> &'static str {
    if site.services.library.apps().is_empty() { "/" } else { "/settings" }
}

pub fn sign_button(site: &Site) -> Html {
    html! {
        @if usable(site) {
            button type="button" class="button primary" data-choose disabled data-ready { (icon!("plus")) "Sign an app" }
        } @else { a class="button primary" href=(setup_address(site)) { "Set up signing" } }
    }
}

pub fn upload_limit(site: &Site) -> String {
    bytes(site.services.active().settings.max_upload_bytes())
}

/// The running upload. Part of the frame, so it stays while pages change.
fn transfer() -> Html {
    html! {
        input type="file" id="file" accept=".ipa" data-ios-accept="application/octet-stream" hidden;
        section class="transfer" id="transfer" aria-label="Upload" hidden {
            strong id="transfer-name" {}
            progress id="transfer-bar" max="1" value="0" aria-label="Uploaded" {}
            p { span id="transfer-size" {} span id="transfer-note" role="status" {} }
            div class="actions" {
                a class="button" id="transfer-open" hidden { "Continue" }
                button type="button" class="button" id="transfer-pause" { "Pause" }
                button type="button" class="button" id="transfer-cancel" { "Cancel" }
            }
        }
        p class="bad" role="alert" id="upload-error" hidden {}
    }
}

/// Everything unfinished. Fetched again every moment while there is something.
pub fn running(site: &Site) -> Html {
    let jobs = site.services.store.all();
    let active: Vec<_> = jobs.iter().filter(|job| !job.state().finished()).collect();
    html! {
        @if !active.is_empty() {
            ul data-busy { @for handle in active {
                @let job = handle.lock();
                li { a class="row" href={ "/jobs/" (job.id) } {
                    (job_icon(&job.id, job.has_icon, job.title(), "small"))
                    span class="what" {
                        b { (job.title()) }
                        @if job.state == JobState::Running {
                            progress max="1" value=(format!("{:.3}", job.progress())) aria-label="Progress" {}
                        } @else { small class=(if job.state == JobState::Review { "soon" } else { "" }) { (job.state.label()) } }
                    }
                } }
            } }
        }
    }
}

/// Whether signing works, in a few words. Shows a placeholder while Apple is asked.
pub fn health(site: &Arc<Site>) -> Html {
    let state = |class: &str, address: &str, words: &str| html! { a class=(class) href=(address) { (words) } };
    let Some(status) = site.services.last_status() else {
        return html! { a href="/status" data-load="/partials/health" { "Checking with Apple" } };
    };
    let certificate = &status["certificate"];
    let left = certificate["days_left"].as_i64().unwrap_or(0);
    match () {
        () if status["configured"] == false => state("soon", setup_address(site), "Signing is not set up"),
        () if text(certificate, "ocsp") == "revoked" => state("bad", "/status", "Certificate revoked"),
        () if left < 0 => state("bad", "/status", "Certificate expired"),
        () if status["api"]["ok"] != true => state("bad", "/status", "Apple not reachable"),
        () if left < super::format::ENDS_SOON_DAYS => state("soon", "/status", "Certificate expires soon"),
        () => state("good", "/status", "Ready to sign"),
    }
}

pub fn alone(site: &Site, title: &str, class: &str, content: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" { head { (head(site, title)) } body class="alone" {
            header class="brand" { (brand_mark()) "Sideload Signer" }
            main class=(class) { (content) }
        } }
    }
}
