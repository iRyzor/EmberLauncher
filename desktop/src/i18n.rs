//! The catalogs shared with the web UI, plus locale formatting.

use crate::model::Msg;
use chrono::{DateTime, Datelike, Local, TimeZone};
use serde_json::{Map, Value};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Es,
}

type Catalog = HashMap<String, String>;

fn catalog(lang: Lang) -> &'static Catalog {
    static EN: OnceLock<Catalog> = OnceLock::new();
    static ES: OnceLock<Catalog> = OnceLock::new();
    let (cell, raw) = match lang {
        Lang::En => (&EN, include_str!("../../src/locales/en.json")),
        Lang::Es => (&ES, include_str!("../../src/locales/es.json")),
    };
    cell.get_or_init(|| serde_json::from_str(raw).expect("invalid locale catalog"))
}

const MONTHS: [&str; 12] = [
    "date.month.m1",
    "date.month.m2",
    "date.month.m3",
    "date.month.m4",
    "date.month.m5",
    "date.month.m6",
    "date.month.m7",
    "date.month.m8",
    "date.month.m9",
    "date.month.m10",
    "date.month.m11",
    "date.month.m12",
];

fn from_tag(tag: &str) -> Option<Lang> {
    match tag
        .split(['-', '_', '.'])
        .next()?
        .to_ascii_lowercase()
        .as_str()
    {
        "en" => Some(Lang::En),
        "es" => Some(Lang::Es),
        _ => None,
    }
}

/// The preference wins; `system` follows the environment, then what the engine saw.
pub fn detect(preference: &str, environment: &[String], engine: Option<&str>) -> Lang {
    from_tag(preference)
        .or_else(|| {
            environment
                .iter()
                .filter(|v| !v.is_empty())
                .find_map(|v| from_tag(v))
        })
        .or_else(|| engine.and_then(from_tag))
        .unwrap_or_default()
}

pub fn environment() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .collect()
}

