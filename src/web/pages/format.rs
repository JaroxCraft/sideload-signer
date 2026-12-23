//! Numbers, dates and versions as people read them.

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::count;
use crate::jobs::now;

pub use crate::apple::provisioning::ENDS_SOON_DAYS;

pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut size, mut unit) = (count as f64, 0);
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    if unit < 2 { format!("{size:.0} {}", UNITS[unit]) } else { format!("{size:.1} {}", UNITS[unit]) }
}

pub fn duration(seconds: f64) -> String {
    match seconds {
        s if s < 1.0 => "less than 1 s".into(),
        s if s < 60.0 => format!("{s:.0} s"),
        s => match (s as u64 / 60, s as u64 % 60) {
            (minutes, 0) => format!("{minutes} min"),
            (minutes, rest) => format!("{minutes} min {rest} s"),
        },
    }
}

pub fn date(moment: Timestamp) -> String {
    moment.to_zoned_datetime(TimeZone::system()).strftime("%-d %b %Y").to_string()
}

pub fn date_of(seconds: f64) -> String {
    date(Timestamp::from_microsecond((seconds * 1e6) as i64).unwrap_or_default())
}

pub fn date_text(iso: &str) -> String {
    let naive = iso.get(..19).and_then(|text| text.parse::<jiff::civil::DateTime>().ok());
    naive
        .and_then(|moment| moment.to_zoned_datetime(TimeZone::UTC).ok())
        .map_or("–".into(), |moment| date(moment.timestamp()))
}

pub fn ago(seconds: f64) -> String {
    let age = (now() - seconds).max(0.0) as usize;
    match age {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", age / 60),
        3600..86400 => format!("{} ago", count(age / 3600, "hour")),
        86400..5_184_000 => format!("{} ago", count(age / 86400, "day")),
        _ => format!("{} ago", count(age / 2_592_000, "month")),
    }
}

pub fn days(left: i64) -> String {
    if left < 0 { "Expired".into() } else { count(left as usize, "day") }
}

pub fn urgency(left: Option<i64>) -> &'static str {
    match left {
        Some(left) if left < 0 => "bad",
        Some(left) if left < ENDS_SOON_DAYS => "soon",
        _ => "",
    }
}

pub fn version_text(version: &str, build: &str) -> String {
    if build.is_empty() || build == version { version.to_owned() } else { format!("{version} ({build})") }
}
