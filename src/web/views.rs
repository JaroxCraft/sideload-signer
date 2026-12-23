//! The pages as HTML. Everything is escaped by the template macro.
//!
//! The screen has two halves: the list of apps on the left and whatever is selected on the right. On
//! a phone each half is a screen of its own.

use std::sync::Arc;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use maud::{DOCTYPE, Markup, PreEscaped, html};
use serde_json::Value;

use super::Site;
use super::install::install_url;
use crate::count;
use crate::jobs::{JobState, now};
use crate::library::Build;

const EXPIRES_SOON_DAYS: i64 = 30;
const PROJECT: &str = "https://github.com/JaroxCraft/sideload-signer";

// Numbers and dates as people read them

pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut size, mut unit) = (count as f64, 0);
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    if unit < 2 { format!("{size:.0} {}", UNITS[unit]) } else { format!("{size:.1} {}", UNITS[unit]) }
}

pub fn duration(seconds: f64) -> String {
    match seconds {
        s if s < 1.0 => "less than 1 s".into(),
        s if s < 60.0 => format!("{s:.0} s"),
        s => match (s as u64 / 60, s as u64 % 60) {
            (minutes, 0) => format!("{minutes} min"),
            (minutes, rest) => format!("{minutes} min {rest} s"),
        },
    }
}

pub fn date(moment: Timestamp) -> String {
    moment.to_zoned(TimeZone::system()).strftime("%-d %b %Y").to_string()
}

pub fn date_of(seconds: f64) -> String {
    date(Timestamp::from_microsecond((seconds * 1e6) as i64).unwrap_or_default())
}

fn date_text(iso: &str) -> String {
    let naive = iso.get(..19).and_then(|text| text.parse::<jiff::civil::DateTime>().ok());
    naive.and_then(|moment| moment.to_zoned(TimeZone::UTC).ok()).map_or("–".into(), |moment| date(moment.timestamp()))
}

pub fn ago(seconds: f64) -> String {
    let age = (now() - seconds).max(0.0) as usize;
    match age {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", age / 60),
        3600..86400 => format!("{} ago", count(age / 3600, "hour")),
        86400..5_184_000 => format!("{} ago", count(age / 86400, "day")),
        _ => format!("{} ago", count(age / 2_592_000, "month")),
    }
}

fn days(left: i64) -> String {
    if left < 0 { "Expired".into() } else { count(left as usize, "day") }
}

fn urgency(left: Option<i64>) -> &'static str {
    match left {
        Some(left) if left < 0 => "bad",
        Some(left) if left < EXPIRES_SOON_DAYS => "soon",
        _ => "",
    }
}

fn version_text(version: &str, build: &str) -> String {
    if build.is_empty() || build == version { version.to_owned() } else { format!("{version} ({build})") }
}

// Pieces used on several pages

pub fn app_icon(url: Option<&str>, name: &str, size: &str) -> Markup {
    html! {
        @if let Some(url) = url {
            img class={ "icon " (size) } src=(url) alt="" loading="lazy" decoding="async";
        } @else {
            span class={ "icon blank " (size) } aria-hidden="true" { (name.chars().next().unwrap_or('?').to_uppercase()) }
        }
    }
}

fn build_icon(build: &Build, size: &str) -> Markup {
    let url = build.has_icon.then(|| format!("/i/{}/icon.png", build.token));
    app_icon(url.as_deref(), &build.name, size)
}

pub fn job_icon(id: &str, has_icon: bool, name: &str, size: &str) -> Markup {
    let url = has_icon.then(|| format!("/api/jobs/{id}/icon.png"));
    app_icon(url.as_deref(), name, size)
}

/// Text with `**bold**` parts.
fn rich(text: &str) -> Markup {
    html! {
        @for (index, part) in text.split("**").enumerate() {
            @if index % 2 == 1 { strong { (part) } } @else { (part) }
        }
    }
}

