//! The settings form.

use maud::{Html, html};

use super::format::date;
use crate::web::Site;

pub const PROJECT: &str = "https://github.com/JaroxCraft/sideload-signer";

pub struct Field<'a> {
    name: &'a str,
    label: &'a str,
    kind: &'a str,
    value: String,
    hint: &'a str,
}

pub fn settings(site: &Site, saved: bool) -> Html {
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
        section {
            h2 { "API" }
            p { "Sign from scripts and other programs. " a href="/docs" { "Read the documentation" } }
            div class="actions" {
                button type="button" class="button" data-token data-confirm=[(!settings.api_token.is_empty()).then_some("Replace the API token?")]
                    data-explain="Programs that use the current one stop working." data-yes="Replace" { @if settings.api_token.is_empty() { "Create a token" } @else { "Replace the token" } }
                @if !settings.api_token.is_empty() {
                    button type="button" class="button danger" data-delete="/api/token" data-go="/settings" data-confirm="Remove the API token?"
                        data-explain="Programs that use it stop working." data-yes="Remove" { "Remove the token" }
                }
            }
        }
        form method="post" action="/logout" class="logout" { button class="button" { "Log out" } }
        p class="muted" { "Sideload Signer " (crate::VERSION) ", " a href=(PROJECT) target="_blank" rel="noopener" { "source code" } " and " a href={ (PROJECT) "/blob/main/CHANGELOG.md" } target="_blank" rel="noopener" { "changes" } }
    }
}
