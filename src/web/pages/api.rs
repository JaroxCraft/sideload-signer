//! The API documentation, made from the same description that API clients read.

use std::sync::LazyLock;

use maud::{Html, html};
use serde_json::{Map, Value};

use super::parts::{icon, text};
use crate::web::Site;
use crate::web::openapi::{SPEC, resolve};

type Object = Map<String, Value>;

/// The description never changes while the service runs, so its parts of the page are made once.
static CONTENTS: LazyLock<Html> = LazyLock::new(|| {
    html! {
        @for tag in list(&SPEC["tags"]) {
            b { (text(tag, "name")) }
            @for (_, _, method, operation) in operations(tag) {
                a href={ "#" (text(operation, "operationId")) } { (method_name(method)) span { (text(operation, "summary")) } }
            }
        }
        b { "Data" }
        @for (name, _) in fields(&SPEC["components"]["schemas"]) { a href={ "#schema-" (name) } { span { (name) } } }
    }
});

static REFERENCE: LazyLock<Html> = LazyLock::new(|| {
    html! {
        @for tag in list(&SPEC["tags"]) {
            section {
                header { h2 { (text(tag, "name")) } p { (marked(text(tag, "description"))) } }
                @for (path, item, method, operation) in operations(tag) { (describe(path, item, method, operation)) }
            }
        }
        section {
            header { h2 { "Data" } p { "What the answers are made of." } }
            @for (name, schema) in fields(&SPEC["components"]["schemas"]) {
                details class="schema" id={ "schema-" (name) } {
                    summary { code { (name) } }
                    @if !text(schema, "description").is_empty() { p { (marked(text(schema, "description"))) } }
                    (properties(schema))
                }
            }
        }
    }
});

pub fn reference(site: &Site) -> Html {
    let address = &site.services.active().settings.public_url;
    html! {
        header class="top" {
            h1 { "API" }
            p { "Everything this page does with apps, from your own scripts" }
            div class="actions" {
                a class="button" href="/settings/access" { "Get a token" }
                a class="button" href="/api/openapi.json" { (icon!("download")) "OpenAPI file" }
            }
        }
        div class="reference" {
            nav class="contents" aria-label="On this page" { a href="#start" { span { "Sign your first app" } } (*CONTENTS) }
            div class="chapters" {
                section id="start" {
                    header { h2 { "Sign your first app" } p { "Four commands for a terminal with curl and jq. Every error is JSON with a " code { "detail" } " that says what to do." } }
                    ol class="recipe" { @for (index, (title, explain, command)) in recipe(address).iter().enumerate() {
                        li { div { h3 { (title) } p { (explain) } } (code(&format!("recipe-{index}"), "Terminal", html! { (command) })) }
                    } }
                }
                (*REFERENCE)
            }
        }
    }
}

/// Title, explanation and command of each step. Every command uses the variables of those before it.
fn recipe(address: &str) -> [(&'static str, &'static str, String); 4] {
    [
        (
            "Say who you are",
            "Paste your token from Settings, Access. Every call sends it.",
            format!("BASE={address}\nFILE=app.ipa\nTOKEN=sls_…\nAUTH=\"Authorization: Bearer $TOKEN\""),
        ),
        (
            "Upload the IPA",
            "Open an upload, then send the file to the address you get back.",
            r#"UPLOAD=$BASE$(curl -sf -X POST "$BASE/api/uploads?filename=$FILE" \
  -H "$AUTH" -H "Tus-Resumable: 1.0.0" \
  -H "Upload-Length: $(wc -c < $FILE | tr -d ' ')" \
  -o /dev/null -w '%header{location}')
curl -sf -X PATCH "$UPLOAD" --data-binary @$FILE \
  -H "$AUTH" -H "Tus-Resumable: 1.0.0" -H "Upload-Offset: 0" \
  -H "Content-Type: application/offset+octet-stream""#
                .into(),
        ),
        (
            "Sign it",
            "The braces hold the settings. Empty means standard, which is right for almost every app.",
            r#"JOB=$(curl -sf -X POST "$UPLOAD/finish" \
  -H "$AUTH" --json '{}' | jq -r .job)"#
                .into(),
        ),
        (
            "Get the install link",
            "Waits until the app is signed. Open the link on your iPhone.",
            r#"curl -sf "$BASE/api/jobs/$JOB?wait=50" -H "$AUTH" \
  | jq '{state, error, page: .build.page_url}'"#
                .into(),
        ),
    ]
}

