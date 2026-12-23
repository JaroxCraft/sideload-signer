//! The page of one job: reading, checking the settings, signing, result. The open page fetches the
//! two parts below again whenever the job changes.

use std::collections::HashSet;
use std::sync::Arc;

use maud::{Markup, html};
use serde_json::Value;

use super::Site;
use super::views;
use super::views::{bytes, duration, job_icon, provisioning_table, text, verification_table, warnings};
use crate::ipa::model::{file_name, stem};
use crate::jobs::{Job, JobState, StageState};
use crate::signing::options::{BundleIdMode, SigningOptions, has_ending};

pub fn page_title(job: &Job) -> String {
    match job.state {
        JobState::Running => format!("{:.0}% {}", job.progress() * 100.0, job.title()),
        _ => job.title().to_owned(),
    }
}

pub fn page(site: &Arc<Site>, job: &Job, revision: u64, show_log: bool) -> Markup {
    html! {
        div id="job" data-id=(job.id) data-revision=(revision) data-state=(job.state.class()) {
            div id="job-main" { (main(site, job)) }
            details class="more" open[show_log] {
                summary { "Technical details" }
                div id="job-tech" { (technical(job)) }
                div class="heading" {
                    h3 { "Log" }
                    label class="check" { input type="checkbox" id="log-debug"; span { "Show every step" } }
                    a class="button" data-turbo="false" href={ "/api/jobs/" (job.id) "/log.txt" } { "Download" }
                }
                div id="log" class="log" role="log" tabindex="0" aria-label="Log" {}
            }
        }
    }
}

fn head(job: &Job, note: Markup) -> Markup {
    let version = job.app_text("version");
    html! {
        div class="title" {
            (job_icon(&job.id, job.has_icon, job.title(), "big"))
            div { h1 { (job.title()) } p { @if version.is_empty() { (job.filename) } @else { "Version " (version) } } (note) }
        }
    }
}

pub fn main(site: &Arc<Site>, job: &Job) -> Markup {
    match job.state {
        JobState::Review => review(site, job),
        JobState::Queued | JobState::Running => working(site, job),
        JobState::Done => match site.services.library.get(&job.build_id) {
            Some(build) => views::build(site, &build),
            None => html! {
                (head(job, html! {}))
                p class="notice" { "This version was signed and has since been deleted." }
                (delete(job))
            },
        },
        JobState::Failed | JobState::Cancelled => html! {
            (head(job, html! {}))
            @if job.state == JobState::Failed {
                section class="notice wrong" {
                    h2 { "This didn't work" }
                    p { (job.error) }
                    p class="muted" { "Once that is solved, add the IPA again. The log below shows every step." }
                }
            } @else { p class="notice" { "Cancelled. Nothing was signed." } }
            (steps(job))
            (warnings(&job.warnings))
            (delete(job))
        },
    }
}

fn delete(job: &Job) -> Markup {
    html! {
        button type="button" class="button danger" data-delete={ "/api/jobs/" (job.id) } data-go="/jobs"
            data-confirm="Delete this entry?" data-explain="Its log is deleted too. Signed apps stay." data-yes="Delete" { "Delete entry" }
    }
}

fn working(site: &Site, job: &Job) -> Markup {
    let ahead = site.services.runner.queue_position(&job.id).saturating_sub(1);
    let running = job.running_stage();
    let reading = job.review_requested;
    html! {
        (head(job, html! {}))
        section class="working" {
            p class="now" role="status" {
                @if ahead > 0 { "Waiting for " (crate::count(ahead, "other app")) }
                @else if reading { "Reading the app" }
                @else if let Some(stage) = running { (stage.label) }
                @else { "Starting" }
            }
            @if reading { p class="muted" { "Next you can check the settings." } } @else {
                progress max="1" value=(format!("{:.3}", job.progress())) aria-label="Progress" {}
                p class="muted" { (running.map(|stage| stage.detail.as_str()).filter(|detail| !detail.is_empty()).unwrap_or("\u{a0}")) }
            }
        }
        @if !reading { (steps(job)) }
        button type="button" class="button" data-post={ "/api/jobs/" (job.id) "/cancel" } data-confirm="Stop signing this app?" data-yes="Stop" data-no="Keep going" { "Cancel" }
    }
}

