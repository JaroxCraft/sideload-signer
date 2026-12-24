//! The settings, one page per area. Every setting says what a change does and what the standard is.
//! Nothing is saved before the bar at the bottom says so (see `frontend/settings.ts`).

use maud::{Html, html};

use super::format::{bytes, date, days, urgency};
use super::parts::{file_field, icon};
use crate::jobs::JobState;
use crate::web::Site;

pub const PROJECT: &str = "https://github.com/JaroxCraft/sideload-signer";
pub const DOCS: &str = "https://sideload.jarox.dev/docs";

#[derive(Clone, Copy, PartialEq)]
pub enum Area {
    Signing,
    Apps,
    Access,
    Status,
}

/// Title and tabs, the same on every settings page.
pub fn area(current: Area, content: Html) -> Html {
    let tab = |area: Area, address: &str, name: &str| {
        html! { a href=(address) aria-current=[(area == current).then_some("page")] { (name) } }
    };
    html! {
        header class="top" { h1 { "Settings" } }
        nav class="areas" aria-label="Settings" {
            (tab(Area::Signing, "/settings", "Signing"))
            (tab(Area::Apps, "/settings/apps", "Apps"))
            (tab(Area::Access, "/settings/access", "Access"))
            (tab(Area::Status, "/status", "Status"))
        }
        (content)
    }
}

/// One setting: what it is and does on the left, the control on the right.
fn setting(title: Html, explain: Html, control: Html) -> Html {
    html! { section class="setting" { div { h2 { (title) } (explain) } div class="control" { (control) } } }
}

fn named(id: &str, title: &str) -> Html {
    html! { label for=(id) { (title) } }
}

/// The form around settings. What is changed collects in the bar at its bottom.
fn form(site: &Site, content: Html) -> Html {
    let busy = site.services.store.all().iter().any(|job| !job.state().finished());
    let waiting = site.services.store.all().iter().any(|job| job.state() == JobState::Review);
    html! {
        @if busy {
            p class="notice" {
                @if waiting { "An app is waiting for you to sign or discard it. " } @else { "An app is being signed. " }
                "Until that is finished, only the password can be changed."
            }
        }
        form id="settings" data-leave="Your changes are not saved yet and would be lost." {
            (content)
            div class="save-bar" id="save-bar" hidden {
                div { b id="save-title" {} p id="save-changes" {} p class="bad" role="alert" {} }
                button type="button" class="button" id="discard" { "Discard" }
                button class="button primary" { "Save" }
            }
        }
    }
}

struct Control<'a> {
    site: &'a Site,
}

impl Control<'_> {
    fn locked(&self, name: &str) -> bool {
        self.site.services.active().settings.is_locked(name)
    }

    fn lock_note(&self, name: &str) -> Html {
        html! { @if self.locked(name) { p class="hint" { "Set by the environment variable " code { (name) } ", so it can only be changed where the container is started." } } }
    }

    /// `data-name` is how the save bar calls it.
    fn input(&self, name: &str, title: &str, kind: &str, value: &str, extra: &[(&str, &str)]) -> Html {
        let find = |name: &str| extra.iter().find(|(key, _)| *key == name).map(|(_, value)| *value);
        let secret = matches!(kind, "password" | "file");
        let input = html! {
            input id=(name) name=(name) data-name=(title) type=(kind) value=[(!secret).then_some(value)] accept=[find("accept")] data-ios-accept=[find("ios")]
                min=[find("min")] minlength=[find("minlength")] placeholder=[find("placeholder")] autocomplete=(find("autocomplete").unwrap_or("off"))
                required[matches!(kind, "number" | "url")] disabled[self.locked(name)];
        };
        html! {
            @if kind == "file" { (file_field(&format!("the {} file", find("accept").and_then(|list| list.split(',').next()).unwrap_or_default()), input)) } @else { (input) }
            (self.lock_note(name))
        }
    }

    /// A list of values with words for them. One that is not in the list is kept.
    fn choice(
        &self, name: &str, title: &str, current: i64, standard: i64, known: &[i64], words: impl Fn(i64) -> String,
    ) -> Html {
        let mut values = known.to_vec();
        if !values.contains(&current) {
            values.push(current);
        }
        html! {
            select id=(name) name=(name) data-name=(title) data-standard=(standard) disabled[self.locked(name)] {
                @for value in values { option value=(value) selected[value == current] { (words(value)) } }
            }
            @if !self.locked(name) { p class="hint" { "Standard: " (words(standard)) " " button type="button" class="link" data-reset=(name) hidden { "Use it" } } }
            (self.lock_note(name))
        }
    }
}

