//! Certificate, Apple account and the service itself.

use std::sync::Arc;

use maud::{Html, html};
use serde_json::Value;

use super::format::{ago, bytes, date_text, days, urgency};
use super::parts::{icon, text};
use super::settings::{DOCS, PROJECT};
use crate::count;
use crate::jobs::now;
use crate::web::Site;

/// Certificates of this kind are valid for a year.
const CERTIFICATE_DAYS: i64 = 365;

/// Filled in by [`status_details`] once Apple has answered.
pub fn status(refresh: bool) -> Html {
    html! {
        div data-load={ "/partials/status?refresh=" (u8::from(refresh)) } {
            div class="grid" aria-hidden="true" { @for _ in 0..3 { div class="card waiting" {} } }
            p class="spoken" role="status" { "Asking Apple about the certificate and devices" }
        }
        // On phones the sidebar has no room for these.
        div class="links" {
            a class="leaves" href={ (DOCS) "/" } target="_blank" rel="noopener" { "Docs" (icon!("arrow-up-right")) }
            a class="leaves" href=(PROJECT) target="_blank" rel="noopener" { "GitHub" (icon!("arrow-up-right")) }
            a class="leaves" href={ (PROJECT) "/blob/main/CHANGELOG.md" } target="_blank" rel="noopener" { "What changed" (icon!("arrow-up-right")) }
        }
    }
}

fn revocation(certificate: &Value) -> Html {
    html! { @match text(certificate, "ocsp") {
        "valid" => { "Not revoked, confirmed by Apple" },
        "revoked" => span class="bad" { "Revoked since " (text(certificate, "revoked_at")) },
        _ => span class="soon" { "Apple could not be asked" },
    } }
}

/// The short version on the start page.
pub fn summary(site: &Arc<Site>) -> Html {
    let Some(status) = site.services.last_status() else {
        return html! { div class="card-wait" data-load="/partials/signing" { p class="muted" { "Asking Apple" } } };
    };
    if status["configured"] == false {
        return html! { p { "Signing is not set up. " a href="/settings" { "Open settings" } } };
    }
    let certificate = &status["certificate"];
    let left = certificate["days_left"].as_i64();
    let devices = status["devices"].as_array().map_or(0, Vec::len);
    html! {
        dl {
            dt { "Certificate" } dd class=(urgency(left)) { (date_text(text(certificate, "expires"))) ", " (days(left.unwrap_or(-1))) }
            dt { "Revoked" } dd { (revocation(certificate)) }
            dt { "Apple account" } dd { @if status["api"]["ok"] == true { "Works, " (count(devices, "device")) } @else { span class="bad" { (text(&status["api"], "error")) } } }
            dt { "Free space" } dd { (bytes(status["storage"]["free_bytes"].as_u64().unwrap_or(0))) }
        }
    }
}

pub fn status_details(site: &Site, status: &Value) -> Html {
    let settings = &site.services.active().settings;
    if status["configured"] == false {
        return html! { p class="notice" { "Signing is not set up. " a href="/settings" { "Open settings" } } };
    }
    let certificate = &status["certificate"];
    let number = |key: &str| status["storage"][key].as_u64().unwrap_or(0);
    let left = certificate["days_left"].as_i64().unwrap_or(-1);
    let devices: Vec<&str> = status["devices"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let (free, total) = (number("free_bytes"), number("total_bytes").max(1));
    html! {
        div class="heading" {
            p class="muted" { "Checked " (ago(status["checked"].as_f64().unwrap_or_else(now))) }
            a class="button" href="/status?refresh=1" { (icon!("refresh-cw")) "Check again" }
        }
        @if text(certificate, "ocsp") == "revoked" {
            p class="notice wrong" { "Create a new Apple Distribution certificate, export it as .p12 and upload it in " a href="/settings" { "Signing" } ". Profiles are made again on their own." }
        }
        div class="grid" {
            section class={ "card " (urgency(Some(left))) } {
                h2 { "Certificate" }
                p class="figure" { (days(left)) @if left >= 0 { small { " left" } } }
                progress max=(CERTIFICATE_DAYS) value=(left.clamp(0, CERTIFICATE_DAYS)) aria-hidden="true" {}
                dl {
                    dt { "Valid until" } dd { (date_text(text(certificate, "expires"))) }
                    dt { "Name" } dd { (text(certificate, "name")) }
                    dt { "Team" } dd { (text(certificate, "team")) }
                    dt { "Apple says" } dd { (revocation(certificate)) }
                }
            }
            section class="card" {
                h2 { "Apple account" }
                @if status["api"]["ok"] == true {
                    p class="figure" { (count(devices.len(), "device")) }
                    p class="muted" { "Apps you sign install on these. Register new ones in the developer portal; apps signed after that include them." }
                    ul class="names" { @for name in &devices { li { (name) } } }
                } @else { p class="bad" { (text(&status["api"], "error")) } }
                dl { dt { "Key" } dd { (settings.asc_key_id) } }
            }
            section class="card" {
                h2 { "This service" }
                p class="figure" { (bytes(free)) small { " free" } }
                progress max="1" value=(format!("{:.3}", 1.0 - free as f64 / total as f64)) aria-label="Used space" {}
                dl {
                    dt { "Disk" } dd { (bytes(total)) }
                    dt { "Signed apps" } dd { (bytes(number("library_bytes"))) }
                    dt { "Address" } dd { (settings.public_url) }
                    dt { "Version" } dd { (crate::VERSION) }
                }
            }
        }
    }
}
