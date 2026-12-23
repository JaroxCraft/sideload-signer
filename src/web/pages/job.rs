//! The page of one job. An open page fetches its two parts again whenever the job changes.

use std::sync::Arc;

use maud::{Html, html};
use serde_json::Value;

use super::app;
use super::format::{bytes, duration};
use super::parts::{back, icon, job_icon, provisioning_table, text, verification_table, warnings};
use super::review::review;
use crate::ipa::model::file_name;
use crate::jobs::{Job, JobState, StageState};
use crate::web::Site;

pub fn page_title(job: &Job) -> String {
    match job.state {
        JobState::Running => format!("{:.0}% {}", job.progress() * 100.0, job.title()),
        _ => job.title().to_owned(),
    }
}

pub fn page(site: &Arc<Site>, job: &Job, revision: u64, show_log: bool) -> Html {
    html! {
        (back("/jobs", "Activity"))
        div id="job" data-id=(job.id) data-revision=(revision) data-state=(job.state.class()) {
            div id="job-main" { (main(site, job)) }
            details class="card" open[show_log || job.state == JobState::Failed] {
                summary { "Log and technical details" }
                div class="heading" {
                    h3 { "Log" }
                    label class="switch" { span { "Show every step" } input type="checkbox" id="log-debug"; }
                    a class="button" href={ "/api/jobs/" (job.id) "/log.txt" } { (icon!("download")) "Download" }
                }
                div id="log" class="log" role="log" tabindex="0" aria-label="Log" {}
                div id="job-tech" { (technical(job)) }
            }
        }
    }
}

pub fn head(job: &Job, note: &str, actions: Html) -> Html {
    let version = job.app_text("version");
    html! {
        header class="hero" {
            (job_icon(&job.id, job.has_icon, job.title(), "huge"))
            div {
                h1 { (job.title()) }
                p { @if version.is_empty() { (job.filename) } @else { "Version " (version) } @if !note.is_empty() { ", " (note) } }
            }
            div class="actions" { (actions) }
        }
    }
}

pub fn main(site: &Arc<Site>, job: &Job) -> Html {
    match job.state {
        JobState::Review => review(site, job),
        JobState::Queued | JobState::Running => working(site, job),
        JobState::Done => match site.services.library.get(&job.build_id) {
            Some(build) => app::content(site, &build),
            None => html! {
                (head(job, "", delete(job)))
                p class="notice" { "This version was signed and has since been deleted." }
            },
        },
        JobState::Failed | JobState::Cancelled => html! {
            (head(job, "", delete(job)))
            div class="columns" {
                div class="stack" {
                    @if job.state == JobState::Failed {
                        section class="notice wrong" {
                            h2 { (icon!("triangle-alert")) "This didn't work" }
                            p { (job.error) }
                            p class="muted" { "Once that is solved, add the IPA again. The log below shows every step." }
                        }
                    } @else { p class="notice" { "Cancelled. Nothing was signed." } }
                    (warnings(&job.warnings))
                }
                (steps(job))
            }
        },
    }
}

fn delete(job: &Job) -> Html {
    html! {
        button type="button" class="button danger" data-delete={ "/api/jobs/" (job.id) } data-go="/jobs"
            data-confirm="Delete this entry?" data-explain="Its log is deleted too. Signed apps stay." data-yes="Delete" { (icon!("trash-2")) "Delete entry" }
    }
}

fn working(site: &Site, job: &Job) -> Html {
    let ahead = site.services.runner.queue_position(&job.id).saturating_sub(1);
    let running = job.running_stage();
    let reading = job.review_requested;
    let percent = format!("{:.0}%", job.progress() * 100.0);
    html! {
        (head(job, "", html! {
            button type="button" class="button" data-post={ "/api/jobs/" (job.id) "/cancel" } data-confirm="Stop signing this app?" data-yes="Stop" data-no="Keep going" { "Cancel" }
        }))
        div class="columns" {
            section class="card working" {
                p class="now" role="status" {
                    @if ahead > 0 { "Waiting for " (crate::count(ahead, "other app")) }
                    @else if reading { "Reading the app" }
                    @else if let Some(stage) = running { (stage.label) }
                    @else { "Starting" }
                }
                @if reading { p class="muted" { "Next you can check the settings. Nothing is signed yet." } } @else {
                    p class="percent" { (percent) }
                    progress max="1" value=(format!("{:.3}", job.progress())) aria-label="Progress" {}
                    p class="muted" { (running.map(|stage| stage.detail.as_str()).filter(|detail| !detail.is_empty()).unwrap_or("You can leave this page. It goes on without you.")) }
                }
            }
            @if !reading { (steps(job)) }
        }
    }
}

fn steps(job: &Job) -> Html {
    html! {
        ol class="card stages" { @for stage in &job.stages {
            @let (class, word) = match stage.state {
                StageState::Pending => ("pending", ""),
                StageState::Running => ("running", "now"),
                StageState::Done => ("done", "done"),
                StageState::Skipped => ("skipped", "skipped"),
                StageState::Failed => ("failed", "failed"),
            };
            li class=(class) {
                span class="mark" { @if stage.state == StageState::Failed { (icon!("x")) } @else { (icon!("check")) } }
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

// Technical details

pub fn technical(job: &Job) -> Html {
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
