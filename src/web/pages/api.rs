//! The API documentation. Scalar (https://scalar.com) draws it from `/api/openapi.json`; it is a page of its
//! own, because it brings its own sidebar. See `frontend/reference.ts`.

use maud::{DOCTYPE, Html, html};

use super::layout::brand_mark;
use super::parts::icon;
use crate::web::Site;

pub fn reference(site: &Site) -> Html {
    let version = &site.asset_version;
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                meta name="color-scheme" content="dark light";
                title { "API · Sideload Signer" }
                link rel="icon" href="/static/favicon.svg" type="image/svg+xml";
                link rel="preload" href="/static/onest.woff2" as="font" type="font/woff2" crossorigin;
                link rel="stylesheet" href={ "/static/reference.css?v=" (version) };
                script src={ "/static/scalar.js.gz?v=" (version) } defer {}
                script src={ "/static/reference.js?v=" (version) } defer {}
            }
            body {
                header class="bar" {
                    a class="bar-home" href="/" { (icon!("chevron-left")) (brand_mark()) "Sideload Signer" }
                    a class="bar-link" href="/settings/access" { "Get a token" }
                }
                main id="reference" { p class="bar-wait" { "Loading the API documentation" } }
            }
        }
    }
}
