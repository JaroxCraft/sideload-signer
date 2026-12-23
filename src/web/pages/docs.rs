//! The API documentation, made from the same description that API clients read.

use std::sync::LazyLock;

use maud::{Html, html};
use serde_json::{Map, Value};

use super::parts::text;
use crate::web::Site;
use crate::web::openapi::{SPEC, resolve};

type Object = Map<String, Value>;

/// The description never changes while the service runs, so its page is made once.
static REFERENCE: LazyLock<Html> = LazyLock::new(|| {
    html! {
        @for tag in list(&SPEC["tags"]) {
            section {
                h2 { (text(tag, "name")) }
                p class="muted" { (marked(text(tag, "description"))) }
                @for (path, item) in fields(&SPEC["paths"]) {
                    @for (method, operation) in fields(item).filter(|(_, operation)| operation["tags"][0] == tag["name"]) {
                        (describe(path, item, method, operation))
                    }
                }
            }
        }
        section {
            h2 { "Data" }
            @for (name, schema) in fields(&SPEC["components"]["schemas"]) {
                details class="operation" {
                    summary { code { (name) } }
                    div id={ "schema-" (name) } {
                        @if !text(schema, "description").is_empty() { p { (marked(text(schema, "description"))) } }
                        (properties(schema))
                    }
                }
            }
        }
    }
});

pub fn docs(site: &Site) -> Html {
    let address = &site.services.active().settings.public_url;
    html! {
        div class="heading" { h1 { "API" } a class="button" href="/api/openapi.json" { "OpenAPI file" } }
        p { (marked(text(&SPEC["info"], "description"))) " Tokens are made in " a href="/settings" { "Settings" } "." }
        section {
            h2 { "Sign an app from the command line" }
            div class="command" { pre id="example" { (example(address)) } button type="button" class="button" data-copy="example" { "Copy" } }
        }
        (*REFERENCE)
    }
}

fn example(address: &str) -> String {
    format!(
        r#"API={address}/api; AUTH="Authorization: Bearer $TOKEN"; TUS="Tus-Resumable: 1.0.0"; FILE=app.ipa
UPLOAD={address}$(curl -sfX POST "$API/uploads?filename=$FILE" -H "$AUTH" -H "$TUS" \
  -H "Upload-Length: $(wc -c < $FILE | tr -d ' ')" -D - -o /dev/null | tr -d '\r' | awk 'tolower($1)=="location:"{{print $2}}')
curl -sfX PATCH "$UPLOAD" -H "$AUTH" -H "$TUS" -H "Upload-Offset: 0" \
  -H "Content-Type: application/offset+octet-stream" --data-binary @$FILE
JOB=$(curl -sfX POST "$UPLOAD/finish" -H "$AUTH" --json '{{}}' | jq -r .job)
curl -sf "$API/jobs/$JOB?wait=50" -H "$AUTH" | jq '{{state, error, page: .build.page_url}}'"#
    )
}

fn list(value: &'static Value) -> impl Iterator<Item = &'static Value> {
    value.as_array().into_iter().flatten()
}

fn fields(value: &'static Value) -> impl Iterator<Item = (&'static String, &'static Value)> {
    value.as_object().into_iter().flat_map(Object::iter).filter(|(name, _)| *name != "parameters")
}

/// Text with `code` and [links](https://…).
fn marked(source: &str) -> Html {
    html! {
        @for (index, part) in source.split('`').enumerate() {
            @if index % 2 == 1 { code { (part) } }
            @else if let Some([before, label, address, after]) = link(part) { (before) a href=(address) target="_blank" rel="noopener" { (label) } (after) }
            @else { (part) }
        }
    }
}

/// The text before a link, its label, its address and the text after it.
fn link(part: &str) -> Option<[&str; 4]> {
    let (before, rest) = part.split_once('[')?;
    let (label, rest) = rest.split_once("](")?;
    let (address, after) = rest.split_once(')')?;
    Some([before, label, address, after])
}

fn describe(path: &str, item: &'static Value, method: &str, operation: &'static Value) -> Html {
    let parameters: Vec<&Value> =
        list(&item["parameters"]).chain(list(&operation["parameters"])).map(resolve).collect();
    let body = fields(&operation["requestBody"]["content"]).next();
    html! {
        details class="operation" id=(text(operation, "operationId")) {
            summary { b class="method" { (method) } code { (path) } span { (text(operation, "summary")) } }
            @if !text(operation, "description").is_empty() { p { (marked(text(operation, "description"))) } }
            form class="try" data-method=(method) data-path=(path) data-body=[body.map(|(kind, _)| kind)] {
                @for parameter in &parameters { (input(parameter)) }
                @if let Some((kind, content)) = body {
                    div class="field" {
                        label { span { "Body, " (type_of(&content["schema"])) }
                            @if kind == "application/json" { textarea name="body" rows="3" spellcheck="false" { (content["example"]) } }
                            @else { input type="file" name="body"; }
                        }
                    }
                }
                div class="actions" { button class="button" disabled data-ready { "Try it" } }
                pre class="log" role="status" hidden {}
            }
            h3 { "Answers" }
            dl { @for (status, response) in fields(&operation["responses"]) {
                @let response = resolve(response);
                @let content = fields(&response["content"]).next();
                dt { (status) }
                dd { (marked(text(response, "description"))) @if let Some((_, content)) = content.filter(|(_, content)| content.get("schema").is_some()) { " " (type_of(&content["schema"])) } }
            } }
        }
    }
}

fn input(parameter: &'static Value) -> Html {
    let (name, schema) = (text(parameter, "name"), &parameter["schema"]);
    let example = parameter.get("example").filter(|_| parameter["required"] == true).map(plain);
    html! {
        div class="field" { label {
            code { (name) } " " span class="muted" { (text(parameter, "in")) ", " (type_of(schema)) @if parameter["required"] != true { ", optional" } }
            input name=(name) data-in=(text(parameter, "in")) value=[example] required[parameter["required"] == true] autocomplete="off";
        } @if !text(parameter, "description").is_empty() { p class="hint" { (marked(text(parameter, "description"))) } } }
    }
}

fn plain(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// Such as `string or null`, `list of Job`, or `one of done, failed`.
fn type_of(schema: &'static Value) -> Html {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.rsplit('/').next().unwrap_or_default();
        return html! { a href={ "#schema-" (name) } { (name) } };
    }
    let several = |values: &'static Value| list(values).map(plain).collect::<Vec<_>>();
    html! {
        @if schema.get("enum").is_some() { "one of " (several(&schema["enum"]).join(", ")) }
        @else if schema.get("oneOf").is_some() { @for (index, choice) in list(&schema["oneOf"]).enumerate() { @if index > 0 { " or " } (type_of(choice)) } }
        @else if schema["type"] == "array" { "list of " (type_of(&schema["items"])) }
        @else if schema["type"].is_array() { (several(&schema["type"]).join(" or ")) }
        @else if schema["format"] == "binary" { "file" }
        @else { (text(schema, "type")) }
    }
}

fn properties(schema: &'static Value) -> Html {
    html! {
        dl class="properties" { @for (name, property) in fields(&schema["properties"]) {
            dt { code { (name) } }
            dd {
                span class="muted" { (type_of(property)) @if let Some(default) = property.get("default") { ", default " (plain(default)) } }
                @if !text(property, "description").is_empty() { p { (marked(text(property, "description"))) } }
                @if property.get("properties").is_some() { (properties(property)) }
            }
        } }
    }
}
