//! Pages for visitors who are not logged in.

use std::sync::Arc;

use maud::{Html, html};

use super::format::{bytes, date, urgency};
use super::layout::{alone, brand_mark};
use super::parts::{build_icon, insecure_note};
use super::settings::DOCS;
use crate::library::Build;
use crate::web::Site;
use crate::web::install::install_url;

/// `code` is the setup code while everyone may choose the password (see `auth.rs`).
pub fn login(site: &Site, setup: bool, code: Option<&str>, next: &str, failed: u8) -> Html {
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
    let code_file = site.services.active().settings.private_dir().join("setup-code");
    let code_file = code_file.display();
    let problem = match (failed, setup) {
        (0, _) => None,
        (2, _) => Some("Choose a different password with at least 8 characters."),
        (_, true) if code.is_some() => Some("This page was out of date. Please try again."),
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
            @if code.is_some() {
                p { "It protects this service. Then we set up signing together, step by step." }
            } @else if setup {
                p { "To prove this is your server, read the one-time code on it:" }
                (command("setup-command", &format!("{compose} cat {code_file}")))
                p { "Or in the console of the container:" }
                (command("console-command", &format!("start cat {code_file}")))
                p { a href={ (DOCS) "/install/#if-it-asks-for-a-setup-code" } target="_blank" rel="noopener" { "Why is there a code?" } }
            }
            @if setup { (insecure_note()) }
            form method="post" action="/login" {
                input type="hidden" name="next" value=(next);
                @if let Some(code) = code { input type="hidden" name="password" value=(code); }
                @else {
                    div class="field" {
                        label for="password" { @if setup { "Setup code" } @else { "Password" } }
                        input id="password" type="password" name="password" autocomplete=(if setup { "off" } else { "current-password" }) autofocus required;
                    }
                }
                @if setup {
                    div class="field" {
                        label for="new_password" { "New password" }
                        input id="new_password" type="password" name="new_password" autocomplete="new-password" minlength="8" autofocus[code.is_some()] required;
                        p class="hint" { "At least 8 characters." }
                    }
                }
                @if let Some(problem) = problem { p class="bad" role="alert" { (problem) } }
                button class="button primary" { @if code.is_some() { "Continue" } @else if setup { "Save and log in" } @else { "Log in" } }
            }
        },
    )
}

/// The public page behind the QR code.
pub fn install(site: &Arc<Site>, build: &Build) -> Html {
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

pub fn missing(site: &Site, title: &str, detail: &str) -> Html {
    alone(site, title, "login", html! { h1 { (title) } p { (detail) } a class="button" href="/" { "Go to your apps" } })
}
