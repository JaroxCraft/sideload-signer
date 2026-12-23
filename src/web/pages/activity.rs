//! Everything that was ever uploaded.

use maud::{Html, html};

use super::format::ago;
use super::parts::{file_label, job_icon};
use crate::count;
use crate::jobs::JobState;
use crate::web::Site;

pub fn activity(site: &Site) -> Html {
    let jobs = site.services.store.all();
    let failed = jobs.iter().filter(|job| job.state() == JobState::Failed).count();
    html! {
        header class="top" {
            h1 { "Activity" }
            p { (count(jobs.len(), "upload")) @if failed > 0 { ", " (failed) " didn't work" } }
        }
        section class="card" { (entries(site, usize::MAX)) }
    }
}

/// The newest uploads and what became of them.
pub fn entries(site: &Site, most: usize) -> Html {
    let jobs = site.services.store.all();
    html! {
        @if jobs.is_empty() { p class="muted" { "Every app you sign leaves an entry here." } }
        ul class="lines entries" { @for handle in jobs.iter().take(most) {
            @let job = handle.lock();
            li { a class="row" href={ "/jobs/" (job.id) } {
                (job_icon(&job.id, job.has_icon, job.title(), "small"))
                span class="what" {
                    b { (job.title()) " " span { (job.app_text("version")) } }
                    @if job.title() != job.filename { (file_label(&job.filename)) }
                    @if job.state == JobState::Failed { small class="bad" { (job.error) } }
                }
                span class={ "state " (job.state.class()) } { (job.state.label()) }
                span class="when" { (ago(job.created)) }
            } }
        } }
    }
}
