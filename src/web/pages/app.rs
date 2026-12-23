//! One signed app.

use std::sync::Arc;

use maud::{Html, html};

use super::format::{ago, bytes, date, date_of, days, duration, urgency, version_text};
use super::parts::{
    back, build_icon, fixes, icon, provisioning_table, resign_button, text, verification_table, warnings,
};
use crate::library::Build;
use crate::web::Site;
use crate::web::install::install_url;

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

/// How much of its time an app still has, as a bar.
pub fn lifetime(build: &Build) -> Html {
    let whole = build.expires().map_or(1.0, |end| (end.as_second() as f64 - build.created).max(1.0));
    let left = build.expires().map_or(0.0, |end| end.as_second() as f64 - crate::jobs::now());
    html! { progress max="1" value=(format!("{:.3}", (left / whole).clamp(0.0, 1.0))) aria-hidden="true" {} }
}

pub fn page(site: &Arc<Site>, build: &Build) -> Html {
    html! { (back("/", "Apps")) (content(site, build)) }
}

/// Install code, actions, facts and other versions. Also what a finished job turns into.
pub fn content(site: &Arc<Site>, build: &Build) -> Html {
    let left = build.days_left();
    let others: Vec<_> = site
        .services
        .library
        .builds_of(&build.bundle_id)
        .into_iter()
        .filter(|other| other.build_id != build.build_id)
        .collect();
    html! {
        header class="hero" {
            (build_icon(build, "huge"))
            div { h1 { (build.name) } p { "Version " (version_text(&build.version, &build.build)) ", " (bytes(build.size)) } }
            div class="actions" {
                a class="button primary ios" href=(install_url(site, build)) { "Install" }
                @if build.has_source {
                    (resign_button(build))
                    button type="button" class="button" data-post={ "/api/builds/" (build.build_id) "/resign?review=1" } { (icon!("sliders-horizontal")) "Change and sign" }
                }
                a class="button" href={ "/api/builds/" (build.build_id) "/download" } { (icon!("download")) "Download" }
            }
        }
        div class="columns" {
            div class="stack" {
                (fixes(&build.fixes, Some(build).filter(|build| build.has_source)))
                (warnings(&build.warnings))
                @if let (Some(left), Some(expires)) = (left, build.expires()) {
                    section class={ "card lifeline " (urgency(Some(left))) } {
                        h2 { @if left < 0 { "Expired" } @else { (days(left)) " left" } }
                        (lifetime(build))
                        p { span { "Signed " (date_of(build.created)) } span { @if left < 0 { "Stopped opening " } @else { "Opens until " } (date(expires)) } }
                        @if left < 0 { p { "Sign it again and install it to use it. Your data in the app stays." } }
                    }
                }
                (facts(build))
                @if !others.is_empty() {
                    section class="card" {
                        h2 { @if others.iter().all(|other| other.created < build.created) { "Earlier versions" } @else { "Other versions" } }
                        ul class="lines" { @for other in &others { li { a class="row" href={ "/builds/" (other.build_id) } {
                            b { (version_text(&other.version, &other.build)) }
                            span class="what muted" { "Signed " (date_of(other.created)) }
                            span class="muted" { (bytes(other.size)) }
                            (icon!("chevron-right"))
                        } } } }
                    }
                }
                (technical(site, build))
                section class="card danger-zone" {
                    div { h2 { "Delete this version" } p { "It can no longer be installed from here. Phones that have it keep it." } }
                    button type="button" class="button danger" data-delete={ "/api/builds/" (build.build_id) } data-go="/"
                        data-confirm={ "Delete " (build.name) " " (build.version) "?" } data-explain="It can no longer be installed from here. Phones that have it keep it." data-yes="Delete" { (icon!("trash-2")) "Delete" }
                }
            }
            figure class="code-card not-ios" {
                img src={ "/i/" (build.token) "/qr.svg" } alt="QR code that opens the install page" width="320" height="320";
                figcaption { b { "Install on your iPhone" } "Scan with the camera, then tap Install" }
            }
        }
    }
}

fn facts(build: &Build) -> Html {
    let extensions = build.provisioning.len().saturating_sub(1);
    let renamed = !build.original_bundle_id.is_empty() && build.original_bundle_id != build.bundle_id;
    html! {
        section class="card" {
            h2 { "About this version" }
            dl class="facts" {
                div { dt { "Notifications" } dd { (notifications(build)) } }
                div { dt { "Extensions" } dd { @if extensions == 0 { "None" } @else { (extensions) } } }
                @if !build.minimum_os.is_empty() { div { dt { "Needs" } dd { "iOS " (build.minimum_os) " or later" } } }
                div { dt { "Signed" } dd { (ago(build.created)) @if build.signing_seconds > 0.0 { ", took " (duration(build.signing_seconds)) } } }
                div { dt { "Changed settings" } dd { @if build.options.is_empty() { "None, all standard" } @else { (build.options.join(", ")) } } }
                div { dt { "Bundle ID" } dd { (build.bundle_id) } }
                @if renamed { div { dt { "Original bundle ID" } dd { (build.original_bundle_id) } } }
            }
        }
    }
}

fn technical(site: &Site, build: &Build) -> Html {
    html! {
        details class="card" {
            summary { "Technical details" }
            dl {
                @if !build.source.is_empty() { dt { "Uploaded file" } dd { (build.source) } }
                @if !build.changes.is_empty() { dt { "Changes" } dd { @for change in &build.changes { p { (change) } } } }
                @if site.services.store.get(&build.job_id).is_some() { dt { "Log" } dd { a href={ "/jobs/" (build.job_id) "?log=1" } { "Show what happened" } } }
            }
            (provisioning_table(&build.provisioning))
            (verification_table(&build.verify))
        }
    }
}
