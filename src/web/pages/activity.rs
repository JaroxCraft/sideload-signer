//! Everything that was ever uploaded.

use maud::{Html, html};

use super::format::ago;
use super::parts::job_icon;
use crate::jobs::JobState;
use crate::web::Site;

pub fn activity(site: &Site) -> Html {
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
