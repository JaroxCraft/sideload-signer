//! The API for scripts: tokens, signing in three calls, and that its documentation tells the truth.

use serde_json::{Value, json};

use crate::support::*;

const JSON: (&str, &str) = ("content-type", "application/json");

/// A client that only has a token, and the token as a header.
fn script(server: &Server) -> (Client, String) {
    let token = server.owner().post("/api/token").json()["token"].as_str().unwrap().to_owned();
    (server.visitor(), format!("Bearer {token}"))
}

#[test]
fn a_token_opens_the_api_but_not_the_settings() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let (script, token) = script(&server);
    let call =
        |method: &str, path: &str, token: &str| script.send(method, path, &[("authorization", token)], b"").status;
    assert_eq!(call("GET", "/api/builds", &token), 200);
    for wrong in ["", "Bearer ", "Bearer sls_wrong", token.trim_start_matches("Bearer ")] {
        assert_eq!(call("GET", "/api/builds", wrong), 401, "{wrong:?}");
    }
    for private in ["/api/token", "/api/settings", "/api/setup/certificate", "/api/setup/device"] {
        assert_eq!(call("POST", private, &token), 403, "{private}");
    }
    assert_eq!(call("GET", "/settings", &token), 303);
    let saved = std::fs::read_to_string(folder.path().join("private/settings.json")).unwrap();
    assert!(!saved.contains(token.trim_start_matches("Bearer ")));
    // A new one replaces it, and it can be removed.
    let (_, newer) = self::script(&server);
    assert_eq!((call("GET", "/api/builds", &token), call("GET", "/api/builds", &newer)), (401, 200));
    assert_eq!(server.owner().send("DELETE", "/api/token", &[OWN], b"").status, 200);
    assert_eq!(call("GET", "/api/builds", &newer), 401);
}

#[test]
fn a_script_signs_an_app_in_three_calls() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let (script, token) = script(&server);
    let auth = ("authorization", token.as_str());
    let data = ipa(&demo_app(&[], &[]));
    let size = data.len().to_string();
    let opened = script.send("POST", "/api/uploads?filename=a.ipa", &[auth, TUS, ("upload-length", &size)], b"");
    let upload = opened.header("location").to_owned();
    let piece = [auth, TUS, ("upload-offset", "0"), ("content-type", "application/offset+octet-stream")];
    assert_eq!(script.send("PATCH", &upload, &piece, &data).status, 204);
    let finish =
        |body: Value| script.send("POST", &format!("{upload}/finish"), &[auth, JSON], body.to_string().as_bytes());
    assert_eq!(finish(json!({"inject": ["a.dylib"]})).status, 400);
    assert_eq!(finish(json!({"nope": 1})).status, 400);
    let job = finish(json!({"display_name": "Scripted"})).json()["job"].as_str().unwrap().to_owned();
    let job = script.send("GET", &format!("/api/jobs/{job}?wait=50"), &[auth], b"").json();
    assert_eq!(
        (job["state"].as_str(), job["build"]["name"].as_str()),
        (Some("done"), Some("Scripted")),
        "{}",
        job["error"]
    );
}

#[test]
fn errors_always_look_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let answers = [
        (404, owner.get("/api/nothing")),
        (404, owner.get("/api/jobs/x")),
        (405, owner.post("/api/builds")),
        (400, owner.get("/api/jobs/x?since=many")),
        (400, owner.send("POST", "/api/jobs/x/options", &[OWN, JSON], b"{")),
        (415, owner.send("POST", "/api/jobs/x/options", &[OWN], b"{}")),
    ];
    for (status, answer) in answers {
        assert_eq!(answer.status, status, "{}", answer.text());
        assert!(answer.json()["detail"].as_str().is_some_and(|detail| !detail.is_empty()));
    }
    // People get a page instead.
    for path in ["/nothing", "/i/nothing"] {
        let answer = owner.get(path);
        assert_eq!((answer.status, answer.header("content-type")), (404, "text/html; charset=utf-8"));
    }
}

/// A schema without references, and with the parts it is put together from as one.
fn whole(spec: &Value, schema: &Value) -> Value {
    if let Some(reference) = schema["$ref"].as_str() {
        return whole(spec, spec.pointer(&reference[1..]).unwrap());
    }
    let Some(parts) = schema["allOf"].as_array() else { return schema.clone() };
    let mut result = json!({"type": "object", "properties": {}, "required": []});
    for part in parts.iter().map(|part| whole(spec, part)) {
        let properties = part["properties"].as_object().cloned().unwrap_or_default();
        result["properties"].as_object_mut().unwrap().extend(properties);
        let required = part["required"].as_array().cloned().unwrap_or_default();
        result["required"].as_array_mut().unwrap().extend(required);
    }
    result
}

