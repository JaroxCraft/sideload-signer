//! The start page: what needs attention, all apps, what happened lately and how signing is doing.

use std::sync::Arc;

use maud::{Html, html};

use super::activity::entries;
use super::app::lifetime;
use super::format::{ENDS_SOON_DAYS, bytes, days, urgency};
use super::layout::{upload_limit, usable};
use super::parts::{build_icon, file_label, icon, resign_button};
use super::setup;
use super::status::summary;
use crate::apple::provisioning::can_be_extended;
use crate::count;
use crate::library::Build;
use crate::web::Site;
use crate::web::install::install_url;

const RECENT: usize = 5;

pub fn home(site: &Arc<Site>) -> Html {
    let apps = site.services.library.apps();
    if apps.is_empty() && !site.services.is_set_up() {
        return setup::setup(site);
    }
    let newest: Vec<&Arc<Build>> = apps.iter().map(|builds| &builds[0]).collect();
    let next = newest.iter().filter_map(|build| Some((build.days_left()?, build))).min_by_key(|(left, _)| *left);
    let urgent: Vec<_> = newest
        .iter()
        .filter_map(|build| Some((build, build.days_left()?)))
        .filter(|(_, left)| *left < ENDS_SOON_DAYS)
        .collect();
    let certificate = site.services.active().identity.clone();
    let extendable = |build: &Build| match (&certificate, build.expires()) {
        (Some(certificate), Some(end)) => can_be_extended(end, certificate.expires),
        _ => true,
    };
    html! {
        header class="top" {
            h1 { "Apps" }
            p {
                @if newest.is_empty() { "None yet. Add an IPA to sign your first one." } @else { (count(newest.len(), "app")) }
                @if let Some((left, build)) = next {
                    @if left < 0 { ". " (build.name) " has expired" } @else { ". " (build.name) " expires first, in " (days(left)) }
                }
            }
        }
        @if !urgent.is_empty() {
            section class="card attention" {
                h2 { (icon!("triangle-alert")) "Ending soon" }
                ul class="lines" { @for (build, left) in urgent { li class="row" {
                    (build_icon(build, "small"))
                    p class="what" {
                        b { (build.name) }
                        small {
                            @if left < 0 { "Expired, it no longer opens" } @else { "Stops opening in " (days(left)) }
                            @if !extendable(build) { ". Signing again does not help, because your certificate ends then too." }
                        }
                    }
                    @if !extendable(build) { a class="button" href="/settings" { "Replace the certificate" } }
                    @else if build.has_source { (resign_button(build)) } @else { a class="button" href={ "/builds/" (build.build_id) } { "Show" } }
                } } }
            }
        }
        ul class="tiles" {
            @if usable(site) { li class="add-tile" { (add_tile(site)) } }
            @for build in &newest { li class="tile" {
                a href={ "/builds/" (build.build_id) } {
                    (build_icon(build, "big"))
                    b { (build.name) }
                    small { @if build.fixes.is_empty() { (build.version) span class="size" { ", " (bytes(build.size)) } } @else { span class="soon" { "One step left at Apple" } } }
                    (file_label(&build.source))
                    @if let Some(left) = build.days_left() {
                        span class={ "life " (urgency(Some(left))) } { (lifetime(build)) (days(left)) @if left >= 0 { " left" } }
                    }
                }
                a class="button ios" href=(install_url(site, build)) aria-label={ "Install " (build.name) } { "Install" }
            } }
        }
        div class="halves" {
            section class="card" {
                header { h2 { "Recent activity" } a href="/jobs" { "Show all" (icon!("chevron-right")) } }
                (entries(site, RECENT))
            }
            section class="card" {
                header { h2 { "Signing" } a href="/status" { "Details" (icon!("chevron-right")) } }
                (summary(site))
            }
        }
    }
}

fn add_tile(site: &Site) -> Html {
    html! {
        button type="button" class="add" data-choose disabled data-ready {
            (icon!("plus"))
            b { "Sign an app" }
            small { span class="not-ios" { "Drop an IPA here or choose one, " } span class="ios" { "Choose an IPA, " } "up to " (upload_limit(site)) }
        }
    }
}
