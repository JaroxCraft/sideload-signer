//! The form in which the settings of an uploaded app are checked before it is signed.

use std::collections::HashSet;

use maud::{Html, html};
use serde_json::Value;

use super::format::bytes;
use super::job::head;
use super::parts::{text, warnings};
use crate::ipa::model::{file_name, stem};
use crate::jobs::Job;
use crate::signing::options::{BundleIdMode, SigningOptions, has_ending};
use crate::web::Site;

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

fn check(name: Option<&str>, data: Option<(&str, &str)>, on: bool, label: &str, note: &str) -> Html {
    let (kind, value) = data.unzip();
    html! {
        label class="check" {
            input type="checkbox" name=[name] data-kind=[kind] value=[value] checked[on];
            span { (label) @if !note.is_empty() { small { (note) } } }
        }
    }
}

pub fn review(site: &Site, job: &Job) -> Html {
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