/// Replaces `{name}` once; values are never re-interpolated.
pub fn interpolate(template: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let name_end = rest[1..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map(|i| i + 1);
        match name_end {
            Some(end) if end > 1 && rest[end..].starts_with('}') => {
                match value(&rest[1..end]) {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(&rest[..=end]),
                }
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl Lang {
    pub fn has(self, key: &str) -> bool {
        catalog(self).contains_key(key)
    }

    pub fn t(self, key: &str) -> String {
        catalog(self)
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.into())
    }

    pub fn tf(self, key: &str, params: &[(&str, &str)]) -> String {
        interpolate(&self.t(key), |name| {
            params
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_string())
        })
    }

    pub fn map(self, key: &str, params: &Map<String, Value>) -> String {
        interpolate(&self.t(key), |name| params.get(name).map(plain))
    }

    /// Engine messages; an unknown key is reported, never shown as prose.
    pub fn msg(self, message: &Msg) -> String {
        if self.has(&message.key) {
            self.map(&message.key, &message.params)
        } else {
            self.tf("errors.unknown", &[("key", &message.key)])
        }
    }

    /// `<prefix>.<id>`, or the id itself when the catalog does not know it.
    pub fn label(self, prefix: &str, id: &str) -> String {
        let key = format!("{prefix}.{id}");
        if self.has(&key) {
            self.t(&key)
        } else {
            id.into()
        }
    }

    pub fn number(self, value: f64, digits: usize) -> String {
        let text = format!("{value:.digits$}");
        match self {
            Lang::En => text,
            Lang::Es => text.replace('.', ","),
        }
    }

    pub fn bytes(self, value: f64) -> String {
        const K: f64 = 1024.0;
        if value >= K * K * K {
            format!("{} GB", self.number(value / (K * K * K), 2))
        } else if value >= K * K {
            format!("{} MB", self.number(value / (K * K), 1))
        } else {
            format!("{} KB", self.number(value / K, 1))
        }
    }

    pub fn duration(self, seconds: u64) -> String {
        let (h, m) = (seconds / 3600, seconds / 60 % 60);
        if h > 0 {
            self.tf(
                "time.hoursMinutes",
                &[("hours", &h.to_string()), ("minutes", &format!("{m:02}"))],
            )
        } else {
            self.tf("time.minutes", &[("minutes", &m.to_string())])
        }
    }

    fn day_month(self, at: DateTime<Local>, now: DateTime<Local>) -> String {
        let month = self.t(MONTHS[at.month0() as usize]);
        let day = at.day().to_string();
        if at.year() == now.year() {
            self.tf("date.dayMonth", &[("day", &day), ("month", &month)])
        } else {
            self.tf(
                "date.dayMonthYear",
                &[
                    ("day", &day),
                    ("month", &month),
                    ("year", &at.year().to_string()),
                ],
            )
        }
    }

    /// Today, Yesterday or a short date; `clock` appends the time for recent days.
    pub fn date_at(self, at: DateTime<Local>, now: DateTime<Local>, clock: bool) -> String {
        let days = (now.date_naive() - at.date_naive()).num_days();
        let day = match days {
            0 => self.t("date.today"),
            1 => self.t("date.yesterday"),
            _ => return self.day_month(at, now),
        };
        if clock {
            format!("{day}, {}", at.format("%H:%M"))
        } else {
            day
        }
    }

    /// A date inside a sentence: the words are lowercased, month names are not.
    fn inline(self, date: String) -> String {
        if date == self.t("date.today") || date == self.t("date.yesterday") {
            date.to_lowercase()
        } else {
            date
        }
    }

    pub fn date_inline(self, millis: i64) -> String {
        self.inline(self.date(millis, false))
    }

    pub fn date(self, millis: i64, clock: bool) -> String {
        match Local.timestamp_millis_opt(millis).single() {
            Some(at) if millis > 0 => self.date_at(at, Local::now(), clock),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interpolation_is_literal() {
        let path = "C:\\Games\\{count}\\$&\\game.exe";
        let out = Lang::En.tf(
            "updates.packageProgress",
            &[("index", "1"), ("count", "2"), ("path", path)],
        );
        assert_eq!(out, format!("Package 1 of 2 · {path}"));
        assert_eq!(interpolate("{a} {b} { } {", |_| None), "{a} {b} { } {");
    }

    #[test]
    fn engine_messages_use_the_catalog() {
        let mut m = Msg::new("errors.stove.http");
        m.params.insert("status".into(), json!(401));
        assert_eq!(Lang::En.msg(&m), "STOVE returned HTTP 401.");
        assert!(
            Lang::Es
                .msg(&Msg::new("errors.nope"))
                .contains("errors.nope")
        );
    }

    #[test]
    fn language_preference_then_environment_then_engine() {
        let env = |v: &str| vec![v.to_string()];
        assert_eq!(detect("es", &env("en_US.UTF-8"), None), Lang::Es);
        assert_eq!(detect("system", &env("es_DO.UTF-8"), None), Lang::Es);
        assert_eq!(detect("system", &env("C"), Some("es-ES")), Lang::Es);
        assert_eq!(detect("system", &[], Some("ja")), Lang::En);
    }

    #[test]
    fn catalogs_cover_dates_and_numbers() {
        let now = Local.with_ymd_and_hms(2026, 12, 22, 15, 0, 0).unwrap();
        for lang in [Lang::En, Lang::Es] {
            assert!(MONTHS.iter().all(|m| lang.has(m)));
        }
        let at = Local.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
        assert_eq!(Lang::Es.date_at(at, now, true), "3 dic");
        assert_eq!(Lang::En.inline(Lang::En.date_at(at, now, false)), "Dec 3");
        assert_eq!(Lang::En.inline("Today".into()), "today");
        assert_eq!(Lang::En.date_at(now, now, true), "Today, 15:00");
        assert_eq!(Lang::Es.bytes(1.5 * 1024.0 * 1024.0), "1,5 MB");
    }
}