fn steps(job: &Job) -> Markup {
    html! {
        ol class="stages" { @for stage in &job.stages {
            @let (class, word) = match stage.state {
                StageState::Pending => ("pending", ""),
                StageState::Running => ("running", "now"),
                StageState::Done => ("done", "done"),
                StageState::Skipped => ("skipped", "skipped"),
                StageState::Failed => ("failed", "failed"),
            };
            li class=(class) {
                span { (stage.label) }
                span class="time" {
                    @match (stage.state, stage.started) {
                        (StageState::Running, Some(started)) => span data-since=(started) {},
                        (StageState::Done, _) => (duration(stage.seconds().unwrap_or(0.0))),
                        _ => (word),
                    }
                }
            }
        } }
    }
}

// Checking the settings

/// What an extension does, in words anyone understands.
fn extension_purpose(point: &str, name: &str) -> Option<&'static str> {
    // Widget extensions also hold Live Activities and Control Center buttons; the name tells.
    if name.contains("LiveActivit") {
        return Some("Live Activities on the Lock Screen");
    }
    if point.contains("widgetkit") && name.contains("Control") {
        return Some("Button in Control Center");
    }
    Some(match point {
        "com.apple.usernotifications.service" => "Pictures and text in notifications",
        "com.apple.usernotifications.content-extension" => "Bigger notification when you press and hold",
        "com.apple.widgetkit-extension" => "Widgets on the Home and Lock Screen",
        "com.apple.widget-extension" => "Widget in the Today view",
        "com.apple.share-services" => "Sharing from other apps",
        "com.apple.ui-services" => "Action in the share menu",
        "com.apple.broadcast-services-upload" => "Screen broadcasting",
        "com.apple.Safari.web-extension" => "Safari extension",
        "com.apple.Safari.content-blocker" => "Safari content blocker",
        "com.apple.intents-service" | "com.apple.intents-ui-service" => "Siri and Shortcuts",
        "com.apple.message-payload-provider" => "App in Messages",
        "com.apple.securecapture" => "Camera on the Lock Screen",
        "com.apple.PassKit.issuer-provisioning" | "com.apple.PassKit.issuer-provisioning.authorization" => {
            "Apple Wallet"
        }
        "com.apple.fileprovider-nonui" => "Files app",
        "com.apple.keyboard-service" => "Keyboard",
        "com.apple.photo-editing" => "Photo editing",
        "com.apple.callkit.call-directory" => "Caller ID",
        "com.apple.background-asset-downloader-extension" => "Downloads in the background",
        _ => return None,
    })
}

fn check(name: Option<&str>, data: Option<(&str, &str)>, on: bool, label: &str, note: &str) -> Markup {
    let (kind, value) = data.unzip();
    html! {
        label class="check" {
            input type="checkbox" name=[name] data-kind=[kind] value=[value] checked[on];
            span { (label) @if !note.is_empty() { small { (note) } } }
        }
    }
}

