//! The form in which the settings of an uploaded app are checked before it is signed.

use std::collections::HashSet;

use maud::{Html, html};
use serde_json::Value;

use super::format::bytes;
use super::job::head;
use super::parts::{icon, job_icon, text, warnings};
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

/// A switch. `data-standard` is what "back to standard" sets it to.
fn switch(name: Option<&str>, data: Option<(&str, &str)>, on: bool, standard: bool, label: &str, note: &str) -> Html {
    let (kind, value) = data.unzip();
    html! {
        label class="switch" {
            span { (label) @if !note.is_empty() { small { (note) } } }
            input type="checkbox" role="switch" name=[name] data-kind=[kind] value=[value] data-standard=(u8::from(standard)) checked[on];
        }
    }
}

/// A group of options. The overview next to the form is made from these: one line for every `item`.
fn section(title: &str, explain: &str, content: Html) -> Html {
    html! { section class="card" { header { h2 { (title) } p { (explain) } } (content) } }
}

fn item(id: &str, name: &str, content: Html) -> Html {
    html! { div class="item" id=(id) data-item=(name) { (content) } }
}

fn text_field(name: &str, label: &str, value: &str, standard: &str, hint: &str) -> Html {
    item(
        &format!("item-{name}"),
        label,
        html! {
            label for=(name) { (label) }
            input id=(name) name=(name) value=(value) placeholder=(standard) data-standard="" maxlength="200" autocomplete="off" autocapitalize="off" spellcheck="false";
            @if !hint.is_empty() { p class="hint" { (hint) } }
        },
    )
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
    let has = |wanted: &str| list("bundles").iter().any(|bundle| text(bundle, "kind") == wanted);
    let size = job.upload.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let flag = |name: &str, label: &str, on: bool, standard: bool, note: &str| {
        item(&format!("item-{name}"), label, switch(Some(name), None, on, standard, label, note))
    };
    let mode = |mode: BundleIdMode, value: &str, short: &str, label: &str, note: Html| {
        html! {
            label class="choice" {
                input type="radio" name="bundle_id_mode" value=(value) data-short=(short) data-standard=(u8::from(mode == BundleIdMode::Original)) checked[saved.bundle_id_mode == mode];
                span { (label) small { (note) } }
            }
        }
    };
    html! {
        (head(job, &bytes(size), html! {
            button type="button" class="button" data-post={ "/api/jobs/" (job.id) "/cancel" } data-go="/" data-confirm={ "Discard " (name) "?" } data-explain="It will not be signed." data-yes="Discard" { "Discard" }
        }))
        form id="options" class="columns" data-id=(job.id) data-name=(name) data-leave="Your choices for this app are lost. The app itself waits for you in Activity." {
            div class="stack" {
                (warnings(&job.warnings))
                (section("Name and version", "How the app shows up on your iPhone.", html! {
                    div class="fields" {
                        (text_field("display_name", "Name under the icon", &saved.display_name, name, ""))
                        (text_field("version", "Version", &saved.version, job.app_text("version"), ""))
                        (text_field("bundle_id", "Bundle ID", &saved.bundle_id, job.app_text("bundle_id"), "Another one installs a second copy next to the original. Notifications stop."))
                        (item("item-icon", "Icon", html! {
                            label for="icon" { "Icon" }
                            div class="file" { (icon!("upload")) span { "Drop a .png here, or choose one" } input id="icon" type="file" accept=".png" data-attach disabled data-ready; }
                            div id="attached-icon" { @for file in job.attachments.iter().filter(|file| has_ending(file, &[".png"])).rev().take(1) { (switch(None, Some(("icon", file)), true, false, file, "")) } }
                        }))
                    }
                }))
                (section("Notifications or lock screen", "Apple allows only one of the two for apps signed like this.", item("item-mode", "Works with", html! {
                    div class="choices" role="radiogroup" aria-label="What should work" {
                        (mode(BundleIdMode::Original, "original", "Notifications", &format!("Notifications from {name}"), html! { "Right for almost every app" }))
                        (mode(BundleIdMode::AppId, "app_id", "Lock screen controls", "Player controls on the lock screen", html! { "Only if you see “The lock screen cannot open " (name) "”. Notifications stop." }))
                    }
                })))
                (section("Extensions", if extensions.is_empty() { "This app has none." } else { "Extra parts of the app. Turn off what you don't need." }, html! {
                    @if !extensions.is_empty() {
                        (flag("remove_all_extensions", "Remove all extensions", saved.remove_all_extensions, false, "Leave out every extension at once"))
                        (item("item-extensions", "Extensions", html! { div class="pairs" {
                            @for bundle in extensions {
                                @let path = text(bundle, "relpath");
                                @let file = stem(path);
                                @let purpose = extension_purpose(text(bundle, "extension_point"), file);
                                (switch(None, Some(("extension", path)), !removed.contains(path), true, purpose.unwrap_or(file), if purpose.is_some() { file } else { "" }))
                            }
                        } }))
                    }
                }))
                (section("Tweaks", "Add your own .dylib or .deb files, or remove ones that are already inside.", html! {
                    (item("item-tweaks", "Tweaks", html! {
                        div class="file" { (icon!("upload")) span { "Drop .dylib or .deb files here, or choose them" } input id="tweaks" type="file" accept=".dylib,.deb" aria-label="Add .dylib or .deb files" data-ios-accept="application/octet-stream" multiple data-attach disabled data-ready; }
                        div class="pairs" id="attached" { @for file in job.attachments.iter().filter(|file| !has_ending(file, &[".png"])) { (switch(None, Some(("tweak", file)), true, false, file, "")) } }
                        @if !libraries.is_empty() {
                            h3 { "Already inside" }
                            div class="pairs" { @for path in &libraries { (switch(None, Some(("library", path)), !saved.remove_dylibs.iter().any(|gone| gone == path), true, file_name(path), "")) } }
                        }
                    }))
                    @if has("extension") { (flag("inject_into_extensions", "Tweaks in extensions", saved.inject_into_extensions, false, "Add the tweaks to the extensions too")) }
                }))
                (section("Compatibility and size", "Rarely needed. The standard is what the developer intended.", html! {
                    div class="fields" {
                        (text_field("minimum_os", "Lowest iOS version", &saved.minimum_os, job.app_text("minimum_os"), "Lower it to try an older iPhone. The app may still not start there."))
                        (item("item-zip_level", "Compression", html! {
                            label for="zip_level" { "Compression" }
                            select id="zip_level" name="zip_level" data-standard="" { @for (value, label) in [("", "As in Settings"), ("0", "None, fastest"), ("1", "Light"), ("6", "Normal"), ("9", "Strong, slowest")] {
                                option value=(value) selected[saved.zip_level.map(|level| level.to_string()).unwrap_or_default() == value] { (label) }
                            } }
                        }))
                    }
                    div class="pairs" {
                        (flag("remove_device_restrictions", "Every iPhone and iPad", saved.remove_device_restrictions, false, "Ignore which models the app asks for"))
                        (flag("enable_file_sharing", "Show in Files", saved.enable_file_sharing, false, "The app's documents appear in the Files app"))
                        @if has("watch_app") { (flag("remove_watch_apps", "Remove Apple Watch app", saved.remove_watch_apps, true, "It would not install anyway")) }
                        @if has("app_clip") { (flag("remove_app_clips", "Remove App Clips", saved.remove_app_clips, true, "They would not install anyway")) }
                    }
                }))
            }
            aside class="overview" aria-label="Overview" {
                div class="card" {
                div class="springboard" aria-hidden="true" { (job_icon(&job.id, job.has_icon, name, "big")) span id="preview-name" { (name) } }
                h2 id="changes" role="status" { @if changed { "As signed with before" } @else { "All standard" } }
                @if changed { p class="muted" { "These are the settings this app was signed with before." } }
                @else { p class="muted" id="standard-note" { "This works for almost every app. You don't have to change anything." } }
                ul id="overview" {}
                button type="button" class="button quiet" id="standard" hidden { "Back to standard" }
                }
                div class="submit" {
                    p class="bad" role="alert" {}
                    span id="changes-short" {}
                    // Works only once the script is there, and never without credentials.
                    button class="button primary" disabled data-ready[!site.inspection_only()] { "Sign " (name) }
                }
            }
        }
    }
}
