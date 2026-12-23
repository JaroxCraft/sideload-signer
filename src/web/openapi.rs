//! The description of the API, written by hand in `openapi.json`. The test `api` compares it with the
//! real routes and answers, so it cannot fall behind.

use std::sync::LazyLock;

use serde_json::Value;

pub static SPEC: LazyLock<Value> = LazyLock::new(|| {
    let mut spec: Value = serde_json::from_str(include_str!("openapi.json")).expect("a valid description");
    spec["info"]["version"] = crate::VERSION.into();
    spec
});

/// The part of the description a `$ref` points to, or the value itself.
pub fn resolve(value: &'static Value) -> &'static Value {
    let target = value.get("$ref").and_then(Value::as_str).and_then(|reference| SPEC.pointer(&reference[1..]));
    target.unwrap_or(value)
}
