//! One signed app, and what a new owner sees instead.

use std::sync::Arc;

use maud::{Html, html};

use super::format::{ago, bytes, date, date_of, days, duration, urgency, version_text};
use super::parts::{build_icon, fixes, provisioning_table, resign_button, text, verification_table, warnings};
use crate::library::Build;
use crate::web::Site;
use crate::web::install::install_url;

pub fn first_steps(site: &Site) -> Html {
    let ready = site.services.ready();
    html! {
        div class="first" {
            h1 { @if ready { "Sign your first app" } @else { "Set up signing" } }
            ol class="steps" {
                li class=[ready.then_some("done")] {
                    b { "Connect your Apple developer account" }
                    p { @if ready { "Done." } @else { "Add your distribution certificate and an App Store Connect key in " a href="/settings" { "Settings" } "." } }
                }
                li { b { "Add an IPA" } p { "Drop the file anywhere on this page. You can check its settings before anything is signed." } }
                li { b { "Install it" } p { "Scan the code with your iPhone, or open this page on the phone and tap Install." } }
            }
        }
    }
}

/// How the app is reachable for the vendor's push notifications.
pub fn notifications(build: &Build) -> &'static str {
    let main = build.verify.get("bundles").and_then(|bundles| bundles.get(0));
    let production = main.is_some_and(|main| text(main, "aps_environment") == "production");
    let renamed = !build.original_bundle_id.is_empty() && build.original_bundle_id != build.bundle_id;
    match production {
        false => "Off",
        true if renamed || build.signing_options.get("bundle_id_mode").is_some_and(|mode| mode == "app_id") => {
            "Off, because of the changed bundle ID"
        }
        true => "On",
    }
}

/// A signed app: install code, actions, facts, other versions.
pub fn build(site: &Arc<Site>, build: &Build) -> Html {
    let left = build.days_left();
    let others: Vec<_> = site
        .services
        .library
        .builds_of(&build.bundle_id)
        .into_iter()
        .filter(|other| other.build_id != build.build_id)
        .collect();
    let extensions = build.provisioning.len().saturating_sub(1);
    html! {
        article class="app" {
            div class="about" {
                div class="title" {
                    (build_icon(build, "big"))
                    div { h1 { (build.name) } p { "Version " (version_text(&build.version, &build.build)) } }
                }
                a class="button primary ios" href=(install_url(site, build)) { "Install" }
                div class="actions" {
                    @if build.has_source { (resign_button(build, false)) (resign_button(build, true)) }
                    a class="button" href={ "/api/builds/" (build.build_id) "/download" } { "Download" }
                }
                dl {
                    @if let (Some(left), Some(expires)) = (left, build.expires()) {
                        dt { "Works until" }
                        dd class=(urgency(Some(left))) {
                            (date(expires)) @if left < 0 { ", expired. Sign it again to use it." } @else { ", " (days(left)) " left" }
                            progress class="life" max="365" value=(left.clamp(0, 365)) aria-hidden="true" {}
                        }
                    }
                    dt { "Notifications" } dd { (notifications(build)) }
                    dt { "Bundle ID" } dd { (build.bundle_id) }
                    @if !build.original_bundle_id.is_empty() && build.original_bundle_id != build.bundle_id {
                        dt { "Original bundle ID" } dd { (build.original_bundle_id) }
                    }
                    dt { "Signed" }
                    dd { (ago(build.created)) @if build.signing_seconds > 0.0 { ", took " (duration(build.signing_seconds)) } }
                    dt { "Extensions" } dd { @if extensions == 0 { "None" } @else { (extensions) } }
                    dt { "Size" } dd { (bytes(build.size)) }
                    @if !build.minimum_os.is_empty() { dt { "Needs" } dd { "iOS " (build.minimum_os) } }
                    @if !build.options.is_empty() { dt { "Settings" } dd { (build.options.join(", ")) } }
                }
            }
            figure class="code-card not-ios" {
                img src={ "/i/" (build.token) "/qr.svg" } alt="QR code that opens the install page" width="336" height="336";
                figcaption { "Scan with your iPhone, tap Install" }
            }
        }
        (fixes(&build.fixes, Some(build).filter(|build| build.has_source)))
        (warnings(&build.warnings))
        @if !others.is_empty() {
            section {
                h2 { @if others.iter().all(|other| other.created < build.created) { "Earlier versions" } @else { "Other versions" } }
                ul class="versions" { @for other in &others { li { a href={ "/builds/" (other.build_id) } {
                    b { (version_text(&other.version, &other.build)) }
                    span { "Signed " (date_of(other.created)) }
                    span class="size" { (bytes(other.size)) }
                } } } }
            }
        }
        details class="more" {
            summary { "Technical details" }
            dl {
                @if !build.source.is_empty() { dt { "Uploaded file" } dd { (build.source) } }
                @if !build.changes.is_empty() { dt { "Changes" } dd { @for change in &build.changes { p { (change) } } } }
                @if site.services.store.get(&build.job_id).is_some() { dt { "Log" } dd { a href={ "/jobs/" (build.job_id) "?log=1" } { "Show what happened" } } }
            }
            (provisioning_table(&build.provisioning))
            (verification_table(&build.verify))
        }
        button type="button" class="button danger" data-delete={ "/api/builds/" (build.build_id) } data-go="/"
            data-confirm={ "Delete " (build.name) " " (build.version) "?" } data-explain="It can no longer be installed from here. Phones that have it keep it." data-yes="Delete" { "Delete this version" }
    }
}