fn review(site: &Site, job: &Job) -> Markup {
    let app = Value::Object(job.app.clone());
    let name = job.title();
    let list = |key: &str| app[key].as_array().map(Vec::as_slice).unwrap_or_default();
    // Signing again starts from the settings of that build.
    let saved = SigningOptions::from_json(&job.options).unwrap_or_default();
    let changed = saved != SigningOptions::default();
    let removed: HashSet<&str> = saved.remove_extensions.iter().map(String::as_str).collect();
    let extensions: Vec<&Value> = list("bundles").iter().filter(|bundle| text(bundle, "kind") == "extension").collect();
    let libraries: Vec<&str> =
        list("injected_dylibs").iter().filter_map(Value::as_str).filter(|path| path.ends_with(".dylib")).collect();
    let kind = |wanted: &str| list("bundles").iter().any(|bundle| text(bundle, "kind") == wanted);
    let input = |name: &str, label: &str, value: &str, placeholder: &str, hint: &str| {
        html! {
            div class="field" {
                label for=(name) { (label) }
                input id=(name) name=(name) value=(value) placeholder=(placeholder) autocomplete="off" autocapitalize="off" spellcheck="false";
                @if !hint.is_empty() { p class="hint" { (hint) } }
            }
        }
    };
    let size = job.upload.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    html! {
        (head(job, html! { p class="muted" { (bytes(size)) ", " (crate::count(extensions.len(), "extension")) } }))
        (warnings(&job.warnings))
        form id="options" class="options" data-id=(job.id) data-name=(name) {
            p { @if changed { "These are the settings this app was signed with before." } @else { "The settings below work for almost every app. Change them only if you want something else." } }
            div class="field" {
                label for="display_name" { "Name under the icon" }
                input id="display_name" name="display_name" maxlength="64" autocomplete="off" value=(if saved.display_name.is_empty() { name } else { &saved.display_name });
            }
            fieldset {
                legend { "What should work?" }
                label class="check" {
                    input type="radio" name="bundle_id_mode" value="original" checked[saved.bundle_id_mode == BundleIdMode::Original];
                    span { "Notifications from " (name) small { "Right for almost every app" } }
                }
                label class="check" {
                    input type="radio" name="bundle_id_mode" value="app_id" checked[saved.bundle_id_mode == BundleIdMode::AppId];
                    span { "Player controls on the lock screen" small { "Only if you see “The lock screen cannot open " (name) "”. Notifications stop." } }
                }
            }
            fieldset {
                legend { "Extensions" }
                @if extensions.is_empty() { p class="hint" { "This app has none." } } @else { p class="hint" { "Untick what you don't need." } }
                @for bundle in extensions {
                    @let path = text(bundle, "relpath");
                    @let file = stem(path);
                    @let purpose = extension_purpose(text(bundle, "extension_point"), file);
                    (check(None, Some(("extension", path)), !saved.remove_all_extensions && !removed.contains(path), purpose.unwrap_or(file), if purpose.is_some() { file } else { "" }))
                }
            }
            fieldset {
                legend { "Tweaks" }
                div class="field" {
                    label for="tweaks" { "Add .dylib or .deb files" }
                    input id="tweaks" type="file" accept=".dylib,.deb" data-ios-accept="application/octet-stream" multiple data-attach disabled data-ready;
                }
                div id="attached" { @for file in job.attachments.iter().filter(|file| !has_ending(file, &[".png"])) { (check(None, Some(("tweak", file)), true, file, "")) } }
                @if !libraries.is_empty() {
                    p class="hint" { "Already inside. Untick to remove." }
                    @for path in &libraries { (check(None, Some(("library", path)), !saved.remove_dylibs.iter().any(|gone| gone == path), file_name(path), "")) }
                }
                @if kind("extension") { (check(Some("inject_into_extensions"), None, saved.inject_into_extensions, "Add tweaks to the extensions too", "")) }
            }
            details open[!saved.bundle_id.is_empty() || !saved.version.is_empty() || !saved.minimum_os.is_empty() || saved.enable_file_sharing || saved.remove_device_restrictions || saved.zip_level.is_some()] {
                summary { "More settings" }
                (input("version", "Version", &saved.version, job.app_text("version"), ""))
                (input("minimum_os", "Lowest iOS version", &saved.minimum_os, job.app_text("minimum_os"), ""))
                (input("bundle_id", "Bundle ID", &saved.bundle_id, job.app_text("bundle_id"), "A different one installs a second copy next to the original. Notifications stop."))
                div class="field" {
                    label for="icon" { "Icon (.png)" }
                    input id="icon" type="file" accept=".png" data-attach disabled data-ready;
                }
                div id="attached-icon" { @for file in job.attachments.iter().filter(|file| has_ending(file, &[".png"])).rev().take(1) { (check(None, Some(("icon", file)), true, file, "")) } }
                @if kind("watch_app") { (check(Some("remove_watch_apps"), None, saved.remove_watch_apps, "Remove the Apple Watch app", "It would not install anyway")) }
                @if kind("app_clip") { (check(Some("remove_app_clips"), None, saved.remove_app_clips, "Remove App Clips", "They would not install anyway")) }
                (check(Some("enable_file_sharing"), None, saved.enable_file_sharing, "Show the app's files in the Files app", ""))
                (check(Some("remove_device_restrictions"), None, saved.remove_device_restrictions, "Allow every iPhone and iPad model", ""))
                div class="field" {
                    label for="zip_level" { "Compression" }
                    select id="zip_level" name="zip_level" { @for (value, label) in [("", "As in Settings"), ("0", "None, fastest"), ("1", "Light"), ("6", "Normal"), ("9", "Strong, slowest")] {
                        option value=(value) selected[saved.zip_level.map(|level| level.to_string()).unwrap_or_default() == value] { (label) }
                    } }
                }
            }
            div class="submit" {
                // Works only once the script is there, and never without credentials.
                button class="button primary" disabled data-ready[!site.inspection_only()] { "Sign " (name) }
                button type="button" class="button" data-post={ "/api/jobs/" (job.id) "/cancel" } data-go="/" data-confirm={ "Discard " (name) "?" } data-explain="It will not be signed." data-yes="Discard" { "Discard" }
                p class="bad" role="alert" {}
            }
        }
    }
}