/// Text in which addresses of the developer portal are links.
fn linked(text: &str) -> Markup {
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

fn texts(value: &Value, key: &str) -> String {
    let items = value.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let joined = items.collect::<Vec<_>>().join(", ");
    if joined.is_empty() { "–".into() } else { joined }
}

pub fn warnings(list: &[String]) -> Markup {
    html! {
        @if !list.is_empty() {
            section class="notice" {
                h2 { "Good to know" }
                ul { @for warning in list { li { (linked(warning)) } } }
            }
        }
    }
}

/// Instructions for what the owner has to do in Apple's portal.
fn fixes(list: &[Value], build: Option<&Build>) -> Markup {
    html! {
        @for (index, fix) in list.iter().enumerate() {
            details class="notice fix" open[index == 0] {
                summary { (text(fix, "title")) }
                p { (text(fix, "problem")) }
                ol { @for step in fix["steps"].as_array().into_iter().flatten().filter_map(Value::as_str) { li { (rich(step)) } } }
                div class="actions" {
                    @if text(fix, "link").starts_with("https://") {
                        a class="button" href=(text(fix, "link")) target="_blank" rel="noopener" { (text(fix, "link_label")) }
                    }
                    @if let Some(build) = build { (resign_button(build, false)) }
                }
                @if !text(fix, "alternative").is_empty() { p class="muted" { (rich(text(fix, "alternative"))) } }
            }
        }
    }
}

fn resign_button(build: &Build, review: bool) -> Markup {
    let address = format!("/api/builds/{}/resign?review={}", build.build_id, u8::from(review));
    html! {
        button type="button" class="button" data-post=(address) { @if review { "Change settings" } @else { "Sign again" } }
    }
}

pub fn provisioning_table(parts: &[Value]) -> Markup {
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

pub fn verification_table(verify: &serde_json::Map<String, Value>) -> Markup {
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

fn part_name(part: &Value) -> &str {
    Some(text(part, "relpath")).filter(|relpath| !relpath.is_empty()).unwrap_or("App")
}

// The frame around every page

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
}

fn head(site: &Site, title: &str) -> Markup {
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
        link rel="stylesheet" href={ "/static/app.css?v=" (version) } data-turbo-track="reload";
        meta name="turbo-cache-control" content="no-preview";
        meta name="turbo-prefetch" content="false";
        script src={ "/static/device.js?v=" (version) } {}
        script src={ "/static/app.js?v=" (version) } data-turbo-track="reload" defer {}
        @if site.development { script src="/static/development.js" defer {} }
    }
}

pub fn shell(site: &Arc<Site>, title: &str, place: Place, content: Markup) -> Markup {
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

fn brand_mark() -> Markup {
    PreEscaped(include_str!("../../static/favicon.svg").to_owned())
}

fn chevron_left() -> Markup {
    html! { svg viewBox="0 0 24 24" aria-hidden="true" { path d="m14.5 5.5-6.5 6.5 6.5 6.5" {} } }
}

fn upload_area(site: &Site) -> Markup {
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
pub fn list(site: &Arc<Site>, place: Place) -> Markup {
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
pub fn health(site: &Arc<Site>) -> Markup {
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

// The right half

pub fn first_steps(site: &Site) -> Markup {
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
fn notifications(build: &Build) -> &'static str {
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
pub fn build(site: &Arc<Site>, build: &Build) -> Markup {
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
                    a class="button" data-turbo="false" href={ "/api/builds/" (build.build_id) "/download" } { "Download" }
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

pub fn activity(site: &Arc<Site>) -> Markup {
    let jobs = site.services.store.all();
    html! {
        h1 { "Activity" }
        @if jobs.is_empty() { p class="empty" { "Every app you sign leaves an entry here." } }
        ul class="history" { @for handle in &jobs {
            @let job = handle.lock();
            li { a class="row" href={ "/jobs/" (job.id) } {
                (job_icon(&job.id, job.has_icon, job.title(), ""))
                span class="what" {
                    b { (job.title()) " " span { (job.app_text("version")) } }
                    @if job.state == JobState::Failed { small class="bad" { (job.error) } } @else { small { (job.filename) } }
                }
                span class="left" { (ago(job.created)) }
                span class={ "state " (job.state.class()) } { (job.state.label()) }
            } }
        } }
    }
}

/// Filled in by [`status_details`] once Apple has answered.
pub fn status(refresh: bool) -> Markup {
    html! {
        div class="heading" { h1 { "Status" } a class="button" href="/status?refresh=1" { "Check again" } }
        div class="status" data-load={ "/partials/status?refresh=" (u8::from(refresh)) } { p class="empty" { "Asking Apple about the certificate and devices" } }
    }
}

pub fn status_details(site: &Site, status: &Value) -> Markup {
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

struct Field<'a> {
    name: &'a str,
    label: &'a str,
    kind: &'a str,
    value: String,
    hint: &'a str,
}

pub fn settings(site: &Site, saved: bool) -> Markup {
    let active = site.services.active();
    let settings = &active.settings;
    let locked = |name: &str| settings.is_locked(name);
    let field = |field: Field, attributes: &[(&str, &str)]| {
        let find = |name: &str| attributes.iter().find(|(key, _)| *key == name).map(|(_, value)| *value);
        let off = locked(field.name);
        html! {
            div class="field" {
                label for=(field.name) { (field.label) }
                input id=(field.name) name=(field.name) type=(field.kind) value=[(!matches!(field.kind, "password" | "file")).then_some(field.value)]
                    accept=[find("accept")] data-ios-accept=[find("ios")] min=[find("min")] max=[find("max")] minlength=[find("minlength")]
                    placeholder=[find("placeholder")] autocomplete=[find("autocomplete")] required[matches!(field.kind, "number" | "url")] disabled[off];
                @if off { p class="hint" { "Set by an environment variable." } } @else if !field.hint.is_empty() { p class="hint" { (field.hint) } }
            }
        }
    };
    let removal = |name: &str, label: &str| {
        html! {
            label class="check" { input type="checkbox" name=(name); span { (label) } }
        }
    };
    let has_key = settings.asc_key_file.as_ref().is_some_and(|path| path.is_file());
    html! {
        div class="heading" { h1 { "Settings" } a class="button" href="/status" { "Status" } }
        @if saved { p class="notice good" role="status" { "Saved." } }
        @if !active.provisioner.is_some() { p class="notice" { "To sign apps, this needs a certificate, a team key and its two IDs. You can save in between." } }
        form id="settings" class="settings" method="post" action="/api/settings" {
            fieldset {
                legend { "Certificate" }
                @if let Some(identity) = &active.identity {
                    p { (identity.common_name) br; span class="muted" { "Valid until " (date(identity.expires)) } }
                }
                (field(Field { name: "CERT_P12", label: if active.identity.is_some() { "Replace it (.p12)" } else { "Distribution certificate with its private key (.p12)" }, kind: "file", value: String::new(), hint: "" },
                    &[("accept", ".p12,.pfx"), ("ios", "application/x-pkcs12")]))
                (field(Field { name: "CERT_P12_PASSWORD", label: "Its password", kind: "password", value: String::new(), hint: "" },
                    &[("autocomplete", "off"), ("placeholder", if settings.cert_password.is_empty() { "" } else { "Unchanged" })]))
                @if !settings.cert_password.is_empty() && !locked("CERT_P12_PASSWORD") { (removal("clear_password", "The certificate has no password")) }
                @if settings.cert_p12.is_some() && !locked("CERT_P12") { (removal("remove_CERT_P12", "Remove the certificate and its password")) }
            }
            fieldset {
                legend { "App Store Connect" }
                (field(Field { name: "ASC_KEY_FILE", label: if has_key { "Replace the team key (.p8)" } else { "Team key (.p8)" }, kind: "file", value: String::new(), hint: "" },
                    &[("accept", ".p8"), ("ios", "application/octet-stream")]))
                @if has_key && !locked("ASC_KEY_FILE") { (removal("remove_ASC_KEY_FILE", "Remove the key")) }
                (field(Field { name: "ASC_KEY_ID", label: "Key ID", kind: "text", value: settings.asc_key_id.clone(), hint: "" }, &[("autocomplete", "off")]))
                (field(Field { name: "ASC_ISSUER_ID", label: "Issuer ID", kind: "text", value: settings.asc_issuer_id.clone(), hint: "" }, &[("autocomplete", "off")]))
            }
            fieldset {
                legend { "Apps" }
                (field(Field { name: "PUBLIC_URL", label: "Address of this site", kind: "url", value: settings.public_url.clone(), hint: "Your iPhone must reach it over trusted HTTPS." }, &[]))
                (field(Field { name: "KEEP_BUILDS", label: "Versions kept per app", kind: "number", value: settings.keep_builds.to_string(), hint: "-1 keeps all." }, &[("min", "-1")]))
                (field(Field { name: "MAX_UPLOAD_MB", label: "Largest upload in MB", kind: "number", value: settings.max_upload_mb.to_string(), hint: "" }, &[("min", "1")]))
                (field(Field { name: "ZIP_LEVEL", label: "Compression", kind: "number", value: settings.zip_level.to_string(), hint: "0 is fastest, 9 makes the smallest file and takes longest." }, &[("min", "0"), ("max", "9")]))
            }
            fieldset {
                legend { "Login" }
                (field(Field { name: "APP_PASSWORD", label: "New password", kind: "password", value: String::new(), hint: "Logs out all other browsers." },
                    &[("autocomplete", "new-password"), ("minlength", "8"), ("placeholder", "Unchanged")]))
                (field(Field { name: "SESSION_DAYS", label: "Stay logged in for days", kind: "number", value: settings.session_days.to_string(), hint: "" }, &[("min", "1"), ("max", "3650")]))
            }
            div class="submit" {
                button class="button primary" disabled data-ready { "Save" }
                p class="bad" role="alert" {}
            }
        }
        form method="post" action="/logout" class="logout" { button class="button" { "Log out" } }
        p class="muted" { "Sideload Signer " (crate::VERSION) ", " a href=(PROJECT) target="_blank" rel="noopener" { "source code" } " and " a href={ (PROJECT) "/blob/main/CHANGELOG.md" } target="_blank" rel="noopener" { "changes" } }
    }
}

// Pages without the frame

fn alone(site: &Site, title: &str, class: &str, content: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" { head { (head(site, title)) } body class="alone" { main class=(class) { (content) } } }
    }
}

pub fn login(site: &Site, setup: bool, next: &str, failed: u8) -> Markup {
    let command = |id: &str, command: &str| {
        html! {
            div class="command" { code id=(id) { (command) } button type="button" class="button" data-copy=(id) { "Copy" } }
        }
    };
    let compose = if site.development {
        "docker compose -f compose.dev.yaml exec -u app web"
    } else {
        "docker compose exec -u app sideload-signer"
    };
    let problem = match (failed, setup) {
        (0, _) => None,
        (2, _) => Some("Choose a different password with at least 8 characters."),
        (_, true) => Some("That is not the setup code."),
        (_, false) => Some("Wrong password."),
    };
    alone(
        site,
        "Log in · Sideload Signer",
        "login",
        html! {
            div class="brand" { (brand_mark()) "Sideload Signer" }
            h1 { @if setup { "Choose a password" } @else { "Log in" } }
            @if setup {
                p { "To prove this is your server, read the one-time code on it:" }
                (command("setup-command", &format!("{compose} cat /data/private/setup-code")))
                p { "Or in the console of the container:" }
                (command("console-command", "start cat /data/private/setup-code"))
            }
            form method="post" action="/login" data-turbo="false" {
                input type="hidden" name="next" value=(next);
                div class="field" {
                    label for="password" { @if setup { "Setup code" } @else { "Password" } }
                    input id="password" type="password" name="password" autocomplete=(if setup { "off" } else { "current-password" }) autofocus required;
                }
                @if setup {
                    div class="field" {
                        label for="new_password" { "New password" }
                        input id="new_password" type="password" name="new_password" autocomplete="new-password" minlength="8" required;
                        p class="hint" { "At least 8 characters." }
                    }
                }
                @if let Some(problem) = problem { p class="bad" role="alert" { (problem) } }
                button class="button primary" { @if setup { "Save and log in" } @else { "Log in" } }
            }
        },
    )
}

/// The public page behind the QR code.
pub fn install(site: &Arc<Site>, build: &Build) -> Markup {
    let left = build.days_left();
    alone(
        site,
        &format!("Install {}", build.name),
        "install",
        html! {
            (build_icon(build, "big"))
            h1 { (build.name) }
            p { "Version " (build.version) ", " (bytes(build.size)) }
            @if left.is_some_and(|left| left < 0) {
                p class="bad" { "This version has expired. Ask for a newly signed one." }
            } @else {
                a class="button primary ios" href=(install_url(site, build)) { "Install" }
                p class="ios" { "Confirm with Install, then find the app on your Home Screen." }
                div class="not-ios" {
                    img src={ "/i/" (build.token) "/qr.svg" } alt="QR code for this page" width="240" height="240";
                    p { "Open this page on your iPhone: scan the code with its camera." }
                }
                @if let Some(expires) = build.expires() { p class={ "muted " (urgency(left)) } { "Works until " (date(expires)) ", only on registered devices" } }
            }
        },
    )
}

pub fn missing(site: &Site, title: &str, detail: &str) -> Markup {
    alone(site, title, "login", html! { h1 { (title) } p { (detail) } a class="button" href="/" { "Go to your apps" } })
}
