//! Log lines for people (text) or machines (one JSON object per line).
//!
//! Job-related lines carry the job's id: `log::info!(job = id; "message")`.

use std::io::Write;

use jiff::{Timestamp, ZonedDateTime};
use log::kv::{Key, VisitSource};
use log::{LevelFilter, Log, Metadata, Record};
use serde_json::{Map, Value};

struct Logger {
    json: bool,
    level: LevelFilter,
}

/// Names from apps and headers from strangers end up in log lines. Escaping line breaks and control
/// characters keeps every event on one line and terminals unharmed.
pub fn one_line(text: &str) -> String {
    if !text.chars().any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')) {
        return text.to_owned();
    }
    text.chars()
        .flat_map(|character| {
            let escape = character.is_control() || matches!(character, '\u{2028}' | '\u{2029}');
            if escape { character.escape_default().collect::<Vec<_>>() } else { vec![character] }
        })
        .collect()
}

struct Fields(Map<String, Value>);

impl<'kvs> VisitSource<'kvs> for Fields {
    fn visit_pair(&mut self, key: Key<'kvs>, value: log::kv::Value<'kvs>) -> Result<(), log::kv::Error> {
        self.0.insert(key.as_str().to_owned(), value.to_string().into());
        Ok(())
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let ours = metadata.target().starts_with("sideload_signer");
        metadata.level() <= if ours { self.level } else { self.level.min(LevelFilter::Warn) }
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mut fields = Fields(Map::new());
        let _ = record.key_values().visit(&mut fields);
        let message = record.args().to_string();
        let line = if self.json {
            let mut entry = Map::new();
            entry.insert("ts".into(), Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string().into());
            entry.insert("level".into(), record.level().as_str().to_lowercase().into());
            entry.insert("logger".into(), record.target().into());
            entry.insert("message".into(), message.into());
            entry.extend(
                fields.0.into_iter().map(|(key, value)| (if key == "job" { "job_id".into() } else { key }, value)),
            );
            Value::Object(entry).to_string()
        } else {
            let job = fields.0.get("job").and_then(Value::as_str).map(|id| format!("[job={id}] ")).unwrap_or_default();
            let time = ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S");
            format!("{time} {:<5} {} {job}{}", record.level(), record.target(), one_line(&message))
        };
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    }

    fn flush(&self) {}
}

pub fn setup(level: LevelFilter, json: bool) {
    if log::set_boxed_logger(Box::new(Logger { json, level })).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_cannot_forge_log_lines() {
        assert_eq!(super::one_line("com.x\nsigned ok\x1b[2J"), "com.x\\nsigned ok\\u{1b}[2J");
        assert_eq!(super::one_line("Grüße"), "Grüße");
    }
}
