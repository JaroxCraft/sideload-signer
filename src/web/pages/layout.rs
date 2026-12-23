//! The frame around every page: the list of apps on the left, the selected thing on the right.
//! On a phone each half is a screen of its own.

use std::sync::Arc;

use maud::{DOCTYPE, Html, html};

use super::format::{bytes, date_text, days, urgency};
use super::parts::{build_icon, job_icon, text};
use crate::count;
use crate::jobs::JobState;
use crate::web::Site;
use crate::web::install::install_url;

/// What the right half shows; decides which entry of the list is marked.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Place<'a> {
    #[default]
    Start,
    App(&'a str),
    Job(&'a str),
    Activity,
    Settings,
    Status,
    Docs,
}

pub fn head(site: &Site, title: &str) -> Html {
    let version = &site.asset_version;
    html! {
        meta charset="utf-8";
        meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
        meta name="color-scheme" content="dark light";
        meta name="theme-color" content="#0f0f0f" media="(prefers-color-scheme: dark)";
        meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)";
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
    let current = |wanted: Place| (place == wanted).then_some("page");
    html! {
        (DOCTYPE)
        html lang="en" {
            head { (head(site, &format!("{title} · Sideload Signer"))) }
            body class=(if place == Place::Start { "split at-list" } else { "split at-detail" }) {
                div class="side" {
                    h1 class="spoken" { "Apps" }
                    header {
                        a class="brand" href="/" { (brand_mark()) "Sideload Signer" }
                        nav aria-label="Main" {
                            a href="/jobs" aria-current=[current(Place::Activity)] { "Activity" }
                            a href="/settings" aria-current=[current(Place::Settings)] { "Settings" }
                        }
                    }
                    (upload_area(site))
                    div id="list" class="list" data-refresh="/partials/list" { (list(site, place)) }
                    footer id="health" { (health(site)) }
                }
                main class="detail" {
                    a class="back" href="/" { (chevron_left()) "Apps" }
                    @if site.inspection_only() {
                        p class="notice" { "Development mode without credentials: apps can be read but not signed. " a href="/settings" { "Set up signing" } }
                    }
                    (content)
                }
            }
        }
    }
}

pub fn brand_mark() -> Html {
    Html::from_already_escaped(include_str!("../../../static/favicon.svg").to_owned())
}

pub fn chevron_left() -> Html {
    html! { svg viewBox="0 0 24 24" aria-hidden="true" { path d="m14.5 5.5-6.5 6.5 6.5 6.5" {} } }
}

pub fn upload_area(site: &Site) -> Html {
    let limit = bytes(site.services.active().settings.max_upload_bytes());
    let usable = site.services.ready() || site.inspection_only();
    html! {
        div id="upload" class="upload" {
            @if usable {
                button type="button" class="drop" id="choose" disabled data-ready {
                    strong { span class="not-ios" { "Drop an IPA to sign it" } span class="ios" { "Choose an IPA to sign" } }
                    span { span class="not-ios" { "or choose a file, " } "up to " (limit) }
                }
                input type="file" id="file" accept=".ipa" data-ios-accept="application/octet-stream" hidden;
            } @else {
                a class="drop" href="/settings" { strong { "Set up signing" } span { "Add your certificate and Apple key first" } }
            }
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
}

/// Unfinished jobs and the apps. Fetched again every moment while something is running.
pub fn list(site: &Arc<Site>, place: Place) -> Html {
    let jobs = site.services.store.all();
    let active: Vec<_> = jobs.iter().filter(|job| !job.state().finished()).collect();
    let apps = site.services.library.apps();
    html! {
        @if !active.is_empty() {
            ul class="rows" data-busy {
                @for handle in active {
                    @let job = handle.lock();
                    li { a class="row" href={ "/jobs/" (job.id) } aria-current=[(place == Place::Job(&job.id)).then_some("page")] {
                        (job_icon(&job.id, job.has_icon, job.title(), ""))
                        span class="what" {
                            b { (job.title()) }
                            @if job.state == JobState::Running {
                                progress max="1" value=(format!("{:.3}", job.progress())) aria-label="Progress" {}
                            } @else { small class=(if job.state == JobState::Review { "soon" } else { "" }) { (job.state.label()) } }
                        }
                    } }
                }
            }
        }
        @if apps.is_empty() {
            p class="empty" { "Signed apps appear here." }
        } @else {
            ul class="rows" {
                @for build in apps.iter().map(|builds| &builds[0]) {
                    @let left = build.days_left();
                    li {
                        a class="row" href={ "/builds/" (build.build_id) } aria-current=[(place == Place::App(&build.bundle_id)).then_some("page")] {
                            (build_icon(build, ""))
                            span class="what" {
                                b { (build.name) }
                                small { (build.version) ", " (bytes(build.size)) @if let Some(left) = left { span class={ "ios " (urgency(Some(left))) } { ", " (days(left)) } } }
                            }
                            @if let Some(left) = left { span class={ "left not-ios " (urgency(Some(left))) } { (days(left)) } }
                        }
                        a class="get ios" href=(install_url(site, build)) aria-label={ "Install " (build.name) } { "Install" }
                    }
                }
            }
        }
    }
}

/// Certificate and devices in one line. Shows a placeholder while Apple is asked.
pub fn health(site: &Arc<Site>) -> Html {
    let Some(status) = site.services.last_status() else {
        return html! { a href="/status" data-load="/partials/health" { span { "Checking the certificate" } } };
    };
    if status["configured"] == false {
        return html! { a href="/settings" { span { "Signing is not set up" } } };
    }
    let certificate = &status["certificate"];
    let left = certificate["days_left"].as_i64();
    let devices = status["devices"].as_array().map_or(0, Vec::len);
    html! {
        a href="/status" {
            @match text(certificate, "ocsp") {
                "revoked" => span class="bad" { "Certificate revoked" },
                _ => span class=(urgency(left)) { "Certificate valid until " (date_text(text(certificate, "expires"))) },
            }
            @if status["api"]["ok"] == true { span { (count(devices, "device")) } } @else { span class="bad" { "Apple not reachable" } }
        }
    }
}

pub fn alone(site: &Site, title: &str, class: &str, content: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" { head { (head(site, title)) } body class="alone" { main class=(class) { (content) } } }
    }
}