// Technical details

pub fn technical(job: &Job) -> Markup {
    let app = Value::Object(job.app.clone());
    // Until the app is read, only its name and version are known.
    let bundles = app["bundles"].as_array().map(Vec::as_slice).unwrap_or_default();
    let size = job.upload.get("bytes").and_then(Value::as_u64);
    let or_dash = |value: String| if value.is_empty() { "–".to_owned() } else { value };
    let joined = |value: &Value| {
        value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>()
    };
    html! {
        dl {
            dt { "File" } dd { (job.filename) }
            @if let Some(size) = size { dt { "Upload" } dd {
                (bytes(size))
                @if job.upload.get("reused").is_some() { ", stored original" }
                @else if let Some(seconds) = job.upload.get("seconds").and_then(Value::as_f64) { " in " (duration(seconds)) }
            } }
            @if !bundles.is_empty() {
                dt { "Libraries" } dd { (or_dash(joined(&app["injected_dylibs"]).iter().map(|path| file_name(path)).collect::<Vec<_>>().join(", "))) }
            }
            @if app["redirects_app_groups"] == true { dt { "Shared data" } dd { "Moved into one app group by a tweak" } }
            @if !job.changes.is_empty() { dt { "Changes" } dd { @for change in &job.changes { p { (change) } } } }
        }
        @if !bundles.is_empty() {
            h3 { "Parts of the app" }
            div class="scroll" { table {
                thead { tr { th { "Part" } th { "Bundle ID" } th { "App groups" } } }
                tbody { @for bundle in bundles { tr {
                    @let problems = joined(&bundle["problems"]).join("; ");
                    td { (Some(text(bundle, "relpath")).filter(|path| !path.is_empty()).unwrap_or("App")) @if !problems.is_empty() { span class="bad" { " " (problems) } } }
                    td class="code" { (text(bundle, "bundle_id")) }
                    td class="code" { (or_dash(joined(&bundle["app_groups"]).join(", "))) }
                } } }
            } }
        }
        (provisioning_table(&job.provisioning))
        (verification_table(&job.verify))
    }
}