/// Fields for a new file stay closed while there is a working one, so nothing is replaced by accident.
fn replace(exists: bool, title: &str, file: &str, fields: Html) -> Html {
    html! {
        @if exists { details class="replace" { summary data-drop={ "Drop the " (file) " file here" } { (title) } div class="fields" { (fields) } } }
        @else { div class="fields" { (fields) } }
    }
}

pub fn signing(site: &Site) -> Html {
    let active = site.services.active();
    let settings = &active.settings;
    let control = Control { site };
    let has_key = settings.asc_key_file.as_ref().is_some_and(|path| path.is_file());
    let has_certificate = settings.cert_p12.is_some();
    let has_password = !settings.cert_password.is_empty();
    let removable = |name: &str| !control.locked(name);
    html! {
        @if active.provisioner.is_none() { p class="notice" { "To sign apps, this needs a certificate, a team key and its two IDs. You can save in between." } }
        p class="promise" { (icon!("check")) "New credentials are tested first. If something is wrong with them, the current ones stay. Apps that are already signed don't change." }
        (form(site, html! {
            (setting(html! { "Certificate" }, html! { p { "Apple's proof that apps come from you. Export it from Keychain Access as .p12, together with its private key." } }, html! {
                @if let Some(identity) = &active.identity {
                    @let left = (identity.expires.as_second() - jiff::Timestamp::now().as_second()).div_euclid(86400);
                    div class="current" {
                        b { (identity.common_name) }
                        p class=(urgency(Some(left))) { "Valid until " (date(identity.expires)) ", " (days(left)) }
                    }
                }
                @if active.identity.is_none() && has_certificate {
                    div class="current" { b { "The stored certificate cannot be used" } p { "Add another one, or remove it below to create a new one." } }
                }
                @if has_key && settings.can_create_certificate() {
                    div class="current" { b { "No certificate" } p { "This service can make one in your Apple account, or you add your own." } }
                    div class="actions" { button type="button" class="button" data-post=(super::setup::create_certificate(&settings.asc_key_id)) data-go="/settings" { "Create a certificate" } }
                }
                (replace(active.identity.is_some(), "Replace the certificate", ".p12", html! {
                    div class="field wide" { (named("CERT_P12", "Distribution certificate (.p12)"))
                        (control.input("CERT_P12", "Certificate", "file", "", &[("accept", ".p12,.pfx"), ("ios", "application/x-pkcs12")])) }
                    div class="field" { (named("CERT_P12_PASSWORD", "Its password"))
                        (control.input("CERT_P12_PASSWORD", "Certificate password", "password", "", &[("placeholder", if has_password { "Unchanged" } else { "" })]))
                        @if has_password && !control.locked("CERT_P12_PASSWORD") { label class="check" { input type="checkbox" name="clear_password" data-name="No certificate password"; span { "The new file has no password" } } } }
                }))
            }))
            (setting(html! { "Apple team key" }, html! { p { "Lets this service register App IDs and make profiles for you. Create it in App Store Connect under Users and Access, Integrations." } }, html! {
                @if has_key { div class="current" { b { "Key " (settings.asc_key_id) } p { "Stored privately on your server" } } }
                (replace(has_key, "Replace the key or its IDs", ".p8", html! {
                    div class="field wide" { (named("ASC_KEY_FILE", "Team key (.p8)"))
                        (control.input("ASC_KEY_FILE", "Team key", "file", "", &[("accept", ".p8"), ("ios", "application/octet-stream")])) }
                    div class="field" { (named("ASC_KEY_ID", "Key ID")) (control.input("ASC_KEY_ID", "Key ID", "text", &settings.asc_key_id, &[])) }
                    div class="field" { (named("ASC_ISSUER_ID", "Issuer ID")) (control.input("ASC_ISSUER_ID", "Issuer ID", "text", &settings.asc_issuer_id, &[])) }
                }))
            }))
        }))
        @if (has_certificate && removable("CERT_P12")) || (has_key && removable("ASC_KEY_FILE")) {
            (setting(html! { "Remove credentials" }, html! { p { "Deletes them from this server. Nothing can be signed until you add new ones. Installed apps and install links keep working." } }, html! {
                div class="actions" {
                    @if has_certificate && removable("CERT_P12") { button type="button" class="button danger" data-remove="CERT_P12" data-confirm="Remove the certificate?" { "Remove certificate" } }
                    @if has_key && removable("ASC_KEY_FILE") { button type="button" class="button danger" data-remove="ASC_KEY_FILE" data-confirm="Remove the team key?" { "Remove key" } }
                }
            }))
        }
    }
}

