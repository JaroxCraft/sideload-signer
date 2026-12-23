//! Certificate, Apple account and the service itself.

use maud::{Html, html};
use serde_json::Value;

use super::format::{ago, bytes, date_text, days, urgency};
use super::parts::text;
use crate::jobs::now;
use crate::web::Site;

/// Filled in by [`status_details`] once Apple has answered.
pub fn status(refresh: bool) -> Html {
    html! {
        div class="heading" { h1 { "Status" } a class="button" href="/status?refresh=1" { "Check again" } }
        div class="status" data-load={ "/partials/status?refresh=" (u8::from(refresh)) } { p class="empty" { "Asking Apple about the certificate and devices" } }
    }
}

pub fn status_details(site: &Site, status: &Value) -> Html {
    let settings = &site.services.active().settings;
    if status["configured"] == false {
        return html! { p class="empty" { "Signing is not set up. " a href="/settings" { "Open Settings" } } };
    }
    let certificate = &status["certificate"];
    let number = |key: &str| status["storage"][key].as_u64().unwrap_or(0);
    let left = certificate["days_left"].as_i64();
    html! {
        section {
            h2 { "Certificate" }
            dl {
                dt { "Name" } dd { (text(certificate, "name")) }
                dt { "Team" } dd { (text(certificate, "team")) }
                dt { "Valid until" } dd class=(urgency(left)) { (date_text(text(certificate, "expires"))) ", " (days(left.unwrap_or(-1))) @if left.unwrap_or(-1) >= 0 { " left" } }
                dt { "Revoked" }
                dd { @match text(certificate, "ocsp") {
                    "valid" => { "No, confirmed by Apple" },
                    "revoked" => span class="bad" { "Yes, since " (text(certificate, "revoked_at")) },
                    _ => span class="soon" { "Apple could not be asked" },
                } }
            }
            @if text(certificate, "ocsp") == "revoked" {
                p class="notice" { "Create a new Apple Distribution certificate, export it as .p12 and upload it in " a href="/settings" { "Settings" } ". Profiles are made again on their own." }
            }
        }
        section {
            h2 { "Apple developer account" }
            dl {
                dt { "Connection" }
                dd { @if status["api"]["ok"] == true { "Works" } @else { span class="bad" { (text(&status["api"], "error")) } } }
                dt { "Key" } dd { (settings.asc_key_id) }
                dt { "Devices" }
                dd { @for name in status["devices"].as_array().into_iter().flatten().filter_map(Value::as_str) { p { (name) } } }
            }
            p class="muted" { "Register new devices in the developer portal. Apps signed after that install on them too." }
        }
        section {
            h2 { "This service" }
            dl {
                dt { "Version" } dd { (crate::VERSION) }
                dt { "Address" } dd { (settings.public_url) }
                dt { "Signed apps" } dd { (bytes(number("library_bytes"))) }
                dt { "Free space" } dd { (bytes(number("free_bytes"))) " of " (bytes(number("total_bytes"))) }
                dt { "Checked" } dd { (ago(status["checked"].as_f64().unwrap_or_else(now))) }
            }
        }
    }
}