/// Compares a value with its schema: right types, nothing missing and nothing undocumented.
fn check(spec: &Value, schema: &Value, value: &Value, at: &str) {
    let schema = &whole(spec, schema);
    if let Some(choices) = schema["oneOf"].as_array() {
        let choice = choices.iter().find(|choice| (choice["type"] == "null") == value.is_null());
        return check(spec, choice.unwrap(), value, at);
    }
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    let allowed: Vec<&Value> = schema["type"].as_array().map_or(vec![&schema["type"]], |kinds| kinds.iter().collect());
    let fits = allowed.iter().any(|allowed| **allowed == kind || (kind == "integer" && **allowed == "number"));
    assert!(fits, "{at} is {kind}, documented as {}", schema["type"]);
    if let Some(choices) = schema["enum"].as_array() {
        assert!(choices.contains(value), "{at} is {value}, documented as one of {choices:?}");
    }
    for item in value.as_array().into_iter().flatten() {
        check(spec, &schema["items"], item, &format!("{at}[]"));
    }
    for (name, field) in value.as_object().into_iter().flatten() {
        let documented = &schema["properties"][name];
        assert!(!documented.is_null(), "{at}.{name} is not documented");
        check(spec, documented, field, &format!("{at}.{name}"));
    }
    for name in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        assert!(value.get(name).is_some(), "{at}.{name} is documented but missing");
    }
}

#[test]
fn the_documentation_describes_the_real_answers() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let files = demo_app(&["com.example.demo.share"], &["group.com.example.demo"]);
    let done = owner.signed(&ipa(&files), json!({"version": "2.0"}));
    assert_eq!(done["state"], "done", "{}", done["error"]);
    let broken = owner.upload(b"PK, but not an archive");
    owner.wait_for(&broken, &["failed"]);
    let waiting = owner.upload(&ipa(&files));
    owner.wait_for(&waiting, &["review"]);

    let spec = owner.get("/api/openapi.json").json();
    assert!(owner.get("/api").text().contains("/static/scalar.js.gz"));
    assert!(spec["info"]["description"].as_str().unwrap().contains("BASE=https://sign.example\n"));
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, operation) in item.as_object().unwrap().iter().filter(|(name, _)| *name != "parameters") {
            let id = if path.contains("/builds/") { &done["build"]["build_id"] } else { &done["id"] };
            let id = if method == "get" { id.as_str().unwrap() } else { "x" };
            let answer = owner.send(&method.to_uppercase(), &path.replace("{id}", id), &[OWN, TUS], b"");
            assert!(answer.status != 405 && !answer.text().contains("nothing at this address"), "{method} {path}");
            let schema = &operation["responses"]["200"]["content"]["application/json"]["schema"];
            if method == "get" && !schema.is_null() {
                assert_eq!(answer.status, 200, "{path}");
                check(&spec, schema, &answer.json(), path);
            }
        }
    }
    let response_schema = |path: &str, method: &str, status: &str| {
        &spec["paths"][path][method]["responses"][status]["content"]["application/json"]["schema"]
    };
    let error = owner.get("/api/jobs/x");
    assert_eq!(error.status, 404);
    check(&spec, response_schema("/api/jobs/{id}", "get", "4XX"), &error.json(), "GET /api/jobs/x");

    let build_id = done["build"]["build_id"].as_str().unwrap();
    let attached = owner.post_form(&format!("/api/jobs/{waiting}/attachments"), &[], &[("file", "T.dylib", b"x")]);
    assert_eq!(attached.status, 200, "{}", attached.text());
    check(&spec, response_schema("/api/jobs/{id}/attachments", "post", "200"), &attached.json(), "attach");

    let cancelled = owner.post(&format!("/api/jobs/{waiting}/cancel"));
    assert_eq!(cancelled.status, 200, "{}", cancelled.text());
    check(&spec, response_schema("/api/jobs/{id}/cancel", "post", "200"), &cancelled.json(), "cancel");

    let resigned = owner.post(&format!("/api/builds/{build_id}/resign?review=1"));
    assert_eq!(resigned.status, 200, "{}", resigned.text());
    let resigned = resigned.json();
    check(&spec, response_schema("/api/builds/{id}/resign", "post", "200"), &resigned, "resign");
    let resigned_id = resigned["job"].as_str().unwrap();
    owner.wait_for(resigned_id, &["review"]);

    let submitted = owner.send("POST", &format!("/api/jobs/{resigned_id}/options"), &[OWN, JSON], b"{}");
    assert_eq!(submitted.status, 200, "{}", submitted.text());
    check(&spec, response_schema("/api/jobs/{id}/options", "post", "200"), &submitted.json(), "options");
    owner.wait_for(resigned_id, &["done", "failed"]);

    let deleted_job = owner.send("DELETE", &format!("/api/jobs/{broken}"), &[OWN], b"");
    assert_eq!(deleted_job.status, 200, "{}", deleted_job.text());
    check(&spec, response_schema("/api/jobs/{id}", "delete", "200"), &deleted_job.json(), "delete job");

    let deleted_build = owner.send("DELETE", &format!("/api/builds/{build_id}"), &[OWN], b"");
    assert_eq!(deleted_build.status, 200, "{}", deleted_build.text());
    check(&spec, response_schema("/api/builds/{id}", "delete", "200"), &deleted_build.json(), "delete build");
}