fn code(id: &str, title: &str, content: Html) -> Html {
    html! {
        figure class="code" {
            figcaption { span { (title) } button type="button" class="link" data-copy=(id) { "Copy" } }
            pre id=(id) tabindex="0" { (content) }
        }
    }
}

/// Path, everything about it, method and operation of all calls in a chapter.
fn operations(
    tag: &'static Value,
) -> impl Iterator<Item = (&'static str, &'static Value, &'static str, &'static Value)> {
    let of_path = |(path, item): (&'static String, &'static Value)| {
        fields(item).map(move |(method, operation)| (path.as_str(), item, method.as_str(), operation))
    };
    fields(&SPEC["paths"]).flat_map(of_path).filter(|(.., operation)| operation["tags"][0] == tag["name"])
}

fn method_name(method: &str) -> Html {
    let short = match method {
        "delete" => "DEL".into(),
        "options" => "OPT".into(),
        other => other.to_uppercase(),
    };
    html! { span class={ "method " (method) } title=(method.to_uppercase()) { (short) } }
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
    let id = text(operation, "operationId");
    let parameters: Vec<&Value> =
        list(&item["parameters"]).chain(list(&operation["parameters"])).map(resolve).collect();
    let body = fields(&operation["requestBody"]["content"]).next();
    let good = fields(&operation["responses"]).map(|(status, response)| (status, resolve(response))).next();
    let answer =
        good.and_then(|(status, response)| Some((status, response["content"]["application/json"].get("schema")?)));
    html! {
        article class="operation" id=(id) {
            div {
                h3 { (text(operation, "summary")) }
                p class="address" { (method_name(method)) code { (path) } }
                @if !text(operation, "description").is_empty() { p { (marked(text(operation, "description"))) } }
                @if !parameters.is_empty() {
                    h4 { "Parameters" }
                    dl class="properties" { @for parameter in &parameters {
                        dt { code { (text(parameter, "name")) } }
                        dd {
                            span class="muted" { (text(parameter, "in")) ", " (type_of(&parameter["schema"])) @if parameter["required"] != true { ", optional" } }
                            @if !text(parameter, "description").is_empty() { p { (marked(text(parameter, "description"))) } }
                        }
                    } }
                }
                @if let Some((kind, content)) = body { h4 { "Body" } p { (type_of(&content["schema"])) span class="muted" { " as " (kind) } } }
                h4 { "Answers" }
                dl class="properties" { @for (status, response) in fields(&operation["responses"]) {
                    @let response = resolve(response);
                    @let content = fields(&response["content"]).next().filter(|(_, content)| content.get("schema").is_some());
                    dt { code { (status) } }
                    dd { (marked(text(response, "description"))) @if let Some((_, content)) = content { " " (type_of(&content["schema"])) } }
                } }
            }
            div class="samples" {
                (code(&format!("request-{id}"), "Request", html! { (request(path, method, &parameters, body)) }))
                @if let Some((status, schema)) = answer { (code(&format!("answer-{id}"), &format!("Answer {status}"), json(&sample(schema, 0), 0))) }
                details class="try" {
                    summary { "Try it here" }
                    form data-method=(method) data-path=(path) data-body=[body.map(|(kind, _)| kind)] {
                        @for parameter in &parameters { (input(parameter)) }
                        @if let Some((kind, content)) = body {
                            div class="field" { label { "Body"
                                @if kind == "application/json" { textarea name="body" rows="3" spellcheck="false" { (content["example"]) } }
                                @else { input type="file" name="body"; }
                            } }
                        }
                        button class={ "button " (if method == "delete" { "danger" } else { "" }) } disabled data-ready { "Send" }
                        pre class="log" role="status" tabindex="0" hidden {}
                    }
                }
            }
        }
    }
}