pub fn apps(site: &Site) -> Html {
    let active = site.services.active();
    let settings = &active.settings;
    let control = Control { site };
    html! {
        (form(site, html! {
            (setting(named("PUBLIC_URL", "Address of this site"), html! {
                p { "Install links and QR codes start with it. Your iPhone has to reach it over HTTPS with a trusted certificate." }
                p class="effect" { "A wrong address breaks installing, not the apps on your phone. You can change it back any time." }
            }, control.input("PUBLIC_URL", "Address", "url", &settings.public_url, &[])))
            (setting(named("KEEP_BUILDS", "Versions kept per app"), html! {
                p { "Older versions let you go back." }
                p class="effect" { "With a limit, the oldest are deleted the next time you sign that app. Nothing is deleted when you save." }
            }, control.choice("KEEP_BUILDS", "Versions kept", settings.keep_builds, -1, &[-1, 1, 2, 3, 5, 10], |value| match value { -1 => "All".into(), 1 => "Only the newest".into(), many => format!("The newest {many}") })))
            (setting(named("ZIP_LEVEL", "Compression"), html! {
                p { "Stronger makes smaller files, which install faster over a slow connection, but signing takes longer." }
                p class="effect" { "Applies to apps you sign from now on." }
            }, control.choice("ZIP_LEVEL", "Compression", settings.zip_level.into(), 6, &[0, 1, 6, 9], |value| match value { 0 => "None, fastest".into(), 1 => "Light".into(), 6 => "Normal".into(), 9 => "Strong, slowest".into(), other => format!("Level {other} of 9") })))
            (setting(named("MAX_UPLOAD_MB", "Largest upload"), html! {
                p { "Bigger files are refused. Raise it if an app does not fit." }
                p class="effect" { "Applies to the next upload." }
            }, control.choice("MAX_UPLOAD_MB", "Largest upload", settings.max_upload_mb as i64, 4000, &[1000, 2000, 4000, 8000, 16000], |value| bytes(value as u64 * 1_000_000))))
        }))
    }
}

pub fn access(site: &Site) -> Html {
    let active = site.services.active();
    let settings = &active.settings;
    let control = Control { site };
    let has_token = !settings.api_token.is_empty();
    html! {
        (form(site, html! {
            (setting(named("APP_PASSWORD", "New password"), html! {
                p { "At least 8 characters." }
                p class="effect" { "You stay logged in here. Every other browser has to log in again." }
            }, control.input("APP_PASSWORD", "Password", "password", "", &[("autocomplete", "new-password"), ("minlength", "8"), ("placeholder", "Unchanged")])))
            (setting(named("SESSION_DAYS", "Stay logged in"), html! {
                p { "How long a browser stays logged in." }
                p class="effect" { "Other browsers get the new time at their next login." }
            }, control.choice("SESSION_DAYS", "Stay logged in", settings.session_days.into(), 30, &[1, 7, 30, 90, 365], |value| crate::count(value as usize, "day"))))
        }))
        (setting(html! { "API token" }, html! {
            p { "Lets scripts and other programs sign apps. It cannot change these settings. " a href="/api" target="_blank" rel="opener" { "How to use it" } }
            p class="effect" { "There is one at a time and it is shown once. A new one replaces it." }
        }, html! {
            div class="current" { b { @if has_token { "A token is active" } @else { "No token" } } p { @if has_token { "Only a fingerprint of it is stored" } @else { "Programs have no access" } } }
            div class="actions" {
                button type="button" class="button" data-token data-confirm=[has_token.then_some("Replace the API token?")]
                    data-explain="Programs that use the current one stop working." data-yes="Replace" { @if has_token { "Replace the token" } @else { "Create a token" } }
                @if has_token {
                    button type="button" class="button danger" data-delete="/api/token" data-go="/settings/access" data-confirm="Remove the API token?"
                        data-explain="Programs that use it stop working." data-yes="Remove" { "Remove the token" }
                }
            }
        }))
        (setting(html! { "This browser" }, html! { p { "Apps and settings stay as they are." } }, html! {
            form method="post" action="/logout" { button class="button" { (icon!("log-out")) "Log out" } }
        }))
    }
}
