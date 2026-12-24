//! Pieces that several pages use.

/// A line icon by its name on lucide.dev. It has to be listed in `frontend/build.ts`.
macro_rules! icon {
    ($name:literal) => {
        maud::Html::from_already_escaped(include_str!(concat!("../../../static/icons/", $name, ".svg")).to_owned())
    };
}
pub(super) use icon;

use maud::{Html, html};
use serde_json::Value;

use super::format::date_text;
use super::settings::DOCS;
use crate::library::Build;

pub fn app_icon(url: Option<&str>, name: &str, size: &str) -> Html {
    html! {
        @if let Some(url) = url {
            img class={ "icon " (size) } src=(url) alt="" loading="lazy" decoding="async";
        } @else {
            span class={ "icon blank " (size) } aria-hidden="true" { (name.chars().next().unwrap_or('?').to_uppercase()) }
        }
    }
}

/// A place to drop a file on or to choose it. `what` says which one, such as "the .p8 file". The script puts
/// the name of the chosen file there.
pub fn file_field(what: &str, input: Html) -> Html {
    let text = format!("Drop {what} here, or choose it");
    html! { div class="file" { (icon!("upload")) span data-empty=(text) { (text) } (input) } }
}

pub fn build_icon(build: &Build, size: &str) -> Html {
    let url = build.has_icon.then(|| format!("/i/{}/icon.png", build.token));
    app_icon(url.as_deref(), &build.name, size)
}

pub fn job_icon(id: &str, has_icon: bool, name: &str, size: &str) -> Html {
    let url = has_icon.then(|| format!("/api/jobs/{id}/icon.png"));
    app_icon(url.as_deref(), name, size)
}

/// The way up from a page that is not in the navigation.
pub fn back(address: &str, name: &str) -> Html {
    html! { a class="back" href=(address) { (icon!("chevron-left")) (name) } }
}

/// The name of the uploaded file. Often the only place that tells which tweak is inside, and its version,
/// so it is never cut off.
pub fn file_label(name: &str) -> Html {
    html! {
        @if !name.is_empty() {
            span class="file-name" {
                // Names have no spaces; this lets them wrap where their parts meet.
                @for part in name.split_inclusive(['_', '-', '+', ' ']) { (part) wbr; }
            }
        }
    }
}

/// Text with `**bold**` parts.
pub fn rich(text: &str) -> Html {
    html! {
        @for (index, part) in text.split("**").enumerate() {
            @if index % 2 == 1 { strong { (part) } } @else { (part) }
        }
    }
}

/// Text in which addresses of the developer portal are links.
pub fn linked(text: &str) -> Html {
    html! {
        @for part in text.split_inclusive(char::is_whitespace) {
            @if part.starts_with("https://") {
                a href=(part.trim_end()) target="_blank" rel="noopener" { "open in the developer portal" } " "
            } @else { (part) }
        }
    }
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub fn texts(value: &Value, key: &str) -> String {
    let items = value.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let joined = items.collect::<Vec<_>>().join(", ");
    if joined.is_empty() { "–".into() } else { joined }
}

pub fn warnings(list: &[String]) -> Html {
    html! {
        @if !list.is_empty() {
            section class="notice" {
                h2 { (icon!("triangle-alert")) "Good to know" }
                ul { @for warning in list { li { (linked(warning)) } } }
            }
        }
    }
}

/// Instructions for what the owner has to do in Apple's portal.
pub fn fixes(list: &[Value], build: Option<&Build>) -> Html {
    html! {
        @for (index, fix) in list.iter().enumerate() {
            details class="notice" open[index == 0] {
                summary { (text(fix, "title")) }
                p { (text(fix, "problem")) }
                ol { @for step in fix["steps"].as_array().into_iter().flatten().filter_map(Value::as_str) { li { (rich(step)) } } }
                div class="actions" {
                    @if text(fix, "link").starts_with("https://") {
                        a class="button" href=(text(fix, "link")) target="_blank" rel="noopener" { (text(fix, "link_label")) }
                    }
                    @if let Some(build) = build { (resign_button(build)) }
                }
                @if !text(fix, "alternative").is_empty() { p class="muted" { (rich(text(fix, "alternative"))) } }
            }
        }
    }
}

pub fn resign_button(build: &Build) -> Html {
    html! {
        button type="button" class="button" data-post={ "/api/builds/" (build.build_id) "/resign" } { (icon!("refresh-cw")) "Sign again" }
    }
}

pub fn provisioning_table(parts: &[Value]) -> Html {
    html! {
        @if !parts.is_empty() {
            h3 { "App IDs and profiles" }
            div class="scroll" { table {
                thead { tr { th { "Part" } th { "App ID" } th { "Profile" } th { "Valid until" } th { "App groups" } } }
                tbody { @for part in parts { tr {
                    td { (part_name(part)) }
                    td class="code" { (text(part, "app_id")) @if part["created_app_id"] == true { " (new)" } }
                    td { (text(part, "profile")) @if part["created_profile"] == true { " (new)" } }
                    td { (date_text(text(part, "profile_expires"))) }
                    td class="code" { (texts(part, "app_groups")) }
                } } }
            } }
        }
    }
}

pub fn verification_table(verify: &serde_json::Map<String, Value>) -> Html {
    let checks = verify.get("bundles").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let or_dash = |value: &str| if value.is_empty() { "–".to_owned() } else { value.to_owned() };
    html! {
        @if !checks.is_empty() {
            h3 { "Checks after signing" }
            div class="scroll" { table {
                thead { tr { th { "Part" } th { "Signed as" } th { "Push" } th { "First app group" } th { "Result" } } }
                tbody { @for check in checks { tr {
                    td { (part_name(check)) }
                    td class="code" { (or_dash(text(check, "app_id"))) }
                    td { (or_dash(text(check, "aps_environment"))) }
                    td class="code" { (or_dash(text(check, "first_app_group"))) }
                    td { @if check["ok"] == true { "Passed" } @else { span class="bad" { (texts(check, "errors")) } } }
                } } }
            } }
        }
    }
}

pub fn part_name(part: &Value) -> &str {
    Some(text(part, "relpath")).filter(|relpath| !relpath.is_empty()).unwrap_or("App")
}

/// Shown by `frontend/setup.ts` when others on the network could read what is entered.
pub fn insecure_note() -> Html {
    html! {
        p class="notice" data-insecure hidden {
            "This page is not encrypted. Others on this network could read your password and keys. If you don't trust everyone on it, "
            a href={ (DOCS) "/install/#on-a-network-you-dont-trust" } target="_blank" rel="noopener" { "open the page securely first" } "."
        }
    }
}