/// The call as a command for the terminal.
fn request(path: &str, method: &str, parameters: &[&Value], body: Option<(&String, &Value)>) -> String {
    let placed = |place: &'static str| {
        parameters.iter().filter(move |parameter| text(parameter, "in") == place && parameter["required"] == true)
    };
    let value = |parameter: &Value| parameter.get("example").map_or("…".into(), plain);
    let query: Vec<String> =
        placed("query").map(|parameter| format!("{}={}", text(parameter, "name"), value(parameter))).collect();
    let mark = if query.is_empty() { "" } else { "?" };
    let address = format!("\"$BASE{}{mark}{}\"", path.replace("{id}", "$ID"), query.join("&"));
    let how = match method {
        "get" => String::new(),
        "head" => "--head ".into(),
        other => format!("-X {} ", other.to_uppercase()),
    };
    let mut lines = vec![format!("curl {how}{address}"), "-H \"$AUTH\"".into()];
    lines.extend(placed("header").map(|parameter| format!("-H \"{}: {}\"", text(parameter, "name"), value(parameter))));
    match body {
        Some((kind, content)) if kind == "application/json" => lines.push(format!("--json '{}'", content["example"])),
        Some((kind, _)) if kind == "multipart/form-data" => lines.push("-F file=@tweak.dylib".into()),
        Some((kind, _)) => lines.extend([format!("-H \"Content-Type: {kind}\""), "--data-binary @app.ipa".into()]),
        None => {}
    }
    lines.join(" \\\n  ")
}

/// An answer that fits a schema. Only the outer two levels are filled in, to keep it readable.
fn sample(schema: &'static Value, depth: usize) -> Value {
    let schema = resolve(schema);
    if let Some(known) = ["example", "const", "default"].iter().find_map(|key| schema.get(*key)) {
        return known.clone();
    }
    if let Some(choice) = schema["oneOf"].get(0) {
        return sample(choice, depth);
    }
    if let Some(value) =
        schema["enum"].as_array().and_then(|values| values.iter().find(|value| **value == "done").or(values.first()))
    {
        return value.clone();
    }
    let kind = schema["type"].as_str().or(schema["type"][0].as_str()).unwrap_or_default();
    match kind {
        "object" if depth < 2 => Value::Object(
            fields(&schema["properties"]).map(|(name, field)| (name.clone(), sample(field, depth + 1))).collect(),
        ),
        "array" if depth < 1 => Value::Array(vec![sample(&schema["items"], depth + 1)]),
        "object" => Value::Object(Object::new()),
        "array" => Value::Array(Vec::new()),
        "boolean" => true.into(),
        "string" => "".into(),
        _ => 0.into(),
    }
}

/// JSON with its names and texts marked, so they can be coloured.
fn json(value: &Value, depth: usize) -> Html {
    let line = |depth: usize| format!("\n{}", "  ".repeat(depth));
    html! { @match value {
        Value::Object(entries) if !entries.is_empty() => {
            "{" @for (index, (name, value)) in entries.iter().enumerate() { @if index > 0 { "," } (line(depth + 1)) span class="name" { "\"" (name) "\"" } ": " (json(value, depth + 1)) } (line(depth)) "}"
        }
        Value::Array(items) if !items.is_empty() => {
            "[" @for (index, item) in items.iter().enumerate() { @if index > 0 { "," } (line(depth + 1)) (json(item, depth + 1)) } (line(depth)) "]"
        }
        Value::String(_) => span class="text" { (value) },
        _ => (value),
    } }
}

fn input(parameter: &'static Value) -> Html {
    let name = text(parameter, "name");
    let example = parameter.get("example").filter(|_| parameter["required"] == true).map(plain);
    html! {
        div class="field" { label {
            code { (name) } @if parameter["required"] != true { span class="muted" { " optional" } }
            input name=(name) data-in=(text(parameter, "in")) value=[example] required[parameter["required"] == true] autocomplete="off";
        } }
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
