//! The description of the API. It is made from the handlers and types themselves (`#[utoipa::path]`,
//! `ToSchema`), and `/api` shows it with Scalar. The test `api` compares it with real answers.

use utoipa::openapi::OpenApi as Description;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

use super::Shared;

/// Stands for this server's address in the introduction.
const ADDRESS: &str = "https://sign.example.com";

#[derive(OpenApi)]
#[openapi(
    info(title = "Sideload Signer API", description = include_str!("introduction.md")),
    servers((url = "/", description = "This server")),
    tags(
        (name = "Uploads", description = "An IPA arrives in pieces ([tus 1.0](https://tus.io/protocols/resumable-upload)), so a lost connection costs nothing. Three calls are enough: open, send, finish."),
        (name = "Jobs", description = "One upload and everything that happens to it."),
        (name = "Signed apps", description = "Ready to install."),
        (name = "Service", description = "The certificate, the Apple account and this program."),
    ),
    security(("token" = [])),
    modifiers(&Token),
)]
pub struct Introduction;

struct Token;

impl Modify for Token {
    fn modify(&self, description: &mut Description) {
        let scheme = HttpBuilder::new().scheme(HttpAuthScheme::Bearer).description(Some(
            "Made in Settings, Access. It can do everything here, but not change settings. \
             On this page your login is enough, so you can leave it empty.",
        ));
        description.info.license = None; // utoipa adds an empty one
        let components = description.components.get_or_insert_default();
        components.add_security_scheme("token", SecurityScheme::Http(scheme.build()));
    }
}

/// The contents of a file.
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
#[allow(dead_code)] // only describes a body
pub struct Binary(Vec<u8>);

/// The description as JSON, with this server's own address in the examples.
pub fn text(site: &Shared, description: &str) -> String {
    description.replace(ADDRESS, &site.services.active().settings.public_url)
}
