//! The start page as long as there are no apps: everything from Apple's key to the first app, in order.
//! Every step says by itself whether it is done, so the setup can be left and continued at any time.

use std::sync::Arc;

use maud::{Html, html};
use serde_json::Value;

use super::format::date;
use super::home::add_tile;
use super::layout::usable;
use super::parts::icon;
use super::settings::DOCS;
use crate::count;
use crate::web::Site;

const TEAM_KEYS: &str = "https://appstoreconnect.apple.com/access/integrations/api";

#[derive(Clone, Copy, PartialEq)]
enum State {
    Done,
    Now,
    Later,
}

/// `guide` leads to the same step in the documentation (`website/src/content/docs/docs/setup.md`), whose
/// headings are the titles used here.
fn step(state: State, title: &str, explain: &str, guide: &str, content: Html) -> Html {
    let class = match state {
        State::Done => "done",
        State::Now => "",
        State::Later => "later",
    };
    html! { li class=(class) { h2 { (title) } @if state != State::Done {
        @let heading = title.to_lowercase().replace(' ', "-");
        p { (explain) " " (elsewhere(&format!("{DOCS}/setup/#{heading}"), guide)) }
    } (content) } }
}

fn good(text: Html) -> Html {
    html! { p class="good" { (icon!("check")) (text) } }
}

fn elsewhere(address: &str, name: &str) -> Html {
    html! { a href=(address) target="_blank" rel="noopener" { (name) } }
}

/// A form that is sent by `frontend/setup.ts`, then the page shows what is next.
fn form(action: &str, json: bool, fields: Html, button: &str, busy: &str) -> Html {
    html! {
        form class="step" action=(action) method="post" data-json[json] {
            (fields)
            p class="bad" role="alert" {}
            button class="button primary" data-busy-text=(busy) disabled data-ready { (button) }
        }
    }
}

fn field(name: &str, label: &str, input: Html) -> Html {
    html! { div class="field" { label for=(name) { (label) } (input) } }
}

pub fn setup(site: &Arc<Site>) -> Html {
    let active = site.services.active();
    let settings = &active.settings;
    let has_key = settings.asc_key_file.as_ref().is_some_and(|path| path.is_file())
        && !settings.asc_key_id.is_empty()
        && !settings.asc_issuer_id.is_empty();
    let has_address = settings.public_url.starts_with("https://");
    let state = |done: bool, possible: bool| match (done, possible) {
        (true, _) => State::Done,
        (_, true) => State::Now,
        _ => State::Later,
    };
    let text = |name: &str, label: &str, value: &str| {
        let locked = settings.is_locked(name);
        field(
            name,
            label,
            html! { input id=(name) name=(name) value=(value) autocomplete="off" autocapitalize="off" spellcheck="false" required disabled[locked]; },
        )
    };
    let ready = site.services.ready();
    html! {
        header class="top" {
            h1 { @if ready { "Sign your first app" } @else { "Set up signing" } }
            p { "You do this once. You can stop at any time and continue later. " (elsewhere(&format!("{DOCS}/setup/"), "Read the guide")) }
        }
        ol class="steps guide" {
            (step(state(has_key, true), "Connect your Apple account", "This needs a paid Apple Developer account and a team key.", "More about the team key", html! {
                @if has_key { (good(html! { "Connected with key " (settings.asc_key_id) })) } @else {
                    ol class="how" {
                        li { "Open " (elsewhere(TEAM_KEYS, "Team Keys in App Store Connect")) "." }
                        li { "Create a key with the role " b { "Admin" } " and download it. Apple offers the file only once." }
                        li { "Copy the Issuer ID, which is above the list." }
                    }
                    (form("/api/setup/key", false, html! { div class="fields" {
                        (field("ASC_KEY_FILE", "Team key (.p8)", html! { input id="ASC_KEY_FILE" name="ASC_KEY_FILE" type="file" accept=".p8" data-ios-accept="application/octet-stream" required disabled[settings.is_locked("ASC_KEY_FILE")]; }))
                        (text("ASC_KEY_ID", "Key ID", &settings.asc_key_id))
                        (text("ASC_ISSUER_ID", "Issuer ID", &settings.asc_issuer_id))
                    } }, "Connect", "Asking Apple"))
                }
            }))
            (step(state(active.identity.is_some(), has_key), "Get a certificate", "Apple's proof that apps come from you. This service can make one in your account and keeps its key on this server.", "More about certificates", html! {
                @if let Some(identity) = &active.identity { (good(html! { (identity.common_name) ", valid until " (date(identity.expires)) })) }
                @else if has_key {
                    (form("/api/setup/certificate", false, html! {}, "Create a certificate", "Creating it at Apple"))
                    details { summary { "I already have a .p12 file" }
                        (form("/api/settings", false, html! { div class="fields" {
                            (field("CERT_P12", "Distribution certificate (.p12)", html! { input id="CERT_P12" name="CERT_P12" type="file" accept=".p12,.pfx" data-ios-accept="application/x-pkcs12" required; }))
                            (field("CERT_P12_PASSWORD", "Its password", html! { input id="CERT_P12_PASSWORD" name="CERT_P12_PASSWORD" type="password" autocomplete="off"; }))
                        } }, "Use this certificate", "Checking"))
                    }
                }
            }))
            (step(state(false, has_key), "Register your iPhone", "Signed apps only install on devices that are registered in your Apple account.", "How to find the UDID", html! {
                @if has_key { div class="wide" data-load="/partials/devices" { p class="muted" { "Asking Apple" } } }
            }))
            (step(state(has_address, true), "Set the address", "Your iPhone downloads apps from this address. iOS insists on HTTPS with a trusted certificate.", "How to get an HTTPS address", html! {
                @if has_address { (good(html! { (settings.public_url) })) } @else {
                    p { "Open this page at that address, log in and confirm it here." }
                    @if !settings.is_locked("PUBLIC_URL") {
                        (form("/api/settings", false, field("PUBLIC_URL", "HTTPS address of this service", html! {
                            input id="PUBLIC_URL" name="PUBLIC_URL" type="url" pattern="https://.+" title="An address that starts with https://" placeholder="https://signer.example.com" autocomplete="off" required data-address;
                        }), "Use this address", "Saving"))
                    }
                }
            }))
            (step(state(false, usable(site)), "Sign your first app", "Add an IPA. You see every setting before anything is signed, then you scan a code to install it.", "What happens then", html! {
                @if usable(site) { (add_tile(site)) }
            }))
        }
    }
}

/// The devices in the account, and a form to add one.
pub fn devices(found: Result<Vec<Value>, String>) -> Html {
    let found = match found {
        Ok(found) => found,
        Err(error) => return html! { p class="bad" { (error) } },
    };
    let names: Vec<&str> = found.iter().filter_map(|device| device["attributes"]["name"].as_str()).collect();
    let add = html! {
        p { "Connect the iPhone to a computer and open it in Finder, the Apple Devices app or iTunes. Click the line below its name until you see the UDID." }
        (form("/api/setup/device", true, html! { div class="fields" {
            (field("device-name", "Name", html! { input id="device-name" name="name" maxlength="50" placeholder="My iPhone" autocomplete="off" required; }))
            (field("device-udid", "UDID", html! { input id="device-udid" name="udid" placeholder="00008110-000A1B2C3D4E5F60" autocomplete="off" autocapitalize="off" spellcheck="false" required; }))
        } p class="hint" { "Apple allows 100 iPhones a year. Removing one does not free its place before your membership renews." } }, "Register", "Registering"))
    };
    html! {
        @if names.is_empty() { (add) } @else {
            (good(html! { (count(names.len(), "device")) ": " (names.join(", ")) }))
            details { summary { "Add another one" } (add) }
        }
    }
}
